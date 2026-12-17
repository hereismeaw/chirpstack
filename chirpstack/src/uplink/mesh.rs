use std::str::FromStr;
use std::sync::LazyLock;

use anyhow::Result;
use chrono::{DateTime, Utc};
use prometheus_client::encoding::EncodeLabelSet;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use tracing::{Instrument, Level, error, info, span, trace, warn};

use chirpstack_api::gw;

use crate::config;
use crate::helpers::errors::PrintFullError;
use crate::monitoring::prometheus;
use crate::storage::{
    error::Error,
    gateway::{self, RelayId},
    relay_mesh,
};
use lrwn::EUI64;

#[derive(Clone, Hash, PartialEq, Eq, EncodeLabelSet, Debug)]
struct HopLabels {
    hop_count: u32,
}

#[derive(Clone, Hash, PartialEq, Eq, EncodeLabelSet, Debug)]
struct EventTypeLabels {
    event_type: u32,
}

static HEARTBEAT_COUNTER: LazyLock<Family<HopLabels, Counter>> = LazyLock::new(|| {
    let counter = Family::<HopLabels, Counter>::default();
    prometheus::register(
        "gateway_mesh_heartbeat_count",
        "Number of Gateway Mesh heartbeats received from Relay Gateways, by number of radio hops",
        counter.clone(),
    );
    counter
});

static PROPRIETARY_EVENT_COUNTER: LazyLock<Family<EventTypeLabels, Counter>> =
    LazyLock::new(|| {
        let counter = Family::<EventTypeLabels, Counter>::default();
        prometheus::register(
            "gateway_mesh_proprietary_event_count",
            "Number of proprietary Gateway Mesh events received from Relay Gateways",
            counter.clone(),
        );
        counter
    });

static RELAYED_UPLINK_COUNTER: LazyLock<Family<HopLabels, Counter>> = LazyLock::new(|| {
    let counter = Family::<HopLabels, Counter>::default();
    prometheus::register(
        "gateway_mesh_relayed_uplink_count",
        "Number of uplink frames received through the Gateway Mesh (before deduplication), by number of radio hops",
        counter.clone(),
    );
    counter
});

/// Counts an uplink frame that a Border Gateway unwrapped from the mesh. The
/// Gateway Mesh sets the `relay_id` and `hop_count` metadata on such frames.
pub fn count_relayed_uplink(rx_info: &gw::UplinkRxInfo) {
    if !rx_info.metadata.contains_key("relay_id") {
        return;
    }
    if let Some(hop_count) = rx_info
        .metadata
        .get("hop_count")
        .and_then(|v| v.parse::<u32>().ok())
    {
        RELAYED_UPLINK_COUNTER
            .get_or_create(&HopLabels { hop_count })
            .inc();
    }
}

pub struct Mesh {
    gateway_id: EUI64,
    relay_id: RelayId,
    time: DateTime<Utc>,
    mesh_event: gw::MeshEvent,
}

impl Mesh {
    pub async fn handle(s: gw::MeshEvent) {
        let gateway_id = match EUI64::from_str(&s.gateway_id) {
            Ok(v) => v,
            Err(e) => {
                warn!(error = %e.full(), "Decode gateway_id error");
                return;
            }
        };

        let relay_id = match RelayId::from_str(&s.relay_id) {
            Ok(v) => v,
            Err(e) => {
                warn!(error = %e.full(), "Decode relay_id error");
                return;
            }
        };

        let span = span!(Level::INFO, "mesh", gateway_id = %gateway_id, relay_id = %relay_id);

        if let Err(e) = Mesh::_handle(gateway_id, relay_id, s)
            .instrument(span)
            .await
        {
            match e.downcast_ref::<Error>() {
                Some(Error::NotFound(_)) => {
                    let conf = config::get();
                    if !conf.gateway.allow_unknown_gateways {
                        error!(error = %e.full(), "Handle mesh error");
                    }
                }
                Some(_) | None => {
                    error!(error = %e.full(), "Handle mesh error");
                }
            }
        }
    }

    async fn _handle(gateway_id: EUI64, relay_id: RelayId, s: gw::MeshEvent) -> Result<()> {
        let ctx = Mesh {
            gateway_id,
            relay_id,
            time: s
                .time
                .ok_or_else(|| anyhow!("Time field is empty"))?
                .try_into()
                .map_err(|e| anyhow!("Covert time error: {}", e))?,
            mesh_event: s,
        };

        ctx.handle_events().await?;

        Ok(())
    }

