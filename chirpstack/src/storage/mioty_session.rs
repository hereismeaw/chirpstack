//! Database-backed gateway ownership. Every radio mutation locks this row first,
//! so an expired process cannot mutate state after another owner takes over.
use chrono::{DateTime, Duration, Utc};
use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use lrwn::EUI64;
use uuid::Uuid;

use super::{
    DbConnection,
    error::Error,
    fields, get_async_db_conn,
    schema::{gateway, mioty_downlink, mioty_gateway_session as sessions},
};

pub const LEASE_SECONDS: i64 = 60;

#[derive(Clone)]
pub struct Lease {
    pub gateway_id: EUI64,
    pub owner: fields::Uuid,
}

pub async fn acquire(gateway_id: EUI64) -> Result<Option<Lease>, Error> {
    let owner = fields::Uuid::from(Uuid::new_v4());
    let mut conn = get_async_db_conn().await?;
    write_transaction!(conn, _, async |conn| {
        let now = Utc::now();
        let changed = diesel::update(
            sessions::table
                .find(gateway_id)
                .filter(sessions::expires_at.le(now)),
        )
        .set((
            sessions::owner.eq(owner),
            sessions::expires_at.eq(now + Duration::seconds(LEASE_SECONDS)),
        ))
        .execute(conn)
        .await?;
        if changed == 0 {
            let inserted = diesel::insert_into(sessions::table)
                .values((
                    sessions::gateway_id.eq(gateway_id),
                    sessions::owner.eq(owner),
                    sessions::expires_at.eq(now + Duration::seconds(LEASE_SECONDS)),
                    sessions::revision.eq(0i64),
                ))
                .on_conflict(sessions::gateway_id)
                .do_nothing()
                .execute(conn)
                .await?;
            if inserted == 0 {
                return Ok(None);
            }
        }
        Ok(Some(Lease { gateway_id, owner }))
    })
    .await
}

pub async fn renew(lease: &Lease) -> Result<i64, Error> {
    diesel::update(
        sessions::table
            .find(lease.gateway_id)
            .filter(sessions::owner.eq(lease.owner))
            .filter(sessions::expires_at.gt(Utc::now())),
    )
    .set(sessions::expires_at.eq(Utc::now() + Duration::seconds(LEASE_SECONDS)))
    .returning(sessions::revision)
    .get_result(&mut get_async_db_conn().await?)
    .await
    .map_err(|err| Error::from_diesel(err, "MIOTY session lease expired".into()))
}

pub async fn release(lease: &Lease) -> Result<(), Error> {
    diesel::delete(
        sessions::table
            .find(lease.gateway_id)
            .filter(sessions::owner.eq(lease.owner)),
    )
    .execute(&mut get_async_db_conn().await?)
    .await?;
    Ok(())
}

pub async fn owns(lease: &Lease) -> Result<bool, Error> {
    Ok(sessions::table
        .find(lease.gateway_id)
        .filter(sessions::owner.eq(lease.owner))
        .filter(sessions::expires_at.gt(Utc::now()))
        .count()
        .get_result::<i64>(&mut get_async_db_conn().await?)
        .await?
        == 1)
}

/// Keep this lock until the caller commits its transaction. Lease renewal,
/// takeover and mutation are serialized even when a process stalls mid-request.
pub async fn fence(
    conn: &mut DbConnection,
    gateway_id: EUI64,
    lease: Option<&Lease>,
) -> Result<(), Error> {
    let Some(lease) = lease else {
        return Ok(());
    }; // Unleased storage fixtures in unit tests.
    if gateway_id != lease.gateway_id {
        return Err(Error::NotAllowed("MIOTY gateway lease mismatch".into()));
    }
    let changed = diesel::update(
        sessions::table
            .find(gateway_id)
            .filter(sessions::owner.eq(lease.owner))
            .filter(sessions::expires_at.gt(Utc::now())),
    )
    .set(sessions::owner.eq(lease.owner))
    .execute(conn)
    .await?;
    if changed != 1 {
        return Err(Error::NotAllowed(
            "MIOTY gateway session is no longer owned by this connection".into(),
        ));
    }
    Ok(())
}

