# Native mioty API contract

Source of truth: `api/proto/api/{device,device_profile,gateway,internal}.proto` and
`api/proto/integration/integration.proto`. Rust proto copies under
`api/rust/proto/chirpstack` must match. Existing Gateway/Device create, update,
certificate, queue and tenant contracts remain in place.

## RF policy operations

| gRPC method on `api.GatewayService` | REST mapping |
| --- | --- |
| `GetMiotyRfConfig(GetMiotyRfConfigRequest)` | `GET /api/gateways/{gateway_id}/mioty/rf` |
| `UpdateMiotyRfConfig(UpdateMiotyRfConfigRequest)` | `PUT /api/gateways/{gateway_id}/mioty/rf`, body `*` |

These HTTP annotations are for the existing generated REST gateway deployment.
ChirpStack's binary provides gRPC/gRPC-Web; annotations alone do not install an
HTTP JSON transcoder. Regenerate/rebuild the separately deployed REST gateway.

Both requests require `gateway_id`: exactly 16 hexadecimal digits. Read requires
existing gateway Read permission; Update requires gateway Update permission
(global admin, tenant admin or gateway admin). Authorization precedes policy
lookup/validation. LoRaWAN gateways are rejected. Update replaces the whole
configuration atomically and returns protobuf Empty. No delete/reset-to-legacy
operation is exposed; omitting config does not remove the safety policy.

`UpdateMiotyRfConfigRequest.config` is a required `MiotyRfConfig`:

| Field | Protobuf type | Meaning |
| --- | --- | --- |
| `profile_id` | string | Required, exactly `TH920_925` |
| `tx_enabled` | bool | Defaults false (receive-only); true permits server-requested downlink scheduling |
| `channels` | repeated MiotyRfChannel | Optional/unconfigured empty list; max 128 |
| `conducted_power_mdbm` | optional int32 | Conducted power in 0.001 dBm |
| `antenna_gain_mdbi` | optional int32 | Antenna gain in 0.001 dBi |
| `cable_loss_mdb` | optional uint32 | Nonnegative cable loss in 0.001 dB |
| `max_eirp_mdbm` | optional int32 | Operator ceiling, not a legal authorization |

`MiotyRfChannel` has uint32 `center_frequency_hz` and
`occupied_bandwidth_hz`. Width must be positive. The complete envelope
`center ± width/2` must be inside inclusive 920000000..925000000 Hz. Duplicate
centers are rejected. There is no arbitrary spacing constraint or default plan.
Supplying channels does not claim they are supported by hardware or configure it.

Power inputs can remain absent. When all three EIRP inputs and a ceiling are
present, validate `conducted + antenna - cable <= ceiling` using signed i64
arithmetic. Empty channels and absent power values are accepted in either mode;
they do not configure hardware or establish regulatory compliance. A valid policy
with `tx_enabled=true` permits scheduling even when these values are absent.

`GetMiotyRfConfigResponse`:

| Field | Behavior |
| --- | --- |
| `config` | Optional persisted config; absent means no selected policy |
| `display_name` | `Thailand 920–925 MHz (Experimental)` |
| `min_frequency_hz`, `max_frequency_hz` | 920000000, 925000000 |
| `experimental` | true |
| `tx_supported` | true for the offered Thailand profile; the operator can save transmit-enabled mode |
| `tx_blockers` | Empty while transmission is offered |
| `reported_bidirectional` | Optional bool, last authenticated BSSCI `bidi`; absent until reported |

Display metadata describes the offered experimental profile even when config is
absent. `tx_supported=true` means this server accepts a transmit-enabled TH920_925
policy. It does not describe the legacy behavior of an unconfigured gateway. Reported bidirectionality does not
verify any RF band, bandwidth, power range or regional interoperability.

Error contract:

* `INVALID_ARGUMENT`: malformed EUI; missing config; unsupported profile; invalid
  channel envelope/count/duplicates; EIRP above supplied ceiling; LoRaWAN gateway;
  pending downlink prevents replacement (existing storage error mapping).
* Existing validator authentication/authorization statuses apply unchanged,
  including unauthenticated callers and callers in another tenant.
