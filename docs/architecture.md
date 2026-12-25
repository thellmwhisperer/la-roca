# Architecture

First-time path: [install and initialize search](lifecycle.md#install).

La Roca is a federating kernel surrounded by domain plugins. The kernel owns no
domain database. Its durable state is configuration and plugin manifests, and
the hub it attaches plugin-owned SQLite files to read-only is an empty in-memory
database.

The migration to that shape is incremental. The current release has
manifest-backed `roca-corpus` and `roca-ops` domains, plus a separate
`roca-cron` journey store that still uses its legacy descriptor. One atomic
`layout.serving` marker selects `legacy-serving` or `cutover`.
Custody preparation and readiness checks follow the
[explicit migration contract](operations.md#explicit-data-split-migration).
DATA-3 refuses cutover unless its reproducible custody reconciliation is exactly
100% green; the detailed count, hash, provenance, and occurrence contract is
owned by the [bundled `roca-corpus` plugin](plugins.md#the-bundled-roca-corpus-plugin).
The retired `shadow-equal` marker requires an explicit serving choice.
Cutover uses compatibility views over persistent plugin indexes and read-only
attachments; it does not open `roca.db`. That file remains
in place as the reversible legacy route until the separate retirement step.

## Runtime map

```text
                         CLI and MCP
                              |
                              v
  +-------------------------------------------------------+
  | kernel                                                |
  | init | manifest engine | read-only gate | FTS search  |
  | config + manifests | in-memory SQLite attachment hub  |
  +---------------------------+---------------------------+
                              |
              +---------------+----------------+
              |                                |
              v                                v
  +---------------------------+    +---------------------------+
  | roca-corpus               |    | roca-ops                  |
  | ingest + perennial archive|    | operational writes/reads  |
  | corpus-owned database     |    | ops-owned database        |
  | corpus retention policy   |    | ops retention policy      |
  +---------------------------+    +---------------------------+

  roca-cron owns a third database for run history and persisted errors.
```

The manifest engine owns discovery, strict schema validation, read-only
attachment, semantic catalog composition, vector registry projection, and the
canonical registry for verbs and executable capabilities. Removing a plugin
removes its databases and surface declarations without requiring edits to the
kernel.

Retention and scale follow the same boundary. Corpus may preserve a perennial
archive, ops may keep a shorter operational window, and cron may prune
successful journeys while retaining failures. No global kernel policy silently
applies one domain's diet to another.

## What lives where

The package builds two independent executables. Only the companion links
the native embedding engine. The core carries a verified copy as an
installation payload. Their wire formats also serve upgrades from an older
running process.

| Responsibility | Source |
|---|---|
| Dispatch, command pages and local configuration | `src/lib.rs`, `src/usage.rs`, `src/runtime.rs` |
| Ingest, identity, and unchanged files | `src/ingest.rs`, `src/ingest/write.rs`, `src/incrementality.rs` |
| Adoption and custody | `src/db/adoption.rs`, `src/db/migration.rs`, `src/db/bundles.rs` |
| Schema and indexing | `src/db/schema/schema.sql`, `src/db/schema/layers.sql`, `src/db/schema/search.sql`, `src/db/schema/vector_changes.sql` |
| SQL, search, writes and health | `src/sql.rs`, `src/search.rs`, `src/memory.rs`, `src/doctor.rs` |
| MCP tools, sessions and serving | `src/mcp.rs`, `src/mcp/tools.json`, `src/mcp/config.rs`, `src/mcp/resident.rs` |
| Vector requests and indexing | `src/vector_client.rs`, `src/bin/roca-vector.rs`, `src/bin/vector/federation.rs` |
| Package verification, playground and lifecycle | `src/packages.rs`, `src/packages/playground.rs`, `src/update.rs`, `src/uninstall.rs` |
| Context and runtime hooks | `src/session.rs`, `src/session/hooks.rs`, `src/session/hooks/zcode.rs`, `src/session/hooks/roca-session.js`, `src/session/hooks/roca-session.ts` |
| Managed skills and ownership | `src/session/skills.rs`, `src/session/skills/artifacts.rs` |
| Internal packaging and test tools (not installed by `cargo install --path .`) | `tools/src/bin/package.rs`, `tools/src/bin/bundle-vector.rs`, `tools/src/bin/model-release.rs`, `tools/src/bin/fixture.rs` |

The skill generator embeds [the session prompt](../src/db/schema/prompt.md),
[the catalog header](../src/ingest/skills/catalog-header.md), [agent instructions](../src/ingest/skills/agents.md),
[operations](../src/ingest/skills/OPERATIONS.md) and [vector guidance](../src/ingest/skills/VECTOR.md).
The [maintenance contracts](operations.md#exact-duplicate-maintenance)
describe custody limits. The [thinking identity contract](ingest.md#per-exchange-provenance)
also applies during corpus adoption.

## Read paths

`roca query` resolves the requested database scope, discovers full-text and
vector surfaces from the validated manifests, selects rare terms from the live
FTS indexes, and fuses full-text and vector candidates by
stable `database.table.id` identity. It invokes no answering model. Missing or
incompatible vector sidecars leave the same federated FTS path running, and
every hit carries its source and per-leg evidence. Snippet resolution uses each
manifest's declared ID and text columns, so every vector-declared table follows
the same path without a hardcoded source-family map.

`roca playground`, `roca explore`, and `roca_sql` dispatch the model-written SQL
path to the [optional playground executable](plugins.md#optional-human-answering).
Discovery validates semantic declarations against each real SQLite
schema, the selected fragments form the NL-to-SQL catalog, and every generated
`SELECT` passes the same read-only gate as explicit SQL. The first inference
sees schema, never result rows; optional interpretation sees only returned
rows. Results declare consulted and omitted databases and carry row provenance.

See [Plugins](plugins.md) for the manifest schema and a complete build-your-own
package.