pub async fn notify(tenant_id: fields::Uuid) -> Result<(), Error> {
    diesel::update(
        sessions::table.filter(
            sessions::gateway_id.eq_any(
                gateway::table
                    .select(gateway::gateway_id)
                    .filter(gateway::tenant_id.eq(tenant_id)),
            ),
        ),
    )
    .set(sessions::revision.eq(sessions::revision + 1i64))
    .execute(&mut get_async_db_conn().await?)
    .await?;
    Ok(())
}

/// Ownership row of one Base Station, joined with inventory facts for display.
pub struct Status {
    pub gateway_id: EUI64,
    pub name: String,
    pub expires_at: DateTime<Utc>,
    pub last_seen_at: Option<DateTime<Utc>>,
    pub properties: fields::KeyValue,
    pub pending_downlinks: i64,
}

/// Number of the tenant's Base Stations with a non-expired ownership lease.
pub async fn active_count(tenant_id: fields::Uuid) -> Result<i64, Error> {
    Ok(sessions::table
        .filter(
            sessions::gateway_id.eq_any(
                gateway::table
                    .select(gateway::gateway_id)
                    .filter(gateway::tenant_id.eq(tenant_id)),
            ),
        )
        .filter(sessions::expires_at.gt(Utc::now()))
        .count()
        .get_result(&mut get_async_db_conn().await?)
        .await?)
}