* Authorized missing gateway: existing NOT_FOUND behavior; storage failures:
  INTERNAL. Invalid requests leave the previous policy unchanged.

Example JSON body (protobuf JSON uses camelCase; zero/false fields may be omitted):

```json
{
  "gatewayId": "0202020202020202",
  "config": {
    "profileId": "TH920_925",
    "txEnabled": false,
    "channels": []
  }
}
```

No channel center or power value is prescribed by this example. Select the policy
on each relevant Base Station before any Thailand simulation/receive-only test.

## Service Center status (read-only)

| gRPC method on `api.GatewayService` | REST mapping |
| --- | --- |
| `GetMiotyServiceCenter(GetMiotyServiceCenterRequest)` | `GET /api/mioty/service-center?tenant_id=…` |

The same REST caveat as above applies. `tenant_id` is a required UUID; anything
else is `INVALID_ARGUMENT`. Access uses the existing gateway **List** permission
of that tenant: global admins, any tenant user, admin API keys and that tenant's
API keys (read-only keys included). Other tenants and unauthenticated callers get
the existing validator statuses. The method changes nothing.

Two kinds of facts are returned and must not be confused:

| Field(s) | Source and meaning |
| --- | --- |
| `enabled`, `listening`, `listener_port`, `service_center_eui`, `idle_timeout_secs`, `max_frame_size` | Configuration and listener state of **the server instance that answered**. `listening` is true only while that process's BSSCI accept loop runs; `listener_port` is 0 otherwise. `service_center_eui` is empty when the backend is disabled. Only the port is exposed, not the bind address or host name. |
| `bssci_version`, `session_lease_secs` | Constants of this build: version answered in `conRsp` (`1.0.0`) and ownership lease lifetime (60 s). |
| `base_station_count` | Registered mioty Base Stations of the tenant. |
| `active_session_count` | Tenant Base Stations with a non-expired row in `mioty_gateway_session`. Not limited by the session list cap. |
| `end_point_count`, `disabled_end_point_count`, `class_z_end_point_count` | Registered mioty End Points of the tenant; the total includes disabled ones. |
| `attached_end_point_count` | Enabled End Points with `attached=true` (pre-attached or class Z). OTA attachment is not implemented. |
| `pending_downlink_count` | Rows in `mioty_downlink` at tenant Base Stations: reserved, result not yet reported. |
| `sessions` | Up to 200 ownership rows ordered by Base Station EUI. |

`MiotyBaseStationSession`: `gateway_id`, `name`, `active` (lease not expired when
the response was built), `lease_expires_at`, `held_by_this_instance` (the TLS
connection is in the answering process), `pending_downlinks`, `last_seen_at`,
`reported_bssci_version` (self-reported in the last `con`) and `resumed` (only
set for an active session).

A row exists while an instance owns the connection. A row with `active=false` is
the expired lease of an owner that stopped renewing, typically a crashed process;
it disappears when the Base Station reconnects and the new session ends. With
several instances behind a load balancer, `held_by_this_instance=false` on an
active row means another instance owns the connection; repeated requests can be
answered by different instances. No per-session BSSCI operation counters, RF
measurements or uptime are exposed, because they are not persisted.

## Existing native endpoint API

`Device.device_type=MIOTY_DEVICE` and `Device.mioty` retain their existing fields:
`ep_class` A/Z, uint32 `short_address` (0..65535), `network_key` and
`application_key` hexadecimal AES-128 write-only strings, `pre_attach`, radio
flags `dual_channel`, `repetition`, `wide_carrier_offset`, `long_block_distance`,
and `application_crypto` (0, 1, 17). Empty keys on update preserve existing keys;
normal Get responses never return them. Class A requires preattachment. Existing
RBAC, application ownership, disabled-device checks and cross-tenant move guards
remain. Profiles currently supply codecs, not mioty waveform configuration.

