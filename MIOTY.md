# Experimental native mioty support

Mioty runs inside ChirpStack using the existing tenants, users, gateways,
applications, devices, queues, codecs and integrations. LoRaWAN and mioty can
share one tenant and application. No external Service Center is required.
The BSSCI listener is disabled by default. This implementation has not been
validated against physical gateways or endpoints.

See the [documentation index](docs/mioty/README.md),
[API contract](docs/mioty/API_CONTRACT.md),
[architecture](docs/mioty/ARCHITECTURE.md) and
[validation instructions](docs/mioty/VALIDATION.md).

## Supported scope

- BSSCI 1.0.x over mutually authenticated TLS with JSON or MessagePack framing.
- Gateway client certificate binding to the registered gateway in its tenant.
- Connect, status, ping, preattachment propagation and uplink operations.
- Preattached Class A uplinks/downlinks and Class Z uplinks.
- Application crypto modes 0, 1 and 17; normal API reads omit keys.
- Durable SQL outbox for uplinks, TX results and failure logs, and atomic
  replay counters and downlink reservations.
- Exclusive SQL gateway ownership leases, cross-process configuration revisions
  and quiescent in-process session resume. Arbitrary outstanding-operation
  recovery/resume after a process crash is not supported.

OTA attach/detach authentication, PFS, agnosticity, optional BSSCI subchannels,
ALB import/decoding and physical radio interoperability remain unfinished.
Unsupported operations return an error; Class A endpoints require preattachment.
The network simulator supports application crypto mode 0 only.

## Configure the listener

Add to an existing ChirpStack TOML configuration:

```toml
[mioty]
enabled = true
bind = "0.0.0.0:5000"
service_center_eui = "0102030405060708"
server_cert = "/etc/chirpstack/certs/mioty-server.pem"
server_key = "/etc/chirpstack/certs/mioty-server-key.pem"
max_frame_size = 1048576
max_connections = 256
idle_timeout_secs = 180
```

Use the existing `gateway.ca_cert` and `gateway.ca_key` configuration and Gateway
certificate API. The listener trusts the gateway CA certificate; the provisioning
API uses its private key. Protect CA, server and client keys with service-account
permissions. Server certificates must include a DNS SAN matching the gateway's
configured hostname. Endpoint keys are write-only through normal API reads but
are stored in SQL; this extension does not introduce encryption at rest.

1. Register a gateway in the existing Gateways screen and select mioty.
2. Generate its client certificate with the existing certificate action and
   configure the peer's BSSCI destination, CA trust and server verification.
3. Create a mioty profile and endpoint in an application of the same tenant.
   Configure matching EUI, short address, class, radio flags, crypto and keys on
   both sides. Enable preattachment for Class A.
4. Use the existing device queue or application MQTT command topic for raw
   downlink payloads. Mioty requires `fPort=0` and `confirmed=false`; LoRaWAN
   activation/encryption/expiry options are not mioty semantics. Class Z rejects
   downlinks.

## RF policy semantics

`TH920_925` is a custom experimental desired policy for 920–925 MHz. It does not
retune hardware, verify supported bands or certify regulatory compliance.

| Saved policy | Server-requested downlinks |
| --- | --- |
| No selected policy | Existing native scheduling behavior is preserved |
| `tx_enabled=false` (default) | Reservation is blocked; queued payloads stay queued |
| `tx_enabled=true` | Scheduling is permitted subject to normal device/session/window checks |

The server accepts empty channels and absent power values in either mode.
Supplied occupied envelopes must fit the band; a supplied complete power budget
must not exceed the supplied operator ceiling. `tx_supported=true` describes
server policy support, not verified hardware capability. `tx_blockers` is
currently empty. Receive-only does not disable autonomous radio responses.
See [hardware and regulatory limitations](docs/mioty/HARDWARE_AND_REGULATORY.md).

## Delivery and recovery

Integration delivery is at least once. Deduplicate uplinks by deduplication ID,
TX results by queue UUID and packet counter, and failure logs by
`context.event_id`. Partial integration failures can repeat delivery to consumers
that already succeeded. TX success means a Base Station transmission report,
not an endpoint acknowledgement.

After a socket loss, pending entries remain in SQL. A fresh BSSCI session releases
old reservations; retrying an uncertain transmission can duplicate application
delivery. Use idempotent commands. Persisted counters prevent reuse of the same
receive window for another payload. Editing keys preserves runtime counters;
blank keys on update preserve existing keys. Queue flush/settings changes are
refused while a radio operation is pending.

The tenant's mioty Service Center page exposes the answering listener instance
and tenant-scoped session/inventory facts. Authenticated session ends are logged
at INFO/WARN with their cause. For testing without RF, use the
[network simulator](tools/mioty/README.md) or
[disposable Docker demo](docs/mioty/LOCAL_DEMO.md).
