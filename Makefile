# La Roca: static core binaries carrying matched vector payloads for every
# platform.
# The release channel publishes the artefacts; `make dist` reproduces them
# locally, while the individual targets support development and verification.

VERSION ?= $(shell git describe --tags --always --dirty 2>/dev/null || echo dev)
COMMIT  ?= $(shell git rev-parse --short HEAD 2>/dev/null || echo none)
DATE    ?= $(shell date -u +%Y-%m-%dT%H:%M:%SZ)
BIN     ?= bin/roca

LDFLAGS := -s -w \
	-X main.version=$(VERSION) \
	-X main.commit=$(COMMIT) \
	-X main.date=$(DATE)

# The core stays CGO_ENABLED=0. The vector payload links the local embedding
# engine on macOS and Linux; Windows keeps the previous path until its own
# native lane exists.
GO_BUILD := CGO_ENABLED=0 go build -trimpath -ldflags "$(LDFLAGS)"
ifneq ($(GOCOVERDIR),)
GO_BUILD += -cover -coverpkg=./...
endif
VECTOR_BUILD := $(MAKE) -C plugins/vector build VERSION=$(VERSION) COMMIT=$(COMMIT) DATE=$(DATE)
VECTOR_TMP := $(abspath .tmp)
VECTOR_BUNDLE := go run ./cmd/bundle-vector
HOST_OS ?= $(shell go env GOOS)
HOST_ARCH ?= $(shell go env GOARCH)

DIST_TARGETS := windows-amd64
ifeq ($(HOST_OS)-$(HOST_ARCH),darwin-arm64)
DIST_TARGETS += darwin-arm64
endif
ifeq ($(HOST_OS)-$(HOST_ARCH),linux-amd64)
DIST_TARGETS += linux-amd64
endif
ifeq ($(HOST_OS)-$(HOST_ARCH),linux-arm64)
DIST_TARGETS += linux-arm64
endif

.PHONY: build
build: ## Build the binary for this machine
	$(VECTOR_BUILD) BIN=$(VECTOR_TMP)/roca-vector-native
	$(GO_BUILD) -o $(BIN) ./cmd/roca
	$(VECTOR_BUNDLE) --binary $(BIN) --payload $(VECTOR_TMP)/roca-vector-native

.PHONY: darwin-arm64 linux-arm64 linux-amd64 windows-amd64
darwin-arm64: ## Build the macOS ARM64 artefact
	$(MAKE) -C plugins/vector darwin-arm64 VERSION=$(VERSION) COMMIT=$(COMMIT) DATE=$(DATE)
	GOOS=darwin GOARCH=arm64 $(GO_BUILD) -o bin/roca-$(VERSION)-darwin-arm64 ./cmd/roca
	$(VECTOR_BUNDLE) --binary bin/roca-$(VERSION)-darwin-arm64 --payload $(VECTOR_TMP)/roca-vector-darwin-arm64

linux-arm64:
	$(MAKE) -C plugins/vector linux-arm64 VERSION=$(VERSION) COMMIT=$(COMMIT) DATE=$(DATE)
	GOOS=linux GOARCH=arm64 $(GO_BUILD) -o bin/roca-$(VERSION)-linux-arm64 ./cmd/roca
	$(VECTOR_BUNDLE) --binary bin/roca-$(VERSION)-linux-arm64 --payload $(VECTOR_TMP)/roca-vector-linux-arm64

linux-amd64:
	$(MAKE) -C plugins/vector linux-amd64 VERSION=$(VERSION) COMMIT=$(COMMIT) DATE=$(DATE)
	GOOS=linux GOARCH=amd64 $(GO_BUILD) -o bin/roca-$(VERSION)-linux-x64 ./cmd/roca
	$(VECTOR_BUNDLE) --binary bin/roca-$(VERSION)-linux-x64 --payload $(VECTOR_TMP)/roca-vector-linux-x64

# The one artefact whose name is a different shape, because Windows will not run
# a file without the extension. `release.ArtefactName` says the same thing in Go
# and a test reads this file to prove the two agree.
windows-amd64:
	$(MAKE) -C plugins/vector windows-amd64 VERSION=$(VERSION) COMMIT=$(COMMIT) DATE=$(DATE)
	GOOS=windows GOARCH=amd64 $(GO_BUILD) -o bin/roca-$(VERSION)-windows-x64.exe ./cmd/roca
	$(VECTOR_BUNDLE) --binary bin/roca-$(VERSION)-windows-x64.exe --payload $(VECTOR_TMP)/roca-vector-windows-x64.exe

