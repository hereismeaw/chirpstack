use std::collections::HashSet;
use std::str::FromStr;
use std::time::SystemTime;

use chirpstack_api::api::gateway_service_server::GatewayService;
use chirpstack_api::tonic::{self, Request, Response, Status};
use chirpstack_api::{api, common};
use chrono::{DateTime, Duration, Local, Utc};
use lrwn::EUI64;
use uuid::Uuid;

use super::auth::validator;
use super::error::ToStatus;
use super::helpers::{self, FromProto};
use crate::certificate;
use crate::storage::{
    fields,
    gateway::{self, RelayId},
    metrics, relay_mesh,
};

pub struct Gateway {
    validator: validator::RequestValidator,
}

impl Gateway {
    pub fn new(validator: validator::RequestValidator) -> Self {
        Gateway { validator }
    }
}

#[tonic::async_trait]
impl GatewayService for Gateway {
    async fn get_mioty_rf_config(
        &self,
        request: Request<api::GetMiotyRfConfigRequest>,
    ) -> Result<Response<api::GetMiotyRfConfigResponse>, Status> {
        let eui = EUI64::from_str(&request.get_ref().gateway_id).map_err(|_| {
            Status::invalid_argument("gateway_id must contain 16 hexadecimal digits")
        })?;
        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewayAccess::new(validator::Flag::Read, eui),
            )
            .await?;
        let gw = gateway::get(&eui).await.map_err(|e| e.status())?;
        if gw.gateway_type != 1 {
            return Err(Status::invalid_argument(
                "RF policy requires a mioty gateway",
            ));
        }
        let config = crate::storage::mioty_rf::get(eui)
            .await
            .map_err(|e| e.status())?;
        Ok(Response::new(api::GetMiotyRfConfigResponse {
            config,
            display_name: crate::mioty::rf::DISPLAY_NAME.into(),
            min_frequency_hz: crate::mioty::rf::MIN_HZ,
            max_frequency_hz: crate::mioty::rf::MAX_HZ,
            experimental: true,
            tx_supported: true,
            tx_blockers: crate::mioty::rf::tx_blockers(),
            reported_bidirectional: gw
                .properties
                .into_hashmap()
                .get("mioty_bidi")
                .and_then(|s| s.parse().ok()),
        }))
    }

    async fn get_mioty_service_center(
        &self,
        request: Request<api::GetMiotyServiceCenterRequest>,
    ) -> Result<Response<api::GetMiotyServiceCenterResponse>, Status> {
        let tenant_id = Uuid::from_str(&request.get_ref().tenant_id)
            .map_err(|_| Status::invalid_argument("tenant_id must be a UUID"))?;
        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewaysAccess::new(validator::Flag::List, tenant_id),
            )
            .await?;
        Ok(Response::new(
            crate::mioty::service_center_status(tenant_id.into()).await?,
        ))
    }

    async fn get_mioty_key_status(
        &self,
        request: Request<()>,
    ) -> Result<Response<api::GetMiotyKeyStatusResponse>, Status> {
        self.validator
            .validate(request.extensions(), validator::ValidateIsAdmin::new())
            .await?;
        Ok(Response::new(crate::mioty::key_status().await?))
    }

    async fn rotate_mioty_master_key(
        &self,
        request: Request<()>,
    ) -> Result<Response<api::RotateMiotyMasterKeyResponse>, Status> {
        self.validator
            .validate(request.extensions(), validator::ValidateIsAdmin::new())
            .await?;
        Ok(Response::new(crate::mioty::rotate_master_key().await?))
    }

    async fn export_mioty_master_key(
        &self,
        request: Request<()>,
    ) -> Result<Response<api::ExportMiotyMasterKeyResponse>, Status> {
        self.validator
            .validate(request.extensions(), validator::ValidateIsAdmin::new())
            .await?;
        let subject = match request.extensions().get::<super::auth::AuthID>() {
            Some(super::auth::AuthID::User(id)) => format!("user {id}"),
            Some(super::auth::AuthID::Key(id)) => format!("api key {id}"),
            _ => "unknown".into(),
        };
        let resp = crate::mioty::export_master_key()?;
        tracing::warn!(%subject, fingerprint = %resp.master_key_fingerprint, "mioty master key exported");
        Ok(Response::new(resp))
    }

    async fn rotate_mioty_data_key(
        &self,
        request: Request<()>,
    ) -> Result<Response<api::RotateMiotyDataKeyResponse>, Status> {
        self.validator
            .validate(request.extensions(), validator::ValidateIsAdmin::new())
            .await?;
        Ok(Response::new(crate::mioty::rotate_data_key().await?))
    }

    async fn update_mioty_rf_config(
        &self,
        request: Request<api::UpdateMiotyRfConfigRequest>,
    ) -> Result<Response<()>, Status> {
        let req = request.get_ref();
        let eui = EUI64::from_str(&req.gateway_id).map_err(|_| {
            Status::invalid_argument("gateway_id must contain 16 hexadecimal digits")
        })?;
        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewayAccess::new(validator::Flag::Update, eui),
            )
            .await?;
        let config = req
            .config
            .as_ref()
            .ok_or_else(|| Status::invalid_argument("config is missing"))?;
        crate::mioty::rf::validate(config).map_err(|e| {
            if config.tx_enabled {
                Status::failed_precondition(e.to_string())
            } else {
                Status::invalid_argument(e.to_string())
            }
        })?;
        crate::storage::mioty_rf::set(eui, config)
            .await
            .map_err(|e| e.status())?;
        Ok(Response::new(()))
    }

    async fn create(
        &self,
        request: Request<api::CreateGatewayRequest>,
    ) -> Result<Response<()>, Status> {
        let req_gw = match &request.get_ref().gateway {
            Some(v) => v,
            None => {
                return Err(Status::invalid_argument("gateway is missing"));
            }
        };
        let tenant_id = Uuid::from_str(&req_gw.tenant_id).map_err(|e| e.status())?;

        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewaysAccess::new(validator::Flag::Create, tenant_id),
            )
            .await?;

        let (lat, lon, alt) = match &req_gw.location {
            Some(v) => (v.latitude, v.longitude, v.altitude as f32),
            None => (0.0, 0.0, 0.0),
        };

        let gw = gateway::Gateway {
            gateway_id: EUI64::from_str(&req_gw.gateway_id).map_err(|e| e.status())?,
            tenant_id: tenant_id.into(),
            gateway_type: api::GatewayType::try_from(req_gw.gateway_type)
                .map_err(|_| Status::invalid_argument("invalid gateway_type"))?
                as i16,
            name: req_gw.name.clone(),
            description: req_gw.description.clone(),
            latitude: lat,
            longitude: lon,
            altitude: alt,
            tags: fields::KeyValue::new(req_gw.tags.clone()),
            stats_interval_secs: req_gw.stats_interval as i32,
            downlink_priority: if req_gw.downlink_priority == 0 {
                10
            } else {
                req_gw.downlink_priority
            } as i16,
            ..Default::default()
        };

        let gw = gateway::create(gw).await.map_err(|e| e.status())?;
        if gw.gateway_type == 1
            && let Err(err) = crate::mioty::create_gateway(&gw).await
        {
            if let Err(rollback) = gateway::delete(&gw.gateway_id).await {
                tracing::error!(gateway_id = %gw.gateway_id, error = %rollback, "MIOTY gateway rollback failed");
            }
            return Err(err);
        }

        let mut resp = Response::new(());
        resp.metadata_mut()
            .insert("x-log-gateway_id", req_gw.gateway_id.parse().unwrap());

        Ok(resp)
    }

    async fn get(
        &self,
        request: Request<api::GetGatewayRequest>,
    ) -> Result<Response<api::GetGatewayResponse>, Status> {
        let req = request.get_ref();
        let gw_id = EUI64::from_str(&req.gateway_id).map_err(|e| e.status())?;

        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewayAccess::new(validator::Flag::Read, gw_id),
            )
            .await?;

        let gw = gateway::get(&gw_id).await.map_err(|e| e.status())?;

        let mut resp = Response::new(api::GetGatewayResponse {
            gateway: Some(api::Gateway {
                gateway_id: gw.gateway_id.to_string(),
                name: gw.name,
                description: gw.description,
                location: Some(common::Location {
                    latitude: gw.latitude,
                    longitude: gw.longitude,
                    altitude: gw.altitude as f64,
                    ..Default::default()
                }),
                tenant_id: gw.tenant_id.to_string(),
                tags: gw.tags.into_hashmap(),
                metadata: gw.properties.into_hashmap(),
                stats_interval: gw.stats_interval_secs as u32,
                downlink_priority: gw.downlink_priority as u32,
                gateway_type: gw.gateway_type as i32,
            }),
            created_at: Some(helpers::datetime_to_prost_timestamp(&gw.created_at)),
            updated_at: Some(helpers::datetime_to_prost_timestamp(&gw.updated_at)),
            last_seen_at: gw
                .last_seen_at
                .as_ref()
                .map(helpers::datetime_to_prost_timestamp),
        });
        resp.metadata_mut()
            .insert("x-log-gateway_id", req.gateway_id.parse().unwrap());

        Ok(resp)
    }

    async fn update(
        &self,
        request: Request<api::UpdateGatewayRequest>,
    ) -> Result<Response<()>, Status> {
        let req_gw = match &request.get_ref().gateway {
            Some(v) => v,
            None => {
                return Err(Status::invalid_argument("gateway is missing"));
            }
        };
        let gw_id = EUI64::from_str(&req_gw.gateway_id).map_err(|e| e.status())?;

        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewayAccess::new(validator::Flag::Update, gw_id),
            )
            .await?;

        let (lat, lon, alt) = match &req_gw.location {
            Some(v) => (v.latitude, v.longitude, v.altitude as f32),
            None => (0.0, 0.0, 0.0),
        };

        let existing = gateway::get(&gw_id).await.map_err(|e| e.status())?;
        if req_gw.gateway_type != existing.gateway_type as i32 {
            return Err(Status::invalid_argument("gateway type cannot be changed"));
        }
        if existing.gateway_type == 1 {
            crate::mioty::update_gateway(&existing, req_gw).await?;
        }

        // A downlink_priority of 0 means the request did not set it.
        let downlink_priority = if req_gw.downlink_priority == 0 {
            existing.downlink_priority
        } else {
            req_gw.downlink_priority as i16
        };

        // update
        let _ = gateway::update(gateway::Gateway {
            gateway_id: gw_id,
            name: req_gw.name.clone(),
            description: req_gw.description.clone(),
            latitude: lat,
            longitude: lon,
            altitude: alt,
            tags: fields::KeyValue::new(req_gw.tags.clone()),
            stats_interval_secs: req_gw.stats_interval as i32,
            downlink_priority,
            ..Default::default()
        })
        .await
        .map_err(|e| e.status())?;

        let mut resp = Response::new(());
        resp.metadata_mut()
            .insert("x-log-gateway_id", req_gw.gateway_id.parse().unwrap());

        Ok(resp)
    }

    async fn delete(
        &self,
        request: Request<api::DeleteGatewayRequest>,
    ) -> Result<Response<()>, Status> {
        let req = request.get_ref();
        let gw_id = EUI64::from_str(&req.gateway_id).map_err(|e| e.status())?;

        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewayAccess::new(validator::Flag::Delete, gw_id),
            )
            .await?;

        let existing = gateway::get(&gw_id).await.map_err(|e| e.status())?;
        if existing.gateway_type == 1 {
            crate::mioty::delete_gateway(&existing).await?;
        }
        gateway::delete(&gw_id).await.map_err(|e| e.status())?;

        let mut resp = Response::new(());
        resp.metadata_mut()
            .insert("x-log-gateway_id", req.gateway_id.parse().unwrap());

        Ok(resp)
    }

    async fn list(
        &self,
        request: Request<api::ListGatewaysRequest>,
    ) -> Result<Response<api::ListGatewaysResponse>, Status> {
        let req = request.get_ref();
        let tenant_id = if req.tenant_id.is_empty() {
            None
        } else {
            Some(Uuid::from_str(&req.tenant_id).map_err(|e| e.status())?)
        };
        let mg_id: Option<Uuid> = if req.multicast_group_id.is_empty() {
            None
        } else {
            Some(Uuid::from_str(&req.multicast_group_id).map_err(|e| e.status())?)
        };

        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewaysAccess::new(
                    validator::Flag::List,
                    tenant_id.unwrap_or(Uuid::nil()),
                ),
            )
            .await?;

        if let Some(mg_id) = mg_id {
            self.validator
                .validate(
                    request.extensions(),
                    validator::ValidateMulticastGroupAccess::new(validator::Flag::Read, mg_id),
                )
                .await?;
        }

        let filters = gateway::Filters {
            tenant_id,
            multicast_group_id: mg_id,
            search: if req.search.is_empty() {
                None
            } else {
                Some(req.search.to_string())
            },
            gateway_type: req
                .gateway_type
                .map(api::GatewayType::try_from)
                .transpose()
                .map_err(|_| Status::invalid_argument("invalid gateway_type"))?
                .map(|v| v as i16),
        };

        let count = gateway::get_count(&filters).await.map_err(|e| e.status())?;
        let result = gateway::list(
            req.limit as i64,
            req.offset as i64,
            &filters,
            req.order_by().from_proto(),
            req.order_by_desc,
        )
        .await
        .map_err(|e| e.status())?;

        let mut resp = Response::new(api::ListGatewaysResponse {
            total_count: count as u32,
            result: result
                .iter()
                .map(|gw| api::GatewayListItem {
                    tenant_id: gw.tenant_id.to_string(),
                    gateway_id: gw.gateway_id.to_string(),
                    name: gw.name.clone(),
                    description: gw.description.clone(),
                    location: Some(common::Location {
                        latitude: gw.latitude,
                        longitude: gw.longitude,
                        altitude: gw.altitude as f64,
                        ..Default::default()
                    }),
                    properties: gw.properties.into_hashmap(),
                    created_at: Some(helpers::datetime_to_prost_timestamp(&gw.created_at)),
                    updated_at: Some(helpers::datetime_to_prost_timestamp(&gw.updated_at)),
                    last_seen_at: gw
                        .last_seen_at
                        .as_ref()
                        .map(helpers::datetime_to_prost_timestamp),
                    state: {
                        if let Some(ts) = gw.last_seen_at {
                            if (Utc::now() - ts)
                                > Duration::try_seconds((gw.stats_interval_secs * 2).into())
                                    .unwrap_or_default()
                            {
                                api::GatewayState::Offline
                            } else {
                                api::GatewayState::Online
                            }
                        } else {
                            api::GatewayState::NeverSeen
                        }
                    }
                    .into(),
                    downlink_priority: gw.downlink_priority as u32,
                    gateway_type: gw.gateway_type as i32,
                })
                .collect(),
        });
        if !req.tenant_id.is_empty() {
            resp.metadata_mut()
                .insert("x-log-tenant_id", req.tenant_id.parse().unwrap());
        }

        Ok(resp)
    }

    async fn generate_client_certificate(
        &self,
        request: Request<api::GenerateGatewayClientCertificateRequest>,
    ) -> Result<Response<api::GenerateGatewayClientCertificateResponse>, Status> {
        let req = request.get_ref();
        let gw_id = EUI64::from_str(&req.gateway_id).map_err(|e| e.status())?;

        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewayAccess::new(validator::Flag::Update, gw_id),
            )
            .await?;

        let (ttl, ca_cert, cert, key) = certificate::client_cert_for_gateway_id(&gw_id)
            .await
            .map_err(|e| e.status())?;

        gateway::partial_update(
            gw_id,
            &gateway::GatewayChangeset {
                tls_certificate: Some(Some(cert.as_bytes().to_vec())),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| e.status())?;

        let mut resp = Response::new(api::GenerateGatewayClientCertificateResponse {
            ca_cert,
            tls_cert: cert,
            tls_key: key,
            expires_at: Some(ttl.into()),
        });
        resp.metadata_mut()
            .insert("x-log-gateway_id", req.gateway_id.parse().unwrap());

        Ok(resp)
    }

    async fn get_metrics(
        &self,
        request: Request<api::GetGatewayMetricsRequest>,
    ) -> Result<Response<api::GetGatewayMetricsResponse>, Status> {
        let req = request.get_ref();
        let gateway_id = EUI64::from_str(&req.gateway_id).map_err(|e| e.status())?;

        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewayAccess::new(validator::Flag::Read, gateway_id),
            )
            .await?;

        let start = SystemTime::try_from(
            *req.start
                .as_ref()
                .ok_or_else(|| anyhow!("start is None"))
                .map_err(|e| e.status())?,
        )
        .map_err(|e| e.status())?;

        let end = SystemTime::try_from(
            *req.end
                .as_ref()
                .ok_or_else(|| anyhow!("end is None"))
                .map_err(|e| e.status())?,
        )
        .map_err(|e| e.status())?;

        let start: DateTime<Local> = start.into();
        let end: DateTime<Local> = end.into();
        let aggregation = req.aggregation().from_proto();

        let gw_metrics = metrics::get(
            &format!("gw:{}", gateway_id),
            metrics::Kind::ABSOLUTE,
            aggregation,
            start,
            end,
        )
        .await
        .map_err(|e| e.status())?;

        let out = api::GetGatewayMetricsResponse {
            rx_packets: Some(common::Metric {
                name: "Received".to_string(),
                timestamps: gw_metrics
                    .iter()
                    .map(|row| {
                        let ts: DateTime<Utc> = row.time.into();
                        let ts: pbjson_types::Timestamp = ts.into();
                        ts
                    })
                    .collect(),
                datasets: vec![common::MetricDataset {
                    label: "rx_count".to_string(),
                    data: gw_metrics
                        .iter()
                        .map(|row| row.metrics.get("rx_count").cloned().unwrap_or(0.0) as f32)
                        .collect(),
                }],
                kind: common::MetricKind::Absolute.into(),
            }),
            tx_packets: Some(common::Metric {
                name: "Transmitted".to_string(),
                timestamps: gw_metrics
                    .iter()
                    .map(|row| {
                        let ts: DateTime<Utc> = row.time.into();
                        let ts: pbjson_types::Timestamp = ts.into();
                        ts
                    })
                    .collect(),
                datasets: vec![common::MetricDataset {
                    label: "tx_count".to_string(),
                    data: gw_metrics
                        .iter()
                        .map(|row| row.metrics.get("tx_count").cloned().unwrap_or(0.0) as f32)
                        .collect(),
                }],
                kind: common::MetricKind::Absolute.into(),
            }),
            tx_packets_per_freq: Some({
                // discover all data-sets
                let mut datasets: HashSet<String> = HashSet::new();
                for m in &gw_metrics {
                    for k in m.metrics.keys() {
                        if k.starts_with("tx_freq_") {
                            datasets.insert(k.trim_start_matches("tx_freq_").to_string());
                        }
                    }
                }

                common::Metric {
                    name: "Transmitted / frequency".to_string(),
                    timestamps: gw_metrics
                        .iter()
                        .map(|row| {
                            let ts: DateTime<Utc> = row.time.into();
                            let ts: pbjson_types::Timestamp = ts.into();
                            ts
                        })
                        .collect(),
                    datasets: datasets
                        .iter()
                        .map(|label| common::MetricDataset {
                            label: label.to_string(),
                            data: gw_metrics
                                .iter()
                                .map(|row| {
                                    row.metrics
                                        .get(&format!("tx_freq_{}", label))
                                        .cloned()
                                        .unwrap_or(0.0) as f32
                                })
                                .collect(),
                        })
                        .collect(),
                    kind: common::MetricKind::Absolute.into(),
                }
            }),
            rx_packets_per_freq: Some({
                // discover all data-sets
                let mut datasets: HashSet<String> = HashSet::new();
                for m in &gw_metrics {
                    for k in m.metrics.keys() {
                        if k.starts_with("rx_freq_") {
                            datasets.insert(k.trim_start_matches("rx_freq_").to_string());
                        }
                    }
                }

                common::Metric {
                    name: "Received / frequency".to_string(),
                    timestamps: gw_metrics
                        .iter()
                        .map(|row| {
                            let ts: DateTime<Utc> = row.time.into();
                            let ts: pbjson_types::Timestamp = ts.into();
                            ts
                        })
                        .collect(),
                    datasets: datasets
                        .iter()
                        .map(|label| common::MetricDataset {
                            label: label.to_string(),
                            data: gw_metrics
                                .iter()
                                .map(|row| {
                                    row.metrics
                                        .get(&format!("rx_freq_{}", label))
                                        .cloned()
                                        .unwrap_or(0.0) as f32
                                })
                                .collect(),
                        })
                        .collect(),
                    kind: common::MetricKind::Absolute.into(),
                }
            }),
            rx_packets_per_dr: Some({
                // discover all data-sets
                let mut datasets: HashSet<String> = HashSet::new();
                for m in &gw_metrics {
                    for k in m.metrics.keys() {
                        if k.starts_with("rx_dr_") {
                            datasets.insert(k.trim_start_matches("rx_dr_").to_string());
                        }
                    }
                }

                common::Metric {
                    name: "Received / DR".to_string(),
                    timestamps: gw_metrics
                        .iter()
                        .map(|row| {
                            let ts: DateTime<Utc> = row.time.into();
                            let ts: pbjson_types::Timestamp = ts.into();
                            ts
                        })
                        .collect(),
                    datasets: datasets
                        .iter()
                        .map(|label| common::MetricDataset {
                            label: label.to_string(),
                            data: gw_metrics
                                .iter()
                                .map(|row| {
                                    row.metrics
                                        .get(&format!("rx_dr_{}", label))
                                        .cloned()
                                        .unwrap_or(0.0) as f32
                                })
                                .collect(),
                        })
                        .collect(),
                    kind: common::MetricKind::Absolute.into(),
                }
            }),
            tx_packets_per_dr: Some({
                // discover all data-sets
                let mut datasets: HashSet<String> = HashSet::new();
                for m in &gw_metrics {
                    for k in m.metrics.keys() {
                        if k.starts_with("tx_dr_") {
                            datasets.insert(k.trim_start_matches("tx_dr_").to_string());
                        }
                    }
                }

                common::Metric {
                    name: "Transmitted / DR".to_string(),
                    timestamps: gw_metrics
                        .iter()
                        .map(|row| {
                            let ts: DateTime<Utc> = row.time.into();
                            let ts: pbjson_types::Timestamp = ts.into();
                            ts
                        })
                        .collect(),
                    datasets: datasets
                        .iter()
                        .map(|label| common::MetricDataset {
                            label: label.to_string(),
                            data: gw_metrics
                                .iter()
                                .map(|row| {
                                    row.metrics
                                        .get(&format!("tx_dr_{}", label))
                                        .cloned()
                                        .unwrap_or(0.0) as f32
                                })
                                .collect(),
                        })
                        .collect(),
                    kind: common::MetricKind::Absolute.into(),
                }
            }),
            tx_packets_per_status: Some({
                // discover all data-sets
                let mut datasets: HashSet<String> = HashSet::new();
                for m in &gw_metrics {
                    for k in m.metrics.keys() {
                        if k.starts_with("tx_status_") {
                            datasets.insert(k.trim_start_matches("tx_status_").to_string());
                        }
                    }
                }

                common::Metric {
                    name: "TX packets / status".to_string(),
                    timestamps: gw_metrics
                        .iter()
                        .map(|row| {
                            let ts: DateTime<Utc> = row.time.into();
                            let ts: pbjson_types::Timestamp = ts.into();
                            ts
                        })
                        .collect(),
                    datasets: datasets
                        .iter()
                        .map(|label| common::MetricDataset {
                            label: label.to_string(),
                            data: gw_metrics
                                .iter()
                                .map(|row| {
                                    row.metrics
                                        .get(&format!("tx_status_{}", label))
                                        .cloned()
                                        .unwrap_or(0.0) as f32
                                })
                                .collect(),
                        })
                        .collect(),
                    kind: common::MetricKind::Absolute.into(),
                }
            }),
        };

        let mut resp = Response::new(out);
        resp.metadata_mut()
            .insert("x-log-gateway_id", req.gateway_id.parse().unwrap());

        Ok(resp)
    }

    async fn get_duty_cycle_metrics(
        &self,
        request: Request<api::GetGatewayDutyCycleMetricsRequest>,
    ) -> Result<Response<api::GetGatewayDutyCycleMetricsResponse>, Status> {
        let req = request.get_ref();
        let gateway_id = EUI64::from_str(&req.gateway_id).map_err(|e| e.status())?;

        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewayAccess::new(validator::Flag::Read, gateway_id),
            )
            .await?;

        let start = SystemTime::try_from(
            *req.start
                .as_ref()
                .ok_or_else(|| anyhow!("start is None"))
                .map_err(|e| e.status())?,
        )
        .map_err(|e| e.status())?;

        let end = SystemTime::try_from(
            *req.end
                .as_ref()
                .ok_or_else(|| anyhow!("end is None"))
                .map_err(|e| e.status())?,
        )
        .map_err(|e| e.status())?;

        let start: DateTime<Local> = start.into();
        let end: DateTime<Local> = end.into();

        let dc_metrics = metrics::get(
            &format!("gw:dc:{}", gateway_id),
            metrics::Kind::COUNTER,
            metrics::Aggregation::MINUTE,
            start,
            end,
        )
        .await
        .map_err(|e| e.status())?;

        let out = api::GetGatewayDutyCycleMetricsResponse {
            max_load_percentage: Some({
                // discover all data-sets
                let mut datasets: HashSet<String> = HashSet::new();
                for m in &dc_metrics {
                    for k in m.metrics.keys() {
                        if k.starts_with("max_load_perc_") {
                            datasets.insert(k.to_string());
                        }
                    }
                }

                common::Metric {
                    name: "Percentage of max tx duty-cycle".into(),
                    timestamps: dc_metrics
                        .iter()
                        .map(|row| {
                            let ts: DateTime<Utc> = row.time.into();
                            let ts: pbjson_types::Timestamp = ts.into();
                            ts
                        })
                        .collect(),
                    datasets: datasets
                        .iter()
                        .map(|key| common::MetricDataset {
                            label: {
                                let s = key.strip_prefix("max_load_perc_").unwrap_or_default();
                                let s: Vec<&str> = s.split('_').collect();

                                format!(
                                    "{} ({:.2}MHz - {:.2}MHz: {:.2}%)",
                                    s.first().unwrap_or(&""),
                                    s.get(1)
                                        .unwrap_or(&"")
                                        .parse::<f64>()
                                        .map(|v| v / 1_000_000.0)
                                        .unwrap_or(0.0),
                                    s.get(2)
                                        .unwrap_or(&"")
                                        .parse::<f64>()
                                        .map(|v| v / 1_000_000.0)
                                        .unwrap_or(0.0),
                                    s.get(3)
                                        .unwrap_or(&"")
                                        .parse::<f64>()
                                        .map(|v| v / 10.0)
                                        .unwrap_or(0.0),
                                )
                            },
                            data: dc_metrics
                                .iter()
                                .map(|row| row.metrics.get(key).cloned().unwrap_or(0.0) as f32)
                                .collect(),
                        })
                        .collect(),
                    kind: common::MetricKind::Absolute.into(),
                }
            }),
            window_percentage: Some({
                // discover all data-sets
                let mut datasets: HashSet<String> = HashSet::new();
                for m in &dc_metrics {
                    for k in m.metrics.keys() {
                        if k.starts_with("window_perc_") {
                            datasets.insert(k.to_string());
                        }
                    }
                }

                common::Metric {
                    name: "Tx duty-cycle".into(),
                    timestamps: dc_metrics
                        .iter()
                        .map(|row| {
                            let ts: DateTime<Utc> = row.time.into();
                            let ts: pbjson_types::Timestamp = ts.into();
                            ts
                        })
                        .collect(),
                    datasets: datasets
                        .iter()
                        .map(|key| common::MetricDataset {
                            label: {
                                let s = key.strip_prefix("window_perc_").unwrap_or_default();
                                let s: Vec<&str> = s.split('_').collect();

                                format!(
                                    "{} ({:.2}MHz - {:.2}MHz: {:.2}%)",
                                    s.first().unwrap_or(&""),
                                    s.get(1)
                                        .unwrap_or(&"")
                                        .parse::<f64>()
                                        .map(|v| v / 1_000_000.0)
                                        .unwrap_or(0.0),
                                    s.get(2)
                                        .unwrap_or(&"")
                                        .parse::<f64>()
                                        .map(|v| v / 1_000_000.0)
                                        .unwrap_or(0.0),
                                    s.get(3)
                                        .unwrap_or(&"")
                                        .parse::<f64>()
                                        .map(|v| v / 10.0)
                                        .unwrap_or(0.0),
                                )
                            },
                            data: dc_metrics
                                .iter()
                                .map(|row| row.metrics.get(key).cloned().unwrap_or(0.0) as f32)
                                .collect(),
                        })
                        .collect(),
                    kind: common::MetricKind::Absolute.into(),
                }
            }),
        };

        let mut resp = Response::new(out);
        resp.metadata_mut()
            .insert("x-log-gateway_id", req.gateway_id.parse().unwrap());

        Ok(resp)
    }

    async fn get_relay_gateway(
        &self,
        request: Request<api::GetRelayGatewayRequest>,
    ) -> Result<Response<api::GetRelayGatewayResponse>, Status> {
        let req = request.get_ref();
        let tenant_id = Uuid::from_str(&req.tenant_id).map_err(|e| e.status())?;
        let relay_id = RelayId::from_str(&req.relay_id).map_err(|e| e.status())?;

        // The tenant_id is part of the relay PK.
        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewaysAccess::new(validator::Flag::List, tenant_id),
            )
            .await?;

        let relay = gateway::get_relay_gateway(tenant_id, relay_id)
            .await
            .map_err(|e| e.status())?;
        let heartbeat = relay_mesh::get_heartbeat(&tenant_id, &relay_id)
            .await
            .map_err(|e| e.status())?;

        let mut resp = Response::new(api::GetRelayGatewayResponse {
            relay_gateway: Some(api::RelayGateway {
                tenant_id: relay.tenant_id.to_string(),
                relay_id: relay.relay_id.to_string(),
                name: relay.name,
                description: relay.description,
                stats_interval: relay.stats_interval_secs as u32,
                region_config_id: relay.region_config_id.to_string(),
            }),
            created_at: Some(helpers::datetime_to_prost_timestamp(&relay.created_at)),
            updated_at: Some(helpers::datetime_to_prost_timestamp(&relay.updated_at)),
            last_seen_at: relay
                .last_seen_at
                .as_ref()
                .map(helpers::datetime_to_prost_timestamp),
            mesh_state: heartbeat.map(|hb| api::RelayGatewayMeshState {
                border_gateway_id: hb.border_gateway_id.to_string(),
                time: Some(helpers::datetime_to_prost_timestamp(&hb.time)),
                relay_path: hb
                    .relay_path
                    .iter()
                    .map(|h| api::RelayGatewayMeshHop {
                        relay_id: h.relay_id.to_string(),
                        rssi: h.rssi,
                        snr: h.snr,
                    })
                    .collect(),
            }),
        });

        resp.metadata_mut()
            .insert("x-log-tenant_id", req.tenant_id.parse().unwrap());
        resp.metadata_mut()
            .insert("x-log-relay_id", req.relay_id.parse().unwrap());

        Ok(resp)
    }

    async fn update_relay_gateway(
        &self,
        request: Request<api::UpdateRelayGatewayRequest>,
    ) -> Result<Response<()>, Status> {
        let req_relay = match &request.get_ref().relay_gateway {
            Some(v) => v,
            None => {
                return Err(Status::invalid_argument("relay_gateway is missing"));
            }
        };
        let tenant_id = Uuid::from_str(&req_relay.tenant_id).map_err(|e| e.status())?;
        let relay_id = RelayId::from_str(&req_relay.relay_id).map_err(|e| e.status())?;

        // The tenant_id is part of the relay PK.
        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewaysAccess::new(validator::Flag::Create, tenant_id),
            )
            .await?;

        let _ = gateway::update_relay_gateway(gateway::RelayGateway {
            relay_id,
            tenant_id: tenant_id.into(),
            name: req_relay.name.clone(),
            description: req_relay.description.clone(),
            stats_interval_secs: req_relay.stats_interval as i32,
            region_config_id: req_relay.region_config_id.clone(),
            ..Default::default()
        })
        .await
        .map_err(|e| e.status())?;

        let mut resp = Response::new(());
        resp.metadata_mut()
            .insert("x-log-tenant_id", req_relay.tenant_id.parse().unwrap());
        resp.metadata_mut()
            .insert("x-log-relay_id", req_relay.relay_id.parse().unwrap());

        Ok(resp)
    }

    async fn delete_relay_gateway(
        &self,
        request: Request<api::DeleteRelayGatewayRequest>,
    ) -> Result<Response<()>, Status> {
        let req = request.get_ref();
        let tenant_id = Uuid::from_str(&req.tenant_id).map_err(|e| e.status())?;
        let relay_id = RelayId::from_str(&req.relay_id).map_err(|e| e.status())?;

        // The tenant_id is part of the relay PK.
        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewaysAccess::new(validator::Flag::Create, tenant_id),
            )
            .await?;

        gateway::delete_relay_gateway(tenant_id, relay_id)
            .await
            .map_err(|e| e.status())?;
        relay_mesh::delete(&tenant_id, &relay_id)
            .await
            .map_err(|e| e.status())?;

        let mut resp = Response::new(());
        resp.metadata_mut()
            .insert("x-log-tenant_id", req.tenant_id.parse().unwrap());
        resp.metadata_mut()
            .insert("x-log-relay_id", req.relay_id.parse().unwrap());

        Ok(resp)
    }

    async fn send_relay_gateway_command(
        &self,
        request: Request<api::SendRelayGatewayCommandRequest>,
    ) -> Result<Response<()>, Status> {
        let req = request.get_ref();
        let tenant_id = Uuid::from_str(&req.tenant_id).map_err(|e| e.status())?;
        let relay_id = RelayId::from_str(&req.relay_id).map_err(|e| e.status())?;

        // Same permission as updating the Relay Gateway.
        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewaysAccess::new(validator::Flag::Create, tenant_id),
            )
            .await?;

        // Gateway Mesh: 128 - 255 are proprietary commands, the value length is one byte.
        let command_type = u8::try_from(req.command_type)
            .ok()
            .filter(|v| *v >= 128)
            .ok_or_else(|| Status::invalid_argument("command_type must be between 128 and 255"))?;
        if req.payload.len() > 255 {
            return Err(Status::invalid_argument(
                "payload must not exceed 255 bytes",
            ));
        }

        let _ = gateway::get_relay_gateway(tenant_id, relay_id)
            .await
            .map_err(|e| e.status())?;
        let heartbeat = relay_mesh::get_heartbeat(&tenant_id, &relay_id)
            .await
            .map_err(|e| e.status())?
            .ok_or_else(|| {
                Status::failed_precondition(
                    "No heartbeat received from this Relay Gateway, its Border Gateway is unknown",
                )
            })?;

        let border_gw = gateway::get(&heartbeat.border_gateway_id)
            .await
            .map_err(|e| e.status())?;
        if Uuid::from(border_gw.tenant_id) != tenant_id {
            return Err(Status::failed_precondition(
                "The Border Gateway of this Relay Gateway belongs to another tenant",
            ));
        }
        let region_config_id = border_gw
            .properties
            .get("region_config_id")
            .cloned()
            .unwrap_or_default();
        if region_config_id.is_empty() {
            return Err(Status::failed_precondition(
                "The region of the Border Gateway is unknown (no stats received yet)",
            ));
        }

        let cmd = chirpstack_api::gw::MeshCommand {
            gateway_id: heartbeat.border_gateway_id.to_string(),
            relay_id: relay_id.to_string(),
            commands: vec![chirpstack_api::gw::MeshCommandItem {
                command: Some(chirpstack_api::gw::mesh_command_item::Command::Proprietary(
                    chirpstack_api::gw::MeshCommandProprietary {
                        command_type: command_type.into(),
                        payload: req.payload.clone(),
                    },
                )),
            }],
        };
        crate::gateway::backend::send_mesh_command(&region_config_id, &cmd)
            .await
            .map_err(|e| e.status())?;

        relay_mesh::append_event(
            &tenant_id,
            &relay_id,
            &relay_mesh::Event {
                time: Utc::now(),
                kind: relay_mesh::EventKind::Command,
                border_gateway_id: heartbeat.border_gateway_id,
                typ: command_type,
                payload: req.payload.clone(),
                hop_count: 0,
            },
        )
        .await
        .map_err(|e| e.status())?;

        let mut resp = Response::new(());
        resp.metadata_mut()
            .insert("x-log-tenant_id", req.tenant_id.parse().unwrap());
        resp.metadata_mut()
            .insert("x-log-relay_id", req.relay_id.parse().unwrap());

        Ok(resp)
    }

    async fn list_relay_gateway_events(
        &self,
        request: Request<api::ListRelayGatewayEventsRequest>,
    ) -> Result<Response<api::ListRelayGatewayEventsResponse>, Status> {
        let req = request.get_ref();
        let tenant_id = Uuid::from_str(&req.tenant_id).map_err(|e| e.status())?;
        let relay_id = RelayId::from_str(&req.relay_id).map_err(|e| e.status())?;

        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewaysAccess::new(validator::Flag::List, tenant_id),
            )
            .await?;

        let _ = gateway::get_relay_gateway(tenant_id, relay_id)
            .await
            .map_err(|e| e.status())?;

        let limit = if req.limit == 0 {
            relay_mesh::MESH_EVENTS_MAX
        } else {
            req.limit as usize
        };
        let events = relay_mesh::list_events(&tenant_id, &relay_id, limit)
            .await
            .map_err(|e| e.status())?;

        let mut resp = Response::new(api::ListRelayGatewayEventsResponse {
            result: events
                .iter()
                .map(|e| api::RelayGatewayEvent {
                    time: Some(helpers::datetime_to_prost_timestamp(&e.time)),
                    kind: match e.kind {
                        relay_mesh::EventKind::Heartbeat => api::RelayGatewayEventKind::Heartbeat,
                        relay_mesh::EventKind::Proprietary => {
                            api::RelayGatewayEventKind::Proprietary
                        }
                        relay_mesh::EventKind::Command => api::RelayGatewayEventKind::Command,
                    }
                    .into(),
                    border_gateway_id: e.border_gateway_id.to_string(),
                    r#type: e.typ.into(),
                    payload: e.payload.clone(),
                    hop_count: e.hop_count,
                })
                .collect(),
        });
        resp.metadata_mut()
            .insert("x-log-tenant_id", req.tenant_id.parse().unwrap());
        resp.metadata_mut()
            .insert("x-log-relay_id", req.relay_id.parse().unwrap());

        Ok(resp)
    }

    async fn list_relay_gateways(
        &self,
        request: Request<api::ListRelayGatewaysRequest>,
    ) -> Result<Response<api::ListRelayGatewaysResponse>, Status> {
        let req = request.get_ref();
        let tenant_id = if req.tenant_id.is_empty() {
            None
        } else {
            Some(Uuid::from_str(&req.tenant_id).map_err(|e| e.status())?)
        };

        self.validator
            .validate(
                request.extensions(),
                validator::ValidateGatewaysAccess::new(
                    validator::Flag::List,
                    tenant_id.unwrap_or(Uuid::nil()),
                ),
            )
            .await?;

        let filters = gateway::RelayGatewayFilters { tenant_id };

        let count = gateway::get_relay_gateway_count(&filters)
            .await
            .map_err(|e| e.status())?;
        let result = gateway::list_relay_gateways(req.limit as i64, req.offset as i64, &filters)
            .await
            .map_err(|e| e.status())?;

        let mut resp = Response::new(api::ListRelayGatewaysResponse {
            total_count: count as u32,
            result: result
                .iter()
                .map(|r| api::RelayGatewayListItem {
                    tenant_id: r.tenant_id.to_string(),
                    relay_id: r.relay_id.to_string(),
                    name: r.name.clone(),
                    description: r.description.clone(),
                    created_at: Some(helpers::datetime_to_prost_timestamp(&r.created_at)),
                    updated_at: Some(helpers::datetime_to_prost_timestamp(&r.updated_at)),
                    last_seen_at: r
                        .last_seen_at
                        .as_ref()
                        .map(helpers::datetime_to_prost_timestamp),
                    state: {
                        if let Some(ts) = r.last_seen_at {
                            if (Utc::now() - ts)
                                > Duration::try_seconds((r.stats_interval_secs * 2).into())
                                    .unwrap_or_default()
                            {
                                api::GatewayState::Offline
                            } else {
                                api::GatewayState::Online
                            }
                        } else {
                            api::GatewayState::NeverSeen
                        }
                    }
                    .into(),
                    region_config_id: r.region_config_id.to_string(),
                })
                .collect(),
        });
        if !req.tenant_id.is_empty() {
            resp.metadata_mut()
                .insert("x-log-tenant_id", req.tenant_id.parse().unwrap());
        }

        Ok(resp)
    }
}

