//! Persistent native MIOTY endpoint state. Secret fields must never be logged.
use super::{
    error::Error,
    fields, get_async_db_conn,
    schema::{
        application, device, device_queue_item, gateway, mioty_device, mioty_downlink, mioty_event,
    },
};
use crate::mioty::keyring::{self, Column};
use anyhow::Result;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use lrwn::EUI64;

/// Database row. Key columns hold either a sealed value (see
/// `crate::mioty::keyring`) or, before encryption was enabled, the plain key.
#[derive(Queryable, Insertable, Clone)]
#[diesel(table_name = mioty_device)]
pub(crate) struct EndpointRow {
    dev_eui: EUI64,
    ep_class: String,
    short_address: i32,
    network_key: Vec<u8>,
    application_key: Vec<u8>,
    session_key: Vec<u8>,
    application_crypto: i16,
    session_context: Vec<u8>,
    attach_counter: i64,
    last_packet_counter: i64,
    last_downlink_counter: i64,
    pre_attach: bool,
    attached: bool,
    radio_flags: i16,
    serving_gateway: Option<EUI64>,
}

/// An End Point with plain keys. Secret fields must never be logged.
#[derive(Clone, PartialEq)]
pub struct Endpoint {
    pub dev_eui: EUI64,
    pub ep_class: String,
    pub short_address: i32,
    pub network_key: Vec<u8>,
    pub application_key: Vec<u8>,
    pub session_key: Vec<u8>,
    pub application_crypto: i16,
    pub session_context: Vec<u8>,
    pub attach_counter: i64,
    pub last_packet_counter: i64,
    pub last_downlink_counter: i64,
    pub pre_attach: bool,
    pub attached: bool,
    pub radio_flags: i16,
    pub serving_gateway: Option<EUI64>,
}

impl Endpoint {
    /// Seal the keys for an insert.
    pub(crate) fn to_row(&self) -> Result<EndpointRow, Error> {
        let eui = self.dev_eui;
        Ok(EndpointRow {
            dev_eui: eui,
            ep_class: self.ep_class.clone(),
            short_address: self.short_address,
            network_key: keyring::seal(eui, Column::Network, &self.network_key)?,
            application_key: keyring::seal(eui, Column::Application, &self.application_key)?,
            session_key: keyring::seal(eui, Column::Session, &self.session_key)?,
            application_crypto: self.application_crypto,
            session_context: self.session_context.clone(),
            attach_counter: self.attach_counter,
            last_packet_counter: self.last_packet_counter,
            last_downlink_counter: self.last_downlink_counter,
            pre_attach: self.pre_attach,
            attached: self.attached,
            radio_flags: self.radio_flags,
            serving_gateway: self.serving_gateway,
        })
    }
}

fn from_row(r: EndpointRow, keys: [Vec<u8>; 3]) -> Endpoint {
    let [network_key, application_key, session_key] = keys;
    Endpoint {
        dev_eui: r.dev_eui,
        ep_class: r.ep_class,
        short_address: r.short_address,
        network_key,
        application_key,
        session_key,
        application_crypto: r.application_crypto,
        session_context: r.session_context,
        attach_counter: r.attach_counter,
        last_packet_counter: r.last_packet_counter,
        last_downlink_counter: r.last_downlink_counter,
        pre_attach: r.pre_attach,
        attached: r.attached,
        radio_flags: r.radio_flags,
        serving_gateway: r.serving_gateway,
    }
}

async fn open_row(r: EndpointRow) -> Result<Endpoint, Error> {
    let eui = r.dev_eui;
    let keys = [
        keyring::open(eui, Column::Network, &r.network_key).await?,
        keyring::open(eui, Column::Application, &r.application_key).await?,
        keyring::open(eui, Column::Session, &r.session_key).await?,
    ];
    Ok(from_row(r, keys))
}

/// For use inside transactions; see `keyring::open_cached`.
fn open_row_cached(r: EndpointRow) -> Result<Endpoint, Error> {
    let eui = r.dev_eui;
    let keys = [
        keyring::open_cached(eui, Column::Network, &r.network_key)?,
        keyring::open_cached(eui, Column::Application, &r.application_key)?,
        keyring::open_cached(eui, Column::Session, &r.session_key)?,
    ];
    Ok(from_row(r, keys))
}

pub async fn get(eui: EUI64) -> Result<Endpoint, Error> {
    let row: EndpointRow = mioty_device::table
        .find(eui)
        .first(&mut get_async_db_conn().await?)
        .await
        .map_err(|err| Error::from_diesel(err, eui.to_string()))?;
    open_row(row).await
}

/// Lock the row and check that the session and application keys are those
/// `ep` was loaded with. False when the row is gone or the keys changed.
async fn keys_unchanged(conn: &mut super::DbConnection, ep: &Endpoint) -> Result<bool, Error> {
    let query = mioty_device::table
        .find(ep.dev_eui)
        .select((mioty_device::session_key, mioty_device::application_key));
    #[cfg(feature = "postgres")]
    let query = query.for_update();
    let Some((session_key, application_key)): Option<(Vec<u8>, Vec<u8>)> =
        query.first(conn).await.optional()?
    else {
        return Ok(false);
    };
    // Compare plain keys: sealed values differ after a data key rotation.
    let eui = ep.dev_eui;
    Ok(
        keyring::open_cached(eui, Column::Session, &session_key)? == ep.session_key
            && keyring::open_cached(eui, Column::Application, &application_key)?
                == ep.application_key,
    )
}