.PHONY: vector-dist
vector-dist:
	$(MAKE) -C plugins/vector dist VERSION=$(VERSION)

.PHONY: dist
dist: $(DIST_TARGETS) vector-dist ## Build native vector payloads plus the Windows compatibility payload

.PHONY: test
test: ## Unit and contract tests
	go test -timeout 30m ./...

.PHONY: codex-identity-test
codex-identity-test: build ## Paired Codex session identity regression on a declared lab
	@test -n "$(ROCA_CODEX_PUBLISHED_BIN)" || (echo 'Set ROCA_CODEX_PUBLISHED_BIN to the v1.84.8 executable'; exit 1)
	ROCA_BIN=$(abspath $(BIN)) go test -tags=acceptance ./test/acceptance -run '^TestCodexIdentityPublished$$' -v -count=1

.PHONY: accept accept-index split-oracle e2e-smoke e2e-federation e2e
ROCA_E2E_VECTOR_MODEL ?= $(HOME)/.roca/models/nomic-embed-text-v2-moe/a5db3381f2e514d3490a3a31fe70eb1a65e95016c85c6c2c23223b810806594f.gguf
# Pin the suite to the artefact this recipe's `build` just wrote. An inherited
# ROCA_BIN, including a stub, cannot select a different binary.
accept: build accept-index ## The godog acceptance suites against the real binary
	ROCA_BIN=$(BIN) ROCA_PLAYGROUND_INTEGRATION= ROCA_PLAYGROUND_FEATURES= ROCA_PUBLISHED_BIN= ROCA_AUDIT_PUBLISHED_BIN= go test -tags=acceptance ./test/acceptance -count=1 -timeout 45m

.PHONY: e2e-cover
e2e-cover: ## Require end-to-end execution of every changed Go line inside coverage blocks
	@set -eu; \
		mkdir -p .tmp; \
		GOCOVERDIR="$$(mktemp -d "$(CURDIR)/.tmp/e2e-cover.XXXXXX")"; \
		export GOCOVERDIR; \
		printf 'e2e-cover: GOCOVERDIR=%s\n' "$$GOCOVERDIR"; \
		$(MAKE) accept; \
		./scripts/cover-diff.sh

e2e-smoke: build ## Real binary in a disposable home: init, ingest, query, plugin install and update
	@test -x "$(ROCA_PUBLISHED_BIN)" || { echo "set ROCA_PUBLISHED_BIN to an installed published release" >&2; exit 1; }
	ROCA_BIN=$(BIN) ROCA_PLAYGROUND_INTEGRATION= ROCA_PLAYGROUND_FEATURES= ROCA_PUBLISHED_BIN="$(ROCA_PUBLISHED_BIN)" go test -tags=acceptance ./test/acceptance -run '^(TestPublishedReleaseUpdateInitSmoke|TestRealBinaryDisposableHomeSmoke)$$' -count=1

e2e-federation: ## Installed candidate against the frozen synthetic federation Gherkin feature
	@test -x "$(ROCA_PUBLISHED_BIN)" || { echo "set ROCA_PUBLISHED_BIN to an installed published release" >&2; exit 1; }
	@test -f "$(ROCA_E2E_VECTOR_MODEL)" || { echo "set ROCA_E2E_VECTOR_MODEL to the pinned embedding model" >&2; exit 1; }
	@test -x "$(ROCA_BIN)" || { echo "set ROCA_BIN to an installed candidate executable" >&2; exit 1; }
	ROCA_BIN="$(abspath $(ROCA_BIN))" ROCA_PLAYGROUND_INTEGRATION= ROCA_PLAYGROUND_FEATURES= ROCA_PUBLISHED_BIN="$(ROCA_PUBLISHED_BIN)" ROCA_E2E_VECTOR_MODEL="$(ROCA_E2E_VECTOR_MODEL)" go test -tags=acceptance,e2e_federation ./test/acceptance -run '^TestE2EFederationJourney$$' -count=1 -v