#[cfg(test)]
pub mod test {
    use chrono::{Datelike, Local, TimeZone, Timelike};
    use std::collections::HashMap;

    use super::*;
    use crate::api::auth::AuthID;
    use crate::api::auth::validator::RequestValidator;
    use crate::storage::metrics;
    use crate::storage::{tenant, user};
    use crate::test;

    #[tokio::test]
    async fn list_filters_by_gateway_type() {
        let _guard = test::prepare().await;
        let (_, _, mioty_gw) = crate::storage::mioty::tests::fixture().await;
        let admin = user::create(user::User {
            email: "admin@admin".into(),
            is_admin: true,
            is_active: true,
            email_verified: true,
            ..Default::default()
        })
        .await
        .unwrap();
        gateway::create(gateway::Gateway {
            gateway_id: EUI64::from_be_bytes([3; 8]),
            tenant_id: mioty_gw.tenant_id,
            name: "lorawan gateway".into(),
            ..Default::default()
        })
        .await
        .unwrap();
        let service = Gateway::new(RequestValidator::new());
        let list = |gateway_type: Option<api::GatewayType>| {
            let mut request = Request::new(api::ListGatewaysRequest {
                tenant_id: mioty_gw.tenant_id.to_string(),
                limit: 10,
                gateway_type: gateway_type.map(Into::into),
                ..Default::default()
            });
            request
                .extensions_mut()
                .insert(AuthID::User(admin.id.into()));
            request
        };

        let resp = service.list(list(None)).await.unwrap();
        assert_eq!(2, resp.get_ref().total_count);

        let resp = service
            .list(list(Some(api::GatewayType::Mioty)))
            .await
            .unwrap();
        assert_eq!(1, resp.get_ref().total_count);
        assert_eq!(
            mioty_gw.gateway_id.to_string(),
            resp.get_ref().result[0].gateway_id
        );

        let resp = service
            .list(list(Some(api::GatewayType::Lorawan)))
            .await
            .unwrap();
        assert_eq!(1, resp.get_ref().total_count);
        assert_eq!("0303030303030303", resp.get_ref().result[0].gateway_id);
    }