pub async fn update(
    ep: &Endpoint,
    dev: super::device::Device,
    preserve_network_key: bool,
    preserve_application_key: bool,
) -> Result<super::device::Device, Error> {
    let mut conn = get_async_db_conn().await?;
    write_transaction!(conn, super::device::Device, async |conn| {
        let query = mioty_device::table.find(ep.dev_eui);
        #[cfg(feature = "postgres")]
        let query = query.for_update();
        let current_row: EndpointRow = query.first(conn).await?;
        let stored_session_key = current_row.session_key.clone();
        let current = open_row_cached(current_row)?;
        let mut ep = ep.clone();
        if preserve_network_key {
            ep.network_key.clone_from(&current.network_key);
        }
        if preserve_application_key {
            ep.application_key.clone_from(&current.application_key);
        }
        if ep.application_crypto != 0 && ep.application_key.len() != 16 {
            return Err(Error::Validation(
                "application key is required for the selected crypto mode".into(),
            ));
        }
        if mioty_downlink::table
            .find(ep.dev_eui)
            .count()
            .get_result::<i64>(conn)
            .await?
            != 0
        {
            return Err(Error::NotAllowed(
                "wait for the pending MIOTY downlink before changing device settings".into(),
            ));
        }
        let reset = ep.network_key != current.network_key
            || ep.pre_attach != current.pre_attach
            || ep.ep_class != current.ep_class;
        let eui = ep.dev_eui;
        let network_key = keyring::seal(eui, Column::Network, &ep.network_key)?;
        let application_key = keyring::seal(eui, Column::Application, &ep.application_key)?;
        let session_key = if reset {
            keyring::seal(eui, Column::Session, &ep.network_key)?
        } else {
            stored_session_key
        };
        // Configuration changes never write a stale copy of runtime counters.
        diesel::update(mioty_device::table.find(ep.dev_eui))
            .set((
                mioty_device::ep_class.eq(&ep.ep_class),
                mioty_device::short_address.eq(ep.short_address),
                mioty_device::network_key.eq(&network_key),
                mioty_device::application_key.eq(&application_key),
                mioty_device::application_crypto.eq(ep.application_crypto),
                mioty_device::pre_attach.eq(ep.pre_attach),
                mioty_device::radio_flags.eq(ep.radio_flags),
                mioty_device::attached.eq(if reset {
                    ep.pre_attach || ep.ep_class == "Z"
                } else {
                    current.attached
                }),
                mioty_device::session_key.eq(&session_key),
                mioty_device::session_context.eq(if reset {
                    &[][..]
                } else {
                    current.session_context.as_slice()
                }),
            ))
            .execute(conn)
            .await?;
        super::device::update_with_conn(dev, conn).await
    })
    .await
}

#[derive(Queryable, Insertable, Clone)]
#[diesel(table_name = mioty_downlink)]
pub struct Downlink {
    pub dev_eui: EUI64,
    pub queue_item_id: fields::Uuid,
    pub gateway_id: EUI64,
    pub queue_id: i64,
    pub packet_counter: i64,
}

/// Reserve one item for a receive window across all gateway connections.
#[cfg(test)]
pub async fn reserve_downlink(
    ep: &Endpoint,
    gateway_id: EUI64,
    counter: u32,
) -> Result<Option<(Downlink, super::device_queue::DeviceQueueItem)>, Error> {
    reserve_downlink_with_lease(ep, gateway_id, counter, None).await
}

pub async fn reserve_downlink_with_lease(
    ep: &Endpoint,
    gateway_id: EUI64,
    counter: u32,
    lease: Option<&super::mioty_session::Lease>,
) -> Result<Option<(Downlink, super::device_queue::DeviceQueueItem)>, Error> {
    let eui = ep.dev_eui;
    let mut conn = get_async_db_conn().await?;
    write_transaction!(conn, _, async |conn| {
        super::mioty_session::fence(conn, gateway_id, lease).await?;
        if !super::mioty_rf::permits_tx_with_conn(conn, gateway_id).await? {
            crate::mioty::metrics::tx_blocked();
            tracing::debug!(%gateway_id, "MIOTY downlink reservation blocked by RF policy");
            return Ok(None);
        }
        if !keys_unchanged(conn, ep).await? {
            return Ok(None);
        }
        // The conditional write serializes reservations on SQLite and PostgreSQL.
        let changed = diesel::update(
            mioty_device::table
                .find(eui)
                .filter(mioty_device::attached.eq(true))
                .filter(mioty_device::ep_class.eq("A"))
                .filter(mioty_device::application_crypto.eq(ep.application_crypto))
                .filter(mioty_device::attach_counter.eq(ep.attach_counter))
                .filter(
                    mioty_device::dev_eui.eq_any(
                        device::table
                            .select(device::dev_eui)
                            .filter(device::is_disabled.eq(false)),
                    ),
                )
                .filter(mioty_device::last_packet_counter.eq(i64::from(counter)))
                .filter(mioty_device::last_downlink_counter.lt(i64::from(counter))),
        )
        .set(mioty_device::last_downlink_counter.eq(i64::from(counter)))
        .execute(conn)
        .await?;
        if changed == 0 {
            return Ok(None);
        }
        if mioty_downlink::table
            .find(eui)
            .count()
            .get_result::<i64>(conn)
            .await?
            != 0
        {
            return Ok(None);
        }
        let qi = device_queue_item::table
            .filter(device_queue_item::dev_eui.eq(eui))
            .filter(device_queue_item::is_pending.eq(false))
            .order(device_queue_item::created_at.asc())
            .first::<super::device_queue::DeviceQueueItem>(conn)
            .await
            .optional()?;
        let Some(qi) = qi else {
            return Ok(None);
        };
        let queue_id =
            i64::from_be_bytes(uuid::Uuid::new_v4().as_bytes()[..8].try_into().unwrap()) & i64::MAX;
        let dl = Downlink {
            dev_eui: eui,
            queue_item_id: qi.id,
            gateway_id,
            queue_id,
            packet_counter: counter.into(),
        };
        diesel::insert_into(mioty_downlink::table)
            .values(&dl)
            .execute(conn)
            .await?;
        diesel::update(device_queue_item::table.find(qi.id))
            .set(device_queue_item::is_pending.eq(true))
            .execute(conn)
            .await?;
        Ok(Some((dl, qi)))
    })
    .await
}