# The release-train round: one command that must pass at the pinned candidate
# SHA before the release merge. docs/release-train.md owns the cadence.
e2e: e2e-smoke e2e-federation ## The release-train e2e round over the real binary

split-oracle: build ## Record and replay the DATA SPLIT compatibility goldens
	ROCA_BIN=$(BIN) ROCA_PLAYGROUND_INTEGRATION= ROCA_PLAYGROUND_FEATURES= ROCA_PUBLISHED_BIN= go test -tags=acceptance ./test/acceptance -run '^TestDataSplitCompatibilityOracle$$' -count=1

accept-index: ## List and verify the per-domain acceptance scenarios
	@files="$$(find features -name '*.feature' -type f | sort)"; \
		test -n "$$files" || { echo "no per-domain acceptance features found"; exit 1; }; \
		unexpected="$$(printf '%s\n' "$$files" | grep -Ev '^features/(store|ingest|provider|distribution)/[^/]+\.feature$$' || true)"; \
		test -z "$$unexpected" || { echo "features must live directly under store, ingest, provider or distribution:"; echo "$$unexpected"; exit 1; }; \
		for file in $$files; do \
			grep -HnE '^[[:space:]]*Scenario( Outline)?:' "$$file" || exit 1; \
		done

.PHONY: check
check: build fmt vet test e2e-cover slop ## What CI requires before merging

# UPGRADE_HOME selects a single frozen version; empty runs every one of them,
# which is what a contributor wants locally and what CI splits across runners.
.PHONY: upgrade-gauntlet
upgrade-gauntlet: build ## Upgrade frozen old-version homes through the current binary
	./scripts/upgrade-gauntlet.sh $(BIN) $(UPGRADE_HOME)

# The slop gate blocks duplication and orphan regressions, verifies every
# catalogued public surface still has a live acceptance claim, and fails when a
# removed adjacent-feature dragon's forbid reappears. `--enforce` fails both
# ways on a ceiling: over is a regression, under is an uncommitted
# improvement. The ratchets in .slop/ceilings.yml are monotonic.
.PHONY: slop
slop: ## Duplication, orphan, public-surface and adjacent-feature gates
	./scripts/slopslint.sh check --classify --enforce
	./scripts/check-dragons.sh

.PHONY: fmt
fmt:
	@test -z "$$(gofmt -l cmd internal data pkg test)" || \
		(echo "gofmt pending in:"; gofmt -l cmd internal data pkg test; exit 1)

.PHONY: vet
vet:
	go vet -tags acceptance ./...

# ATM's checks: each command line in .atm.yaml runs one of these targets.
.PHONY: typecheck lint test-file
typecheck:
	go vet ./...
	go vet -tags=acceptance,migrate_100k ./test/acceptance/

lint: fmt slop

test-file:
	CGO_ENABLED=0 go -C $(DIR) test -count=1 .

.PHONY: clean
clean:
	rm -rf bin

.PHONY: help
help:
	@grep -E '^[a-z-]+:.*?## .*$$' $(MAKEFILE_LIST) | \
		awk 'BEGIN {FS = ":.*?## "}; {printf "  %-16s %s\n", $$1, $$2}'

# Core's optional-plugin contracts use local fake executables and no native build.
.PHONY: playground-test
playground-test: ## Test local playground argv, absence, audit and custody contracts
	go test ./internal/distribution/cli -run '^Test(Playground|OpenForPlugin)' -count=1

.PHONY: audit-test
audit-test: build ## Observe audit writes, optionally comparing an explicit published binary
	ROCA_BIN="$(CURDIR)/$(BIN)" ROCA_AUDIT_PUBLISHED_BIN="$(ROCA_AUDIT_PUBLISHED_BIN)" go test -tags acceptance ./test/acceptance -run '^TestCostAuditDestination$$' -count=1 -v