    #[tokio::test]
    async fn mioty_service_center_status_is_tenant_scoped() {
        let _guard = test::prepare().await;
        let (dev, _, gw) = crate::storage::mioty::tests::fixture().await;
        let member = user::create(user::User {
            email: "sc-member@example.com".into(),
            is_active: true,
            email_verified: true,
            ..Default::default()
        })
        .await
        .unwrap();
        tenant::add_user(
            tenant::TenantUser {
                tenant_id: gw.tenant_id,
                user_id: member.id,
                ..Default::default()
            },
            &[],
            &[],
        )
        .await
        .unwrap();
        let other_tenant = tenant::create(tenant::Tenant {
            name: "other tenant".into(),
            can_have_gateways: true,
            ..Default::default()
        })
        .await
        .unwrap();
        let outsider = user::create(user::User {
            email: "sc-other@example.com".into(),
            is_active: true,
            email_verified: true,
            ..Default::default()
        })
        .await
        .unwrap();
        tenant::add_user(
            tenant::TenantUser {
                tenant_id: other_tenant.id,
                user_id: outsider.id,
                is_admin: true,
                ..Default::default()
            },
            &[],
            &[],
        )
        .await
        .unwrap();
        let service = Gateway::new(RequestValidator::new());
        let status = async |tenant_id: String, user: Uuid| {
            let mut request = Request::new(api::GetMiotyServiceCenterRequest { tenant_id });
            request.extensions_mut().insert(AuthID::User(user));
            service
                .get_mioty_service_center(request)
                .await
                .map(|resp| resp.into_inner())
        };

        // A plain tenant member may read; the fixture has no session yet.
        let idle = status(gw.tenant_id.to_string(), member.id.into())
            .await
            .unwrap();
        assert_eq!(idle.bssci_version, "1.0.0");
        assert_eq!(idle.session_lease_secs, 60);
        assert_eq!(idle.base_station_count, 1);
        assert_eq!(idle.end_point_count, 1);
        assert_eq!(idle.attached_end_point_count, 1);
        assert_eq!(idle.disabled_end_point_count, 0);
        assert_eq!(idle.class_z_end_point_count, 0);
        assert_eq!(idle.active_session_count, 0);
        assert_eq!(idle.pending_downlink_count, 0);
        assert!(idle.sessions.is_empty());

        // An owned session with a reserved downlink is reported from SQL. No TLS
        // connection exists in this process, so it is not claimed as local.
        let lease = crate::storage::mioty_session::acquire(gw.gateway_id)
            .await
            .unwrap()
            .unwrap();
        crate::storage::device_queue::enqueue_item(crate::storage::device_queue::DeviceQueueItem {
            dev_eui: dev.dev_eui,
            data: vec![1],
            ..Default::default()
        })
        .await
        .unwrap();
        // A receive window only exists for the counter of an accepted uplink.
        let ep = crate::storage::mioty::get(dev.dev_eui).await.unwrap();
        let now = Utc::now();
        let uplink = crate::storage::mioty::Event {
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
            crate::storage::mioty::accept_event_with_lease(
                &ep,
                1,
                gw.gateway_id,
                &uplink,
                now,
                Some(&lease)
            )
            .await
            .unwrap()
        );
        crate::storage::mioty::reserve_downlink_with_lease(&ep, gw.gateway_id, 1, Some(&lease))
            .await
            .unwrap()
            .unwrap();
        let owned = status(gw.tenant_id.to_string(), member.id.into())
            .await
            .unwrap();
        assert_eq!(owned.active_session_count, 1);
        assert_eq!(owned.pending_downlink_count, 1);
        assert_eq!(owned.sessions.len(), 1);
        let session = &owned.sessions[0];
        assert_eq!(session.gateway_id, gw.gateway_id.to_string());
        assert_eq!(session.name, "mioty gateway");
        assert!(session.active && session.lease_expires_at.is_some());
        assert!(!session.held_by_this_instance && !session.resumed);
        assert_eq!(session.pending_downlinks, 1);

        // Another tenant's admin sees neither this tenant nor its sessions.
        assert!(
            status(gw.tenant_id.to_string(), outsider.id.into())
                .await
                .is_err()
        );
        let foreign = status(other_tenant.id.to_string(), outsider.id.into())
            .await
            .unwrap();
        assert_eq!(foreign.base_station_count, 0);
        assert_eq!(foreign.end_point_count, 0);
        assert_eq!(foreign.active_session_count, 0);
        assert_eq!(foreign.pending_downlink_count, 0);
        assert!(foreign.sessions.is_empty());
        assert!(status("".into(), member.id.into()).await.is_err());
    }