pub async fn pending_downlink(eui: EUI64) -> Result<Downlink, Error> {
    Ok(mioty_downlink::table
        .find(eui)
        .first(&mut get_async_db_conn().await?)
        .await?)
}

pub async fn gateway_has_pending(gateway_id: EUI64) -> Result<bool, Error> {
    Ok(mioty_downlink::table
        .filter(mioty_downlink::gateway_id.eq(gateway_id))
        .count()
        .get_result::<i64>(&mut get_async_db_conn().await?)
        .await?
        != 0)
}

pub async fn flush_queue(eui: EUI64) -> Result<(), Error> {
    let mut conn = get_async_db_conn().await?;
    write_transaction!(conn, (), async |conn| {
        // Serialize with reservations before checking and deleting queue entries.
        diesel::update(mioty_device::table.find(eui))
            .set(mioty_device::dev_eui.eq(eui))
            .execute(conn)
            .await?;
        if device_queue_item::table
            .filter(device_queue_item::dev_eui.eq(eui))
            .filter(device_queue_item::is_pending.eq(true))
            .count()
            .get_result::<i64>(conn)
            .await?
            != 0
        {
            return Err(Error::NotAllowed(
                "MIOTY downlink is pending at a gateway; wait for its result".into(),
            ));
        }
        diesel::delete(device_queue_item::table.filter(device_queue_item::dev_eui.eq(eui)))
            .execute(conn)
            .await?;
        Ok(())
    })
    .await
}

pub async fn delete_device(eui: EUI64) -> Result<(), Error> {
    let mut conn = get_async_db_conn().await?;
    write_transaction!(conn, (), async |conn| {
        diesel::update(mioty_device::table.find(eui))
            .set(mioty_device::dev_eui.eq(eui))
            .execute(conn)
            .await?;
        if mioty_downlink::table
            .find(eui)
            .count()
            .get_result::<i64>(conn)
            .await?
            != 0
        {
            return Err(Error::NotAllowed(
                "wait for the pending MIOTY downlink before deleting the device".into(),
            ));
        }
        let count = diesel::delete(device::table.find(eui))
            .execute(conn)
            .await?;
        if count != 1 {
            return Err(Error::NotFound(eui.to_string()));
        }
        Ok(())
    })
    .await
}

/// Retire a confirmed result or release for a later window after an explicit rejection.
#[cfg(test)]
pub async fn finish_downlink(dl: &Downlink, sent: bool, event: &Event) -> Result<(), Error> {
    finish_downlink_with_lease(dl, sent, event, None).await
}

pub async fn finish_downlink_with_lease(
    dl: &Downlink,
    sent: bool,
    event: &Event,
    lease: Option<&super::mioty_session::Lease>,
) -> Result<(), Error> {
    let mut conn = get_async_db_conn().await?;
    write_transaction!(conn, (), async |conn| {
        super::mioty_session::fence(conn, dl.gateway_id, lease).await?;
        let deleted = diesel::delete(
            mioty_downlink::table
                .find(dl.dev_eui)
                .filter(mioty_downlink::queue_id.eq(dl.queue_id)),
        )
        .execute(conn)
        .await?;
        if deleted != 1 {
            return Err(Error::NotFound(dl.queue_item_id.to_string()));
        }
        if sent {
            diesel::delete(device_queue_item::table.find(dl.queue_item_id))
                .execute(conn)
                .await?;
        } else {
            diesel::update(device_queue_item::table.find(dl.queue_item_id))
                .set(device_queue_item::is_pending.eq(false))
                .execute(conn)
                .await?;
        }
        diesel::insert_into(mioty_event::table)
            .values(event)
            .execute(conn)
            .await?;
        Ok(())
    })
    .await
}

/// A new BSSCI session discards the previous gateway queue. Retry in a newer
/// radio window; preserve last_downlink_counter to prevent counter reuse.
#[cfg(test)]
pub async fn reset_gateway_downlinks(gateway_id: EUI64) -> Result<(), Error> {
    reset_gateway_downlinks_with_lease(gateway_id, None).await
}

pub async fn reset_gateway_downlinks_with_lease(
    gateway_id: EUI64,
    lease: Option<&super::mioty_session::Lease>,
) -> Result<(), Error> {
    let mut conn = get_async_db_conn().await?;
    write_transaction!(conn, (), async |conn| {
        super::mioty_session::fence(conn, gateway_id, lease).await?;
        let items: Vec<Downlink> = mioty_downlink::table
            .filter(mioty_downlink::gateway_id.eq(gateway_id))
            .load(conn)
            .await?;
        for dl in items {
            diesel::update(device_queue_item::table.find(dl.queue_item_id))
                .set(device_queue_item::is_pending.eq(false))
                .execute(conn)
                .await?;
        }
        diesel::delete(mioty_downlink::table.filter(mioty_downlink::gateway_id.eq(gateway_id)))
            .execute(conn)
            .await?;
        Ok(())
    })
    .await
}

#[derive(Queryable, Insertable, Clone)]
#[diesel(table_name = mioty_event)]
pub struct Event {
    pub id: fields::Uuid,
    pub application_id: fields::Uuid,
    pub payload: Vec<u8>,
    pub variables: String,
    pub ready_at: DateTime<Utc>,
    pub lease_until: DateTime<Utc>,
    pub kind: String,
    pub rx_key: Option<String>,
    pub attempts: i32,
}