/// Read-only ownership rows of one tenant, ordered by Base Station EUI.
/// Expired rows of crashed owners are included until another owner takes over.
pub async fn list_for_tenant(tenant_id: fields::Uuid, limit: i64) -> Result<Vec<Status>, Error> {
    let mut conn = get_async_db_conn().await?;
    let rows: Vec<(EUI64, DateTime<Utc>)> = sessions::table
        .select((sessions::gateway_id, sessions::expires_at))
        .filter(
            sessions::gateway_id.eq_any(
                gateway::table
                    .select(gateway::gateway_id)
                    .filter(gateway::tenant_id.eq(tenant_id)),
            ),
        )
        .order_by(sessions::gateway_id)
        .limit(limit)
        .load(&mut conn)
        .await?;
    let ids: Vec<EUI64> = rows.iter().map(|(id, _)| *id).collect();
    // The tenant filter is repeated: a gateway can be deleted between queries.
    let gateways: Vec<(EUI64, String, Option<DateTime<Utc>>, fields::KeyValue)> = gateway::table
        .select((
            gateway::gateway_id,
            gateway::name,
            gateway::last_seen_at,
            gateway::properties,
        ))
        .filter(gateway::gateway_id.eq_any(&ids))
        .filter(gateway::tenant_id.eq(tenant_id))
        .load(&mut conn)
        .await?;
    let pending: Vec<EUI64> = mioty_downlink::table
        .select(mioty_downlink::gateway_id)
        .filter(mioty_downlink::gateway_id.eq_any(&ids))
        .load(&mut conn)
        .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(gateway_id, expires_at)| {
            let (_, name, last_seen_at, properties) =
                gateways.iter().find(|gw| gw.0 == gateway_id)?.clone();
            Some(Status {
                gateway_id,
                name,
                expires_at,
                last_seen_at,
                properties,
                pending_downlinks: pending.iter().filter(|id| **id == gateway_id).count() as i64,
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn status_is_tenant_scoped_and_reports_expired_owners() {
        let _guard = crate::test::prepare().await;
        let (_, _, gw) = super::super::mioty::tests::fixture().await;
        let other = super::super::tenant::create(super::super::tenant::Tenant {
            name: "other tenant".into(),
            can_have_gateways: true,
            ..Default::default()
        })
        .await
        .unwrap();
        let foreign = super::super::gateway::create(super::super::gateway::Gateway {
            gateway_id: EUI64::from_be_bytes([3; 8]),
            tenant_id: other.id,
            name: "foreign mioty gateway".into(),
            gateway_type: 1,
            ..Default::default()
        })
        .await
        .unwrap();
        assert_eq!(active_count(gw.tenant_id).await.unwrap(), 0);
        assert!(list_for_tenant(gw.tenant_id, 10).await.unwrap().is_empty());
        let lease = acquire(gw.gateway_id).await.unwrap().unwrap();
        let foreign_lease = acquire(foreign.gateway_id).await.unwrap().unwrap();
        assert_eq!(active_count(gw.tenant_id).await.unwrap(), 1);
        let rows = list_for_tenant(gw.tenant_id, 10).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].gateway_id, gw.gateway_id);
        assert_eq!(rows[0].name, "mioty gateway");
        assert!(rows[0].expires_at > Utc::now());
        assert_eq!(rows[0].pending_downlinks, 0);
        assert!(list_for_tenant(gw.tenant_id, 0).await.unwrap().is_empty());
        // A crashed owner leaves an expired row: listed, but no longer active.
        diesel::update(sessions::table.find(gw.gateway_id))
            .set(sessions::expires_at.eq(Utc::now() - Duration::seconds(1)))
            .execute(&mut get_async_db_conn().await.unwrap())
            .await
            .unwrap();
        assert_eq!(active_count(gw.tenant_id).await.unwrap(), 0);
        assert_eq!(list_for_tenant(gw.tenant_id, 10).await.unwrap().len(), 1);
        assert_eq!(active_count(other.id).await.unwrap(), 1);
        release(&lease).await.unwrap();
        release(&foreign_lease).await.unwrap();
        assert!(list_for_tenant(gw.tenant_id, 10).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn gateway_lease_serializes_owners_and_fences_expired_connections() {
        let _guard = crate::test::prepare().await;
        let (dev, ep, gw) = super::super::mioty::tests::fixture().await;
        let (a, b) = tokio::join!(acquire(gw.gateway_id), acquire(gw.gateway_id));
        let a = a.unwrap();
        let b = b.unwrap();
        assert_eq!(usize::from(a.is_some()) + usize::from(b.is_some()), 1);
        let old = a.or(b).unwrap();
        assert_eq!(renew(&old).await.unwrap(), 0);
        notify(gw.tenant_id).await.unwrap();
        assert_eq!(renew(&old).await.unwrap(), 1);
        diesel::update(sessions::table.find(gw.gateway_id))
            .set(sessions::expires_at.eq(Utc::now() - Duration::seconds(1)))
            .execute(&mut get_async_db_conn().await.unwrap())
            .await
            .unwrap();
        let new = acquire(gw.gateway_id).await.unwrap().unwrap();
        assert!(renew(&old).await.is_err());
        assert!(
            fence(
                &mut get_async_db_conn().await.unwrap(),
                gw.gateway_id,
                Some(&old)
            )
            .await
            .is_err()
        );
        release(&old).await.unwrap();
        assert!(owns(&new).await.unwrap());
        let now = Utc::now();
        let event = super::super::mioty::Event {
            id: Uuid::new_v4().into(),
            application_id: dev.application_id,
            payload: Vec::new(),
            variables: "{}".into(),
            ready_at: now,
            lease_until: now,
            kind: "uplink".into(),
            rx_key: None,
            attempts: 0,
        };
        assert!(
            super::super::mioty::accept_event_with_lease(
                &ep,
                1,
                gw.gateway_id,
                &event,
                now,
                Some(&old)
            )
            .await
            .is_err()
        );
        assert_eq!(
            super::super::mioty::get(ep.dev_eui)
                .await
                .unwrap()
                .last_packet_counter,
            -1
        );
        assert!(
            super::super::mioty::accept_event_with_lease(
                &ep,
                1,
                gw.gateway_id,
                &event,
                now,
                Some(&new)
            )
            .await
            .unwrap()
        );
        super::super::device_queue::enqueue_item(super::super::device_queue::DeviceQueueItem {
            dev_eui: ep.dev_eui,
            data: vec![1],
            ..Default::default()
        })
        .await
        .unwrap();
        assert!(
            super::super::mioty::reserve_downlink_with_lease(&ep, gw.gateway_id, 1, Some(&old))
                .await
                .is_err()
        );
        let (dl, _) =
            super::super::mioty::reserve_downlink_with_lease(&ep, gw.gateway_id, 1, Some(&new))
                .await
                .unwrap()
                .unwrap();
        let result = super::super::mioty::Event {
            id: Uuid::new_v4().into(),
            kind: "txack".into(),
            ..event.clone()
        };
        assert!(
            super::super::mioty::finish_downlink_with_lease(&dl, true, &result, Some(&old))
                .await
                .is_err()
        );
        assert!(
            super::super::mioty::pending_downlink(ep.dev_eui)
                .await
                .is_ok()
        );
        super::super::mioty::finish_downlink_with_lease(&dl, true, &result, Some(&new))
            .await
            .unwrap();
        release(&new).await.unwrap();
        assert!(acquire(gw.gateway_id).await.unwrap().is_some());
    }
}