    #[tokio::test]
    async fn mioty_rf_api_enforces_tenant_access_and_preserves_policy_on_error() {
        let _guard = test::prepare().await;
        let (_, _, gw) = crate::storage::mioty::tests::fixture().await;
        let owner = user::create(user::User {
            email: "rf-owner@example.com".into(),
            is_active: true,
            email_verified: true,
            ..Default::default()
        })
        .await
        .unwrap();
        tenant::add_user(
            tenant::TenantUser {
                tenant_id: gw.tenant_id,
                user_id: owner.id,
                is_gateway_admin: true,
                ..Default::default()
            },
            &[],
            &[],
        )
        .await
        .unwrap();
        let outsider = user::create(user::User {
            email: "rf-other@example.com".into(),
            is_active: true,
            email_verified: true,
            ..Default::default()
        })
        .await
        .unwrap();
        let other_tenant = tenant::create(tenant::Tenant {
            name: "other tenant".into(),
            ..Default::default()
        })
        .await
        .unwrap();
        tenant::add_user(
            tenant::TenantUser {
                tenant_id: other_tenant.id,
                user_id: outsider.id,
                is_admin: true,
                ..Default::default()
            },
            &[],
            &[],
        )
        .await
        .unwrap();
        let service = Gateway::new(RequestValidator::new());
        let read = || api::GetMiotyRfConfigRequest {
            gateway_id: gw.gateway_id.to_string(),
        };
        let mut request = Request::new(read());
        request
            .extensions_mut()
            .insert(AuthID::User(owner.id.into()));
        let initial = service
            .get_mioty_rf_config(request)
            .await
            .unwrap()
            .into_inner();
        assert!(initial.config.is_none());
        assert!(initial.reported_bidirectional.is_none());
        assert!(initial.tx_supported);
        assert!(initial.tx_blockers.is_empty());
        let policy = api::MiotyRfConfig {
            profile_id: crate::mioty::rf::PROFILE_ID.into(),
            ..Default::default()
        };
        let write = |config| api::UpdateMiotyRfConfigRequest {
            gateway_id: gw.gateway_id.to_string(),
            config: Some(config),
        };
        let mut request = Request::new(write(policy.clone()));
        request
            .extensions_mut()
            .insert(AuthID::User(owner.id.into()));
        service.update_mioty_rf_config(request).await.unwrap();
        let mut enabled = policy.clone();
        enabled.tx_enabled = true;
        let mut request = Request::new(write(enabled));
        request
            .extensions_mut()
            .insert(AuthID::User(owner.id.into()));
        service.update_mioty_rf_config(request).await.unwrap();
        let mut request = Request::new(write(policy.clone()));
        request
            .extensions_mut()
            .insert(AuthID::User(owner.id.into()));
        service.update_mioty_rf_config(request).await.unwrap();
        let mut request = Request::new(read());
        request
            .extensions_mut()
            .insert(AuthID::User(outsider.id.into()));
        assert!(service.get_mioty_rf_config(request).await.is_err());
        let mut request = Request::new(write(policy.clone()));
        request
            .extensions_mut()
            .insert(AuthID::User(outsider.id.into()));
        assert!(service.update_mioty_rf_config(request).await.is_err());
        let mut request = Request::new(read());
        request
            .extensions_mut()
            .insert(AuthID::User(owner.id.into()));
        assert_eq!(
            service
                .get_mioty_rf_config(request)
                .await
                .unwrap()
                .into_inner()
                .config,
            Some(policy)
        );
    }

