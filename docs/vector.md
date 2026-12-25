# Local vector search

Vector retrieval is opt-in and off by default. The release core carries its
matching `roca-vector` companion; the installation step extracts the companion
next to `roca`, and the switch enables semantic answering. It does not require
`features.plugins`. Windows remains an indexing seat through its compatibility
payload: the matching artefacts are `roca-<version>-windows-x64.exe` (core, carrying
`roca-vector.exe`) and
`roca-vector-vX.Y.Z-windows-x64.tar.gz` (standalone archive in the same
release).

## The one-command path

There is one command and one question. `roca init` stops at working full-text
search, and then, in that same run, asks whether to read the history for
meaning as well, saying plainly that word search already answers, that it
answers partially, and that a yes downloads what it needs.

A yes does everything the sections below describe by hand: it gets the local
embedding runtime going if this machine allows it, fetches the model if it is
missing, turns `features.vector` on in the configuration `roca doctor` names,
and starts the background pass. Word search keeps answering the whole time. If
the machine cannot embed, init reports that and prints one next step instead of
failing, and leaves `features.vector` off so nothing promises an index that is
not being built.

The question is asked only where an answer means something: a terminal with a
person reading it, a word search that has just hit, and a machine that is not
already indexing. A non-interactive run, a run with `--db-path`, and CI are
never asked; they stop at working full-text search, download nothing, and do
not rewrite an existing configuration. On those machines the pass starts at the
plugin instead, with `roca vector install`. There is no `--vectors` flag: a run
nobody answered has not consented to a download.

`roca vector status` reports one row per database declared in
`vector-registry.json`: plugin, database, declared tables, embedded chunks,
candidate chunks, sidecar size, last write, state, lock status, and a
`compact_recommended` flag. Embedded counts report live indexed chunks;
candidate counts for a complete source are stored by a completed unrestricted
indexing pass under the declared chunking policy. For an `outdated` source,
`candidate_chunks` counts rows with an ID above the sidecar's indexed high-water
ID, using a primary-key range count without reading source text. If the sidecar
has no usable high-water ID or the count fails or runs out of time, the row
shows `candidate_chunks: "not counted"` in the terminal output. In JSON,
`candidate_chunks` remains `null` and `candidates` is `"not counted"`. Sidecar
size and last write include its SQLite WAL and shared-memory files when present.

