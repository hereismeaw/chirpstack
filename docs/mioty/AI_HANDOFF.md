# mioty continuation handoff

## Shared demo tenant — user-requested follow-up

The user confirmed the demo should expose one tenant for LoRaWAN and mioty.
Before exposing the UI, `e2e.py --serve-ui` removes temporary authorization-test
tenants and the empty migration-seeded tenant, then renames the retained tenant
to **ChirpStack Demo** and its shared application to **Demo Application**. It adds
explicitly labeled LoRaWAN inventory examples without a connected radio alongside
the live mioty peer. Standalone E2E checks retain multi-tenant authorization tests.
Rebuilt/recreated the demo; all eight smoke checks passed, including one tenant
and both device/gateway protocol types together. MQTT counters 7 and 8 passed.
Read current IDs from `/data/current.json`; previous run IDs below are historical.

## Codex continuation — 12 November 2026, afternoon (Asia/Bangkok)

Rebuilt the current UI and SQLite binary with embedded assets, rebuilt the local
Docker image, and recreated the isolated disposable demo. It is healthy at
http://127.0.0.1:8080/ (`admin` / `admin`). The new Service Center API is included
in the running image. All seven container smoke checks passed; Windows HTTP
returned 200. See [DOCKER_DEMO_SMOKE_REPORT.json](DOCKER_DEMO_SMOKE_REPORT.json).
Tenant for this run: `cdf90fd4-455c-4069-9c91-b0b38b59fe72`; IDs change on restart.

Current-source checks passed: 270 tests per SQL backend (SQLite 42.89 s,
PostgreSQL 61.95 s), 109 UI tests, UI type-check and production build. Fixed
outstanding Rust formatting in the working tree.
Clippy passed on both SQL variants with 32 project warnings per binary run;
`cargo fmt --check` and `git diff --check` passed as well. Logs are outside the repository
at `/home/meaw/chirpstack-validation/resume-*.log`. Computer-use exposed no
browser surfaces, so this continuation adds API/asset checks but no visual QA.
Preserved all previous uncommitted work and generated Go changes; no commit or
push. The older transaction/multicast/FUOTA backlog in the Thai handover is stale;
use the implementation and current tests rather than that historical list.

## Session resume — 12 November 2026 (Asia/Bangkok), server restored

Resumed the newest Claude and Codex sessions for this repository, then restored the local demo.

- Claude session `5ad32b32-5a90-40a3-a963-a9fd05ccda86` (title: multi-protocol ChirpStack UI). The reader skipped 456 unknown records, so the transcript is incomplete. Treat the source tree and `UI_IMPLEMENTATION.md` as the record of that UI work. The session ended on a usage limit, not on a recorded code change after the existing UI milestone.
- Codex session `01a1cb35-1d0a-7630-b96d-1b97df200396`. It brought up the Docker demo (`admin` / `admin`, tenant **Mioty E2E A**, simulated uplinks). The next request was an in-app **mioty Service Center** page (listener status, Service Center EUI, Base Station sessions, endpoint counts). That page was not started in source: the user then asked for a handover and a running server. There is still no dedicated Service Center status API. `ui/src/views/mioty/MiotyNetwork.tsx` remains the tenant mioty screen and already uses existing gateway list and RF APIs.
- The demo container had been left **unhealthy**. `e2e.py` failed on `device.FlushQueue` (`0 bytes read on a total of 12 expected bytes`) before `--serve-ui`, so ports 8080/1884 were closed while the container stayed up. `docker compose -f compose.mioty-demo.yml restart demo` created a new disposable fixture. After restart the container was **healthy** and `http://127.0.0.1:8080/` returned HTTP 200 (531 bytes). This run’s IDs are in the container file `/data/current.json` (tenant `4270292b-2ed9-4f98-9a1c-a67b2204904e`, gateway `04e59c5dda8c0057`, device `482ad1a83e23673b`). They change on every start. MQTT for this demo is `localhost:1884`.
- The image was not rebuilt. Source edits after the image build are not in the running UI. No commit, deploy, or user-database migration was made. Browser click-through was not done in this resume. The FlushQueue failure was not root-caused; a later start can hit it again and take the UI down the same way.

**Done later the same day (uncommitted):** the read-only `GatewayService.GetMiotyServiceCenter` API (contract in [API_CONTRACT.md](API_CONTRACT.md)) and the `/tenants/:tenantId/mioty/service-center` page. Session ends of authenticated Base Stations are now logged at INFO/WARN with their cause. The demo's uplink loop reconnects after a lost session instead of failing the fixture. Validation: 258 Rust tests on each SQL backend, 108 UI tests, 14/14 real-process checks ([SERVICE_CENTER_E2E_REPORT.json](SERVICE_CENTER_E2E_REPORT.json)), 7/7 Docker smoke checks and a headless-Edge check of the page with no console errors. The earlier `FlushQueue` failure was not reproduced or root-caused; the new session logs are there to capture it.