    async fn handle_events(&self) -> Result<()> {
        trace!("Handling mesh events");

        // The Border Gateway determines the tenant of the Relay Gateway.
        let border_gw = gateway::get(&self.gateway_id).await?;

        for event in &self.mesh_event.events {
            let result = match &event.event {
                None => Ok(()),
                Some(gw::mesh_event_item::Event::Proprietary(v)) => {
                    self.handle_proprietary(&border_gw, v).await
                }
                Some(gw::mesh_event_item::Event::Heartbeat(v)) => {
                    self.handle_heartbeat(&border_gw, v).await
                }
            };
            if let Err(e) = result {
                error!(error = %e.full(), "Handle mesh event error");
            }
        }

        Ok(())
    }

    async fn handle_heartbeat(
        &self,
        border_gw: &gateway::Gateway,
        pl: &gw::MeshEventHeartbeat,
    ) -> Result<()> {
        trace!("Handling heartbeat event");

        let region_config_id = border_gw
            .properties
            .get("region_config_id")
            .cloned()
            .unwrap_or_default();

        match gateway::get_relay_gateway(border_gw.tenant_id.into(), self.relay_id).await {
            Ok(mut v) => {
                if let Some(last_seen_at) = v.last_seen_at
                    && last_seen_at > self.time
                {
                    warn!("Time is less than last seen timestamp, ignoring heartbeat");
                    return Ok(());
                }

                v.last_seen_at = Some(self.time);
                v.region_config_id = region_config_id;
                gateway::update_relay_gateway(v).await?;
            }
            Err(Error::NotFound(_)) => {
                info!("Creating Relay Gateway from first heartbeat");
                let _ = gateway::create_relay_gateway(gateway::RelayGateway {
                    tenant_id: border_gw.tenant_id,
                    relay_id: self.relay_id,
                    name: self.relay_id.to_string(),
                    last_seen_at: Some(self.time),
                    region_config_id,
                    ..Default::default()
                })
                .await?;
            }
            Err(e) => return Err(e.into()),
        }

        let mut relay_path = Vec::with_capacity(pl.relay_path.len());
        for hop in &pl.relay_path {
            relay_path.push(relay_mesh::Hop {
                relay_id: RelayId::from_str(&hop.relay_id)?,
                rssi: hop.rssi,
                snr: hop.snr,
            });
        }
        let hb = relay_mesh::Heartbeat {
            border_gateway_id: self.gateway_id,
            time: self.time,
            relay_path,
        };

        HEARTBEAT_COUNTER
            .get_or_create(&HopLabels {
                hop_count: hb.hop_count(),
            })
            .inc();

        relay_mesh::save_heartbeat(&border_gw.tenant_id.into(), &self.relay_id, &hb).await
    }

    async fn handle_proprietary(
        &self,
        border_gw: &gateway::Gateway,
        pl: &gw::MeshEventProprietary,
    ) -> Result<()> {
        trace!(event_type = pl.event_type, "Handling proprietary event");

        PROPRIETARY_EVENT_COUNTER
            .get_or_create(&EventTypeLabels {
                event_type: pl.event_type,
            })
            .inc();

        relay_mesh::append_event(
            &border_gw.tenant_id.into(),
            &self.relay_id,
            &relay_mesh::Event {
                time: self.time,
                kind: relay_mesh::EventKind::Proprietary,
                border_gateway_id: self.gateway_id,
                typ: u8::try_from(pl.event_type)
                    .map_err(|_| anyhow!("Invalid event_type: {}", pl.event_type))?,
                payload: pl.payload.clone(),
                hop_count: 0,
            },
        )
        .await
    }
}

#[cfg(test)]
pub mod test {
    use super::*;
    use crate::storage::tenant;
    use crate::test;
    use std::collections::HashMap;

