# Install, update, and uninstall

La Roca ships as a static core executable carrying its platform-matched vector
companion. Installation puts both in the selected executable directory, update
refreshes them after verification, and uninstall removes the executables and
integrations. Data is deleted only with explicit purge consent.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/thellmwhisperer/la-roca/main/install.sh | sh
```

The shell installer uses `curl` to download the release artefact and
`checksums.txt`, and `tar` if the artefact is an archive. It verifies the SHA-256
digest before unpacking or replacing the target by rename. It refuses to
overwrite an unrelated executable and converges safely after an interrupted run.
Once installed, the La Roca binaries handle update downloads, plugin archives,
and native vector model downloads themselves, without invoking `curl`, `tar`,
or `gzip`.

On Unix, `install.sh` refuses before downloading or writing when it is running
as root over a `$HOME/.roca` directory owned by another user, including when
that directory is a symlink. The CLI applies the same refusal to every
invocation other than bare help or version forms before command parsing,
capability reconciliation, or execution logging; the exempt forms remain
available without writing core audit or reconciliation state. Re-run the
command as the owner named in the error instead of using `sudo`.

The installed core materializes `roca-vector` in the same directory, including
when `--prefix` or `ROCA_PREFIX` selects a custom one. Its manifest and dormant
`state/` directory live under `~/.roca/plugins/roca-vector/`; the semantic
answering verbs stay hidden unless the existing `features.vector` switch is true,
while `roca vector install` and `roca vector status` remain reachable whenever
the companion is installed. See
[Local vector search](vector.md) for the operator path from that switch to a
first query. Installation refuses to
replace an externally sourced plugin package, an unmanaged plugin directory, or
an executable it does not own, and reports the collision instead.
Re-running the installer with an existing zero-byte vector index lock still
updates the binary: the lock file's presence alone does not block the update or
require deleting it.

The core also places its bundled data plugins under `~/.roca/plugins/`. Each
starts as an empty SQLite database, is verified and recorded like any other
[installed package](plugins.md#verified-packages-and-lifecycle), and is removed
by a purge with the rest of that tree. It ships the resident
[`roca-ops`](plugins.md#the-bundled-roca-ops-plugin) store, the resident
[`roca-corpus`](plugins.md#the-bundled-roca-corpus-plugin) archive and the
custodial [`roca-cron`](plugins.md#scheduled-rides) journey store. If they cannot be
placed, the installer puts the previous binary back and reports the reason, so
no partial update is left behind; when even that restore fails it names the copy
it kept for the operator to move back by hand. A `--version` older than bundled
plugins reports that none were placed.

| Flag | Default |
|---|---|
| `--repo owner/name` | `thellmwhisperer/la-roca`, or `ROCA_REPO` |
| `--version vX.Y.Z` | Latest published release |
| `--prefix DIR` | `~/.local/bin`, or `ROCA_PREFIX` |
| `--api URL` | `https://api.github.com`, or `ROCA_GITHUB_API` |
| `--force` | Reinstall even when that version is already active |

