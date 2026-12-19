# Support your agent in four steps

La Roca ships its agent parsers in the same binary. Supporting another agent is
a normal pull request: one real-store measurement, one synthetic fixture folder,
one parser file, and one registry line. There is no external parser loading or
plugin installation.

> **Privacy rule: never copy real conversation data into a fixture.** Reproduce
> the real structure, field names, ordering, and edge cases with entirely
> invented identities and content. Remove tokens, account IDs, local paths,
> repository names, prompts, answers, and other user data. A fixture that is not
> unmistakably synthetic cannot be accepted.

## 0. Measure the real store before writing a fixture

This step is mandatory. On a machine where the agent has real sessions, inspect
its store read-only before inventing any test data. Record all of the following:

- the store and session path layout, including the primary content filename;
- total file count and total bytes, plus counts and sizes for candidate content
  files;
- record-type counts inside the primary candidates;
- which secondary surfaces were checked and whether they add unique records or
  only repeat primary data.

Put those aggregate measurements in the pull request under a **Real-store
measurement** heading, following the
[public-text publication rules](../CONTRIBUTING.md#public-text). Never quote
conversation text, identifiers, account data or literal local paths. A fixture
that cannot be traced from its field names,
nesting and record types back to this measured shape is invalid, even when the
synthetic conformance test passes. If no populated real store is available, the
parser is not ready to contribute: do not substitute documentation, guessed
JSON or an author-invented fixture for measurement.

## 1. Add a synthetic fixture folder

Copy one of the worked examples under
`tests/fixtures/parsers/testdata/conformance/` and give the new folder your
parser's stable name. It contains:

- `fixture.json`, which names the parser, its destination, source file,
  scan metadata, and the normalized records expected from it;
- one source file whose extension is arbitrary because encoding belongs to the
  parser, not to the contribution contract.

Use the smallest honest example that contains one complete record. Include the
agent's real structural markers but only fabricated content. The shared suite
automatically discovers every fixture folder and checks that the registered
parser:

- claims its own fixture, and rejects both a foreign control and every fixture
  another registered parser owns;
- returns the golden normalized sessions, exchanges, tool calls (including
  session-level orphan calls), or memories;
- emits no record outside its declared destination;
- labels every normalized record with the registry's canonical harness;
- has exactly the registry entry named by the fixture.

## 2. Parse and register the source

Start with a failing process test modeled on [the growing rollout](../tests/incremental_rollout.rs).
Create a disposable home, write the fixture to its documented discovery
path and run the built CLI. Compare the normalized session, exchange,
reasoning and tool counts using qualified read-only queries.

Add source discovery in `src/ingest/scan.rs` and dispatch in `src/ingest.rs`.
Keep parsing separate from writes. Use `src/ingest/write.rs` for identity and
persistence and `src/ingest/reconcile.rs` for incremental matching. Preserve
native IDs as strings. Cover foreign input, malformed input, repeated
scans and an appended message. Verify that unrelated sources stay unchanged.

Run `cargo test --locked` and `make check`. Report only synthetic fixture
results in public. Historical parser measurements belong with the private
comparison harness.