/// Commit acceptance and event together. A process crash cannot leave an
/// accepted packet without its integration event in the durable outbox.
#[cfg(test)]
pub async fn accept_event(
    ep: &Endpoint,
    counter: u32,
    gateway_id: EUI64,
    event: &Event,
    time: DateTime<Utc>,
) -> Result<bool, Error> {
    accept_event_with_lease(ep, counter, gateway_id, event, time, None).await
}

pub async fn accept_event_with_lease(
    ep: &Endpoint,
    counter: u32,
    gateway_id: EUI64,
    event: &Event,
    time: DateTime<Utc>,
    lease: Option<&super::mioty_session::Lease>,
) -> Result<bool, Error> {
    let mut conn = get_async_db_conn().await?;
    write_transaction!(conn, bool, async |conn| {
        super::mioty_session::fence(conn, gateway_id, lease).await?;
        if !keys_unchanged(conn, ep).await? {
            return Ok(false);
        }
        let changed = diesel::update(
            mioty_device::table
                .find(ep.dev_eui)
                .filter(mioty_device::last_packet_counter.lt(i64::from(counter)))
                .filter(
                    mioty_device::dev_eui.eq_any(
                        device::table
                            .select(device::dev_eui)
                            .filter(device::is_disabled.eq(false)),
                    ),
                )
                .filter(mioty_device::application_crypto.eq(ep.application_crypto))
                .filter(mioty_device::attach_counter.eq(ep.attach_counter))
                .filter(mioty_device::attached.eq(true)),
        )
        .set((
            mioty_device::last_packet_counter.eq(i64::from(counter)),
            mioty_device::serving_gateway.eq(gateway_id),
        ))
        .execute(conn)
        .await?;
        if changed == 0 {
            return Ok(false);
        }
        diesel::insert_into(mioty_event::table)
            .values(event)
            .execute(conn)
            .await?;
        diesel::update(device::table.find(ep.dev_eui))
            .set(device::f_cnt_up.eq(i64::from(counter)))
            .execute(conn)
            .await?;
        diesel::update(
            device::table.find(ep.dev_eui).filter(
                device::last_seen_at
                    .is_null()
                    .or(device::last_seen_at.lt(time)),
            ),
        )
        .set(device::last_seen_at.eq(Some(time)))
        .execute(conn)
        .await?;
        Ok(true)
    })
    .await
}

pub async fn ready_events() -> Result<Vec<Event>, Error> {
    Ok(mioty_event::table
        .filter(mioty_event::ready_at.le(Utc::now()))
        .filter(mioty_event::lease_until.le(Utc::now()))
        .order(mioty_event::ready_at.asc())
        .limit(32)
        .load(&mut get_async_db_conn().await?)
        .await?)
}

pub async fn claim_event(event: &Event) -> Result<bool, Error> {
    Ok(diesel::update(
        mioty_event::table
            .find(event.id)
            .filter(mioty_event::lease_until.eq(event.lease_until)),
    )
    .set(mioty_event::lease_until.eq(Utc::now() + chrono::Duration::seconds(60)))
    .execute(&mut get_async_db_conn().await?)
    .await?
        == 1)
}

pub async fn delete_event(id: fields::Uuid) -> Result<(), Error> {
    diesel::delete(mioty_event::table.find(id))
        .execute(&mut get_async_db_conn().await?)
        .await?;
    Ok(())
}

pub async fn set_event_payload(id: fields::Uuid, payload: &[u8]) -> Result<(), Error> {
    diesel::update(mioty_event::table.find(id))
        .set(mioty_event::payload.eq(payload))
        .execute(&mut get_async_db_conn().await?)
        .await?;
    Ok(())
}

pub async fn set_event_attempts(id: fields::Uuid, attempts: i32) -> Result<(), Error> {
    diesel::update(mioty_event::table.find(id))
        .set(mioty_event::attempts.eq(attempts))
        .execute(&mut get_async_db_conn().await?)
        .await?;
    Ok(())
}

pub async fn for_tenant(tenant_id: fields::Uuid) -> Result<Vec<Endpoint>, Error> {
    let rows: Vec<EndpointRow> = mioty_device::table
        .inner_join(device::table.inner_join(application::table))
        .select(mioty_device::all_columns)
        .filter(application::tenant_id.eq(tenant_id))
        .filter(device::is_disabled.eq(false))
        .load(&mut get_async_db_conn().await?)
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(open_row(row).await?);
    }
    Ok(out)
}

type KeyColumns = (EUI64, Vec<u8>, Vec<u8>, Vec<u8>);
type RewriteFn<'a> = dyn Fn(EUI64, Column, &[u8]) -> anyhow::Result<Option<Vec<u8>>> + Sync + 'a;
/// Maps a stored key value to its new stored value.
pub type ResealFn<'a> = dyn Fn(EUI64, Column, &[u8]) -> anyhow::Result<Vec<u8>> + Sync + 'a;

fn key_columns() -> (
    mioty_device::dev_eui,
    mioty_device::network_key,
    mioty_device::application_key,
    mioty_device::session_key,
) {
    (
        mioty_device::dev_eui,
        mioty_device::network_key,
        mioty_device::application_key,
        mioty_device::session_key,
    )
}