## Latest UI continuation checkpoint — 12 November 2026

The sections below originally described the earlier backend milestone. The
current uncommitted working tree also includes Claude's multi-protocol UI/API
work and the continuation documented in [UI_IMPLEMENTATION.md](UI_IMPLEMENTATION.md).
That document is the current route, workflow, validation and unsupported-feature
record. Historical statements below about no frontend changes apply only to the
earlier backend milestone.

Profiles now persist protocol identity, inventory APIs accept optional protocol
filters, and the UI provides native endpoint/Base Station management, receive-only
TH920_925 policy, existing per-device Live Events and real inventory monitoring.
The API additions are recorded in [API_CONTRACT.md](API_CONTRACT.md).

Continuation fixes include accessible selectors, subscription cleanup and bounded
event buffers, RF editor isolation between gateways, strict backend enum checks,
and an SQLite writer-lock fix exposed by real concurrent endpoint edits. This
combined implementation was prepared against `02c244f3` and is recorded with its
validation reports in the commit containing this document. Preserve prior work.

Docker Engine 29.9.3 / Compose 5.7.0 are available and `docker compose config
--quiet` passed. Integration validation continues in the existing isolated WSL
environment; no Compose services or deployment were started for that check.
The subsequent user-requested local Docker demo is described in
[LOCAL_DEMO.md](LOCAL_DEMO.md). It runs an isolated disposable fixture, with
continuous authenticated simulated uplinks and localhost-only HTTP/MQTT ports.

Final continuation checks: UI type-check/build passed; 103 UI tests passed;
SQLite and PostgreSQL each passed 256 Rust tests. The rebuilt SQLite binary
passed all 13 real-service checks in [UI_E2E_REPORT.json](UI_E2E_REPORT.json),
including decoded MQTT uplinks, authorized Live Events, concurrent edits and
TH TX refusal. Whole-UI lint still has documented errors; the seven focused
continuation files pass ESLint. No connected browser was available; HTTP assets
were verified, and the manual browser workflow remains in UI_IMPLEMENTATION.md.

Branch: `master`. Development base/current HEAD at handoff authoring:
`02c244f3` (`Add MIOTY gateway session leases, resume, and profile checks.`).
The milestone was prepared as a reviewable diff on that commit; inspect its
containing commit and verify the current state with `git log` and `git status`.
No branches were reset, merged, force-pushed or deployed. `cnis` remains
`df1a9412`; its branding is intact on
that branch. See [BASELINE_AUDIT.md](BASELINE_AUDIT.md) for all fork-only commits
and the verified upstream merge-base.

## Implemented in this milestone

* `chirpstack/src/mioty/rf.rs`: TH920_925 identity/display name, immutable
  920000000..925000000 Hz boundaries, desired occupied-envelope channels,
  exact integer EIRP validation, serialization and explicit TX rejection.
* `chirpstack/src/storage/mioty_rf.rs`: optional persisted gateway policy;
  atomic replacement, pending-send guard, shared lock with downlink reservation,
  migration compatibility/cascade tests. Matching new PostgreSQL/SQLite
  `2026-11-11-000000_mioty_rf_policy` migrations and Diesel schema declarations.
* `chirpstack/src/api/gateway.rs`: authenticated tenant-scoped get/update policy
  methods, readable errors and limited last-reported bidi capability.
* `api/proto/api/gateway.proto`: RF methods/messages. Exact contracts and REST
  deployment requirements: [API_CONTRACT.md](API_CONTRACT.md).
* `api/proto/integration/integration.proto`: typed native mioty metadata in
  existing UplinkEvent/TxAckEvent. Matching Rust proto copies are synchronized.
  New native events no longer project packet counters into LoRaWAN FCnt fields.
  Native queue reservations likewise leave the LoRaWAN FCnt column unset.
* `chirpstack/src/mioty/{uplink,events,server}.rs`: populated native event fields,
  desired-region RX metadata, persisted authenticated BSSCI bidi declaration,
  and both-encoding receive-only network test. Present invalid optional payload
  format values are now rejected instead of silently defaulted.
* `chirpstack/src/mioty/wire.rs`: exact synthetic ping fixtures derived from the
  official framing/operation definitions, clearly distinguished from hardware captures.
* `chirpstack/src/mioty/metrics.rs`: handled/rejected uplink operations and
  policy-blocked reservation counters through existing Prometheus monitoring.
