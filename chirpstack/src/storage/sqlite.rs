use std::sync::{LazyLock, RwLock};
use std::time::Instant;

use anyhow::Result;
use tracing::info;

use crate::monitoring::prometheus;
use diesel::sqlite::SqliteConnection;
use diesel::{Connection, ConnectionError, ConnectionResult};
use diesel_async::pooled_connection::deadpool::{Object as DeadpoolObject, Pool as DeadpoolPool};
use diesel_async::pooled_connection::{AsyncDieselConnectionManager, ManagerConfig};
use diesel_async::sync_connection_wrapper::SyncConnectionWrapper;
use futures::future::{BoxFuture, FutureExt, TryFutureExt};
use prometheus_client::metrics::histogram::{Histogram, exponential_buckets};

use crate::config;

pub type AsyncSqlitePool = DeadpoolPool<SyncConnectionWrapper<SqliteConnection>>;
pub type AsyncSqlitePoolConnection = DeadpoolObject<SyncConnectionWrapper<SqliteConnection>>;

static ASYNC_SQLITE_POOL: LazyLock<RwLock<Option<AsyncSqlitePool>>> =
    LazyLock::new(|| RwLock::new(None));
static STORAGE_SQLITE_CONN_GET: LazyLock<Histogram> = LazyLock::new(|| {
    let histogram = Histogram::new(exponential_buckets(0.001, 2.0, 12));
    prometheus::register(
        "storage_sqlite_conn_get_duration_seconds",
        "Time between requesting a SQLite connection and the connection-pool returning it",
        histogram.clone(),
    );
    histogram
});

pub fn setup(conf: &config::Sqlite) -> Result<()> {
    info!("Setting up SQLite connection pool");
    let mut config = ManagerConfig::default();
    config.custom_setup = Box::new(sqlite_establish_connection);
    let mgr =
        AsyncDieselConnectionManager::<SyncConnectionWrapper<SqliteConnection>>::new_with_config(
            &conf.path, config,
        );
    let pool = DeadpoolPool::builder(mgr)
        .max_size(conf.max_open_connections as usize)
        .build()?;
    set_async_db_pool(pool);

    Ok(())
}

fn sqlite_establish_connection(
    url: &str,
) -> BoxFuture<'_, ConnectionResult<SyncConnectionWrapper<SqliteConnection>>> {
    let url = url.to_string();
    tokio::task::spawn_blocking(
        move || -> ConnectionResult<SyncConnectionWrapper<SqliteConnection>> {
            let mut conn = SqliteConnection::establish(&url)?;

            use diesel::connection::SimpleConnection;
            let conf = config::get();
            let pragmas = &conf
                .sqlite
                .pragmas
                .iter()
                .map(|p| format!("PRAGMA {};", p))
                .collect::<Vec<String>>()
                .join("");
            conn.batch_execute(pragmas)
                .map_err(|err| ConnectionError::BadConnection(err.to_string()))?;
            Ok(SyncConnectionWrapper::new(conn))
        },
    )
    .unwrap_or_else(|err| Err(ConnectionError::BadConnection(err.to_string())))
    .boxed()
}

fn get_async_db_pool() -> Result<AsyncSqlitePool> {
    let pool_r = ASYNC_SQLITE_POOL.read().unwrap();
    let pool: AsyncSqlitePool = pool_r
        .as_ref()
        .ok_or_else(|| anyhow!("SQLite connection pool is not initialized"))?
        .clone();
    Ok(pool)
}

pub async fn get_async_db_conn() -> Result<AsyncSqlitePoolConnection> {
    let pool = get_async_db_pool()?;

    let start = Instant::now();
    let res = pool.get().await?;

    STORAGE_SQLITE_CONN_GET.observe(start.elapsed().as_secs_f64());

    Ok(res)
}

fn set_async_db_pool(p: AsyncSqlitePool) {
    let mut pool_w = ASYNC_SQLITE_POOL.write().unwrap();
    *pool_w = Some(p);
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::sql_types::Integer;
    use diesel_async::{AsyncConnection, RunQueryDsl};
    use std::time::Duration;
    use tokio::sync::oneshot;

    use crate::storage::error::Error;

    #[derive(diesel::QueryableByName)]
    struct Counter {
        #[diesel(sql_type = Integer)]
        value: i32,
    }

    #[tokio::test]
    async fn write_transaction_waits_before_reading_a_concurrent_writer() {
        // Use two real connections: :memory: or a one-connection pool cannot
        // reproduce SQLite's deferred read-to-write lock upgrade failure.
        let directory =
            std::env::temp_dir().join(format!("chirpstack-sqlite-writer-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("counter.sqlite");
        let url = path.to_str().unwrap();
        let mut first = SyncConnectionWrapper::<SqliteConnection>::establish(url)
            .await
            .unwrap();
        diesel::sql_query("CREATE TABLE counter (value INTEGER NOT NULL)")
            .execute(&mut first)
            .await
            .unwrap();
        diesel::sql_query("INSERT INTO counter VALUES (0)")
            .execute(&mut first)
            .await
            .unwrap();
        let mut second = SyncConnectionWrapper::<SqliteConnection>::establish(url)
            .await
            .unwrap();
        for conn in [&mut first, &mut second] {
            diesel::sql_query("PRAGMA busy_timeout=5000")
                .execute(conn)
                .await
                .unwrap();
        }
        let (locked_tx, locked_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let writer = tokio::spawn(async move {
            write_transaction!(first, (), async |conn| {
                let counter: Counter = diesel::sql_query("SELECT value FROM counter")
                    .get_result(conn)
                    .await?;
                assert_eq!(counter.value, 0);
                locked_tx.send(()).unwrap();
                release_rx.await.unwrap();
                diesel::sql_query("UPDATE counter SET value=1")
                    .execute(conn)
                    .await?;
                Ok(())
            })
            .await
            .unwrap();
        });
        locked_rx.await.unwrap();
        let (attempt_tx, attempt_rx) = oneshot::channel();
        let (entered_tx, mut entered_rx) = oneshot::channel();
        let contender = tokio::spawn(async move {
            attempt_tx.send(()).unwrap();
            write_transaction!(second, (), async |conn| {
                entered_tx.send(()).unwrap();
                let counter: Counter = diesel::sql_query("SELECT value FROM counter")
                    .get_result(conn)
                    .await?;
                assert_eq!(counter.value, 1);
                diesel::sql_query("UPDATE counter SET value=2")
                    .execute(conn)
                    .await?;
                Ok(())
            })
            .await
            .unwrap();
            second
        });
        attempt_rx.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut entered_rx)
                .await
                .is_err(),
            "a competing writer must acquire the write lock before reading"
        );
        release_tx.send(()).unwrap();
        writer.await.unwrap();
        let mut second = contender.await.unwrap();
        entered_rx.await.unwrap();
        let counter: Counter = diesel::sql_query("SELECT value FROM counter")
            .get_result(&mut second)
            .await
            .unwrap();
        assert_eq!(counter.value, 2);
        drop(second);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