/// Write `f(eui, column, stored)` to every key column where `f` returns
/// Some, in the caller's transaction. Returns the number of rows changed.
async fn rewrite_keys(conn: &mut super::DbConnection, f: &RewriteFn<'_>) -> Result<usize, Error> {
    let query = mioty_device::table.select(key_columns());
    #[cfg(feature = "postgres")]
    let query = query.for_update();
    let rows: Vec<KeyColumns> = query.load(conn).await?;
    let mut changed = 0;
    for (eui, network_key, application_key, session_key) in rows {
        let network_key = f(eui, Column::Network, &network_key)?;
        let application_key = f(eui, Column::Application, &application_key)?;
        let session_key = f(eui, Column::Session, &session_key)?;
        if network_key.is_none() && application_key.is_none() && session_key.is_none() {
            continue;
        }
        let target = mioty_device::table.find(eui);
        if let Some(v) = network_key {
            diesel::update(target)
                .set(mioty_device::network_key.eq(v))
                .execute(conn)
                .await?;
        }
        if let Some(v) = application_key {
            diesel::update(target)
                .set(mioty_device::application_key.eq(v))
                .execute(conn)
                .await?;
        }
        if let Some(v) = session_key {
            diesel::update(target)
                .set(mioty_device::session_key.eq(v))
                .execute(conn)
                .await?;
        }
        changed += 1;
    }
    Ok(changed)
}

/// Encrypt keys stored unencrypted (encryption enabled on an existing
/// database). Returns the number of End Points changed.
pub async fn seal_plaintext_keys() -> Result<usize, Error> {
    let mut conn = get_async_db_conn().await?;
    write_transaction!(conn, usize, async |conn| {
        rewrite_keys(conn, &|eui, column, stored| {
            if stored.is_empty() || keyring::is_sealed(stored) {
                return Ok(None);
            }
            keyring::seal(eui, column, stored).map(Some)
        })
        .await
    })
    .await
}

/// Insert `key` as the only active data key and re-encrypt every key with
/// `f`, in one transaction. Data keys older than `previous` are deleted; the
/// previous one stays readable for instances that have not reloaded yet.
pub async fn reseal_all_keys(
    key: &super::mioty_key::DataKey,
    previous: i32,
    f: &ResealFn<'_>,
) -> Result<usize, Error> {
    use super::schema::mioty_data_key;
    let mut conn = get_async_db_conn().await?;
    write_transaction!(conn, usize, async |conn| {
        diesel::update(mioty_data_key::table.filter(mioty_data_key::active.eq(true)))
            .set(mioty_data_key::active.eq(false))
            .execute(conn)
            .await?;
        diesel::insert_into(mioty_data_key::table)
            .values(key)
            .execute(conn)
            .await?;
        let changed = rewrite_keys(conn, &|eui, column, stored| {
            if stored.is_empty() {
                return Ok(None);
            }
            f(eui, column, stored).map(Some)
        })
        .await?;
        diesel::delete(mioty_data_key::table.filter(mioty_data_key::id.lt(previous)))
            .execute(conn)
            .await?;
        Ok(changed)
    })
    .await
}

/// How the End Point keys are stored.
#[derive(Debug, Default, PartialEq)]
pub struct KeyInventory {
    pub end_points: usize,
    /// End Points with at least one key stored unencrypted.
    pub unencrypted: usize,
    /// End Points with a key sealed by another than the active data key.
    pub previous_data_key: usize,
}

pub async fn key_inventory(active_data_key: i32) -> Result<KeyInventory, Error> {
    let rows: Vec<KeyColumns> = mioty_device::table
        .select(key_columns())
        .load(&mut get_async_db_conn().await?)
        .await?;
    let mut inv = KeyInventory {
        end_points: rows.len(),
        ..Default::default()
    };
    for (_, n, a, s) in &rows {
        let keys = [n, a, s];
        let values = keys.iter().filter(|v| !v.is_empty());
        if values.clone().any(|v| !keyring::is_sealed(v)) {
            inv.unencrypted += 1;
        } else if values
            .filter_map(|v| keyring::sealed_key_id(v))
            .any(|id| id != active_data_key)
        {
            inv.previous_data_key += 1;
        }
    }
    Ok(inv)
}

/// Inventory counts of one tenant for read-only status display.
#[derive(Debug, Default, PartialEq)]
pub struct TenantSummary {
    pub base_stations: i64,
    pub end_points: i64,
    pub attached_end_points: i64,
    pub disabled_end_points: i64,
    pub class_z_end_points: i64,
    pub pending_downlinks: i64,
}

