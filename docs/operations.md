# Operations: memory layers, audit logs, redaction, retention

First-time path: [install and initialize search](lifecycle.md#install).

## Privacy

Static local executables, local SQLite stores under `~/.roca`, zero network in
the ingest path. The optional playground plugin calls providers only to answer
the questions you ask, and the SQL phase never sees your rows. With `--full` or
`explore`, the prose phase
receives at most ten result rows with each field truncated to 240 characters;
the database, the full result set, and the search index never leave the machine.
Explore reads the whole result set locally to compute its terrain, and only the
aggregates travel: row counts per source, month clusters, co-occurring terms,
and negative space. The ten-row cap governs raw row content in every model
prompt, so an interpreter sees that capped sample plus those precomputed
aggregates, never the full result set as text. Configure only Ollama when no
query content may leave it at all.

The row and field caps, and the terrain aggregates, are also stated under
[Investigation missions and deep routing](models.md#investigation-missions-and-deep-routing).
The audit log, redaction, and `ROCA_READ_ONLY=1` boundary follow below.

## Memory authorship

Every new memory stores a system-stamped harness, model and write surface in
`memories.source_agent`, `source_model` and `source_surface`. MCP takes the
harness from the connected client's handshake `clientInfo`, trims and
lowercases it, and maps known Claude Desktop, Cowork, Claude Code and Claude AI
names to `claude`, Codex CLI to `codex`, Hermes Agent to `hermes`, Pi Signed
or Pi Launcher to `pi`, Cursor IDE to `cursor`, and Qwen Code to `qwen`. Names
outside those alias sets remain the trimmed, lowercase client name.
The CLI's primary path is explicit `roca store --agent <harness> --model
<model>`. Best-effort CLI environment and process detection accepts only one
unambiguous harness and otherwise records `unknown`. Existing rows remain NULL
and are rendered as unknown; La Roca never retroactively guesses. The three
names are reserved: `agent`, `model` and `surface` in `--metadata` are refused
with the flags to use instead, so no tag is ever silently dropped.

`roca hooks install claude` adds a Claude Code `PreToolUse` hook for Bash. It
signs `roca store` commands with `--agent claude` and the latest model recorded
in Claude's own transcript, or `unknown` when that direct evidence is absent.
The entry launches this executable's absolute path, overridable with
`--executable` or `ROCA_BIN`, because Claude runs hooks in a non-interactive
shell that does not read an interactive `PATH`. Reinstalling repoints an entry
whose binary moved instead of adding a second one.

### Session hooks

`roca hooks install <runtime>` installs one session-start hook, and it is the
same hook on every supported harness: `antigravity`, `claude`, `codex`,
`cursor`, `opencode`, `pi` and `zcode`. Installing `antigravity` also writes
the La Roca skills into `~/.gemini/config/skills/`, and uninstalling it
removes them again; skill folders La Roca did not write stay. On session start it injects a fixed SYSTEM fragment — vectors
first, `roca exec` with the semantic catalog, `roca query` as last resort, and
never sqlite3 or python over the `.db` files — plus one line naming each alias
`roca exec` attaches under the current features and its tables, so a fresh
session on any harness knows how to search before it starts guessing. `--pills` adds the active pills
for the working directory's project; `--handoff` adds that project's latest
handoff. Both are opt-in and neither is installed by init or update. The handoff
runner selects at most one handoff using the
[session-context selection rules](queries.md#session-context); its AXI/TOON
output stays below 4,000 bytes, including UTF-8 content, escaping, metadata and
the envelope.

Every installed hook launches this executable's absolute path, overridable with
`--executable` or `ROCA_BIN`, because harnesses run hooks in a non-interactive
shell that does not read an interactive `PATH`. Reinstalling repoints an entry
whose binary moved instead of adding a second one. `roca hooks uninstall
<runtime>` is symmetric, idempotent, takes no flags, and withdraws everything La
Roca owns for that runtime. Neighbouring hooks another tool installed are never
moved, rewritten or removed, on any of the files below.

| Runtime | File this install touches | How to verify it |
| --- | --- | --- |
| `antigravity` | `~/.gemini/config/hooks.json` | the named hook `roca` holds a `SessionStart` command with `--runtime antigravity` and a `timeout` |
| `claude` | `~/.claude/settings.json` (`CLAUDE_CONFIG_DIR`) | `hooks.SessionStart` holds a command ending in `hooks run session --runtime claude` |
| `codex` | `~/.codex/hooks.json` (`CODEX_HOME`) | `hooks.SessionStart` holds the same command with `--runtime codex` and a `timeout` |
| `cursor` | `~/.cursor/hooks.json` (`CURSOR_HOME`) | `version` is 1 and `hooks.sessionStart` holds the command with `--runtime cursor` |
| `opencode` | `~/.config/opencode/plugins/roca-session.js` (`OPENCODE_CONFIG`) | the file carries `ROCA_MANAGED_HOOK=session` and an `experimental.chat.system.transform` hook |
| `pi` | `~/.pi/agent/extensions/roca-session.ts` (`PI_CODING_AGENT_DIR`) | the file carries `ROCA_MANAGED_HOOK=session` and a `before_agent_start` handler |
| `zcode` | `~/.zcode/cli/config.json` plus `~/.zcode/hooks/roca-handoff.sh` (`ZCODE_HOME`) | the nested `hooks.events.SessionStart` names the wrapper, and the wrapper calls `hooks run session --runtime zcode` |

Claude hook installs, removals and update refreshes follow a symlinked
`settings.json` to its regular-file target and keep the symlink in place. A
broken symlink or a link to a non-regular target is refused.

What a live session of each harness actually received, and the two things that
only a live session could find, are recorded in
[session hooks: evidence](session-hooks-evidence.md).

The quickest end-to-end check on any of them is to run the installed command by
hand and read its stdout: `roca hooks run session --runtime <runtime> --pills`.
Each harness reads a different envelope, so that is what the runner writes:
`hookSpecificOutput.additionalContext` for Claude Code and Codex,
`additional_context` for Cursor, `additionalContext` for ZCode,
`injectSteps[].systemMessage.systemMessage` for Antigravity, and plain text
for pi and OpenCode, whose extension and plugin inject it themselves. A runner
that cannot reach the database still emits the fixed fragment; a harness is
never shown a read error where its project context belongs.

Each harness's own file shape decides what La Roca owns inside it. In Claude's
and Codex's documents it is the command object; in Cursor's it is the one
`sessionStart` entry; in Antigravity's it is the command inside the `roca`
named hook, and other named hooks are left alone; in ZCode's it is the nested command plus the wrapper it
names, and parent containers (`hooks`, `hooks.events`,
`hooks.events.SessionStart`) this install created are recorded beside the config
and pruned on uninstall only when removing La Roca's command left them empty.
The command and a `hooks.enabled` La Roca had to add are claimed by digest: an
operator-edited command (say its `timeoutMs`) is theirs, so reinstall and
uninstall leave it as it is, and an operator's `hooks.enabled` is never
changed. A verbatim operator copy of La Roca's command cannot be told apart
from La Roca's own and is withdrawn with it. The wrapper is claimed by the
digest of its bytes. Install refuses an existing wrapper that does not match
that claim, even if it still has the ownership marker. A legacy sidecar without
a wrapper digest accepts only the byte-for-byte wrapper this version writes.
Uninstall removes the wrapper only when its bytes still match the claim and no
hook entry in the config refers to it. An unmarked file at the wrapper path is
refused before anything is written.
For pi and OpenCode the whole written file is the SYSTEM fragment: it carries an
ownership line, a file at that path without it is refused rather than replaced,
and one La Roca wrote and the operator edited is left alone until `roca hooks
install <runtime> --force` replaces it, keeping a recovery copy. `roca update`
does not refresh those two scripts; reinstalling is how they are repointed.

`roca hooks install claude` additionally maintains the Claude-only `PreToolUse`
hook described under [Memory authorship](#memory-authorship). That exact command
hook inside `PreToolUse` is its own registered SYSTEM fragment; the enclosing
group, surrounding Claude settings, and every other hook are its USER zone.
Refresh never rewrites the surrounding settings, and an edited fragment is left
alone until `roca hooks install claude --force` replaces it. See
[Update](lifecycle.md#update) for the shared zone, divergence and registry
contract. Because both Claude hooks live in one file, the signing entry is
written first: settings this product cannot parse refuse the whole install
rather than leave one hook written and the other not.

Codex is the one harness with a step this product cannot take for the operator:
it runs a hook only once that exact command has been trusted, recording a
`trusted_hash` per entry in its own `config.toml`, and skips an untrusted hook in
silence. `roca hooks install codex` says so; accepting the hook is the
operator's decision and La Roca never writes that approval on their behalf.

Installs that supersede a pre-1.85 Claude install withdraw its two separate
`hooks run claude-pills` and `hooks run claude-handoff` entries, so the same
pills are not injected twice from one file.

`roca hooks uninstall <runtime>` leaves every other setting, and every hook that
is not La Roca's, exactly as it was. `roca uninstall` independently attempts the
same withdrawal for every supported runtime before it unlinks the binary, so a
problem reading one file does not suppress any of the others. Settings La Roca
cannot read stop an install, which cannot safely edit what it cannot parse, but
never stop a withdrawal: the file is left byte for byte as it is, and stderr
names each ownership marker to delete by hand. Claude's two events are probed
separately, so an unreadable `PreToolUse` never holds the session entry hostage,
and one unreadable file still produces exactly one warning line.

The implementation is owned by the
[`src/session/hooks.rs`](../src/session/hooks.rs) package:
[session](../src/session/hooks.rs)
(what an install and a withdrawal do per runtime),
[context](../src/session/hooks.rs) (the fixed
fragment and the per-harness envelopes),
[runtimes](../src/session/hooks.rs) (the table
of harnesses and their files),
[json](../src/session/hooks.rs) (Claude, Codex,
Cursor and Antigravity), [script](../src/session/hooks.rs) (pi
and OpenCode) and
[`src/session/hooks/zcode.rs`](../src/session/hooks.rs) (ZCode). Claude
Desktop is not part of this installer.

Other harnesses can use the same client-side pattern: intercept the shell tool,
read identity only from a harness-owned session source, and inject both flags.

## Memory layers

Curated memories use typed layers (`handoff`, `pattern`, `discovery`,
`feedback`, `pill`, among others), the same shape for every runtime.

### Handoff writes

A handoff is stored only on explicit operator instruction. `roca store` and
`roca_store` accept one only from a recognized interactive session harness on
the CLI or MCP surface. MCP stamps that harness from the client's identity card
under the [memory authorship](#memory-authorship) contract. For session
continuity, prefer `branch:`, `scope:`, or `branch/scope:`, followed by the
literal labels `done:`, `state:` (or `current state:`), and `next:`.
For the normal session replacement, omit `--supersedes`: storing a new active
handoff for a named project automatically retires every current handoff for
that project. Pending or resolved writes do not trigger that automatic
retirement. CLI `--supersedes` or the MCP `supersedes` field still names a
specific predecessor when the writer wants something other than the current
one; a SUPERSEDE in prose does not. Only a handoff of the same project
retires a handoff: a memory of another layer or project that names it with
`--supersedes` leaves it the current handoff. A writer refusal names the
agent, surface and origin it saw, lists the session writers, and shows those
recommended labels with one example. Rejections direct worker progress to tasks-axi,
delivery to the `pr` field, session decisions to layer `decision`, and expiring
job state to a layer with `expires_at`.

`roca store --layer <name>` accepts only a name in the live layer registry and
lists the registered layers when it refuses a write. This validation is shared
by the CLI and MCP store paths.
Every rejected MCP `roca_store` call also names the accepted layers for that
surface and includes a valid `discovery` example, including requests rejected
before the shared store service can inspect their payload.
Use the `roca layers` registry commands for the supported catalogue surface.
For direct SQL, follow the [authored-SQL table-name contract](queries.md#table-names-in-authored-sql);
explicitly qualified physical references such as `main.layers` intentionally
expose physical storage.

Register a deliberate custom layer with `roca layers add <name>`. To repair
existing rows that used the wrong layer, run
`roca layers migrate <from> <registered-to>`. `roca doctor` reports
`runtime_layers_not_in_registry` drift and prints a `roca layers add` command
for each unknown runtime layer. Those per-layer commands use the normal
trimmed-input path; for padded legacy spellings, or to register all unknown
layers in one pass, use `roca doctor repair runtime_layers_not_in_registry`.
Migration remains available when the right repair is to move those memories
into an existing layer. Layer commands follow the same selected database and
`roca-ops` routing as `roca store`; commands printed by doctor include the
matching `--db-path`.
Every failing `roca health` check carries a remedy naming the database the
verdict came from. Five of them print
`roca doctor repair <check> --db-path <db>`, whose direct targets are exactly
the rows that check counted: it clears a dangling `supersedes` pointer,
registers every unknown runtime layer, moves an alias-layer memory onto its
physical layer, or deletes a test row. Deleting a memory repairs incoming
`supersedes` references to the nearest surviving predecessor, or NULL when
none remains, because `memories.supersedes` references `memories.id`; any
exact-dedup `memory_id_remaps` aliases that named the deleted memory as
canonical are retired too. Repair output lists each diagnosed memory or layer
row, not every supporting row changed to preserve referential integrity. Each
repair follows the same routing as the layer commands above, is refused in
read-only mode, and rejects an unknown check by listing the repairs that exist.
The runtime-layer remedy registers all unknown layers in one command using
their exact stored spellings, including legacy surrounding whitespace; new
`roca layers add` input is still trimmed. Use `roca layers migrate` instead
when those memories belong in an existing layer.

CLI commands and MCP tool calls write one redacted audit record to JSONL under
the selected data directory's `logs/`, whether they succeed or fail. CLI runs
with `--read-only`, `roca remote cross`, and `roca doctor --report` suppress
audit logging. Call history is written only to JSONL.
The support report writes no audit record because its read-only contract
includes observability. An append failure emits a warning without changing
the command or tool result. Query result rows are never logged.

Ops schema version 5 deletes the legacy audit tables, their rows, and owned
indexes during the normal bundled-plugin upgrade. There is no database audit
archive or automatic VACUUM. Deleted ops rows cannot be recovered by reverting
the binary. Recovery from JSONL covers only the same-day files that still exist;
expired or previously rotated-away records are gone. Use the scratch import
below to query retained records without restoring an ops audit destination.

## Streams and contents

CLI and MCP calls share one `executions` JSONL stream. Retention is three
months. Each file is capped at 5 MiB and the stream keeps at most 200 files.
The retired `mcp-audit` stream is no longer written or read. Leftover
`mcp-audit-*.jsonl` files are ignored by `roca doctor` and left untouched by
uninstall. `ingest` and `migrations`
stay separate housekeeping streams.
Consumers should glob `<stream>-*.jsonl`; rotated segments have the same prefix.
An individual record larger than the file cap is dropped under the same
non-failing writer contract. Rotation and redaction are unchanged.

`executions` carries one top-level call contract for both surfaces. Surface-specific
fields are `command` plus `flags` for CLI and `tool` for MCP:

```json
{"timestamp":"2026-08-12T10:30:00Z","source":"mcp","tool":"roca_sql","args":{"query":"find the synthetic lighthouse"},"ok":false,"error":"the generated SQL was rejected","error_type":"invalid_sql","duration_ms":184,"question":"find the synthetic lighthouse","sql":"SELECT missing FROM memories","model_sql":"SELECT missing FROM memories","sql_provider":"codex","sql_model":"gpt-synthetic","row_count":0,"fallback_reason":"invalid_sql","retry_type":"gate_rejection","retry_reason":"no such column: missing","correlation_id":"qf_0123456789abcdef"}
```

Historical records may contain an ops-derived `call_id`; new records use the
existing `correlation_id` for surfaced failures without segment identities.
The stable fields are:

- `timestamp`, `source`, `args`, `ok`, `duration_ms`, and `row_count` on every
  call; `command` or `tool` identifies the operation.
- `args` is present on every call and its JSON shape follows the surface: a
  string array of the positional arguments for CLI commands and plugin
  commands, and the tool argument object for MCP calls, or the raw argument
  text as a string when that payload is not valid JSON.
- Every MCP `roca_store` call adds its system-stamped `agent` and `surface`,
  plus the requested `origin` or its `agent` default, whether the call succeeds
  or is refused.
- `error` and `error_type` on failures. `error_type` is a declared category and
  never a Go type name: `invalid_sql`, `model_error`, `model_unavailable`,
  `sql_execution_error`, `sql_execution_timeout`, `not_initialized`,
  `invalid_usage`, `not_found`, `permission_denied`, `already_exists`,
  `timeout`, `canceled`, `command_failure`, `tool_error`, or
  `unclassified_error` when this build cannot categorize the failure. Further
  categories may be declared; the vocabulary is the contract, and the Go error
  behind it may change without changing the line.
- `correlation_id` on every recorded failure, expected or not, so what the
  operator saw always names its log line: a read-only gate rejection, a rejected
  SQL statement, a degraded query and an external plugin that exited non-zero
  are correlated exactly like an unexpected exception. An error carries the ID
  in its own text. A failure with no error text to carry it, which is every
  command that exits non-zero after reporting the failure itself, gets a
  `correlation_id` line on the shell's error stream, where no answer is parsed
  from; the MCP surface appends the same line to the tool result it marks as an
  error. An external plugin that explains its own non-zero exit on stderr keeps
  its streams untouched; the execution record adds the exit reason and an ID
  that can be read through `roca doctor`. If the plugin exits non-zero without
  writing any stderr, the CLI instead surfaces that omission as the reason and
  correlates it normally, so no plugin failure is reasonless.
- Model-written SQL calls add `question`, `sql`, `model_sql`, `sql_provider`,
  `sql_model`, phase timings, and any `degraded`, `fallback_reason`,
  `retry_reason`, provider note, or `queryplan`. `sql` is the cleaned
  model-generated statement,
  including when a deterministic rescue later answers the call. `model_sql` is
  the model's exact answer; `raw_sql` remains its compatibility alias when that
  answer differs from `sql`. The provider field names match the query result
  envelope; they do not depend on memory authorship schema changes.
- The CLI and MCP model-written SQL surfaces record route and retry provenance
  at the top level:
  `path`, `retried`, `retried_sql`, `retry_type`, `model_sql`, the failed
  `first_model_sql`, and the `sql_retry_inference_ms` and
  `sql_retry_provider_latency_ms` subsets of the SQL phase. A degraded query
  keeps its non-empty diagnostic payload there even when the literal rescue
  later supplies rows.

Optional fields are omitted when they do not apply. New compatible fields may
be added, but the names and meanings above are the consumer contract. Query
records never contain result row contents. The CLI's existing row-free `result`
metadata remains for compatibility.

`ingest` records retain each run's verdict and complete bounded ingest envelope,
including file errors, exact excluded and discarded totals, collapsed reasons,
and up to 100 source-record details with path, parser, record position, and
reason. `migrations` records retain each `roca init` schema-adoption verdict,
repairs, and failure. Both streams are plain files beside the call audit.

## Reading query failures

Doctor reads retained `executions` JSONL segments, including MCP calls that
land there with `source` `mcp` and a `tool` field.
Malformed lines and unreadable files remain visible as gaps in that sample.

Doctor reports the number of failed query calls in the last 24 hours, on either
surface: `query`, `explore`, `roca_query`, `roca_explore`, and `roca_sql`. It
renders the five newest errors with their source, type, and correlation
ID. `roca doctor --json` exposes the same data under
`query_failures` for automation. It only opens the dated segments that can hold
a record inside the window. Malformed historical lines are skipped and counted
in `malformed_lines`, and a segment that cannot be read is skipped and counted
in `unreadable_files`: the count and the five newest errors still describe
everything that could be read, and the read failure is a warning, not a failed
diagnosis.
When one of those recent failures timed out, human output suggests running
`roca vector query` for the semantic leg alone and raising `query.timeout_ms`
only when the hybrid path is required.

## State ownership diagnosis

`roca doctor` scans the resolved `~/.roca` state tree before opening the
service. A path owned by a user other than the current operator is an ownership
failure, not evidence that an index lock is leftover. Local human output names the
path and owner and prints the exact repair command. `roca doctor --json`
exposes the same local details under `foreign_owned` as `path`, `owner`, and
`chown`. If the service itself cannot open the state, human doctor still emits
the repair on its error stream.

Each foreign-owned directory is reported once with a recursive repair for its
whole subtree:

```sh
sudo chown -R <current-user> '<foreign-directory>'
```

A file or symlink gets a no-follow leaf repair so a later symlink substitution
cannot redirect `chown` to another target:

```sh
sudo chown -h <current-user> '<foreign-path>'
```

Run the printed command locally, then rerun doctor. Do not delete an index lock
to repair ownership.

## Support report

`roca doctor --report` is the shareable diagnosis for a remote maintainer. It
prints one fenced text block with a generation timestamp; when ownership
findings exist, a count after the block directs the operator to run local
doctor for the exact commands. `roca doctor --report --json` emits the same
snapshot and an optional `foreign_owned_count`. The collector is read-only: it
does not install plugins, adopt schema, prepare the federation hub, or change
`layout.serving`; it also writes no audit record and makes no network calls.
Support-only database observation uses short, context-aware lock waits, so a
locked store is reported as unreadable instead of delaying the snapshot. All
support queries share a bounded observer context; timed-out health checks are
skipped, while incomplete migration, vector, and ingest observations are
reported as unreadable rather than as successful empty results.

The block is ordered and bounded so it stays pasteable regardless of corpus
size:

1. **Identity** — version, commit, OS/arch, and install shape (`default-home`
   or `custom-data-dir`). Binary location is a shape (`home-local`, `prefix`,
   `other`), never an absolute path.
2. **Plugins** — each installed package's name, version, origin (`bundled` vs
   `external`), checksum, and whether its state directory exists. A local
   filesystem source, including `file://`, is reported as `local-directory`.
   Remote sources expose only their hostname, or `remote` when none is safely
   available. An unreadable, missing, or invalid installed manifest remains a
   content-free entry with that error class; an unreadable plugin root is
   reported as an unreadable inventory rather than as no plugins. Installed
   manifests are opened without following links and must name their containing
   plugin directory. All dynamic text fields are single-line escaped so damaged
   state cannot break the report fence.
3. **Feature flags** — on/off for every `features.*` switch.
4. **Federation** — first-class mode (`fresh`, `legacy-only`, `migrating`,
   `federated`, `uninitialized`, `legacy-serving`, or `unknown`), the
   `layout.serving` marker, where corpus text actually lives (`legacy-core`, `plugin-corpus`,
   `split`, `empty`, or `unknown`), which stores exist and are readable with
   family row counts (including present paths that cannot be followed or
   opened), and named migration states plus the shared DATA-6
   cutover verdict. The verdict is `true`, `false`, or `unknown` (`null` in
   JSON): a timeout reading destination readiness is unknown, never evidence of
   an incomplete migration. A locked legacy core does not obscure readable
   destination readiness. A verified verdict requires readable corpus, ops,
   and cron stores
   together with verified DATA-2, DATA-3, and DATA-4 custody. A fresh init, a
   core-only legacy home, a mid-migration home, and a verified cutover home are
   distinguishable at a glance.
5. **Health** — pass/warn/fail/skipped per check name, taking the worst verdict
   across every applicable core and plugin store, using the ops layer registry
   with core fallback only when ops cannot be read for all memory stores, and
   never including finding rows. Registry-owned checks are skipped when neither
   registry is readable.
6. **Vector** — when `plugins/roca-vector/state/vector.db` exists: model,
   dimensions, chunk totals by kind, store size, and the last recorded delta
   counts.
7. **Ingest** — detected agent names and the latest `ingest_file_state`
   timestamp. Supported timestamp forms are normalized to UTC; malformed text
   is reported only as `invalid`. No source paths.

The report never includes conversation text, memory bodies, raw filesystem
paths, local account names, or person names. Ownership findings expose only
their count: exact paths, owners, and repair commands remain in local doctor
output. Corpus totals remain scale-only.

## Query one day of call history with SQL

Import only the retained execution and MCP segments for a chosen UTC date into
scratch SQLite. Python 3's standard library is sufficient. Choose an unused
scratch database path; this recipe creates it with operator-only permissions
(mode `0600`) and refuses any existing path. It reads the logs without modifying
them and includes rotated segments. Malformed JSON aborts the import transaction.

```sh
python3 - "$HOME/.roca/logs" 2026-09-09 "${TMPDIR:-/tmp}/roca-audit.sqlite" <<'PY'
import json, os, pathlib, sqlite3, sys
logs, day, scratch = sys.argv[1:]
os.close(os.open(scratch, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600))
with sqlite3.connect(scratch) as db:
    db.execute("CREATE TABLE audit (record TEXT NOT NULL CHECK(json_valid(record)))")
    for stream in ("executions",):
        for path in sorted(pathlib.Path(logs).glob(f"{stream}-{day}*.jsonl")):
            with path.open() as source:
                for line in source:
                    json.loads(line)
                    db.execute("INSERT INTO audit VALUES (?)", (line.strip(),))
    for row in db.execute("""
        SELECT coalesce(json_extract(record, '$.command'),
                        json_extract(record, '$.tool')) AS operation,
               count(*) AS calls,
               sum(json_extract(record, '$.ok') = 0) AS failures
        FROM audit GROUP BY operation ORDER BY operation
    """):
        print(row)
PY
```

Use the selected data directory's `logs/` instead of `~/.roca/logs` when it
is customized. A day with no retained files yields an empty scratch table;
SQL cannot recover expired history. Delete the scratch database when finished.
This is an ad hoc diagnostic import, not a second product audit destination.

## Redaction

Before a record reaches the log, redaction covers sensitive field names;
bearer and key/value secrets; PEM private keys; OpenAI `sk-*`, GitHub
`gh[pousr]_*` and `github_pat_*`, Slack `xox*`, JWT `eyJ*`, AWS `AKIA*`, and
Google `AIza*` credential shapes.

Log directories and files are created with operator-only permissions.
The public contract, JSONL adapter, rotation, retention, and redaction are owned
by `src/audit.rs`.

## Read-only boundary

`ROCA_READ_ONLY=1` refuses writes in the shared service before database I/O,
so CLI and MCP enforce the same boundary. Installing the bundled
[`roca-corpus`](plugins.md#the-bundled-roca-corpus-plugin) archive is itself a
write, so a read-only run never places it: on an installation that does not have
it yet, answers cover core only and carry that omission as a warning. Read-only
commands using `ROCA_READ_ONLY=1` may still append JSONL audit records; the CLI
`--read-only` flag suppresses them. The other audit exceptions are listed above.
No command writes or backfills audit history into a database.
See [Read-only snapshot cleanup](#read-only-snapshot-cleanup)
for SQLite reader traffic and operator-consented cleanup.

## Exact duplicate maintenance

`roca dedup sessions [database]` repairs the historical sibling groups that
`roca doctor` reports: session IDs of any length that differ only in the last
character, with the same ID length, `source_agent`, `started_at`, and title.
It also collapses a copy saved again under an unrelated ID, such as a resumed or
forked conversation written to a new file with its earlier history: sessions
with the same non-empty `source_agent` and `started_at` whose IDs do not share
a stem. Within one such start, sessions rank by the same order as the kept copy
below, and a copy with text is removed into the highest ranked session that
contains it, preferring its own sibling group. A copy without text is never
compared across IDs on its own; it follows its sibling group's kept copy.
It prints a dry-run plan per group, with `--json` for
structured output. `--apply` performs the repair in one transaction and refuses
read-only mode. Without a
path it selects the installed corpus next to the selected `--db-path`.

The repair keeps the most complete copy of each group: the one with the most
exchanges, then the most characters of human and agent text, then the lowest
session ID. It removes the other sessions and their exchanges, thinking blocks
and tool uses, except a copy kept whole as described below. This holds for
every group, including empty shells and groups whose non-empty copies differ;
an all-empty group keeps its lowest session ID.
The plan marks a group whose non-empty copies have different human or agent
text at some turn number, or different duplicate turn counts, as `different`;
`--apply` collapses it like the others, so the shorter copies are deleted.
A copy is removed outright when its text is contained in the kept copy, unless
it is kept whole as described below: each
non-empty human text and each non-empty agent text of the copy appears inside
some exchange of the kept copy, at any turn number, including exchanges without
one. The human and agent text may be found in different kept exchanges. When a
copy of the same id stem holds text the kept copy lacks, the plan marks its
group `uncontained`, and `--apply` moves each exchange holding that text into
the kept session, with its own timestamps, its thinking blocks and tool uses,
and a new turn number after the kept session's last one. A text another
removed copy of the group already supplies moves only once. The copy is then
removed. Any copy the repair would remove, contained or not, is kept whole
instead when one of its thinking blocks or tool uses that would not move with
an exchange is missing from the kept session once the group's moves are done.
A tool use is missing when it has parameters and no kept or moved tool use has
the same tool name and parameters, or when it has none and no kept or moved
tool use has the same tool name. A thinking block with text is missing when no
kept or moved thinking block has the same text. A
copy under an unrelated ID is removed only when its text is contained.
`roca doctor` counts every copy the repair would remove, copies under an
unrelated ID included; its warning text still names the id stem. Each plan lists the kept ID, the IDs to remove
and the count of their exchanges that are deleted, not moved.
A copy removed across IDs or merged from an `uncontained` group is also
recorded in `session_id_remaps` under a new `dedup_runs` row, pointing to the
kept session.
In the same transaction, existing session, exchange and thinking-block remaps
that point to removed rows are redirected to the kept rows. A removed exchange
matches the kept exchange, at any turn number, whose human and agent text
contain the removed exchange's text, preferring exactly the same text at the
same turn number, then exactly the same text, then the same turn number, then
the lowest ID. A removed thinking block matches the kept block with the
same text, preferring the same turn number, then the lowest ID. A remap whose
removed exchange or thinking block has no counterpart in the kept copy is
deleted. Memory references move to the
surviving session; if that would make a memory an exact duplicate of one
already there, the existing memory stays and the duplicate is removed. Existing
remaps to that duplicate memory point to the kept memory.
The archive and vector index are outside this repair; a later vector delta
pass refreshes the index.

`roca dedup [database ...]` is an explicit, exact-payload maintenance surface.
With no path it targets only the federated `roca-corpus` and `roca-ops`
databases. An explicitly named legacy `roca.db` may be inspected as read-only
evidence, but apply refuses it: pre-federation rows remain untouched. The
default dry run opens each physical database read-only and reports, per
table, the exact and ambiguous groups observed at rest, then the certified
apply set after session IDs are canonicalized. This makes session-induced child
duplicates visible instead of hiding them inside a changed aggregate. Row
counts before and after and same-identity groups whose payloads differ travel
beside those two views. Divergent groups are preserved except for the adopted
thinking-block identity described below. The four governed tables are
`memories`, `sessions`, `exchanges`, and `thinking_blocks`; session winners are
resolved first so child payloads are compared using canonical session IDs.

When the corpus has its unique thinking identity index, dedup uses the
[thinking identity contract](ingest.md#per-exchange-provenance) after resolving
session aliases. It keeps the highest-ID thinking row even when non-identity
fields differ, and redirects existing thinking aliases to that survivor.
Without that index, thinking rows still require an exact-payload match.

An apply is deliberately not inferred from a dry run and is restricted to the
two federated custody databases. First freeze writes,
create a verified copy with `--backup-out`, and retain the printed manifest
SHA-256. Apply exactly one physical database at a time with `--apply`, the same
`--expected-manifest`, and `--backup`. The command rechecks the manifest under
its immediate write lock, performs remaps, reference rewrites, deletes, FTS
rebuilds, and unique exact-payload index creation in one transaction, then runs
duplicate, FTS, foreign-key, and integrity acceptance checks before commit. A
changed source fails the drift gate without a partial cleanup. Repeating a
completed run is safe: no exact losers remain and all guards and audit tables
are created idempotently.

Every deleted public identity remains in its table-specific `*_id_remaps`
audit table. `roca memory resolve <id>` follows the memory remap and returns the
canonical ID explicitly, so references retained outside SQLite do not become
silent misses. Normal store writes use the same complete-payload law inside the
serialized write transaction and return `skipped_duplicate: true` with that
canonical ID on an exact retry. A difference in metadata, provenance, project,
status, supersedes, expiry, or non-equivalent authorship is not a duplicate.
MCP retries expand the system-stamped source agent to the aliases described
under [Memory authorship](#memory-authorship). CLI retries match the stored
agent exactly, so distinct harness names stay distinct authors.

For historical sibling session cleanup, see the [`roca dedup sessions`
procedure](#exact-duplicate-maintenance). `roca doctor` reports every copy
that repair would remove, cross-id copies included, names `roca dedup sessions` as the repair, and
prints a query listing every sibling candidate group, including `uncontained`
groups whose copies the repair merges, and copies of any group it keeps
whole.

## Data directory

The default data directory is `~/.roca`. It contains `roca.db`,
configuration, backups, `prompt.md`, and operational JSONL under
`logs/`. The machine-wide managed-artifact registry is `artifacts.json` in the
default `~/.roca` home even when a database is selected elsewhere. La Roca does
not edit agent instruction files; the operator decides whether to use the
generated prompt or install the bundled skill.

Experimental plugin packages are not part of the selected data directory: they
live under `~/.roca/plugins`, and protected removals are archived beside them.
The bundled `roca-cron` plugin keeps its canonical journey database there too;
it observes the selected data directory's existing `logs/.roca.lock` without
owning it. Call history belongs to the selected data directory's JSONL logs,
independently of the plugin tree. See [Plugins](plugins.md#scheduled-rides).

## Read-only snapshot cleanup

Read-only commands open the live SQLite file with `mode=ro` and `query_only`.
They do not copy the database. WAL read marks in the `-shm` file are ordinary
SQLite reader traffic, not a copy of the store. A database behind a symbolic
link is judged by the files next to the real database. A reader that loses a
race with a writer closing its WAL looks again for up to 150 ms. Only a command
without `--read-only` may then let SQLite create the shared index file; a
`--read-only` command keeps its error and writes nothing next to the databases.

Older binaries copied each database into `roca-read-only-snapshot-*` directories
under the process temp root and left them behind when a run was killed.
`roca doctor` reports the count and size of matching directories under its
current process temp root. It does not check whether an older binary still
owns them: stop older `roca` processes and confirm the copies are abandoned
before accepting cleanup.

An interactive run offers deletion with a default of no; only `y` or `yes`
consents. Nothing is deleted automatically. Non-interactive runs and
`roca doctor --json` only report leftovers; `roca doctor --report` uses the
separate support collector and neither scans for these directories nor offers
cleanup.

## Explicit DATA SPLIT migration

[`roca migrate`](../src/db/migration.rs) resumes DATA-2 memory custody, DATA-3 corpus custody and DATA-4
legacy custody, then reports `migration: verified` (`{"verified":true}` with
`--json`). It prepares the bundled destinations and resumes from committed
batch receipts. An interrupted run can be invoked again; the
[ops snapshot contract](plugins.md#the-bundled-roca-ops-plugin) defines when
frozen sources are reused or replaced. When all destination ledgers are
verified, another run returns without opening frozen snapshots, hashing,
checking integrity or materializing rows. Backups remain in place.
Read-only mode refuses migration. Preparing bundled destinations also follows
the [schema-upgrade authorization contract](lifecycle.md#update).

While work remains, stage lines identify DATA-2 snapshot preparation, memory
import, FTS rebuild and verification, followed by DATA-3 corpus and DATA-4
legacy custody when needed. Each committed DATA-2 import batch prints
`stage=data2-import source=... batch=N/T rows=R`. The batch number and total
cover the pending work for that source in this invocation; `rows` is the batch
size. Snapshot lines explain reuse or replacement. Text mode writes progress
to stdout; `--json` writes progress to stderr and leaves stdout as the single
final verification object.

`roca migrate --status` reads the bundled ops, corpus and cron custody ledgers
without migrating, creating missing databases or taking the migration lock.
It works in read-only mode and alongside a running migration. It reports plugin
schema/index versions and each named migration's state, destination table,
membership count and committed batch count. `roca migrate --status --json`
returns these under `ledgers`, with `present: false` for an absent ledger;
status reports recorded progress rather than performing verification.

Run `roca migrate` before selecting `cutover` in `[layout].serving`.
`shadow-equal` has finished its validation purpose and is retired: an existing
marker returns a serving-choice error. Choose `legacy-serving` to retain legacy
reads, or run `roca migrate` and select `cutover` to read the verified plugins.
The command preserves that selection. With an existing core database, ordinary
service opens in either layout check destination readiness and report
`run roca migrate` if required custody is unfinished, including in read-only
mode. They preserve the serving selection on this failure. Ordinary commands
never migrate custody as a side effect of opening the service. Verified opens
read fixed destination ledger entries, without reading frozen sources or doing
row-count, hash, integrity-check or materialization work. Older DATA-4 imports
with batch receipts but no completion seals also require this explicit step. See [plugin custody](plugins.md) for reconciliation and storage-upgrade
rules.

In cutover, qualified FTS queries use persistent plugin indexes directly.
Internal legacy search uses column and identifier views, preserving historical
memory IDs and forwarding SQLite's MATCH/bm25 handle without rebuilding
temporary indexes. When the corpus plugin is in scope, `roca query` searches
sessions, exchanges and thinking blocks through its surfaces only, so each row
comes back once; core memories keep their own view. Ranks now reflect the owning persistent index's population.
Explicit SQL follows the
[table qualification rule](queries.md#table-names-in-authored-sql).

[Build and test](../CONTRIBUTING.md#build-and-test) owns the synthetic D2 cost
regression and published-versus-branch evidence procedure.