# Optional extraction evidence uses an explicitly supplied published binary.
# Human answering scenarios belong to the plugin repo.
ROCA_PUBLISHED_BIN ?=
.PHONY: playground-evidence
playground-evidence: build ## Compare extraction against an explicit v1.82.6 binary
	@test -x "$(ROCA_PUBLISHED_BIN)" || { echo "set ROCA_PUBLISHED_BIN to the published v1.82.6 binary" >&2; exit 1; }
	ROCA_BIN=$(BIN) ROCA_PUBLISHED_BIN="$(ROCA_PUBLISHED_BIN)" go test -tags acceptance ./test/acceptance -run '^TestCostPlayground$$' -count=1 -v

.PHONY: playground-integration
playground-integration: build
	ROCA_BIN=$(BIN) ROCA_PLAYGROUND_INTEGRATION=1 go test -tags acceptance ./test/acceptance -run '^TestPlaygroundPinnedReleaseIntegration$$' -count=1 -v

.PHONY: migrate-test
migrate-test: build ## Measure D2 against published and branch binaries on one lab
	@test -x "$(ROCA_PUBLISHED_BIN)" || { echo "set ROCA_PUBLISHED_BIN to a published binary" >&2; exit 1; }
	ROCA_BIN="$(CURDIR)/$(BIN)" ROCA_PUBLISHED_BIN="$(ROCA_PUBLISHED_BIN)" go test -tags acceptance ./test/acceptance -run '^TestCostMigrate$$' -count=1 -v

# D3's paired baseline is opt-in; the branch cost runs in ordinary acceptance.
ROCA_FTS_PUBLISHED_BIN ?=
.PHONY: vector-reader-test
vector-reader-test: ## Measure D4 on a synthetic lab; requires explicit v1.84.1 binary
	CGO_ENABLED=0 go -C plugins/vector test ./internal/vector -run '^TestCostCoreReader$$' -count=1 -v

.PHONY: fts-test
fts-test: build ## Measure qualified FTS on a synthetic lab, optionally against v1.84.0
	ROCA_BIN="$(CURDIR)/$(BIN)" ROCA_FTS_PUBLISHED_BIN="$(ROCA_FTS_PUBLISHED_BIN)" go test -tags acceptance ./test/acceptance -run '^TestCostQualifiedFTSCLI$$' -count=1 -v

# D1's historical kill is deliberately absent from the ordinary Go suite.
ROCA_SNAPSHOT_PUBLISHED_BIN ?=
.PHONY: snapshot-evidence
snapshot-evidence: ## Compare D1 killed readers using an explicit v1.82.3 binary
	@test -x "$(ROCA_SNAPSHOT_PUBLISHED_BIN)" || { echo "set ROCA_SNAPSHOT_PUBLISHED_BIN to an absolute pinned v1.82.3 executable" >&2; exit 1; }
	@mkdir -p .tmp/snapshot-evidence
	@ROCA_SNAPSHOT_PUBLISHED_BIN="$(ROCA_SNAPSHOT_PUBLISHED_BIN)" go test -tags snapshot_evidence ./internal/distribution/cli -run '^TestPublishedBinaryKillLeavesReadOnlySnapshotOrphans$$' -count=1 -v > .tmp/snapshot-evidence/published.txt 2>&1 || { cat .tmp/snapshot-evidence/published.txt; exit 1; }
	@go test ./internal/store -run '^TestOpenReadOnlyKillLeavesNoDirectory$$' -count=1 -v > .tmp/snapshot-evidence/branch.txt 2>&1 || { cat .tmp/snapshot-evidence/branch.txt; exit 1; }
	@cat .tmp/snapshot-evidence/published.txt .tmp/snapshot-evidence/branch.txt

# D6 native evidence runs only on an explicit lab model and published controls.
.PHONY: model-verification-test
model-verification-test:
	@test -n "$(ROCA_D6_MODEL)" -a -n "$(ROCA_D6_PUBLISHED_CORE)" -a -n "$(ROCA_D6_PUBLISHED_VECTOR)"
	go build -o .tmp/d6-core ./cmd/roca
	$(MAKE) -C plugins/vector build-native BIN=../../.tmp/d6-vector
	python3 testdata/d6-model/compare.py --branch-core .tmp/d6-core --branch-vector .tmp/d6-vector \
		--published-core "$(ROCA_D6_PUBLISHED_CORE)" --published-vector "$(ROCA_D6_PUBLISHED_VECTOR)" \
		--model "$(ROCA_D6_MODEL)" --lab ".tmp/d6-compare-$$$$"
