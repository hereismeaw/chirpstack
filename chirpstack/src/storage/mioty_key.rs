//! Data keys protecting the mioty End Point keys at rest. Each data key is
//! stored wrapped (encrypted) by the master key of the server; see
//! `crate::mioty::keyring`. Never log the wrapped or unwrapped key material.
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel_async::RunQueryDsl;

use super::{error::Error, get_async_db_conn, schema::mioty_data_key};

#[derive(Queryable, Insertable, Clone)]
#[diesel(table_name = mioty_data_key)]
pub struct DataKey {
    pub id: i32,
    pub wrapped_key: Vec<u8>,
    pub master_key_fingerprint: Vec<u8>,
    pub active: bool,
    pub created_at: DateTime<Utc>,
}

/// Maps a data key to its new (wrapped key, master key fingerprint).
pub type RewrapFn<'a> = dyn Fn(&DataKey) -> anyhow::Result<(Vec<u8>, Vec<u8>)> + Sync + 'a;

pub async fn list() -> Result<Vec<DataKey>, Error> {
    Ok(mioty_data_key::table
        .order(mioty_data_key::id.asc())
        .load(&mut get_async_db_conn().await?)
        .await?)
}

/// Insert the first active data key. Returns false when another server
/// instance created one first; the caller must then load that one.
pub async fn create_first(key: &DataKey) -> Result<bool, Error> {
    let mut conn = get_async_db_conn().await?;
    write_transaction!(conn, bool, async |conn| {
        let count: i64 = mioty_data_key::table.count().get_result(conn).await?;
        if count != 0 {
            return Ok(false);
        }
        diesel::insert_into(mioty_data_key::table)
            .values(key)
            .execute(conn)
            .await?;
        Ok(true)
    })
    .await
}

/// Re-wrap every data key under a new master key in one transaction. Fails
/// when a row is not wrapped by the expected master key, i.e. another
/// instance rotated the master key concurrently.
pub async fn rewrap(expected_fingerprint: &[u8], f: &RewrapFn<'_>) -> Result<usize, Error> {
    let mut conn = get_async_db_conn().await?;
    write_transaction!(conn, usize, async |conn| {
        let query = mioty_data_key::table.order(mioty_data_key::id.asc());
        #[cfg(feature = "postgres")]
        let query = query.for_update();
        let keys: Vec<DataKey> = query.load(conn).await?;
        for key in &keys {
            if key.master_key_fingerprint != expected_fingerprint {
                return Err(Error::NotAllowed(
                    "a data key is wrapped by another master key; reload and retry".into(),
                ));
            }
            let (wrapped, fingerprint) = f(key)?;
            diesel::update(mioty_data_key::table.find(key.id))
                .set((
                    mioty_data_key::wrapped_key.eq(wrapped),
                    mioty_data_key::master_key_fingerprint.eq(fingerprint),
                ))
                .execute(conn)
                .await?;
        }
        Ok(keys.len())
    })
    .await
}
