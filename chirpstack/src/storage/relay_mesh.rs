//! Gateway Mesh state of Relay Gateways, kept in Redis.
//!
//! * The last heartbeat (Border Gateway and relay path with per-hop RSSI / SNR).
//!   It also tells through which Border Gateway a command can reach the relay.
//! * A capped stream of recent mesh events: heartbeats, proprietary events
//!   (e.g. command responses) and the commands sent through the API.
//!
//! Like the gateway frame logs this is monitoring data: it expires and is not
//! stored in SQL.

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::gateway::RelayId;
use super::{get_async_redis_conn, redis_key};
use lrwn::EUI64;

/// Heartbeat state and events are kept for 7 days after the last write.
pub const MESH_TTL_SECS: u64 = 7 * 24 * 60 * 60;

/// Max. number of events kept per Relay Gateway (approximately, Redis MAXLEN ~).
pub const MESH_EVENTS_MAX: usize = 100;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    pub relay_id: RelayId,
    pub rssi: i32,
    pub snr: i32,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Heartbeat {
    pub border_gateway_id: EUI64,
    pub time: DateTime<Utc>,
    pub relay_path: Vec<Hop>,
}

impl Heartbeat {
    /// Number of radio hops between the Relay Gateway and the Border Gateway.
    pub fn hop_count(&self) -> u32 {
        self.relay_path.len() as u32 + 1
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Heartbeat,
    Proprietary,
    Command,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub time: DateTime<Utc>,
    pub kind: EventKind,
    pub border_gateway_id: EUI64,
    #[serde(default)]
    pub typ: u8,
    #[serde(default, with = "hex_bytes")]
    pub payload: Vec<u8>,
    #[serde(default)]
    pub hop_count: u32,
}

mod hex_bytes {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(b: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&hex::encode(b))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        hex::decode(s).map_err(serde::de::Error::custom)
    }
}

fn heartbeat_key(tenant_id: &Uuid, relay_id: &RelayId) -> String {
    redis_key(format!(
        "relay:mesh:{{{}:{}}}:heartbeat",
        tenant_id, relay_id
    ))
}

fn events_key(tenant_id: &Uuid, relay_id: &RelayId) -> String {
    redis_key(format!("relay:mesh:{{{}:{}}}:events", tenant_id, relay_id))
}

/// Stores the heartbeat as the current state and appends it to the events.
pub async fn save_heartbeat(tenant_id: &Uuid, relay_id: &RelayId, hb: &Heartbeat) -> Result<()> {
    let event = Event {
        time: hb.time,
        kind: EventKind::Heartbeat,
        border_gateway_id: hb.border_gateway_id,
        typ: 0,
        payload: Vec::new(),
        hop_count: hb.hop_count(),
    };

    () = redis::pipe()
        .atomic()
        .cmd("SETEX")
        .arg(heartbeat_key(tenant_id, relay_id))
        .arg(MESH_TTL_SECS)
        .arg(serde_json::to_vec(hb)?)
        .ignore()
        .cmd("XADD")
        .arg(events_key(tenant_id, relay_id))
        .arg("MAXLEN")
        .arg("~")
        .arg(MESH_EVENTS_MAX)
        .arg("*")
        .arg("event")
        .arg(serde_json::to_vec(&event)?)
        .ignore()
        .cmd("EXPIRE")
        .arg(events_key(tenant_id, relay_id))
        .arg(MESH_TTL_SECS)
        .ignore()
        .query_async(&mut get_async_redis_conn().await?)
        .await?;

    Ok(())
}

/// Returns the last heartbeat, or None when none was received (or it expired).
pub async fn get_heartbeat(tenant_id: &Uuid, relay_id: &RelayId) -> Result<Option<Heartbeat>> {
    let b: Vec<u8> = redis::cmd("GET")
        .arg(heartbeat_key(tenant_id, relay_id))
        .query_async(&mut get_async_redis_conn().await?)
        .await?;

    if b.is_empty() {
        return Ok(None);
    }

    Ok(Some(serde_json::from_slice(&b)?))
}

