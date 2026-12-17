.PHONY: dist release-native release-amd64-v3 release-amd64-v4 release-arm64-cpu

PKG_VERSION := $(shell cargo metadata --no-deps --format-version 1 | jq -r '.packages[0].version')
DATABASE ?= postgres
ifeq ($(DATABASE),postgres)
	VARIANT_FLAGS ?=
else
	VARIANT_FLAGS ?= --variant="$(DATABASE)"
endif

debug-amd64:
	cross build --target x86_64-unknown-linux-musl --no-default-features --features="$(DATABASE)"

release-amd64:
	cross build --target x86_64-unknown-linux-musl --release $(SPEED_OPT) --no-default-features --features="$(DATABASE)"

# CPU-specific builds. They run only on CPUs that have the selected instructions
# (an older CPU stops with "illegal instruction"), so they are not part of `dist`.
#  - release-native: for the machine that builds it (all of its extensions).
#  - release-amd64-v3: x86-64-v3 + AES-NI/PCLMUL (AVX2, FMA, BMI2; Intel Haswell 2013+,
#    AMD Zen 1+, Intel N100). On Alder Lake: AES-CMAC 2x, LoRaWAN uplink MIC+crypto 1.2x.
#  - release-amd64-v4: adds AVX-512 (Intel Xeon Skylake-SP+, AMD Zen 4+). Desktop/laptop
#    Intel 12th gen+ have AVX-512 disabled and stop with SIGILL.
#  - release-arm64-cpu: set AARCH64_CPU, e.g. neoverse-n1 (Graviton2, Ampere Altra),
#    cortex-a76 (Raspberry Pi 5). The baseline arm64 build stays for Raspberry Pi 4.
# release-native sets `-sha`: enabling SHA-NI at compile time together with AVX2 makes the
# sha2 crate ~90x slower (Rust 1.100, sha2 0.11); sha2 still uses SHA-NI via runtime
# detection. The speed-optimised profile (release-perf) gives the largest gain: 2-4x
# over the size-optimised `release` profile on the same paths.
AARCH64_CPU ?= neoverse-n1

release-native:
	RUSTFLAGS="-C target-cpu=native -C target-feature=-sha" cargo build --profile release-perf --no-default-features --features="$(DATABASE)"

release-amd64-v3:
	cross build --target x86_64-unknown-linux-musl --profile release-perf --config 'target.x86_64-unknown-linux-musl.rustflags=["-C","target-cpu=x86-64-v3","-C","target-feature=+aes,+pclmulqdq"]' --no-default-features --features="$(DATABASE)"

release-amd64-v4:
	cross build --target x86_64-unknown-linux-musl --profile release-perf --config 'target.x86_64-unknown-linux-musl.rustflags=["-C","target-cpu=x86-64-v4","-C","target-feature=+aes,+pclmulqdq"]' --no-default-features --features="$(DATABASE)"

release-arm64-cpu:
	cross build --target aarch64-unknown-linux-musl --profile release-perf --config 'target.aarch64-unknown-linux-musl.rustflags=["-C","target-cpu=$(AARCH64_CPU)"]' --no-default-features --features="$(DATABASE)"

# amd64 and arm64 packages are optimised for speed (opt-level 3: 2-4x faster LoRaWAN
# crypto/JSON paths, stripped binary +23%, 48 -> 59 MB); armv7 (mostly gateways with
# little flash) stays size-optimised. The binaries stay in target/<triple>/release.
SPEED_OPT := --config profile.release.opt-level=3