Lock status (`index_lock` in JSON) is `held` when another process holds the
flock, `unheld` when the file exists but is free, or `absent`. A lock that
cannot be inspected is `error`. Ingest and compact reuse the existing flock
file; they do not delete a free lock. On Unix, a newly created index lock takes the UID of its state
directory through the open file descriptor; an existing lock is opened without
being re-owned. An ownership error is separate from lock status and is repaired
with the exact command from
[State ownership diagnosis](operations.md#state-ownership-diagnosis), not by
deleting the lock. The compaction flag recommends reclaiming sparse embedding
pages based on page and live chunk counts, not file size alone. A false flag
does not prove there is no reclaimable space, including when page counts are
unavailable. JSON also includes `embedding_pages` when readable. See
[Disk and maintenance](#disk-and-maintenance) for sizing and reclamation.

`roca doctor` includes sidecar diagnostics and the same remedies when the
installed companion returns database rows within its bounded status call;
otherwise it omits this section. `roca doctor --json` exposes these under
`vector`. For the separate `roca doctor --report` snapshot, see
[Support report](operations.md#support-report).

The states are `building`, `complete`, `empty`, `outdated`, `invalid`, and `unknown`.
`complete` requires a sealed source fingerprint, the current declaration,
and a matching current source-file marker. A missing or unreadable marker
means `unknown`; the next real indexing pass refreshes the seal. Status does
not hash source files or read source text. For ops, it also checks chunk
identifiers against `memories.legacy_id`; detected stale identifiers make an
otherwise `building`, `complete`, or `outdated` sidecar `invalid`.
A changed declaration or stored marker is `outdated`. A missing sidecar,
or a readable unsealed sidecar with exactly zero chunks, is `empty`.
An unsealed sidecar is `building` only while the live worker identifies that
database. Missing or unreadable evidence is `unknown`.

After ops memory IDs are compacted, the adjacent sidecar remaps chunk and
source identifiers and locators through `legacy_id`, preserving embeddings.
For a home compacted before this repair was available, run
`roca vector ingest --delta`: it repairs those identifiers before checking
whether the source is unchanged. If both old and current chunk identifiers
exist, the normal delta sweep removes the obsolete chunks. Unchanged text
does not require re-embedding; a completed repair restores `complete` once
the source generation and declaration match.

One worker line says whether a pass is running, its pid, backend (`cpu` or
`metal`), and current database. Backend and database are unknown unless they
can be attributed to that live worker. Its claim is run-scoped and bound to the
process-start identity, so PID reuse cannot revive activity from an earlier
run; a scheduled current database follows the
[batch lifecycle](#index-declared-databases).
Status never uses historical telemetry, waits for the model, or waits
indefinitely for count work. Default output is bounded AXI; `--json` is the
complete envelope; `help[]` names the next command. Registry or command errors
return a non-zero exit status; inspection failures for an individual database
remain in the successful envelope, using the field-specific states described
above.

The help recommends `roca vector install` only when a database is missing or
has zero embedded chunks without being `complete`; a finished pass over tables
with nothing to embed is `complete` at zero chunks and needs no install. An unheld index lock is the reusable flock file and
needs no operator action; a held lock names the sidecar still being written.
An inspection error is reported as `error`, not as a leftover lock. An existing
partial index is not treated as absent work.

```sh
roca vector status
```

A pass that stopped partway leaves the rows it already wrote queryable; those
rows answer, and full text answers for the rest.

The rest of this document is the contract underneath, for operators who want
each step separately or who are on a machine the one command cannot serve.

## Windows install

[Install](lifecycle.md#install) owns the recommended Windows path and its
detection limitation. The native `.exe` procedure below is a manual, untested
fallback.

1. Download `roca-<version>-windows-x64.exe` from the release, put it in a
   permanent directory as `roca.exe`, and add that directory to the user
   `PATH`. This stable name is what the shipped skills and the commands below
   assume.
2. Open a new PowerShell window and have the core extract its carried companion
   into that same directory:

   ```powershell
   $RocaDir = Split-Path (Get-Command roca.exe).Source
   $env:ROCA_PREFIX = $RocaDir
   roca.exe _install-bundled-plugins
   Get-Command roca-vector.exe
   ```

The final command must resolve `roca-vector.exe` from `$RocaDir`.

No-rename PATH alternative: replace `<version>` below with the downloaded
release version and extract through that filename:

```powershell
$RocaDir = Split-Path (Get-Command roca-<version>-windows-x64.exe).Source
$env:ROCA_PREFIX = $RocaDir
roca-<version>-windows-x64.exe _install-bundled-plugins
```

The docs and shipped skills assume the stable `roca` / `roca.exe` name. A user
who keeps the versioned filename must substitute it for bare `roca` in every
later docs or skill command.

Turn it on in the configuration `roca doctor` names
(`~/.roca/config.toml`, or `%USERPROFILE%\.roca\config.toml` on Windows,
or `config.toml` next to a `--db-path` database):

```toml
[features]
vector = true
```

That exposes the semantic answering verbs and lists `vector` in `roca plugins`.
When the switch is absent or false, answering stays unavailable, but `roca
vector install` and `roca vector status` remain reachable whenever the
companion is installed so an operator can start, resume, or inspect the pass.
On Windows, keep `roca-vector.exe` beside `roca.exe` in the directory on `PATH`.

## The one download

On macOS and Linux, semantic search downloads one embedding model (~1 GB) into
the selected Roca data directory. That is the only extra download. There is no
second runtime and no extra command after you consent. See the
[MCP lifecycle](mcp.md#1-roca-mcp-serve-the-mcp-over-stdio) for model sharing
and process lifetime. The download is size- and checksum-verified before it
becomes active, then reused by later
indexing and queries. The pinned bytes are served from La Roca's `models-v1`
GitHub release, whose release lane verifies the upstream source before
publication.

The [model verification contract](d6-model-evidence.md#d6-model-verification)
defines when later opens can reuse verification, what invalidates it, and how
read-only opens and filesystems without receipt support behave.

The [init flow](lifecycle.md#initialize) owns first-run consent and ordering. If
semantic search is enabled there, no separate vector command is needed.
`roca vector install` performs the same download and build only when you turn it
on later.

macOS and Linux run the embedding engine inside the vector companion. On
macOS, live queries use hardware acceleration when available and fall back to
CPU if it cannot start. Indexing picks its backend by occasion: a full install
and `roca vector ingest --delta --reembed` are bulk builds and take the
accelerator by default, while an ordinary delta pass stays on CPU so it cannot
contend with live search. A background worker started by a query that finds the
model missing also counts as a bulk build and therefore accelerates by default.

Both `install` and `ingest` accept a tri-state `--accelerate` lever. Omitting it
keeps the occasion's default; `--accelerate` requests the accelerator, and
`--accelerate=false` forces CPU. `ROCA_VECTOR_WRITER_GPU=1` or `0` supplies the
same choice through the environment, including to a spawned worker, and an
explicit flag wins over the variable. Set `ROCA_VECTOR_WRITER_GPU=0` if a
query-triggered background build should remain on CPU.

Engine telemetry records the selected backend and decision in
`fallback_reason`: `operator requested accelerator`, `operator requested cpu`,
`bulk build default`, or `indexing leaves the accelerator for live search`.
An engine-level reason such as `accelerator init failed` takes precedence over
the policy reason. Each native engine instance serializes model opens and
embeddings. Waiting for that engine is bounded by ten minutes. Once acquired,
model opening and each individual embedding have separate ten-minute watchdogs;
a progressing batch can take longer overall. The caller's earlier deadline or
cancellation still bounds the whole call. Once native work begins, a timeout
asks llama.cpp to abort. Reaching the internal
cap marks the native engine as trapped: a one-shot command reports `semantic
search stalled`, while a resident reports the terminal error before closing its
transport. A resumable background worker instead cancels and reaps its active
core reader children, then restarts once for that exact embedding element. If the
same element traps again, the worker fails with its hashed element identity in
`worker.log` and
`completion.json` rather than restarting indefinitely. Linux uses CPU for both
paths. The Windows companion uses Ollama for embeddings. It connects directly
to the endpoint selected by `OLLAMA_HOST`, which defaults to
`http://127.0.0.1:11434`. Ollama requests bypass proxy settings and reject
redirect responses.

## Index declared databases

A yes to the question `roca init` asks starts this build. To start it
separately instead, which is also how a machine init never asked gets an index:

```sh
roca vector install
```

`install` reads the kernel-generated `vector-registry.json` under the plugin
root (`~/.roca/plugins/` by default, or `%USERPROFILE%\.roca\plugins\` on
Windows) and embeds every declared database in the background. Each database
owns an adjacent sidecar: `roca-corpus.db` owns `roca-corpus.vector.db`,
`roca-ops.db` owns `roca-ops.vector.db`, and third-party declarations follow
the same rule. In a home served in `cutover`, the ops declaration also
covers `core_memories`: migrated memories that only core held, which no other
sidecar embeds; corpus-sourced memories stay with the corpus sidecar. The ops
sidecar is declared only while the home serves ops: when `roca_ops = true`,
once `roca migrate` has started (the DATA SPLIT writer fence), or when
`[layout].serving` is `shadow-equal` or `cutover`; before that, a memory `roca store` wrote lives in core and answers
through full-text search (`roca query`). Every
`roca vector` command regenerates an existing registry before the companion
reads it, so a hand edit of `[layout].serving` takes effect on the next
command. Plugin update preserves that sidecar; uninstall archives or
removes it under the database's custody policy. Manual filesystem operations
must treat the pair together or discard the sidecar and regenerate it. Every
completed sidecar records its owner, embedding model, dimensions, build
version, declaration fingerprint, source fingerprint, and the cheap source-file
marker used by status.

When upgrading from the former central `state/vector.db`, the first worker pass
reuses compatible corpus and ops embeddings in their owned sidecars before it
runs the normal delta, including gaps in sidecars that already contain a
partial build. Fingerprint mismatches, changed chunking, and content that was
never present in the central index fall through to embedding; an unreadable or
incompatible legacy index is ignored and the ordinary build continues. The
central index is removed only after every declared sidecar has completed
successfully. Existing compatible indexes remain valid across the engine
upgrade and do not need a full re-embedding pass. An older generated vector
registry is accepted during upgrade and refreshed by core; it needs no manual
migration.

Worker coordination remains under `~/.roca/plugins/roca-vector/state/`
(`%USERPROFILE%\.roca\plugins\roca-vector\state` on Windows). macOS and Linux
can send a desktop notification with the exit status and aggregate counts.
Windows sends no desktop notification: inspect `completion.json` or
`worker.log` in that state directory. The worker log path is printed at launch;
when the worker reaches its completion path, `completion.json` records
`started_at`, `finished_at`, and `exit_status`. A process-level stall termination
may therefore leave the previous completion record; `worker.log` owns that
termination's diagnostic. The completion record describes the worker run, not
sidecar readiness. A sidecar is ready when its identity, model, and dimensions
match the current declaration. Rows already written remain queryable whether
the pass finished, failed, or stopped early; deterministic FTS and SQL answer
for the rest. The timestamps time the first pass on this machine. During setup,
download and indexing progress stream live with completed counts, the current
time range, and an ETA. Engine timings
(load, pre-warm, per-query embedding, throughput, backend and fallback, memory
high-water, and errors) are rotated, dated JSONL files at
`<data-directory>/logs/engine-YYYY-MM-DD.jsonl`. They contain no query or
document text, never enter a database table, and never leave the machine.

Indexing is incremental after that. `vector ingest` always requires `--delta`:

```sh
roca vector ingest --delta
roca vector ingest --delta --reembed
```

A full delta covers every table and prose column declared by installed plugin
manifests. The bundled corpus declares session titles/projects, memory content,
human/agent exchanges, and thinking text; ops declares operational memory
content. Raw tool data, call telemetry, and other undeclared columns stay
FTS-only. Restrict a repair to a declared table with `--source <table>`.

Generation policy: each declared text column is embedded on its own, so a short
human turn is not averaged into a long agent answer. Windows are about 250
tokens with about 100 tokens of overlap, and each embedding input gets a short
deterministic header from session title or project and year-month when those
columns exist. `--reembed` rebuilds a sidecar under that policy. It is
resumable: interrupting and running it again continues, and it does not
duplicate chunks. A partially rebuilt sidecar can contain multiple chunk
generations; queries search all of them while re-embedding continues. Progress
prints counts, rate, and ETA at batch boundaries.

After any ops identifier repair described above, an ordinary full delta
compares source file identity, size, modification and change times (including
the WAL) with the completed sidecar's stored generation. When that marker,
the declaration, model, and progress metadata match, and no stale ops
identifiers remain, it skips source hashing and the row sweep. Otherwise, the worker hashes
the database and WAL through `pkg/incrementality`; a matching fingerprint can
still avoid the sweep. `roca vector ingest --delta --verify` bypasses the cheap
check and hashes the source even when its marker matches. SQLite
connection-local `data_version` counters are not persisted generation evidence.
Opening and closing the source during a pass can change its file marker. After
the reader closes, a changed marker triggers another database-and-WAL fingerprint
check. If the fingerprint still matches the indexed generation, the seal stores
the new marker; otherwise it retains the earlier seal so status does not claim
that the changed source is complete.

The corpus can be written while a pass reads it. The pass holds one `mode=ro`
connection from before its first read to its end, so SQLite keeps the WAL in
place and every reader gets a consistent snapshot, even when no `-wal` file
existed at the start. The pass then seals the sidecar with the marker it took
before reading: a write during the pass leaves the corpus `outdated`, and the
next delta visits it. For other sources, or when the WAL cannot be opened, a
write during the pass still ends it with `vector source changed during ingest`.

`--source` and `--reembed` also bypass the cheap check and perform their sweep.
When source indexing is needed, the bundled corpus can restrict the sweep using
its [change frontier](#corpus-change-frontier). Existing chunk fingerprints decide
added, updated, and unchanged work; a desired-versus-stored fingerprint diff
garbage-collects chunks and embeddings whose source disappeared. Optional
manifest chunking hints override the kernel defaults without giving plugins
executable generation code. Source sweeps use one read-only core helper per operation. Each table's
SELECT passes the existing schema, function and visibility gate once, then
keeps a SQLite cursor open and streams pages of at most 500 rows. Scope and
neighbour text requests share that helper. Each cursor owns a separate read
connection and its attachments, so interleaved source sweeps do not accumulate
each other's on-demand databases against one connection's attachment limit.
Closing a cursor releases its connection and attachments; helper shutdown
closes all remaining cursors. The cursor bounds each response
instead of imposing the interactive SQL row cap on the whole sweep. A page
has a two-minute deadline; a stalled helper and its process group are killed
and reaped so the worker can fail cleanly and a later pass can resume.
Independent resident query requests open fresh readers. See
[D4 reader evidence](d4-reader-evidence.md) for the lab-only cost test. Source counts use the
bounded exec path with an explicit 30-second statement timeout, independent
of the interactive query timeout; serving lookups keep the configured
interactive query budget.

Across declared databases, indexing uses batches of up to 64 chunks from one
database, with a smaller final batch. Newest-first ordering compares the first
chunk of each ready batch; chunks within a selected batch stay together. The
scheduler waits one second to gather ready batches, then embeds what is
available rather than waiting for a silent peer. Each batch commits its chunks,
embeddings, and source progress in one transaction. An interrupted batch leaves
that transaction uncommitted; a later pass reuses previously committed chunks
whose fingerprints still match. Worker activity records the selected database
before embedding each batch and clears it when that embedding call ends.

Scanning, reconciliation, and embedding all count as progress. If none of
them progresses for 30 minutes, the worker exits with `indexing stalled
waiting for embedding work`; `worker.log` and `completion.json` retain the
failure. On macOS and Linux, the background install worker also has a separate
process watchdog around indexing. Progress refreshes its heartbeat; ten minutes
without progress makes a sibling process verify the worker's process-start
identity, append `semantic search stalled` to `worker.log`, and send SIGTERM.
That watchdog does not wrap queries, residents, or foreground `ingest --delta`.
Foreground `ingest --delta` takes the same worker claim as the install worker:
`roca vector status` shows the worker while the delta runs, and a second
`ingest --delta` exits immediately with the running pid instead of waiting on
index locks until the 30-minute stall. A non-zero ingest always names the
failure: silent exits print `plugin vector exited with code N without writing a
reason`, and a pass that already wrote progress still ends with
`plugin vector exited with code N` so the execution log is never a bare
`command exited with code 1`. When the pass ends, a leftover `.index.lock`
file stays on disk; status reports it as `unheld` when nobody holds it. A later
morning check should read
`~/.roca/logs/executions-*.jsonl` and `plugin_roca_cron.journeys`, not only
the ride's own exit code.

For a non-default database:

```sh
roca vector --db-path /path/to/roca.db ingest --delta
```

`ROCA_READ_ONLY` refuses `install`, `ingest --delta`, and `compact`.
The companion always sets `ROCA_READ_ONLY=1` on its core CLI subprocesses for
database scope and source reads, so those lookups cannot trigger core writes.

## Disk and maintenance

As an order-of-magnitude reference, a production home with 353,663 chunks
measured 1.3 GB on disk after compaction. Expect roughly 1.3-1.5 GB per
~350k chunks per sidecar; the footprint varies with the source and embedding
model. Per-column windows and overlap can raise live chunk count by roughly 2x
on a mixed conversation corpus, so measure the rebuilt sidecars before setting
a permanent disk budget.
Churn (many updates and deletes) leaves empty pages; reclaim every
installed sidecar explicitly:

```sh
roca vector compact
```

Ingest does not compact on its own.

## First query

```sh
roca vector query "what did we decide" 10
roca vector query --databases corpus,ops "what did we decide" 10
```

See the [shared resident lifecycle](mcp.md#1-roca-mcp-serve-the-mcp-over-stdio)
for CLI model reuse, startup fallback, and compatibility after an update.
Without `--databases`, vector queries search every ready sidecar in the default
database scope, regardless of file size. This also applies to the vector leg of
hybrid search and MCP vector queries. `--databases` accepts an explicit
comma-list or `all`, using the same database selection rules as `roca query`.
Naming all the same databases explicitly searches the same sidecars as the
default query.
Same-model scores merge into one top-N. If selected sidecars use different
models, results stay grouped per database with a notice because their scores
are not comparable. Every hit carries database, table, and source id. `k` is
optional (default 10) and capped at 100.

After a federated hit whose declaration supplies its database alias, ID column,
and text columns, `help[]` prints an exact `roca exec "SELECT ..." --max-chars
2000` command for reading that hit in full; JSON exposes the same shape as
`alias`, `id_column`, and `text_columns`. Text and JSON contain the same help
lines whether the CLI reuses the shared resident or runs the standalone
companion path. Every result also suggests repeating the query with one
`--databases` value to narrow it or a larger `k` to widen it.

Query setup reads model and dimension metadata without loading every stored
chunk's bookkeeping. Search and reranking still depend on the index size.
Sidecar opens use a 100 ms SQLite busy timeout. An open failure during metadata
setup or search fails the vector query with an error identifying the sidecar.
Errors from the subsequent search also fail the vector query.

A missing or unready sidecar or unavailable embedding model emits a notice and
leaves that database on its deterministic FTS/SQL route. A pending model download never
blocks a query: FTS answers immediately and the download continues in the
background until a later query can join the vector leg. Databases without a
vector declaration are still recognized routing targets and behave the same way.
Vector serving never invokes the answering model, and core search never
depends on a model or sidecar.

## Verify the index

Re-run a full delta with no source database change. Healthy sidecars report a
null aggregate delta — `0 added · 0 updated · 0 removed` — and an unchanged
count equal to the live chunk count across declared databases. That is the
operator's own confidence probe; it needs no golden file.

Search craft for agents lives in the `roca-operations` skill. The
`roca-vector` skill owns index installation, progress, and maintenance.

### Corpus change frontier

Corpus schema 9 records inserts, embedding-relevant updates and deletes in
[`vector_changes`](../data/vector_changes.sql), in the same SQLite transaction as the content. Changes to a
session title, project or start time also record its dependent sources. File
watermarks and unrelated metadata do not enter this journal. Each event stores
an integer sequence, a 32-character history token, table name and source ID;
an insert adds one event and an update or delete adds at most two per source.
The journal is retained so independent sidecars can resume from their own
completed position. An index on `memories.source_session` bounds dependent-source
lookup to that session.

The vector companion saves its position only after indexing succeeds. For the
bundled corpus, with a compatible model and declaration, the next unrestricted
delta visits only changed source IDs
and retains other indexed chunks. `sources_walked` reports actual visited
sources; `sources` and `chunks` remain the complete index totals. During a journal delta,
`unchanged` counts only visited chunks. Existing databases without a journal,
changed models or declarations, interrupted indexing, replaced journal history
and explicit reembedding use a full pass. Declarations outside the supported
corpus tables and columns also use the full walk. `--source` bypasses the frontier
and sweeps the selected table, clearing the saved frontier. The next unrestricted
pass that indexes sources establishes it with a full walk; an unchanged-generation
skip does not establish a frontier. Database and WAL fingerprinting still follows the
generation checks above; the frontier bounds source visits, not bytes hashed.

`TestCorpusChangeFrontierAppend` exercises the shared corpus writer against a
January archive and a September append: 1 source walked, 2 chunks added and 0
unchanged chunks. The same test requires zero walked sources after watermark
and unrelated session metadata writes. Recovery tests cover edits, empty text,
deletions, session context, rolled-back writes, failed embedding and legacy
sidecars. Nightly accelerator selection follows the operator overrides described
under [The one download](#the-one-download).