    #[tokio::test]
    async fn test_gateway() {
        let _guard = test::prepare().await;

        // setup admin user
        let u = user::User {
            is_admin: true,
            is_active: true,
            email: "admin@admin".into(),
            email_verified: true,
            ..Default::default()
        };
        let u = user::create(u).await.unwrap();

        // create tenant
        let t = tenant::create(tenant::Tenant {
            name: "test-tenant".into(),
            can_have_gateways: true,
            max_gateway_count: 10,
            ..Default::default()
        })
        .await
        .unwrap();

        // setup api
        let service = Gateway::new(RequestValidator::new());

        // create
        let create_req = api::CreateGatewayRequest {
            gateway: Some(api::Gateway {
                gateway_id: "0102030405060708".into(),
                tenant_id: t.id.to_string(),
                name: "test-gw".into(),
                location: Some(common::Location {
                    latitude: 1.1,
                    longitude: 1.2,
                    altitude: 1.0,
                    ..Default::default()
                }),
                downlink_priority: 10,
                ..Default::default()
            }),
        };
        let mut create_req = Request::new(create_req);
        create_req
            .extensions_mut()
            .insert(AuthID::User(Into::<uuid::Uuid>::into(u.id)));
        let _ = service.create(create_req).await.unwrap();

        // get
        let get_req = api::GetGatewayRequest {
            gateway_id: "0102030405060708".into(),
        };
        let mut get_req = Request::new(get_req);
        get_req
            .extensions_mut()
            .insert(AuthID::User(Into::<uuid::Uuid>::into(u.id)));
        let get_resp = service.get(get_req).await.unwrap();
        assert_eq!(
            Some(api::Gateway {
                gateway_id: "0102030405060708".into(),
                tenant_id: t.id.to_string(),
                name: "test-gw".into(),
                location: Some(common::Location {
                    latitude: 1.1,
                    longitude: 1.2,
                    altitude: 1.0,
                    ..Default::default()
                }),
                downlink_priority: 10,
                ..Default::default()
            }),
            get_resp.get_ref().gateway
        );

        // update
        let up_req = api::UpdateGatewayRequest {
            gateway: Some(api::Gateway {
                gateway_id: "0102030405060708".into(),
                tenant_id: t.id.to_string(),
                name: "updated-gw".into(),
                location: Some(common::Location {
                    latitude: 2.1,
                    longitude: 2.2,
                    altitude: 2.0,
                    ..Default::default()
                }),
                downlink_priority: 11,
                ..Default::default()
            }),
        };
        let mut up_req = Request::new(up_req);
        up_req
            .extensions_mut()
            .insert(AuthID::User(Into::<uuid::Uuid>::into(u.id)));
        let _ = service.update(up_req).await.unwrap();

        // get
        let get_req = api::GetGatewayRequest {
            gateway_id: "0102030405060708".into(),
        };
        let mut get_req = Request::new(get_req);
        get_req
            .extensions_mut()
            .insert(AuthID::User(Into::<uuid::Uuid>::into(u.id)));
        let get_resp = service.get(get_req).await.unwrap();
        assert_eq!(
            Some(api::Gateway {
                gateway_id: "0102030405060708".into(),
                tenant_id: t.id.to_string(),
                name: "updated-gw".into(),
                location: Some(common::Location {
                    latitude: 2.1,
                    longitude: 2.2,
                    altitude: 2.0,
                    ..Default::default()
                }),
                downlink_priority: 11,
                ..Default::default()
            }),
            get_resp.get_ref().gateway
        );

        // update without downlink_priority keeps the stored one
        let up_req = api::UpdateGatewayRequest {
            gateway: Some(api::Gateway {
                gateway_id: "0102030405060708".into(),
                tenant_id: t.id.to_string(),
                name: "updated-gw".into(),
                location: Some(common::Location {
                    latitude: 2.1,
                    longitude: 2.2,
                    altitude: 2.0,
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };
        let mut up_req = Request::new(up_req);
        up_req
            .extensions_mut()
            .insert(AuthID::User(Into::<uuid::Uuid>::into(u.id)));
        let _ = service.update(up_req).await.unwrap();

        let get_req = api::GetGatewayRequest {
            gateway_id: "0102030405060708".into(),
        };
        let mut get_req = Request::new(get_req);
        get_req
            .extensions_mut()
            .insert(AuthID::User(Into::<uuid::Uuid>::into(u.id)));
        let get_resp = service.get(get_req).await.unwrap();
        assert_eq!(
            11,
            get_resp
                .get_ref()
                .gateway
                .as_ref()
                .unwrap()
                .downlink_priority
        );

        // list
        let list_req = api::ListGatewaysRequest {
            search: "updated".into(),
            tenant_id: t.id.to_string(),
            limit: 10,
            offset: 0,
            ..Default::default()
        };
        let mut list_req = Request::new(list_req);
        list_req
            .extensions_mut()
            .insert(AuthID::User(Into::<uuid::Uuid>::into(u.id)));
        let list_resp = service.list(list_req).await.unwrap();
        assert_eq!(1, list_resp.get_ref().total_count);
        assert_eq!(1, list_resp.get_ref().result.len());

        // delete
        let del_req = api::DeleteGatewayRequest {
            gateway_id: "0102030405060708".into(),
        };
        let mut del_req = Request::new(del_req);
        del_req
            .extensions_mut()
            .insert(AuthID::User(Into::<uuid::Uuid>::into(u.id)));
        let _ = service.delete(del_req).await.unwrap();

        let del_req = api::DeleteGatewayRequest {
            gateway_id: "0102030405060708".into(),
        };
        let mut del_req = Request::new(del_req);
        del_req
            .extensions_mut()
            .insert(AuthID::User(Into::<uuid::Uuid>::into(u.id)));
        let del_resp = service.delete(del_req).await;
        assert!(del_resp.is_err());
    }

    #[tokio::test]
    async fn test_gateway_stats() {
        let _guard = test::prepare().await;

        // setup admin user
        let u = user::User {
            is_admin: true,
            is_active: true,
            email: "admin@admin".into(),
            email_verified: true,
            ..Default::default()
        };
        let u = user::create(u).await.unwrap();

        // create tenant
        let t = tenant::create(tenant::Tenant {
            name: "test-tenant".into(),
            can_have_gateways: true,
            max_gateway_count: 10,
            ..Default::default()
        })
        .await
        .unwrap();

        // create gateway
        let _ = gateway::create(gateway::Gateway {
            gateway_id: EUI64::from_be_bytes([1, 2, 3, 4, 5, 6, 7, 8]),
            tenant_id: t.id,
            name: "test-gw".into(),
            ..Default::default()
        })
        .await
        .unwrap();

        let now = Local::now();

        // insert stats
        let mut m = metrics::Record {
            kind: metrics::Kind::ABSOLUTE,
            time: now,
            metrics: HashMap::new(),
        };

        m.metrics.insert("rx_count".into(), 10.0);
        m.metrics.insert("rx_freq_868100000".into(), 10.0);
        m.metrics.insert("rx_dr_5".into(), 10.0);

        m.metrics.insert("tx_count".into(), 5.0);
        m.metrics.insert("tx_freq_868200000".into(), 5.0);
        m.metrics.insert("tx_dr_4".into(), 5.0);

        metrics::save(
            "gw:0102030405060708",
            &m,
            &metrics::Aggregation::default_aggregations(),
        )
        .await
        .unwrap();

        // setup api
        let service = Gateway::new(RequestValidator::new());

        // request stats
        let now_st: SystemTime = now.into();
        let stats_req = api::GetGatewayMetricsRequest {
            gateway_id: "0102030405060708".into(),
            start: Some(now_st.into()),
            end: Some(now_st.into()),
            aggregation: common::Aggregation::Day.into(),
        };
        let mut stats_req = Request::new(stats_req);
        stats_req
            .extensions_mut()
            .insert(AuthID::User(Into::<uuid::Uuid>::into(u.id)));
        let stats_resp = service.get_metrics(stats_req).await.unwrap();
        let stats_resp = stats_resp.get_ref();
        assert_eq!(
            Some(common::Metric {
                name: "Received".to_string(),
                timestamps: vec![{
                    let ts = Local
                        .with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
                        .unwrap();
                    //let ts: SystemTime = ts.into();
                    let ts: DateTime<Utc> = ts.into();
                    ts.into()
                }],
                datasets: vec![common::MetricDataset {
                    label: "rx_count".to_string(),
                    data: vec![10.0],
                }],
                kind: common::MetricKind::Absolute.into(),
            }),
            stats_resp.rx_packets
        );
    }

    #[tokio::test]
    async fn test_gateway_duty_cycle_stats() {
        let _guard = test::prepare().await;

        // setup admin user
        let u = user::User {
            is_admin: true,
            is_active: true,
            email: "admin@admin".into(),
            email_verified: true,
            ..Default::default()
        };
        let u = user::create(u).await.unwrap();

        // create tenant
        let t = tenant::create(tenant::Tenant {
            name: "test-tenant".into(),
            can_have_gateways: true,
            max_gateway_count: 10,
            ..Default::default()
        })
        .await
        .unwrap();

        // create gateway
        let _ = gateway::create(gateway::Gateway {
            gateway_id: EUI64::from_be_bytes([1, 2, 3, 4, 5, 6, 7, 8]),
            tenant_id: t.id,
            name: "test-gw".into(),
            ..Default::default()
        })
        .await
        .unwrap();

        let now = Local::now();

        // insert stats
        let mut m = metrics::Record {
            kind: metrics::Kind::COUNTER,
            time: now,
            metrics: HashMap::new(),
        };

        m.metrics
            .insert("window_perc_M_868000000_868600000_10".into(), 0.5);
        m.metrics
            .insert("max_load_perc_L_865000000_868000000_10".into(), 5.0);

        metrics::save(
            "gw:dc:0102030405060708",
            &m,
            &[metrics::Aggregation::MINUTE],
        )
        .await
        .unwrap();

        // setup api
        let service = Gateway::new(RequestValidator::new());

        // request stats
        let now_st: SystemTime = now.into();
        let stats_req = api::GetGatewayDutyCycleMetricsRequest {
            gateway_id: "0102030405060708".into(),
            start: Some(now_st.into()),
            end: Some(now_st.into()),
        };
        let mut stats_req = Request::new(stats_req);
        stats_req.extensions_mut().insert(AuthID::User(u.id.into()));
        let stats_resp = service.get_duty_cycle_metrics(stats_req).await.unwrap();
        let stats_resp = stats_resp.get_ref();
        assert_eq!(
            Some(common::Metric {
                name: "Percentage of max tx duty-cycle".into(),
                timestamps: vec![{
                    let ts = Local
                        .with_ymd_and_hms(
                            now.year(),
                            now.month(),
                            now.day(),
                            now.hour(),
                            now.minute(),
                            0,
                        )
                        .unwrap();
                    //let ts: SystemTime = ts.into();
                    let ts: DateTime<Utc> = ts.into();
                    ts.into()
                }],
                datasets: vec![common::MetricDataset {
                    label: "L (865.00MHz - 868.00MHz: 1.00%)".into(),
                    data: vec![5.0],
                }],
                kind: common::MetricKind::Absolute.into(),
            }),
            stats_resp.max_load_percentage
        );
        assert_eq!(
            Some(common::Metric {
                name: "Tx duty-cycle".into(),
                timestamps: vec![{
                    let ts = Local
                        .with_ymd_and_hms(
                            now.year(),
                            now.month(),
                            now.day(),
                            now.hour(),
                            now.minute(),
                            0,
                        )
                        .unwrap();
                    //let ts: SystemTime = ts.into();
                    let ts: DateTime<Utc> = ts.into();
                    ts.into()
                }],
                datasets: vec![common::MetricDataset {
                    label: "M (868.00MHz - 868.60MHz: 1.00%)".into(),
                    data: vec![0.5],
                }],
                kind: common::MetricKind::Absolute.into(),
            }),
            stats_resp.window_percentage
        );

        // create relay gateway
        let _ = gateway::create_relay_gateway(gateway::RelayGateway {
            tenant_id: t.id,
            relay_id: gateway::RelayId::from_be_bytes([1, 2, 3, 4]),
            name: "test-relay".into(),
            description: "test relay".into(),
            region_config_id: "eu868".into(),
            ..Default::default()
        })
        .await
        .unwrap();

        // get relay gateway
        let get_relay_req = api::GetRelayGatewayRequest {
            tenant_id: t.id.to_string(),
            relay_id: "01020304".into(),
        };
        let mut get_relay_req = Request::new(get_relay_req);
        get_relay_req
            .extensions_mut()
            .insert(AuthID::User(u.id.into()));
        let get_relay_resp = service.get_relay_gateway(get_relay_req).await.unwrap();
        assert_eq!(
            Some(api::RelayGateway {
                tenant_id: t.id.to_string(),
                relay_id: "01020304".into(),
                name: "test-relay".into(),
                description: "test relay".into(),
                stats_interval: 900,
                region_config_id: "eu868".into(),
            }),
            get_relay_resp.get_ref().relay_gateway
        );

        // update
        let up_relay_req = api::UpdateRelayGatewayRequest {
            relay_gateway: Some(api::RelayGateway {
                tenant_id: t.id.to_string(),
                relay_id: "01020304".into(),
                name: "updated-relay".into(),
                description: "updated relay".into(),
                stats_interval: 600,
                region_config_id: "us915_0".into(),
            }),
        };
        let mut up_relay_req = Request::new(up_relay_req);
        up_relay_req
            .extensions_mut()
            .insert(AuthID::User(u.id.into()));
        let _ = service.update_relay_gateway(up_relay_req).await.unwrap();

        // get relay gateway
        let get_relay_req = api::GetRelayGatewayRequest {
            tenant_id: t.id.to_string(),
            relay_id: "01020304".into(),
        };
        let mut get_relay_req = Request::new(get_relay_req);
        get_relay_req
            .extensions_mut()
            .insert(AuthID::User(u.id.into()));
        let get_relay_resp = service.get_relay_gateway(get_relay_req).await.unwrap();
        assert_eq!(
            Some(api::RelayGateway {
                tenant_id: t.id.to_string(),
                relay_id: "01020304".into(),
                name: "updated-relay".into(),
                description: "updated relay".into(),
                stats_interval: 600,
                region_config_id: "us915_0".into(),
            }),
            get_relay_resp.get_ref().relay_gateway
        );

        // list
        let list_relay_req = api::ListRelayGatewaysRequest {
            tenant_id: t.id.to_string(),
            limit: 10,
            offset: 0,
        };
        let mut list_relay_req = Request::new(list_relay_req);
        list_relay_req
            .extensions_mut()
            .insert(AuthID::User(u.id.into()));
        let list_relay_resp = service.list_relay_gateways(list_relay_req).await.unwrap();
        assert_eq!(1, list_relay_resp.get_ref().total_count);
        assert_eq!(1, list_relay_resp.get_ref().result.len());

        // delete
        let del_relay_req = api::DeleteRelayGatewayRequest {
            tenant_id: t.id.to_string(),
            relay_id: "01020304".into(),
        };
        let mut del_relay_req = Request::new(del_relay_req);
        del_relay_req
            .extensions_mut()
            .insert(AuthID::User(u.id.into()));
        let del_relay_resp = service.delete_relay_gateway(del_relay_req).await;
        assert!(del_relay_resp.is_ok());

        let del_relay_req = api::DeleteRelayGatewayRequest {
            tenant_id: t.id.to_string(),
            relay_id: "01020304".into(),
        };
        let mut del_relay_req = Request::new(del_relay_req);
        del_relay_req
            .extensions_mut()
            .insert(AuthID::User(u.id.into()));
        let del_relay_resp = service.delete_relay_gateway(del_relay_req).await;
        assert!(del_relay_resp.is_err());
    }

    #[tokio::test]
    async fn test_relay_gateway_mesh() {
        let _guard = test::prepare().await;
        crate::gateway::backend::set_backend(
            "eu868",
            Box::new(crate::gateway::backend::mock::Backend {}),
        )
        .await;
        crate::gateway::backend::mock::reset().await;

        let u = user::create(user::User {
            is_admin: true,
            is_active: true,
            email: "admin@admin".into(),
            email_verified: true,
            ..Default::default()
        })
        .await
        .unwrap();
        let t = tenant::create(tenant::Tenant {
            name: "test-tenant".into(),
            can_have_gateways: true,
            max_gateway_count: 10,
            ..Default::default()
        })
        .await
        .unwrap();
        let tenant_id: Uuid = t.id.into();
        let border_id = EUI64::from_be_bytes([1, 2, 3, 4, 5, 6, 7, 8]);
        gateway::create(gateway::Gateway {
            gateway_id: border_id,
            tenant_id: t.id,
            name: "border".into(),
            properties: fields::KeyValue::new(HashMap::from([(
                "region_config_id".to_string(),
                "eu868".to_string(),
            )])),
            ..Default::default()
        })
        .await
        .unwrap();
        let relay_id = RelayId::from_be_bytes([1, 2, 3, 4]);
        gateway::create_relay_gateway(gateway::RelayGateway {
            tenant_id: t.id,
            relay_id,
            name: "relay".into(),
            ..Default::default()
        })
        .await
        .unwrap();

        let service = Gateway::new(RequestValidator::new());
        let uid: Uuid = u.id.into();
        fn with_auth<T>(msg: T, uid: Uuid) -> Request<T> {
            let mut r = Request::new(msg);
            r.extensions_mut().insert(AuthID::User(uid));
            r
        }
        let cmd = |command_type: u32, payload: Vec<u8>| {
            with_auth(
                api::SendRelayGatewayCommandRequest {
                    tenant_id: t.id.to_string(),
                    relay_id: relay_id.to_string(),
                    command_type,
                    payload,
                },
                uid,
            )
        };

        // No heartbeat yet: the Border Gateway is unknown.
        let err = service
            .send_relay_gateway_command(cmd(130, vec![1]))
            .await
            .unwrap_err();
        assert_eq!(tonic::Code::FailedPrecondition, err.code());
        let get = service
            .get_relay_gateway(with_auth(
                api::GetRelayGatewayRequest {
                    tenant_id: t.id.to_string(),
                    relay_id: relay_id.to_string(),
                },
                uid,
            ))
            .await
            .unwrap();
        assert!(get.get_ref().mesh_state.is_none());

        relay_mesh::save_heartbeat(
            &tenant_id,
            &relay_id,
            &relay_mesh::Heartbeat {
                border_gateway_id: border_id,
                time: Utc::now(),
                relay_path: vec![relay_mesh::Hop {
                    relay_id: RelayId::from_be_bytes([5, 6, 7, 8]),
                    rssi: -101,
                    snr: 4,
                }],
            },
        )
        .await
        .unwrap();

        // Mesh state is returned.
        let get = service
            .get_relay_gateway(with_auth(
                api::GetRelayGatewayRequest {
                    tenant_id: t.id.to_string(),
                    relay_id: relay_id.to_string(),
                },
                uid,
            ))
            .await
            .unwrap();
        let state = get.get_ref().mesh_state.clone().unwrap();
        assert_eq!("0102030405060708", state.border_gateway_id);
        assert_eq!(
            vec![api::RelayGatewayMeshHop {
                relay_id: "05060708".into(),
                rssi: -101,
                snr: 4,
            }],
            state.relay_path
        );

        // Invalid command type and payload size.
        for (typ, len) in [(127, 1), (256, 1), (130, 256)] {
            let err = service
                .send_relay_gateway_command(cmd(typ, vec![0; len]))
                .await
                .unwrap_err();
            assert_eq!(tonic::Code::InvalidArgument, err.code(), "{typ} {len}");
        }
        assert!(
            crate::gateway::backend::mock::get_mesh_commands()
                .await
                .is_empty()
        );

        // Valid command goes to the Border Gateway.
        service
            .send_relay_gateway_command(cmd(130, vec![1, 2, 3]))
            .await
            .unwrap();
        assert_eq!(
            vec![chirpstack_api::gw::MeshCommand {
                gateway_id: "0102030405060708".into(),
                relay_id: "01020304".into(),
                commands: vec![chirpstack_api::gw::MeshCommandItem {
                    command: Some(chirpstack_api::gw::mesh_command_item::Command::Proprietary(
                        chirpstack_api::gw::MeshCommandProprietary {
                            command_type: 130,
                            payload: vec![1, 2, 3],
                        }
                    )),
                }],
            }],
            crate::gateway::backend::mock::get_mesh_commands().await
        );

        // Events: the command (newest) and the heartbeat.
        let events = service
            .list_relay_gateway_events(with_auth(
                api::ListRelayGatewayEventsRequest {
                    tenant_id: t.id.to_string(),
                    relay_id: relay_id.to_string(),
                    limit: 0,
                },
                uid,
            ))
            .await
            .unwrap();
        let events = &events.get_ref().result;
        assert_eq!(2, events.len());
        assert_eq!(api::RelayGatewayEventKind::Command as i32, events[0].kind);
        assert_eq!(130, events[0].r#type);
        assert_eq!(vec![1, 2, 3], events[0].payload);
        assert_eq!(api::RelayGatewayEventKind::Heartbeat as i32, events[1].kind);
        assert_eq!(2, events[1].hop_count);

        // Deleting the Relay Gateway removes its mesh state.
        service
            .delete_relay_gateway(with_auth(
                api::DeleteRelayGatewayRequest {
                    tenant_id: t.id.to_string(),
                    relay_id: relay_id.to_string(),
                },
                uid,
            ))
            .await
            .unwrap();
        assert!(
            relay_mesh::get_heartbeat(&tenant_id, &relay_id)
                .await
                .unwrap()
                .is_none()
        );
    }
}