On Windows, use WSL (first class): the Linux binaries and curl installer work
as-is inside the distribution. Windows-side agent paths under `/mnt/c` are not
auto-detected. The native `.exe` route is manual and untested; operators who
choose it must download the release artefact, place it as `roca.exe` in a
directory on `PATH`, and let that core binary extract its carried
`roca-vector.exe` beside it. The exact native sequence is in
[Local vector search](vector.md#windows-install). Windows keeps the previous
local embeddings runtime until its own native lane exists. The same release also
publishes `roca-vector-vX.Y.Z-windows-x64.tar.gz` for standalone use. Core
executable release artefacts are:

- `roca-<version>-darwin-arm64`
- `roca-<version>-linux-x64`
- `roca-<version>-linux-arm64`
- `roca-<version>-windows-x64.exe`

The Linux binaries, and the `roca-vector` they carry, need glibc 2.35 or later
(Ubuntu 22.04 or later).

## Initialize

Run `roca init` after installation. With no home database it asks for one of
two explicit choices:

- `new` creates an empty database and ingests detected local sources.
- `adopt` asks for an existing database path, copies it into the home data
  directory, and leaves the source untouched.

If the home database already exists, init asks whether to keep or reinitialize
it. Non-interactive automation must select a location with `--db-path`; init
never guesses. Existing tables outside the current schema are reported and left
intact.

Before repairing an existing core schema, La Roca writes a temporary copy in
the selected data directory's `backups/` folder. It assigns the dated
`<db>.<UTC>.backup.db` name only after the SQLite integrity check passes and
the row counts for `sessions`, `memories`, and `exchanges` match the source.
If a check fails, La Roca reports the failed check, stops before repairing
the schema, and attempts to remove the temporary copy and its SQLite sidecar
files. It refuses to overwrite an existing backup.

When init begins without a configuration, it creates `config.toml` in
`~/.roca/` for the standard database, or next to the database selected with
`--db-path` or `ROCA_DB_PATH`. Interactive and non-interactive init use the
same new-install feature block:

```toml
[features]
plugins = true
roca_ops = true
cron = true
vector = false
```

Init prepares search without selecting or probing an answering model and does
not add model settings. If a configuration already exists beside the resolved
database, init preserves it; the optional vector-consent update is described
below. A normal fresh terminal init asks for the database and, after full-text
indexing is ready, one semantic-search decision. Adoption separately asks for
its source path.

### Word search before init returns

Init succeeds only after word search works. After the first ingest it takes a
word out of a row this machine now holds, asks the full-text index for it, and
reports the round trip. A machine with no agent history yet says exactly that,
which is a fact about the machine and not a fault in the index. If a populated
index does not answer, init rebuilds it once and tries again. If the initial
proof times out, init returns an error without rebuilding the index; retry with
`roca init`.

### The yes, inside the same run

After word search is ready, an eligible terminal init says that semantic search
finds by meaning rather than exact words and that enabling it downloads one
embedding model. It then asks once. A yes starts setup and, after the background
pass acknowledges that it started, stores `features.vector = true` and
`features.vector_consent = true`; a no stores the consent decision with vector
search disabled. Existing configurations are otherwise preserved.

There is no `roca init --vectors` flag. Non-interactive init, CI, and runs with
`--db-path` are not asked and do not start the optional download. Machines that
opt in later enable `features.vector` and start the pass with
`roca vector install`. Word search keeps answering while it runs, and
`roca vector status` reports per-database sidecar facts without waiting for the
model.

Init also writes and registers `prompt.md` in the selected data directory. Its
marked SYSTEM zone is shipped by La Roca; its marked USER zone belongs to the
operator. A file an earlier release wrote is moved into those zones once, and
init names the recovery copy holding the previous file; [Update](#update) owns
that migration's rules. If that optional write fails, init reports a warning and
leaves the prepared database usable. It does not edit agent instruction files or
install integrations without a separate command.

A successful human-readable init reports the corpus floor: the oldest ingested
moment, the bedrock your memory reaches back to. An empty database says so
plainly instead of printing a zero date. It ends with a `search: ready` line
and a pointer to [optional human answering](plugins.md#optional-human-answering).
`roca doctor` reports the same floor as part of installation health, and
`--json` carries the machine fields in both commands.
`roca doctor --report` is the pasteable, privacy-safe support snapshot;
[Operations](operations.md#support-report) owns that contract.

With `--db-path` on non-terminal input, scripts receive no prompts. A missing
configuration receives the new-install feature block above; `--json` remains
one JSON document.

[Local vector search](vector.md) owns model, index, progress, and platform
details for this optional setup.

## Skills

Patterns in your history become skills that travel back to every agent.

A regular skill is a snapshot of a tool. A skill distilled from La Roca
comes with its whole story: the how, the why, and the failed attempts behind
the final answer, one question away.

`roca init` ships the three embedded skills (`roca`, `roca-operations`,
`roca-vector`) into every detected skill seat, and with them `roca-semantica`,
a catalog of every installed plugin's tables and example questions generated
from the same fragments natural-language search uses. `roca skill install`
writes the same four for a runtime init did not detect. A newly installed
auto-detected runtime receives the three embedded skills after the next
successful non-dry-run ingest, whether plain or nightly. Antigravity and ZCode
are explicitly opt-in and are never seeded by init, ingest, or update; use
`roca skill install antigravity` or `roca skill install zcode` (or explicitly select every runtime with `roca skill install --all`).
Each installed skill and the generated prompt keep shipped SYSTEM content
separate from an operator-owned USER zone, and `roca update` tracks their
release in `~/.roca/artifacts.json`. Automatic refresh is available behind the
default-off `features.artifact_refresh` key.

The `pill` layer is built for what comes next: condensed artifacts distilled
from your own history and injected through hooks, charging an agent with
exactly the information the task needs instead of a whole skill.

Runtimes, paths, and the measured skill seats live in
[The MCP plug](mcp.md#3-three-adoption-layers).

## Update

```sh
roca update
```

Update resolves the selected release and verifies the artefact's checksum.
For a `.tar.gz` artefact, it stages only the regular `roca` file at the archive
root. It runs the staged binary's version check and swaps it into place by
rename. The swapped binary then refreshes every shipped plugin payload exactly
as installation does.
A binary whose bundled plugin schema is newer than the version recorded for
that plugin in the database's `plugin_schema` refuses that migration unless
`ROCA_ALLOW_HOME_MIGRATE=1`. This compares schema versions, even when the build
version is unchanged; it does not track which executable installed the home.
`roca compact` applies the same guard before changing the corpus database.
Fresh databases and databases without a recorded plugin identity still allow
initial adoption. The explicit
`_install-bundled-plugins` command authorizes schema upgrades for both the
installer and `roca update`, including updates from older releases. Validate
branch and test builds only against fixtures or isolated homes. Data
plugins keep the databases and adjacent vector sidecars they already own;
`roca-vector` is replaced from the same core release while its manifest-owned
worker `state/` directory is preserved byte for byte. An unowned or externally
sourced vector installation is named and left untouched instead of being
overwritten. Existing data, configuration and agent integrations remain in
place. If bundled placement or verification fails, the previous core remains
active. Each bundled plugin refresh first removes that plugin's
`.<name>-bundle-*` and `.<name>-schema-preflight-*` staging folders left by an
interrupted run once they are older than one hour and their `.held` lock is
free; a fresh or still-held folder is left in place, and a folder whose
contents were written within the last hour counts as fresh. A leftover that cannot be
removed never fails the refresh or the command that triggered it. `roca doctor`
runs the same sweep (listing only in read-only mode) and reports each leftover
still present, with its path, surviving bytes and cause, under `plugin_staging`
in `--json`. If leftover exact-payload session clones would prevent corpus place
from refreshing an existing `idx_sessions_exact_payload`, that prior same-named
index stays, new nullable columns still land, and exact-payload uniqueness
remains pending until the [dedup maintenance flow](operations.md#exact-duplicate-maintenance)
removes the clones. Provenance and machine backfills use `UPDATE OR IGNORE` so
a live unique guard plus historical clones that differ only by an empty
`source_surface` (or a missing `machine`) cannot roll the place back; colliding
fields remain empty until an operator manually normalizes the differing
provenance or machine values; once they are exact duplicates, the dedup flow
can remove the clone. Read-only
`roca doctor` and `roca vector query` answer when the only schema gap is a
missing `machine` column on one of the four harvest tables; a writable open
adopts those columns. A real table a bundled plugin database carries that its
semantic layer does not declare — the signature an interrupted `roca migrate`
leaves — is an orphan: doctor exits 0 and names it, the plugin keeps serving,
and the table stays in place untouched.

The `roca`, `roca-operations`, and `roca-vector` skills, the generated
`roca-semantica` catalog skill, `prompt.md`, and
the Claude authorship hook are registered in the schema-versioned
`~/.roca/artifacts.json`. Pi and OpenCode session scripts are recorded
there as hook entries; [session hooks](operations.md#session-hooks) owns
that lifecycle. Each entry records its harness,
path, installed release, available release, format, and SYSTEM checksum. The
same registry feeds uninstall's central owned-path inventory; an artifact with
operator bytes in its USER zone is not claimed as a whole file.

Automatic artifact refresh is a default-off rollout:

```toml
[features]
artifact_refresh = true
```

With the key absent or false, `roca update` discovers legacy installs, records
their state and reports outdated artifacts, but changes none of them. Proposals
for another already-supported harness are informative only. Enabling the key
lets update replace each unchanged SYSTEM zone with the new release while
transplanting the USER zone byte for byte. A pre-zone file is recognized as this
product's own by the opening every release of that artifact has carried, so the
text an older release installed becomes SYSTEM instead of surviving as a stale
copy; any unrecognized legacy bytes become USER content on the one-time
migration. A recognized file is replaced whole, so anything appended to it goes
too, and the command names the recovery copy that holds it.

An edit inside SYSTEM is divergence. So is a zoned file no registry entry stands
behind, whose SYSTEM zone cannot be proven to be La Roca's. Update and `roca
skill install` name that file, say which of the two happened, and give the
force command for it (`roca update --force-artifacts`, or `roca skill install
<runtime> --force` for one skill), then leave it alone without prompting.
Forcing a diverged artifact replaces SYSTEM and still preserves USER. A SYSTEM
zone that already equals this release's text is current whatever checksum the
registry recorded, as when several runtimes reach one shared skill file: it is
not rewritten, and its entry is recorded at this release.

A registered artifact the operator deleted — a skill or prompt file, or the
Claude authorship hook entry removed from Claude's settings — is a withdrawal,
not divergence. Update says once that it was removed and is no longer tracked,
writes nothing back even with `--force-artifacts`, and stays silent about it on
later runs. A deleted prompt's entry is dropped; a deleted skill or hook keeps a
`withdrawn` entry so update does not propose reinstalling it.

An explicit install is the one thing that brings a deleted artifact back:
`roca skill install <runtime>` and `roca hooks install claude` write it again
without force, because the operator asked for it by name and an artifact that
is gone has no bytes of theirs to overwrite.

An artifact whose zone markers are there but broken is the one state no zone can
be read from, so nothing can be transplanted: it is reported apart from
divergence, it never stops the other registered artifacts from being refreshed,
and forcing it rewrites the whole file rather than preserving USER. Every
changed file gets a named `.roca.bak` recovery copy before publication, and that
copy is where the replaced bytes survive.

The Claude authorship hook uses the same ownership split inside Claude's
settings: the one entry whose command ends in `hooks run claude` is the
explicitly marked SYSTEM fragment, while the surrounding settings and other
hook entries are USER. Session hooks follow their own
[lifecycle](operations.md#session-hooks).

This registry is only for the artifacts La Roca itself ships. Third-party
skills, skill marketplaces, and remote artifact distribution are not part of
this feature.

If an existing database uses the legacy search tokenizer, the first writable
command after the update automatically rebuilds only the derived full-text
indexes from their source rows. La Roca prints one progress line while this
runs; source rows are never changed. The replacement tables and their contents
commit together, so an interrupted upgrade leaves the previous index in place
and the next writable command retries it. A rebuilding marker from an older
release resumes from its per-table markers. Completed upgrades are not rebuilt
again.

After the swap, update reports how many new capability proposals are open. On
the first eligible command run with each new version, La Roca offers every open
proposal once for that version. Init reserves its short question budget for the
database and semantic-search decision, so proposals wait for the next command.
In a terminal La Roca asks before each proposal change; an accepted change edits only
the declared TOML values, preserves unrelated content, and creates the same
named recovery backup as other configuration edits. A rejection changes no
configuration. Without a terminal, each proposal is one plain alert: La Roca
does not prompt or edit the configuration.

`roca doctor` always lists proposals that remain open, even after they were
already offered for the current version. An interactive doctor run offers them
again; `--json` reports them under `capability_proposals` without prompting.
Provider proposals come from the optional playground plugin; without it this
registry is empty. Its current proposals are:

- When an explicit provider order excludes a detected Claude Code binary,
  offer the shipped local-CLI preset at the front of that configured order;
  its default model is `sonnet`. An absent order already detects it as the
  factory default and needs no proposal.
- When a configuration names a retired remote provider, offer migration to a
  detected local agent CLI. A provider that declares its own `command`, or whose
  own CLI is detected, is offered the removal of its retired authentication keys
  instead: its transport and the rest of its table stay. If no CLI is on `PATH`,
  offer to drop the retired entry. Declining leaves the document unchanged and
  queries degrade honestly.
- When only a credential file from an older release is left, offer to remove
  that file alone. It changes no model configuration and never disables a
  provider this build can still run.

The binaries' built-in HTTPS client uses bundled trust roots. Set
`SSL_CERT_FILE` to a PEM certificate bundle when an endpoint uses a private
certificate authority. The certificates in that file replace the bundled roots.
For downloads, HTTPS requests select the first nonempty variable among
`https_proxy`, `HTTPS_PROXY`, `all_proxy`, and `ALL_PROXY`, in that order.
HTTP requests use `http_proxy`, `all_proxy`, and `ALL_PROXY`. The client accepts
HTTP and HTTPS proxy URLs and honors proxy exclusions from the environment.

The update channel can be selected with the same repository and API environment
variables used by installation.

`--api` and `ROCA_GITHUB_API` exist only for tests and trusted GitHub-compatible
mirrors. A custom base must be HTTPS, contain no credentials, query or fragment,
and is combined only with an `owner/name` repository path. Setting either
redirects release metadata and downloads, so use only a trusted origin.
Release metadata requests require a direct response from that origin. Asset
downloads can follow up to nine HTTPS redirects by default. Enabling
`features.release_redirects` reduces the limit for `roca update` to three.
The binary retains the `GITHUB_TOKEN` authorization header across redirects
within the same scheme, host, and port. It removes the header for the rest of
the download as soon as a redirect changes any of them.

## Uninstall

```sh
roca uninstall
roca uninstall --keep-data
roca uninstall --purge
```

Without an explicit data flag, uninstall asks for consent in an interactive
terminal. `--keep-data` removes the executable and integrations while retaining
the data directory. `--purge` removes every artefact La Roca currently owns,
including the database, configuration, indexes, owned logs, generated prompt,
backups, skills, and integration recovery copies, plus the credential files and
model catalogue cache that older releases left behind. See
[streams and contents](operations.md#streams-and-contents) for the detailed log
ownership contract. The recovery copies a refresh left beside a
managed artifact belong to the same family: a regular uninstall names them as
kept, and a purge takes them with the rest, so the directory holding them can be
taken back too.

A pre-zone skill an older release installed is recognized by its opening rather
than by a checksum, so withdrawing one leaves a recovery copy of the file before
removing it: anything an operator appended to it before the zones existed lives
nowhere else. A skill whose USER zone the operator wrote into leaves the same
named copy and the same way. Their lines are not left behind at `SKILL.md`,
because a skill file kept there without its frontmatter is one the runtime goes
on loading after La Roca is gone.

That one copy is the exception a purge does not take. Everything else beside the
skill goes under the same consent as the rest of the recovery family, but what
an operator wrote is never this product's to delete, so the copy holding it is
kept and named — the same rule that keeps a `prompt.md` with content in its USER
zone out of the owned-path inventory. The directory holding it stays with it.

A purge also removes the installed plugin packages under `~/.roca/plugins/` and
the `roca-<name>` executables the installer placed, so no plugin code is left on
a machine La Roca was removed from. A directory there is claimed only through the
manifest the installer generated in it, whose declared writable state directory
is a package-owned namespace claimed whole, and anything else under that path
survives untouched. An executable whose bytes changed since its install is no
longer the file La Roca placed, so it survives too.

Archived plugin data is the one thing a purge asks about separately.
`~/.roca/plugin-custody/` holds the directories a custodial [plugin
uninstall](plugins.md#verified-packages-and-lifecycle) refused to delete, so this
command names each archive with its size and removes it only after an explicit
`y`. Declining, and any run with nobody at the terminal or with `--json`, leaves
the archives untouched and names where each one remains.

Uninstall edits each supported agent configuration surgically, preserving all
unrelated bytes. It refuses to delete files it cannot identify as product-owned
and reports them with a reason. Re-running uninstall is safe.

## Release ownership

The authoritative release channel, platform matrix, checksums, and optional
plugin packages are documented in [Releases](releases.md).