    #[tokio::test]
    async fn test_mesh_events() {
        let _guard = test::prepare().await;

        let t = tenant::create(tenant::Tenant {
            name: "tenant".into(),
            can_have_gateways: true,
            ..Default::default()
        })
        .await
        .unwrap();

        let border_id = EUI64::from_be_bytes([1, 2, 3, 4, 5, 6, 7, 8]);
        gateway::create(gateway::Gateway {
            gateway_id: border_id,
            tenant_id: t.id,
            name: "border".into(),
            properties: crate::storage::fields::KeyValue::new(HashMap::from([(
                "region_config_id".to_string(),
                "eu868".to_string(),
            )])),
            ..Default::default()
        })
        .await
        .unwrap();

        let relay_id = RelayId::from_be_bytes([1, 2, 3, 4]);
        let tenant_id: uuid::Uuid = t.id.into();

        // First heartbeat over two relays creates the Relay Gateway.
        Mesh::handle(gw::MeshEvent {
            gateway_id: border_id.to_string(),
            relay_id: relay_id.to_string(),
            time: Some(DateTime::from_timestamp(1_700_000_000, 0).unwrap().into()),
            events: vec![gw::MeshEventItem {
                event: Some(gw::mesh_event_item::Event::Heartbeat(
                    gw::MeshEventHeartbeat {
                        relay_path: vec![
                            gw::MeshEventHeartbeatRelayPath {
                                relay_id: "05060708".into(),
                                rssi: -110,
                                snr: -3,
                            },
                            gw::MeshEventHeartbeatRelayPath {
                                relay_id: "090a0b0c".into(),
                                rssi: -95,
                                snr: 6,
                            },
                        ],
                    },
                )),
            }],
        })
        .await;

        let relay = gateway::get_relay_gateway(tenant_id, relay_id)
            .await
            .unwrap();
        assert_eq!("eu868", relay.region_config_id);
        assert_eq!(
            Some(DateTime::from_timestamp(1_700_000_000, 0).unwrap()),
            relay.last_seen_at
        );

        let hb = relay_mesh::get_heartbeat(&tenant_id, &relay_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(border_id, hb.border_gateway_id);
        assert_eq!(3, hb.hop_count());
        assert_eq!(
            RelayId::from_be_bytes([5, 6, 7, 8]),
            hb.relay_path[0].relay_id
        );
        assert_eq!(-110, hb.relay_path[0].rssi);

        // Proprietary event (e.g. a command response).
        Mesh::handle(gw::MeshEvent {
            gateway_id: border_id.to_string(),
            relay_id: relay_id.to_string(),
            time: Some(DateTime::from_timestamp(1_700_000_030, 0).unwrap().into()),
            events: vec![gw::MeshEventItem {
                event: Some(gw::mesh_event_item::Event::Proprietary(
                    gw::MeshEventProprietary {
                        event_type: 130,
                        payload: b"ok".to_vec(),
                    },
                )),
            }],
        })
        .await;

        let events = relay_mesh::list_events(&tenant_id, &relay_id, 10)
            .await
            .unwrap();
        assert_eq!(2, events.len());
        assert_eq!(relay_mesh::EventKind::Proprietary, events[0].kind);
        assert_eq!(130, events[0].typ);
        assert_eq!(b"ok".to_vec(), events[0].payload);
        assert_eq!(relay_mesh::EventKind::Heartbeat, events[1].kind);
        assert_eq!(3, events[1].hop_count);

        // An older heartbeat is ignored and does not replace the path.
        Mesh::handle(gw::MeshEvent {
            gateway_id: border_id.to_string(),
            relay_id: relay_id.to_string(),
            time: Some(DateTime::from_timestamp(1_699_999_000, 0).unwrap().into()),
            events: vec![gw::MeshEventItem {
                event: Some(gw::mesh_event_item::Event::Heartbeat(
                    gw::MeshEventHeartbeat { relay_path: vec![] },
                )),
            }],
        })
        .await;
        let hb = relay_mesh::get_heartbeat(&tenant_id, &relay_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(3, hb.hop_count());

        // A bad item must not drop the rest of the batch.
        Mesh::handle(gw::MeshEvent {
            gateway_id: border_id.to_string(),
            relay_id: relay_id.to_string(),
            time: Some(DateTime::from_timestamp(1_700_000_060, 0).unwrap().into()),
            events: vec![
                gw::MeshEventItem {
                    event: Some(gw::mesh_event_item::Event::Proprietary(
                        gw::MeshEventProprietary {
                            event_type: 300,
                            payload: b"bad".to_vec(),
                        },
                    )),
                },
                gw::MeshEventItem {
                    event: Some(gw::mesh_event_item::Event::Proprietary(
                        gw::MeshEventProprietary {
                            event_type: 7,
                            payload: b"next".to_vec(),
                        },
                    )),
                },
            ],
        })
        .await;
        let events = relay_mesh::list_events(&tenant_id, &relay_id, 10)
            .await
            .unwrap();
        assert_eq!(b"next".to_vec(), events[0].payload);
        assert!(events.iter().all(|event| event.payload != b"bad"));
    }

    #[test]
    fn test_count_relayed_uplink() {
        let labels = HopLabels { hop_count: 2 };
        let before = RELAYED_UPLINK_COUNTER.get_or_create(&labels).get();

        // Direct uplink: not counted.
        count_relayed_uplink(&gw::UplinkRxInfo::default());
        count_relayed_uplink(&gw::UplinkRxInfo {
            metadata: HashMap::from([
                ("relay_id".to_string(), "01020304".to_string()),
                ("hop_count".to_string(), "2".to_string()),
            ]),
            ..Default::default()
        });

        assert_eq!(
            before + 1,
            RELAYED_UPLINK_COUNTER.get_or_create(&labels).get()
        );
    }
}
