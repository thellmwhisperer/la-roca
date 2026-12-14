VERSION ?= $(shell git describe --tags --always --dirty 2>/dev/null || echo dev)
COMMIT ?= $(shell git rev-parse --short HEAD 2>/dev/null || echo none)
DATE ?= $(shell date -u +%Y-%m-%dT%H:%M:%SZ)
export ROCA_BUILD_VERSION := $(VERSION)
export ROCA_BUILD_COMMIT := $(COMMIT)
export ROCA_BUILD_DATE := $(DATE)
export TMPDIR := $(CURDIR)/.scratch/tmp
export ROCA_GGML_NATIVE := OFF
export LLAMA_JOBS ?= 2
.PHONY: build prepare test test-file fmt vet slop check typecheck lint accept dist upgrade-gauntlet vector-plugin native-test windows-amd64 linux-amd64 darwin-arm64 linux-arm64 upgrade-live e2e-cover

build: prepare
	./scripts/dist .scratch/release
	mkdir -p bin
	# The first checksum is the core just built, even if other versions remain.
	cp ".scratch/release/$$(awk 'NR == 1 {print $$2}' .scratch/release/checksums.txt)" bin/roca
	cp target/release/roca-vector bin/roca-vector

prepare:
	mkdir -p $(TMPDIR)
	./scripts/prepare-llama
	cargo fetch --locked

# Exercise the release updater with Cargo's package version. Development
# stamps from git describe deliberately block self-replacement.
test test-file: prepare
	env -u ROCA_BUILD_VERSION cargo test --locked --offline --workspace --features vector

fmt:
	cargo fmt --all --check

typecheck: prepare
	cargo check --locked --workspace --all-targets
	cargo check --locked --workspace --all-targets --features vector

vet: prepare
	cargo clippy --locked --workspace --all-targets
	cargo clippy --locked --workspace --all-targets --features vector
	./scripts/portability-guard.sh

slop:
	./scripts/slopslint.sh check --classify --enforce

lint: fmt vet slop

check: lint test accept
	python3 -B scripts/public-text-test.py

accept: upgrade-gauntlet
	python3 -B tests/acceptance.py bin/roca

upgrade-gauntlet: build
	./scripts/upgrade-gauntlet.sh bin/roca "$(UPGRADE_HOME)"

.PHONY: published-binary e2e-smoke e2e-federation
published-binary:
	@test -n "$(ROCA_PUBLISHED_BIN)" && test -x "$(ROCA_PUBLISHED_BIN)" || { echo "set ROCA_PUBLISHED_BIN to the published binary" >&2; exit 1; }

upgrade-live e2e-smoke: published-binary build
	ROCA_PUBLISHED_BIN="$(ROCA_PUBLISHED_BIN)" ROCA_BIN=bin/roca cargo test --offline --locked --features vector --test release_contract -- --ignored --exact journey::TestPublishedReleaseUpdateInitSmoke

e2e-federation: published-binary
	@test -n "$(ROCA_BIN)" && test -x "$(ROCA_BIN)" || { echo "set ROCA_BIN to an installed candidate" >&2; exit 1; }
	python3 -B tests/upgrade.py "$(ROCA_PUBLISHED_BIN)" "$(ROCA_BIN)"
	ROCA_TEST_FEDERATION_BIN="$(ROCA_BIN)" cargo test --locked --offline --features vector --test release_contract TestE2EFederationJourney

native-test: prepare
	cargo test --locked --features vector --bin roca-vector
	@if test -n "$$ROCA_VECTOR_LAB_DATA_DIR"; then cargo test --locked --features vector --bin roca-vector zero_layers_and_public_equivalence -- --ignored --exact engine::tests::zero_layers_and_public_equivalence; fi

vector-plugin: native-test
	cargo build --locked --features vector --bin roca-vector
	cargo build --locked -p roca-tools --features roca/vector --bin package --bin bundle-vector

darwin-arm64 linux-amd64 linux-arm64: prepare
	./scripts/dist bin "$@"

windows-amd64: prepare
	./scripts/dist bin windows-amd64

dist: prepare
	./scripts/dist bin
	$(MAKE) windows-amd64
	cd bin && shasum -a 256 roca-* > checksums.txt && shasum -a 256 -c checksums.txt

e2e-cover: prepare
	./scripts/cover-diff.sh
