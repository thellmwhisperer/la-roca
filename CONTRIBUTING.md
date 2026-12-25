# Contributing

The [docs index](docs/README.md) is the operator-facing reading order.
Contributor entry guidance lives in [AGENTS.md](AGENTS.md#contributor-notes);
build, test, release, and architecture notes are in
[project memory](docs/project-memory.md).

## Adjacent features

La Roca is a light binary that queries local SQLite, attaches other databases,
answers by FTS or by vectors with one embedding model, plus plugins. Anything
else is adjacent until proven core.

Rules every brief and review must follow:

- Every brief states what NOT to build and the real data size.
- A reviewer demand must state its cost (bytes, seconds, lines) or it cannot
  block.
- No new subsystem outside the ticket's scope.
- Read-only means SQLite `mode=ro`, never a copy.
- Reuse the OS, SQLite and the standard library before writing an equivalent.

Adjacent features already found are recorded in the
[dragon registry](.slop/dragons/README.md), which owns removal rules and gate
scope. See [Build and test](#build-and-test) for cost-check mechanics.

## Public text

Issues, PR titles and bodies, commit messages, changed filenames, and added diff
lines must omit personal home, temporary and mounted-volume paths, local
hostnames, private LAN addresses, and session UUIDs. Use `~`, `$TMPDIR`, `<workspace>`, `<host>`,
`<lan-ip>`, and rounded counts. The UUID check detects version 4; it exempts
files beneath a `testdata/` directory.
Existing history is outside this gate's scope.

Commit messages must not include `Co-authored-by` trailers. The public author
face is Teseo: Javier Mellado <sol@javiermellado.com>. Cursor, machine-local,
and other harness trailers must not be added.

Use the [bug report](.github/ISSUE_TEMPLATE/bug_report.md) or
[feature request](.github/ISSUE_TEMPLATE/feature_request.md) template when opening
an issue; both include the public-text reminder.

`scripts/public-text.py` owns the shared check. The `public-text` CI job fails
with the offending line; opening or editing an issue flags the pattern without
repeating the value. Before publishing a PR, pipe its final title and body
(including generated evidence) to `python3 scripts/public-text.py --text` and
replace findings until it passes.
Rare legitimate matches belong in `.github/public-text-allow.txt` as exact
matched strings or exact complete lines, never regexes or globs.
Run `python3 scripts/public-text-test.py` for the synthetic acceptance/cost check.

## Build and test

Use rustup: it installs the Rust version pinned in `rust-toolchain.toml`.
Also install rustfmt, Clippy, Git, Make, CMake, a C++17 compiler,
Python 3.9 or newer, OpenSSL, Ruby, and Bun 1.3.5 or npm. On a clean checkout,
`cargo build`, `cargo test`, and `cargo install --path .` work without
`make prepare`, CMake, or a C++ compiler and build core `roca` without the
native `roca-vector` engine. To build or test `roca-vector` (`--features vector`)
or run `make build` / `make check`, run `make prepare` once to fetch locked
crates and the llama.cpp revision in `native/revision`. It never fetches a model.

| Command | What it checks |
|---|---|
| `cargo build` / `cargo install --path .` | Build or install core `roca` on a clean checkout with no prior setup. |
| `make build` | Produce `bin/roca` with its matched companion and `bin/roca-vector`. |
| `make lint` | Check formatting, Clippy, paths, duplication, public claims and removed features. |
| `cargo test --locked --workspace --features vector` | Run unit and isolated process tests, including vector and read-only file checks and the internal `tools/` workspace member. |
| `make check` | Run lint, Cargo, acceptance, the frozen upgrades and public text tests. |
| `make upgrade-gauntlet UPGRADE_HOME=v1.30.0` | Replay one historical installation. |
| `make upgrade-live ROCA_PUBLISHED_BIN=/path/to/previous/roca VERSION=v1.96.5` | Exercise both upgrade clients over local TLS. Choose a version different from the previous release. |
| `make native-test` | Exercise vector setup, timeouts, cancellation, integrity and resident behavior. |
| `make e2e-cover` | Compare instrumented CLI line coverage against `COVER_BASE`. Requires the rustup llvm-tools-preview component. |

To compare native embeddings with the [public vectors](tests/native/golden/public-golden-vectors.json),
set `ROCA_VECTOR_LAB_DATA_DIR` to a disposable data directory containing the
verified model before running `make native-test`. The [test inventory](tests/port/inventory.tsv)
tracks all 1,761 named tests in the 378 Go test files at
[950d911c](https://github.com/thellmwhisperer/la-roca/tree/950d911c).
The four TestMain entry points set up packages and are not test cases.

The Rust test function has the same name as its Go source. Each suite
entry point can exercise multiple examples. The inventory counts named
functions, not individual assertions or feature scenarios. To run one,
use `cargo test --locked --offline TestJourneyAcceptanceSuite`.

Linux runs the ordinary Cargo set, including two Linux-specific probes.
The two live upgrade jobs run the additional Cargo test marked
`upgrade-live` on macOS and Linux, using the previous published executable.
Rows marked `N/A` explain the external prerequisites or retired code path.
After preparation, `python3 -B scripts/test-inventory.py` checks the
compiled test lists, duplicates, disabled cases and source inventory
digest. The checks require neither a Go toolchain nor a Go checkout.

Use `make darwin-arm64`, `make linux-amd64` or `make linux-arm64` on matching
hosts. The Linux x64 release runner also builds the Windows compatibility
package with MinGW and the Rust target `x86_64-pc-windows-gnu`. `make dist`
requires both tools. See [releases](docs/releases.md).

The duplication gate measures Rust and test code separately.
[Archived Go decisions](.slop/history/go/README.md) refer to the previous
tree and grant no exemptions to Rust. Keep incident records under
[dragons](.slop/dragons/README.md) up to date when moving code.

### Historical evidence

These reports record measurements and commands from the Go tree.
Use the Cargo commands above for current changes.

- Ingest and session behavior are covered by [Codex identity](docs/codex-identity-evidence.md) and [session hooks](docs/session-hooks-evidence.md).
- Database compatibility is documented in [schema adoption](docs/schema-adoption-187-aceptacion.md), [federation](docs/e2e-federation.md) and [federation acceptance](docs/e2e-federation-aceptacion.md).
- See [full-text search](docs/d3-fts-evidence.md), [reader costs](docs/d4-reader-evidence.md), [model verification](docs/d6-model-evidence.md), [batching](docs/d7-batch-evidence.md) and [follow-up measurements](docs/d8-d9-evidence.md) for earlier performance work.