pub async fn tenant_summary(tenant_id: fields::Uuid) -> Result<TenantSummary, Error> {
    let mut conn = get_async_db_conn().await?;
    let end_points = || {
        mioty_device::table
            .inner_join(device::table.inner_join(application::table))
            .filter(application::tenant_id.eq(tenant_id))
    };
    Ok(TenantSummary {
        base_stations: gateway::table
            .filter(gateway::tenant_id.eq(tenant_id))
            .filter(gateway::gateway_type.eq(1))
            .count()
            .get_result(&mut conn)
            .await?,
        end_points: end_points().count().get_result(&mut conn).await?,
        attached_end_points: end_points()
            .filter(device::is_disabled.eq(false))
            .filter(mioty_device::attached.eq(true))
            .count()
            .get_result(&mut conn)
            .await?,
        disabled_end_points: end_points()
            .filter(device::is_disabled.eq(true))
            .count()
            .get_result(&mut conn)
            .await?,
        class_z_end_points: end_points()
            .filter(mioty_device::ep_class.eq("Z"))
            .count()
            .get_result(&mut conn)
            .await?,
        pending_downlinks: mioty_downlink::table
            .filter(
                mioty_downlink::gateway_id.eq_any(
                    gateway::table
                        .select(gateway::gateway_id)
                        .filter(gateway::tenant_id.eq(tenant_id)),
                ),
            )
            .count()
            .get_result(&mut conn)
            .await?,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::storage::{self, device_queue, gateway};

    #[tokio::test]
    async fn summaries_filter_by_technology() {
        let _guard = crate::test::prepare().await;
        let (dev, _, gw) = fixture().await;
        let tenant_id = Some(gw.tenant_id.into());
        storage::device::create(storage::device::Device {
            dev_eui: EUI64::from_be_bytes([4; 8]),
            application_id: dev.application_id,
            device_profile_id: dev.device_profile_id,
            name: "lorawan".into(),
            last_seen_at: Some(Utc::now()),
            ..Default::default()
        })
        .await
        .unwrap();
        for id in [5u8, 6] {
            gateway::create(gateway::Gateway {
                gateway_id: EUI64::from_be_bytes([id; 8]),
                tenant_id: gw.tenant_id,
                name: format!("lorawan {id}"),
                stats_interval_secs: 30,
                ..Default::default()
            })
            .await
            .unwrap();
        }
        gateway::partial_update(
            gw.gateway_id,
            &gateway::GatewayChangeset {
                last_seen_at: Some(Some(Utc::now())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let gateways = |t| gateway::get_counts_by_state(&tenant_id, t);
        let all = gateways(None).await.unwrap();
        assert_eq!(
            all.online_count + all.offline_count + all.never_seen_count,
            3
        );
        let mioty = gateways(Some(1)).await.unwrap();
        assert_eq!(
            (
                mioty.online_count,
                mioty.offline_count,
                mioty.never_seen_count
            ),
            (1, 0, 0)
        );
        let lorawan = gateways(Some(0)).await.unwrap();
        assert_eq!(
            (
                lorawan.online_count,
                lorawan.offline_count,
                lorawan.never_seen_count
            ),
            (0, 0, 2)
        );
        let devices = |t| storage::device::get_active_inactive(&tenant_id, t);
        let total = |c: storage::device::DevicesActiveInactive| {
            c.active_count + c.inactive_count + c.never_seen_count
        };
        assert_eq!(total(devices(None).await.unwrap()), 2);
        let mioty = devices(Some(1)).await.unwrap();
        assert_eq!((mioty.never_seen_count, total(mioty)), (1, 1));
        let lorawan = devices(Some(0)).await.unwrap();
        assert_eq!((lorawan.active_count, total(lorawan)), (1, 1));
        // Another tenant sees nothing of either technology.
        let other = Some(uuid::Uuid::new_v4());
        assert_eq!(
            total(
                storage::device::get_active_inactive(&other, Some(1))
                    .await
                    .unwrap()
            ),
            0
        );
    }

    pub(crate) async fn fixture() -> (super::super::device::Device, Endpoint, gateway::Gateway) {
        crate::integration::set_mock().await;
        crate::integration::mock::reset().await;
        let dp = storage::device_profile::test::create_device_profile(None).await;
        let app =
            storage::application::test::create_application(dp.tenant_id.map(Into::into)).await;
        let eui = EUI64::from_be_bytes([1; 8]);
        let ep = Endpoint {
            dev_eui: eui,
            ep_class: "A".into(),
            short_address: 1,
            network_key: vec![1; 16],
            application_key: Vec::new(),
            session_key: vec![1; 16],
            application_crypto: 0,
            session_context: Vec::new(),
            attach_counter: -1,
            last_packet_counter: -1,
            last_downlink_counter: -1,
            pre_attach: true,
            attached: true,
            radio_flags: 0,
            serving_gateway: None,
        };
        let dev = storage::device::create_with_mioty(
            storage::device::Device {
                dev_eui: eui,
                application_id: app.id,
                device_profile_id: dp.id,
                device_type: 1,
                name: "mioty".into(),
                ..Default::default()
            },
            Some(ep.clone()),
        )
        .await
        .unwrap();
        let gw = gateway::create(gateway::Gateway {
            gateway_id: EUI64::from_be_bytes([2; 8]),
            tenant_id: app.tenant_id,
            name: "mioty gateway".into(),
            gateway_type: 1,
            ..Default::default()
        })
        .await
        .unwrap();
        (dev, ep, gw)
    }

    fn event(app: fields::Uuid) -> Event {
        Event {
            id: uuid::Uuid::new_v4().into(),
            application_id: app,
            payload: vec![1],
            variables: "{}".into(),
            ready_at: Utc::now(),
            lease_until: Utc::now(),
            kind: "uplink".into(),
            rx_key: None,
            attempts: 0,
        }
    }

    #[tokio::test]
    async fn counter_and_outbox_commit_together() {
        let _guard = crate::test::prepare().await;
        let (dev, ep, gw) = fixture().await;
        let bad = event(uuid::Uuid::nil().into());
        assert!(
            accept_event(&ep, 1, gw.gateway_id, &bad, Utc::now())
                .await
                .is_err()
        );
        assert_eq!(get(ep.dev_eui).await.unwrap().last_packet_counter, -1);
        let good = event(dev.application_id);
        assert!(
            accept_event(&ep, 1, gw.gateway_id, &good, Utc::now())
                .await
                .unwrap()
        );
        assert!(
            !accept_event(
                &ep,
                1,
                gw.gateway_id,
                &event(dev.application_id),
                Utc::now()
            )
            .await
            .unwrap()
        );
        assert!(
            !accept_event(
                &ep,
                0,
                gw.gateway_id,
                &event(dev.application_id),
                Utc::now()
            )
            .await
            .unwrap()
        );
        let events = ready_events().await.unwrap();
        assert_eq!(events.len(), 1);
        assert!(claim_event(&events[0]).await.unwrap());
        assert!(!claim_event(&events[0]).await.unwrap());
        assert!(ready_events().await.unwrap().is_empty());
        delete_event(good.id).await.unwrap();
        assert_eq!(storage::device::get(&ep.dev_eui).await.unwrap().f_cnt_up, 1);
    }

    #[tokio::test]
    async fn queue_reservations_survive_reset_without_counter_reuse() {
        let _guard = crate::test::prepare().await;
        let (dev, ep, gw) = fixture().await;
        assert!(
            accept_event(
                &ep,
                1,
                gw.gateway_id,
                &event(dev.application_id),
                Utc::now()
            )
            .await
            .unwrap()
        );
        let item = device_queue::enqueue_item(device_queue::DeviceQueueItem {
            dev_eui: ep.dev_eui,
            data: vec![42],
            ..Default::default()
        })
        .await
        .unwrap();
        let (dl, _) = reserve_downlink(&ep, gw.gateway_id, 1)
            .await
            .unwrap()
            .unwrap();
        assert!(
            reserve_downlink(&ep, gw.gateway_id, 1)
                .await
                .unwrap()
                .is_none()
        );
        assert!(flush_queue(ep.dev_eui).await.is_err());
        assert!(update(&ep, dev.clone(), true, true).await.is_err());
        reset_gateway_downlinks(gw.gateway_id).await.unwrap();
        assert!(
            !device_queue::get_item(&item.id.into())
                .await
                .unwrap()
                .is_pending
        );
        assert!(
            reserve_downlink(&ep, gw.gateway_id, 1)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            accept_event(
                &ep,
                2,
                gw.gateway_id,
                &event(dev.application_id),
                Utc::now()
            )
            .await
            .unwrap()
        );
        let (next, _) = reserve_downlink(&ep, gw.gateway_id, 2)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(next.queue_item_id, dl.queue_item_id);
        assert_ne!(next.queue_id, dl.queue_id);
        finish_downlink(&next, true, &event(dev.application_id))
            .await
            .unwrap();
        assert!(
            device_queue::get_for_dev_eui(&ep.dev_eui)
                .await
                .unwrap()
                .is_empty()
        );
        // A stale configuration read cannot rewind either counter.
        update(&ep, dev, true, true).await.unwrap();
        let current = get(ep.dev_eui).await.unwrap();
        assert_eq!(current.last_packet_counter, 2);
        assert_eq!(current.last_downlink_counter, 2);
    }

    #[tokio::test]
    async fn native_create_and_settings_updates_are_atomic() {
        let _guard = crate::test::prepare().await;
        let (mut dev, mut ep, _) = fixture().await;
        ep.short_address = 999;
        dev.name = String::new();
        assert!(update(&ep, dev.clone(), true, true).await.is_err());
        assert_eq!(get(ep.dev_eui).await.unwrap().short_address, 1);
        dev.dev_eui = EUI64::from_be_bytes([3; 8]);
        dev.name = "new device".into();
        ep.dev_eui = dev.dev_eui;
        ep.network_key = vec![1];
        assert!(
            storage::device::create_with_mioty(dev.clone(), Some(ep))
                .await
                .is_err()
        );
        assert!(storage::device::get(&dev.dev_eui).await.is_err());
    }

    #[tokio::test]
    async fn downlink_result_and_event_roll_back_and_commit_together() {
        let _guard = crate::test::prepare().await;
        let (dev, ep, gw) = fixture().await;
        accept_event(
            &ep,
            1,
            gw.gateway_id,
            &event(dev.application_id),
            Utc::now(),
        )
        .await
        .unwrap();
        let qi = device_queue::enqueue_item(device_queue::DeviceQueueItem {
            dev_eui: ep.dev_eui,
            data: vec![42],
            ..Default::default()
        })
        .await
        .unwrap();
        let (dl, _) = reserve_downlink(&ep, gw.gateway_id, 1)
            .await
            .unwrap()
            .unwrap();
        let mut result = event(uuid::Uuid::nil().into());
        result.kind = "txack".into();
        assert!(finish_downlink(&dl, true, &result).await.is_err());
        assert!(
            device_queue::get_item(&qi.id.into())
                .await
                .unwrap()
                .is_pending
        );
        assert_eq!(
            pending_downlink(ep.dev_eui).await.unwrap().queue_id,
            dl.queue_id
        );
        assert_eq!(ready_events().await.unwrap().len(), 1);
        result.application_id = dev.application_id;
        finish_downlink(&dl, true, &result).await.unwrap();
        assert!(device_queue::get_item(&qi.id.into()).await.is_err());
        assert!(pending_downlink(ep.dev_eui).await.is_err());
        assert_eq!(ready_events().await.unwrap().len(), 2);
        // Repeated finalization cannot append a second result event.
        assert!(
            finish_downlink(&dl, true, &event(dev.application_id))
                .await
                .is_err()
        );
        assert_eq!(ready_events().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn simultaneous_gateways_accept_and_reserve_only_once() {
        let _guard = crate::test::prepare().await;
        let (dev, ep, gw) = fixture().await;
        let other = gateway::create(gateway::Gateway {
            gateway_id: EUI64::from_be_bytes([3; 8]),
            tenant_id: gw.tenant_id,
            name: "second gateway".into(),
            gateway_type: 1,
            ..Default::default()
        })
        .await
        .unwrap();
        let event1 = event(dev.application_id);
        let event2 = event(dev.application_id);
        let (first, second) = tokio::join!(
            accept_event(&ep, 1, gw.gateway_id, &event1, Utc::now()),
            accept_event(&ep, 1, other.gateway_id, &event2, Utc::now()),
        );
        assert_eq!(u8::from(first.unwrap()) + u8::from(second.unwrap()), 1);
        assert_eq!(ready_events().await.unwrap().len(), 1);
        device_queue::enqueue_item(device_queue::DeviceQueueItem {
            dev_eui: ep.dev_eui,
            data: vec![7],
            ..Default::default()
        })
        .await
        .unwrap();
        let (first, second) = tokio::join!(
            reserve_downlink(&ep, gw.gateway_id, 1),
            reserve_downlink(&ep, other.gateway_id, 1),
        );
        assert_eq!(
            u8::from(first.unwrap().is_some()) + u8::from(second.unwrap().is_some()),
            1
        );
        assert_eq!(
            device_queue::get_for_dev_eui(&ep.dev_eui)
                .await
                .unwrap()
                .iter()
                .filter(|qi| qi.is_pending)
                .count(),
            1
        );
    }

    async fn raw_keys(eui: EUI64) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        mioty_device::table
            .find(eui)
            .select((
                mioty_device::network_key,
                mioty_device::application_key,
                mioty_device::session_key,
            ))
            .first(&mut get_async_db_conn().await.unwrap())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn keys_are_encrypted_at_rest_and_rotated() {
        let _guard = crate::test::prepare().await;
        let (dev, plain_ep, gw) = fixture().await;
        let loaded_plain = get(plain_ep.dev_eui).await.unwrap();
        assert_eq!(raw_keys(dev.dev_eui).await.0, vec![1; 16]);

        let dir = std::env::temp_dir().join(format!("cs-mioty-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("master.key");
        let conf = crate::config::Mioty {
            master_key_file: file.display().to_string(),
            ..Default::default()
        };

        // Enabling encryption generates the master key and seals stored keys.
        keyring::setup(&conf).await.unwrap();
        assert!(file.exists());
        let (n, a, sk) = raw_keys(dev.dev_eui).await;
        assert_eq!((n.len(), a.len(), sk.len()), (49, 0, 49));
        assert_eq!(keyring::sealed_key_id(&n), Some(1));
        let ep = get(dev.dev_eui).await.unwrap();
        assert!(ep == plain_ep);
        assert_eq!(ep.network_key, vec![1; 16]);
        assert_eq!(
            key_inventory(1).await.unwrap(),
            KeyInventory {
                end_points: 1,
                unencrypted: 0,
                previous_data_key: 0
            }
        );

        // An End Point loaded before the keys were sealed is still accepted.
        assert!(
            accept_event(
                &loaded_plain,
                1,
                gw.gateway_id,
                &event(dev.application_id),
                Utc::now()
            )
            .await
            .unwrap()
        );

        // Data key rotation re-encrypts; earlier loaded End Points stay valid.
        let (id, count) = keyring::rotate_data_key().await.unwrap();
        assert_eq!((id, count), (2, 1));
        let (n2, _, _) = raw_keys(dev.dev_eui).await;
        assert_eq!(keyring::sealed_key_id(&n2), Some(2));
        assert_ne!(n, n2);
        assert!(
            accept_event(
                &ep,
                2,
                gw.gateway_id,
                &event(dev.application_id),
                Utc::now()
            )
            .await
            .unwrap()
        );
        assert_eq!(get(dev.dev_eui).await.unwrap().last_packet_counter, 2);
        assert_eq!(key_inventory(2).await.unwrap().previous_data_key, 0);
        assert_eq!(key_inventory(1).await.unwrap().previous_data_key, 1);

        // A changed key is still detected after re-encryption.
        let mut other = get(dev.dev_eui).await.unwrap();
        other.session_key = vec![9; 16];
        assert!(
            !accept_event(
                &other,
                3,
                gw.gateway_id,
                &event(dev.application_id),
                Utc::now()
            )
            .await
            .unwrap()
        );

        // Settings updates seal new keys.
        let mut changed = get(dev.dev_eui).await.unwrap();
        changed.network_key = vec![7; 16];
        update(&changed, dev.clone(), false, true).await.unwrap();
        let updated = get(dev.dev_eui).await.unwrap();
        assert_eq!(updated.network_key, vec![7; 16]);
        assert_eq!(updated.session_key, vec![7; 16]);
        assert_eq!(raw_keys(dev.dev_eui).await.2.len(), 49);

        // Master key rotation keeps a backup and the file opens the database.
        let (_, exported_fp) = keyring::export_master().unwrap();
        let old_content = std::fs::read_to_string(&file).unwrap();
        let (fp, backup) = keyring::rotate_master().await.unwrap();
        assert_ne!(fp, exported_fp);
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), old_content);
        assert_ne!(std::fs::read_to_string(&file).unwrap(), old_content);
        let (exported, fp2) = keyring::export_master().unwrap();
        assert_eq!(fp, fp2);
        assert_eq!(
            exported.as_str(),
            std::fs::read_to_string(&file).unwrap().trim()
        );
        assert!(!dir.join("master.key.new").exists());

        // A restart with the rotated file decrypts the keys.
        keyring::reset();
        keyring::setup(&conf).await.unwrap();
        assert_eq!(get(dev.dev_eui).await.unwrap().network_key, vec![7; 16]);

        // The previous key file, a missing file or no configuration is refused.
        std::fs::copy(&backup, &file).unwrap();
        keyring::reset();
        assert!(keyring::setup(&conf).await.is_err());
        std::fs::remove_file(&file).unwrap();
        assert!(keyring::setup(&conf).await.is_err());
        assert!(!file.exists());
        assert!(keyring::setup(&Default::default()).await.is_err());
        // Without the master key, sealed keys cannot be read.
        assert!(get(dev.dev_eui).await.is_err());

        // Restore from the export.
        std::fs::write(
            &file,
            format!(
                "{}
",
                exported.as_str()
            ),
        )
        .unwrap();
        keyring::setup(&conf).await.unwrap();
        assert_eq!(get(dev.dev_eui).await.unwrap().network_key, vec![7; 16]);
        keyring::reset();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