Existing queue methods/MQTT commands use raw payloads, fPort=0 and confirmed=false
as compatibility request slots. LoRaWAN encryption/activation/expiry options are
not mioty semantics. Class Z downlinks are rejected. Under a selected TH policy
with `tx_enabled=false`, enqueued payloads remain queued and are not reserved or
transmitted. `tx_enabled=true` permits reservation; normal device, session and
receive-window checks still apply. With no selected policy, legacy scheduling is preserved.

## Application events

Existing integration topics and event names remain unchanged. Protocol is
identified by presence of `UplinkEvent.mioty` or `TxAckEvent.mioty` and by the
existing `deviceInfo.tags.protocol=mioty` tag. Context, endpoint EUI, receive time,
plaintext `data`, optional decoded `object`, RX Base Station IDs and deduplication
UUID remain in the standard envelope.

`MiotyUplinkInfo`: uint32 `packet_counter` (field 1), uint32 `application_format`
(2), bytes `raw_user_data` (3). JSON encodes bytes as base64. `MiotyTxInfo`:
uint32 `packet_counter` (1). New mioty events leave LoRaWAN `fCnt`/`fCntDown` at
their default; migrate consumers of the earlier fork preview to these typed
fields. Old persisted outbox payloads retain their original representation.
LoRaWAN events do not acquire mioty metadata.

When reading historical mioty events without the typed field, the existing
protocol tag identifies the older preview format; consumers needing those old
counters can explicitly handle that legacy representation during migration.

Each RX entry may have `metadata.regional_profile=TH920_925`,
`regional_profile_source=desired_policy` and `regional_tx_enabled` reflecting the
saved boolean policy as a string (`true` or `false`).
Base Station `profile`, `mode`, `eqSnr`, `rxDuration` retain their separate reported
meaning when supplied. Missing RF values are not inferred from desired settings.
At-least-once outbox delivery requires consumer deduplication.

## Client generation and UI behavior

Use the repository's language Makefiles: `make -C api rust`,
`make -C api grpc-web`, `make -C api go`, etc. Rust generation occurs during Cargo
build; grpc-web output is ignored/generated. Build existing UI with
`make -C ui build` (pnpm), then backend, because Rust embeds `ui/build`.

The existing gateway RF editor uses these methods and gateway permissions. It
shows the experimental label and backend blockers. Transmit-enabled is offered
only when `tx_supported=true` and `tx_blockers` is empty; receive-only is the
default. Blank optional power inputs remain absent. Desired channels are shown
separately from hardware support; last-reported bidi is a limited declaration.
Normal device reads do not populate secret key inputs. Live Events render native
packet counters from the typed mioty event fields.

## Shared inventory protocol fields

`DeviceProfile.protocol` and `DeviceProfileListItem.protocol`, both field 100,
use `ProfileProtocol`: `PROFILE_LORAWAN=0`, `PROFILE_MIOTY=1`. The default preserves
existing LoRaWAN profiles. Both SQL backends add a constrained SMALLINT through
`2026-11-11-000001_device_profile_protocol`. Create/update reject unknown enum
values before narrowing to SQL integers. LoRaWAN devices cannot use mioty
profiles; a profile used by LoRaWAN devices cannot be converted to mioty. Native
mioty endpoints may retain legacy LoRaWAN-typed profiles for existing codecs.

`ListDevicesRequest.device_type` (optional enum, field 10) and
`ListGatewaysRequest.gateway_type` (optional enum, field 8) filter both counts and
rows. Omission means all protocols; explicitly present zero selects LoRaWAN and
one selects mioty. Unknown values fail validation. Existing tenant/application
authorization remains authoritative; no tenant-global event stream was added.

Authenticated native BSSCI connect metadata persists only bounded, allowlisted
identity/software/version/resume fields. These are self-reported device data,
not verified RF capabilities. No arbitrary connect object or private key is
returned as metadata. The existing JavaScript codec works for native uplinks;
there is no ALB schema/import contract or standalone codec-test RPC.

The UI uses the existing gRPC-Web stores and generated clients. Rebuild a
separately deployed REST gateway to expose the updated annotated contracts;
that external gateway runtime was not tested in this continuation. New routes,
permission behavior and validation are described in the
[configuration guide](../../MIOTY.md) and [validation guide](VALIDATION.md).