dist:
	# Keep these in this order, as aarch64 is based on Debian Buster (older),
	# the others on Bullseye. For some build scripts we want to build against
	# least recent LIBC.
	cross build --target aarch64-unknown-linux-musl --release $(SPEED_OPT) --no-default-features --features="$(DATABASE)"
	cross build --target x86_64-unknown-linux-musl --release $(SPEED_OPT) --no-default-features --features="$(DATABASE)"
	cross build --target armv7-unknown-linux-musleabihf --release --no-default-features --features="$(DATABASE)"

	cargo deb --target x86_64-unknown-linux-musl --no-build --no-strip $(VARIANT_FLAGS)
	cargo deb --target armv7-unknown-linux-musleabihf --no-build --no-strip $(VARIANT_FLAGS)
	cargo deb --target aarch64-unknown-linux-musl --no-build --no-strip $(VARIANT_FLAGS)

	cargo generate-rpm --target x86_64-unknown-linux-musl --target-dir ../target $(VARIANT_FLAGS)
	cargo generate-rpm --target armv7-unknown-linux-musleabihf --target-dir ../target $(VARIANT_FLAGS)
	cargo generate-rpm --target aarch64-unknown-linux-musl --target-dir ../target $(VARIANT_FLAGS)

	mkdir -p ../dist

	cp ../target/x86_64-unknown-linux-musl/debian/*.deb ../dist
	cp ../target/armv7-unknown-linux-musleabihf/debian/*.deb ../dist
	cp ../target/aarch64-unknown-linux-musl/debian/*.deb ../dist

	cp ../target/x86_64-unknown-linux-musl/generate-rpm/*.rpm ../dist
	cp ../target/armv7-unknown-linux-musleabihf/generate-rpm/*.rpm ../dist
	cp ../target/aarch64-unknown-linux-musl/generate-rpm/*.rpm ../dist

	tar -czvf ../dist/chirpstack_$(PKG_VERSION)_$(DATABASE)_amd64.tar.gz -C ../target/x86_64-unknown-linux-musl/release chirpstack
	tar -czvf ../dist/chirpstack_$(PKG_VERSION)_$(DATABASE)_armv7hf.tar.gz -C ../target/armv7-unknown-linux-musleabihf/release chirpstack
	tar -czvf ../dist/chirpstack_$(PKG_VERSION)_$(DATABASE)_arm64.tar.gz -C ../target/aarch64-unknown-linux-musl/release chirpstack

test:
	cargo fmt --check
	cargo clippy --no-deps --no-default-features --features="$(DATABASE)"
	RUST_MIN_STACK=8388608 TZ=UTC cargo test --no-default-features --features="$(DATABASE)"

test-all:
	cargo fmt --check
	cargo clippy --no-deps --no-default-features --features="$(DATABASE)"
	RUST_MIN_STACK=8388608 TZ=UTC cargo test --no-default-features --features="$(DATABASE),test-all-integrations"

migration-generate:
ifeq ($(NAME),)
	@echo "You must provide a NAME parameter, e.g. make migration-generate NAME=test-migration"
else
	diesel --config-file diesel_$(DATABASE).toml migration --migration-dir migrations_$(DATABASE) generate $(NAME)
endif

migration-run: chirpstack_test.sqlite
ifeq ($(DATABASE),postgres)
	diesel --config-file diesel_postgres.toml migration --migration-dir migrations_postgres run
endif
ifeq ($(DATABASE),sqlite)
	DATABASE_URL="chirpstack_test.sqlite" diesel --config-file diesel_sqlite.toml migration --migration-dir migrations_sqlite run
	sed -i 's/Timestamp/TimestamptzSqlite/g' src/storage/schema_sqlite.rs
endif

migration-revert: chirpstack_test.sqlite
ifeq ($(DATABASE),postgres)
	diesel --config-file diesel_postgres.toml migration --migration-dir migrations_postgres revert
endif
ifeq ($(DATABASE),sqlite)
	DATABASE_URL="chirpstack_test.sqlite" diesel --config-file diesel_sqlite.toml migration --migration-dir migrations_sqlite revert
	sed -i 's/Timestamp/TimestamptzSqlite/g' src/storage/schema_sqlite.rs
endif

chirpstack_test.sqlite:
	DATABASE_URL=chirpstack_test.sqlite diesel --config-file diesel_sqlite.toml setup --migration-dir migrations_sqlite