* `chirpstack/src/api/fuota.rs`: repaired an existing test fixture's missing device
  name after it caused the full suite's shared-lock failure cascade. Production
  FUOTA behavior is unchanged.
* `tools/mioty/e2e.py`: extended the real-process gRPC/mTLS/MQTT harness with typed
  event assertions, cross-instance RF configuration and TX refusal, tenant
  isolation and retained-queue checks. All 11 checks passed; see E2E_REPORT.json.

The existing native BSSCI listener, endpoint lifecycle, crypto modes, replay checks,
session leases/resume, durable outbox, codecs and integrations were extended,
not replaced. No frontend source or Gateway OS source was changed.

Verified outcomes: 252 tests passed on each SQL backend, final focused PostgreSQL
mioty rerun 29/29, real-process end-to-end 11/11, supporting protocol/library tests,
both clippy variants, formatting, SQLite binary build and existing frontend
type-check/build. See VALIDATION.md for timing, warnings and exact sequencing.

## Run and validate

See [DEPLOYMENT.md](DEPLOYMENT.md) for server configuration and receive-only API
example, `tools/mioty/README.md` for the network simulator, and
[VALIDATION.md](VALIDATION.md) for exact executed commands and real results.
Tests that use `crate::test::prepare` reset the configured SQL database and flush
the configured Redis database. Only use isolated disposable services.

The validation environment uses WSL Ubuntu 26.04, Rust 1.98.1, PostgreSQL 18.6
on localhost:15432 and isolated Redis on localhost:16379 database 15. Linux build
tools were installed because this WSL environment initially had no C toolchain,
Rust, protobuf headers or DB tooling. Persistent build/log output is outside the
repository at `/home/meaw/chirpstack-validation`. Repository toolchain and
dependency locks are unchanged. Native Windows backend compilation is blocked
by the existing Unix signal dependencies; use Linux/Nix/WSL.

## UI integration

Use the additive GatewayService methods and typed mioty event messages described
in API_CONTRACT. Existing create-device/gateway selectors and dashboards are
preserved. Add RF controls without replacing those flows. Keep experimental TX
disabled, show blockers, and distinguish desired values from verified hardware
capabilities. Last-reported bidi alone is not frequency support. Optional empty
power fields must stay absent. All old LoRaWAN clients continue using their
existing contracts; earlier mioty-preview consumers must move counter reads to
the new `mioty.packetCounter` field. Old persisted events are not rewritten.

## Limitations and continuation backlog

1. **RF TX blocked by external evidence:** no verified Thailand firmware/channel
   plan/endpoint support, driver configuration/readback or regulatory and physical
   interoperability results. [HARDWARE_AND_REGULATORY.md](HARDWARE_AND_REGULATORY.md)
   identifies primary sources and exact uncertainties. The backend policy cannot
   disable autonomous hardware radio responses; configure those radios separately.
2. Add endpoint/profile regional association and capability matching for mixed
   regions. Current policy is per Base Station; select it on every Base Station
   that could serve Thailand endpoints. Existing unconfigured gateways deliberately
   retain their previous native behavior. No API removes a selected safety policy.
3. Implement a vendor-specific capability/configuration adapter only against a
   verified contract; persist measured/reported ranges separately from desired
   policy. Do not send invented BSSCI retuning fields or accept user-editable
   attestations as hardware verification.
4. Extend the native protocol only with verified OTA authentication, PFS,
   outstanding-operation crash recovery/resume and subchannel fixtures. Current
   preattachment and quiescent in-process resume restrictions remain.
5. Verify ALB schema/version/decoder behavior before adding it. Existing JavaScript
   codecs remain the working application decoding path. A separate external
   Service Center adapter is optional future work, not implemented or relabeled
   as native in this milestone. Reuse/license assessment is in ARCHITECTURE.md.
6. Expand malformed-message, nesting/resource, reconnect/queue-overflow and fault
   injection coverage; current tests include existing bounds/timeouts/session
   recovery and synthetic peers, not physical protocol certification. Expand
   observability for TLS connection states and integration delivery failures.
7. Review key encryption-at-rest/key rotation and least-privilege deployment.
   Existing keys remain write-only in normal APIs but are stored in SQL; do not
   describe that as encryption-at-rest or a complete credential lifecycle.
8. Complete physical gateway validation and regulatory review before considering
   production claims. The highest-value working slice here is persisted,
   tenant-controlled Thailand receive-only policy on the existing native backend.

Architecture decisions: [ARCHITECTURE.md](ARCHITECTURE.md). Stale historical
statements in MIOTY.md/HANDOVER_MIOTY.md must not override current source or the
new validation record.
