# Reproducible mioty validation

Use an isolated development environment. Backend tests reset the configured SQL
database and Redis database. Never point them at an existing deployment.

## API compatibility

Requires Python with `protobuf`, Git and `protoc`, plus a fetched upstream ref:

```sh
python tools/mioty/check_api_compat.py --base upstream/master
```

The check compiles upstream and current descriptor sets, preserves existing
field numbers/types/names/presence/oneofs, enum values and RPC signatures, checks
reserved field reuse, and compares canonical protos with the Rust copies.
Wire checks cover legacy LoRaWAN inventory defaults, explicit-zero versus absent
protocol filters, and optional RF power presence. It does not run an external
REST transcoder or prove every third-party consumer's source compatibility.

## Populated-database upgrade and rollback

SQLite needs Python's standard library and Git:

```sh
python tools/mioty/check_migrations.py --backend sqlite --base upstream/master
```

PostgreSQL additionally needs `psql`, `createdb`, `dropdb` and permission to create
databases on an isolated test server. Set connection parameters explicitly:

```sh
python tools/mioty/check_migrations.py --backend both --base upstream/master \
  --pg-host 127.0.0.1 --pg-port 15432 --pg-user TEST_USER
```

The harness creates and drops a UUID-named database. It applies every upstream
migration, seeds legacy tenant/application/profile/gateway/device/key/queue rows,
applies the five added migrations, verifies LoRaWAN defaults and enum constraints,
checks an existing uplink outbox row through its delivery migration, rolls back
the extension and reapplies it. Legacy rows and original columns must survive.
Rollback deliberately removes native mioty tables/data; it is not a recovery
procedure for a running mioty deployment. Foreign-key constraints stay enabled.

## Backend and frontend checks

Follow the repository's Nix/Makefile workflow for CI. These focused commands use
an explicitly selected toolchain and dedicated test services:

```sh
export TEST_POSTGRESQL_DSN=postgresql://TEST_USER@127.0.0.1:15432/TEST_DATABASE
export TEST_REDIS_URL=redis://127.0.0.1:16379/15
export RUST_MIN_STACK=8388608 TZ=UTC
cargo test -p chirpstack --locked --no-default-features --features sqlite mioty -- --test-threads=1
cargo test -p chirpstack --locked --no-default-features --features postgres mioty -- --test-threads=1
cargo test -p chirpstack --locked --no-default-features --features sqlite test_device_profile_protocol
cargo test -p chirpstack --locked --no-default-features --features postgres test_device_profile_protocol
cargo fmt --all -- --check
cd api/go && go test ./...
```

In `ui/`, run `pnpm type-check`, `pnpm test` and `pnpm build`. Generate API clients
first with the language Makefiles under `api/`. Rust protos must match canonical
protos; grpc-web outputs are generated/ignored. Run real-process integration
checks using `tools/mioty/e2e.py --chirpstack PATH_TO_SQLITE_BINARY` in a Python
environment containing the simulator requirements. All fixtures use network
peers, SQLite, Redis and Mosquitto; no RF is transmitted.

## Recorded review preparation checks (12 November 2026)

- API descriptors preserved 448 messages, 1,536 fields, 43 enums and 157 RPCs
  from upstream `62b1eb9975ee390798d93c5b51e96bac2272ac56`; six wire checks and
  18 canonical/Rust proto comparisons passed.
  Negative controls rejected six deliberate breaks: field type, field number,
  optional presence, RPC signature, RPC options/HTTP mapping and enum value removal.
- SQLite (14 upstream migrations) and PostgreSQL (31 upstream migrations) each
  passed populated upgrade, five new migrations, rollback and reapply.
- Focused native mioty tests: 44 passed per SQL backend. Profile protocol API:
  one passed per backend. The earlier same-day full suite passed 270 per backend.
- Regenerated Go and grpc-web clients for the five changed canonical protos;
  unchanged Go outputs were preserved to avoid compiler/header/comment churn.
  Go generation used protoc 7.35.1, protoc-gen-go 1.36.11 and
  protoc-gen-go-grpc 1.6.2. grpc-web used grpc-tools 1.13.1 (protoc 3.19.1) and
  protoc-gen-grpc-web 1.5.0 with the existing Makefile output options.
  `go test ./...` compiled every Go API package using Go 1.27.1; those packages
  have no unit tests. Other downstream language packages were not built.
- UI type-check, production build and all 110 component tests passed after
  regeneration, including saving transmit-enabled policy through confirmation.
  The existing production bundle-size warning remains.
- Rebuilt the embedded UI binary and disposable Docker image. The container
  became healthy; all eight smoke checks passed and host HTTP returned 200,
  including shared LoRaWAN/mioty inventory and decoded MQTT counters 10 and 11.
- Validation used Rust 1.98.1. The pinned Rust 1.89.0/Nix CI workflow has not been
  verified by these checks. Full UI lint and physical interoperability remain
  separate work. See PR_REVIEW.md for remaining integration boundaries.

## PostgreSQL 19 default (23 November 2026)

`docker-compose.yml` now uses `postgres:19-alpine` (PostgreSQL 19 GA:
19 November 2026). After merging upstream `3f8dad84`, the complete backend
suite was run against PostgreSQL 19.0 (`postgres:19-alpine` with the repository
`initdb` scripts) and the isolated WSL Redis:

```sh
cargo +1.98.1 test -p chirpstack --locked --no-default-features --features postgres -- --test-threads=1
```

Result: 278 passed, 0 failed. Existing PostgreSQL 18 data directories are not
readable by 19; upgrade them with `pg_upgrade` or dump/restore before switching.
On Windows checkouts the `initdb` shell scripts must keep LF line endings
(enforced by `.gitattributes`), otherwise the container fails with
`/bin/bash^M: bad interpreter`.