/// Appends a (non-heartbeat) event.
pub async fn append_event(tenant_id: &Uuid, relay_id: &RelayId, event: &Event) -> Result<()> {
    () = redis::pipe()
        .atomic()
        .cmd("XADD")
        .arg(events_key(tenant_id, relay_id))
        .arg("MAXLEN")
        .arg("~")
        .arg(MESH_EVENTS_MAX)
        .arg("*")
        .arg("event")
        .arg(serde_json::to_vec(event)?)
        .ignore()
        .cmd("EXPIRE")
        .arg(events_key(tenant_id, relay_id))
        .arg(MESH_TTL_SECS)
        .ignore()
        .query_async(&mut get_async_redis_conn().await?)
        .await?;

    Ok(())
}

/// Returns up to `limit` events, newest first.
pub async fn list_events(tenant_id: &Uuid, relay_id: &RelayId, limit: usize) -> Result<Vec<Event>> {
    let limit = limit.clamp(1, MESH_EVENTS_MAX);
    let reply: redis::streams::StreamRangeReply = redis::cmd("XREVRANGE")
        .arg(events_key(tenant_id, relay_id))
        .arg("+")
        .arg("-")
        .arg("COUNT")
        .arg(limit)
        .query_async(&mut get_async_redis_conn().await?)
        .await?;

    let mut out = Vec::with_capacity(reply.ids.len());
    for id in reply.ids {
        if let Some(redis::Value::BulkString(b)) = id.map.get("event") {
            out.push(serde_json::from_slice(b)?);
        }
    }

    Ok(out)
}

/// Removes the mesh state and events (used when the Relay Gateway is deleted).
pub async fn delete(tenant_id: &Uuid, relay_id: &RelayId) -> Result<()> {
    () = redis::cmd("DEL")
        .arg(heartbeat_key(tenant_id, relay_id))
        .arg(events_key(tenant_id, relay_id))
        .query_async(&mut get_async_redis_conn().await?)
        .await?;

    Ok(())
}

#[cfg(test)]
pub mod test {
    use super::*;
    use crate::test;

    #[tokio::test]
    async fn test_relay_mesh() {
        let _guard = test::prepare().await;

        let tenant_id = Uuid::new_v4();
        let relay_id = RelayId::from_be_bytes([1, 2, 3, 4]);
        let border = EUI64::from_be_bytes([1, 2, 3, 4, 5, 6, 7, 8]);

        assert!(
            get_heartbeat(&tenant_id, &relay_id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            list_events(&tenant_id, &relay_id, 10)
                .await
                .unwrap()
                .is_empty()
        );

        let hb = Heartbeat {
            border_gateway_id: border,
            time: DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
            relay_path: vec![Hop {
                relay_id: RelayId::from_be_bytes([5, 6, 7, 8]),
                rssi: -100,
                snr: 7,
            }],
        };
        save_heartbeat(&tenant_id, &relay_id, &hb).await.unwrap();
        assert_eq!(
            Some(hb.clone()),
            get_heartbeat(&tenant_id, &relay_id).await.unwrap()
        );

        let ev = Event {
            time: DateTime::from_timestamp(1_700_000_060, 0).unwrap(),
            kind: EventKind::Proprietary,
            border_gateway_id: border,
            typ: 130,
            payload: vec![1, 2, 3],
            hop_count: 0,
        };
        append_event(&tenant_id, &relay_id, &ev).await.unwrap();

        let events = list_events(&tenant_id, &relay_id, 10).await.unwrap();
        assert_eq!(2, events.len());
        // Newest first.
        assert_eq!(ev, events[0]);
        assert_eq!(EventKind::Heartbeat, events[1].kind);
        assert_eq!(2, events[1].hop_count);

        assert_eq!(
            1,
            list_events(&tenant_id, &relay_id, 1).await.unwrap().len()
        );

        delete(&tenant_id, &relay_id).await.unwrap();
        assert!(
            get_heartbeat(&tenant_id, &relay_id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            list_events(&tenant_id, &relay_id, 10)
                .await
                .unwrap()
                .is_empty()
        );
    }
}
