# Upstream review scope

## Proposed behavior

Add experimental native mioty support behind a listener disabled by default.
LoRaWAN and mioty share existing tenants, users, applications, gateway/device
inventory, codecs, queues and integrations. Preserve legacy LoRaWAN defaults
and existing protobuf field/RPC contracts. No external Service Center is needed.

## Review groups

1. API: additive protocol fields, RF/status RPCs, typed events, synchronized
   Rust protos and generated Go clients.
2. Backend: configuration/dependencies, paired SQL migrations, native BSSCI,
   counters/outbox/reservations, ownership, authorization and regression checks.
3. UI: shared inventory forms and protocol selectors, mioty dashboards, RF policy,
   tenant network health and Service Center status, with component tests.
4. Tools/demo: standalone network peer, real-process harness, disposable Docker
   fixture and reproducible compatibility checks.
5. Documentation: supported scope, configuration, protocol contracts, RF semantics
   and portable validation commands.

Run `python tools/mioty/prepare_pr.py` to export these groups under the ignored
`.mioty-pr/review` directory. The exporter uses a temporary Git index, includes
new source files, verifies ordered patch replay against the documented merge-base,
and checks that the real index is unchanged. It creates no commits or branches.
These groups organize review; apply all groups before building. They are not
independently buildable releases. Local handovers, session histories, old test
reports and screenshots remain available locally but are excluded from export.

## Compatibility and RF contract

See [VALIDATION.md](VALIDATION.md) for descriptor and populated migration checks.
LoRaWAN enum defaults remain zero. Omitted inventory protocol filters select all;
explicit zero selects LoRaWAN. Optional power fields distinguish absent from zero.
Added migrations preserve existing LoRaWAN inventory, keys and queue payloads.
Downgrading removes mioty-specific tables/state and must not be used as a native
mioty backup/recovery procedure.

The custom TH920_925 desired policy defaults to receive-only. Transmit-enabled
permits server-requested scheduling, including with unconfigured channels/power.
The policy does not verify radio capabilities, configure firmware, enforce an
airtime scheduler or certify regulatory compliance. A bidirectional declaration
alone does not verify frequency support. Receive-only cannot suppress autonomous
radio responses. No physical gateway/endpoint interoperability is claimed.

## Remaining boundaries

- Maintainer agreement on adding another native protocol has not been obtained.
- The branch contains current upstream `master` (`3f8dad84`), including the SQLite
  `write_transaction!` change (#1065). All mioty read-then-write storage paths use
  `write_transaction!` (BEGIN IMMEDIATE on SQLite). Rebase again if upstream moves.
- With pinned Rust 1.89.0 and the CI environment (`RUST_MIN_STACK=8388608 TZ=UTC`),
  SQLite `cargo test` (279 passed), `cargo fmt --check` and `cargo clippy` pass.
  PostgreSQL on 1.89.0, the Nix shell itself, full UI lint, distribution builds
  and a separately deployed REST gateway runtime remain unverified. Generated Go code compiles locally; this does
  not validate every downstream language package or REST consumer.
- OTA attach/detach authentication, PFS, agnosticity, optional subchannels,
  arbitrary pending-operation crash resume and physical interoperability are
  outside the supported scope.
- This preparation does not open, publish, commit or push a PR.
