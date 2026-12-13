use super::*;
use rusqlite::Connection;
use std::{
    path::Path,
    time::{Duration, Instant},
};
fn origin(source: &str) -> (&'static str, String) {
    if source == "bundled:roca" {
        return ("bundled", source.into());
    }
    let reported = if source.starts_with(['.', '/', '~'])
        || source.contains('\\')
        || source.to_ascii_lowercase().starts_with("file:")
    {
        "local-directory"
    } else {
        let host = source
            .strip_prefix("git@")
            .and_then(|s| s.split_once(':').map(|x| x.0))
            .or_else(|| {
                let authority = source.split_once("://")?.1.split(['/', '?', '#']).next()?;
                authority.rsplit('@').next()?.split(':').next()
            });
        host.filter(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c))
        })
        .unwrap_or("remote")
    };
    ("external", reported.to_ascii_lowercase())
}

fn inventory(root: &Path) -> (Vec<Value>, &'static str) {
    let mut plugins = vec![];
    let dir = match fs::read_dir(root) {
        Ok(dir) => dir,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (plugins, "absent"),
        Err(_) => return (plugins, "unreadable"),
    };
    for entry in dir {
        let Ok(entry) = entry else {
            return (plugins, "unreadable");
        };
        if !entry.file_type().is_ok_and(|t| t.is_dir())
            || entry.file_name().to_string_lossy().starts_with('.')
        {
            continue;
        }
        let path = entry.path().join(".roca-plugin.json");
        let meta = path.symlink_metadata();
        let status = if meta
            .as_ref()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            "missing"
        } else {
            "invalid"
        };
        if meta.is_ok_and(|m| m.is_file())
            && let Ok(bytes) = fs::read(&path)
            && let Ok(m) = serde_json::from_slice::<Value>(&bytes)
            && m["name"] == entry.file_name().to_string_lossy().as_ref()
            && m["schema"] == 1
        {
            let (kind, source) = origin(m["source"].as_str().unwrap_or_default());
            plugins.push(json!({"name":m["name"],"version":m["version"],"origin":kind,"source":source,"checksum":m["checksum"],"manifest_status":"ok","state_directory_present":entry.path().join("state").is_dir()}));
        } else {
            plugins.push(json!({"name":"unknown","manifest_status":status}));
        }
    }
    plugins.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    (plugins, "readable")
}

pub(super) fn escaped(v: &Value) -> String {
    let escaped = serde_json::to_string(v.as_str().unwrap_or_default()).unwrap();
    escaped[1..escaped.len() - 1].replace('`', "\\u0060")
}
fn last(db: &Connection, latest: &mut String) -> rusqlite::Result<()> {
    let mut stmt = db
        .prepare("SELECT last_synced_at FROM ingest_file_state WHERE last_synced_at IS NOT NULL")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let stamp = row.get::<_, String>(0).ok().and_then(|raw| {
            chrono::DateTime::parse_from_rfc3339(&raw)
                .map(|t| t.to_utc())
                .or_else(|_| {
                    chrono::NaiveDateTime::parse_from_str(&raw, "%Y-%m-%d %H:%M:%S%.f")
                        .map(|t| t.and_utc())
                })
                .ok()
        });
        let Some(time) = stamp else {
            *latest = "invalid".into();
            return Ok(());
        };
        let text = time.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        if text > *latest {
            *latest = text
        }
    }
    Ok(())
}
fn reader(path: &Path, deadline: Instant) -> Option<Connection> {
    if Instant::now() >= deadline || !path.is_file() {
        return None;
    }
    // Opening a closed WAL store with mode=ro alone creates -shm and
    // -wal. Consult SQLite's read and write versions even without a WAL.
    // Keep ordinary locking on rollback journals, including EXCLUSIVE.
    use std::io::Read;
    let mut header = [0; 20];
    std::fs::File::open(path)
        .ok()?
        .read_exact(&mut header)
        .ok()?;
    let db = if header[18..].contains(&2) {
        db::connect(path, true).ok()?
    } else {
        // Respect exclusive rollback-journal locks during observation.
        Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?
    };
    db.busy_timeout(Duration::from_millis(80)).ok()?;
    db.progress_handler(1000, Some(move || Instant::now() >= deadline))
        .ok()?;
    Some(db)
}
fn observe(path: &Path, tables: &str, deadline: Instant, latest: &mut String) -> Option<Value> {
    let db = reader(path, deadline)?;
    let mut counts = BTreeMap::new();
    for table in tables.split_whitespace() {
        if Instant::now() >= deadline {
            return None;
        }
        let present: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name=? AND type='table')",
                [table],
                |r| r.get(0),
            )
            .ok()?;
        if !present {
            continue;
        }
        let n = db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .ok()?;
        counts.insert(table, n);
        if table == "ingest_file_state" {
            last(&db, latest).ok()?;
        }
    }
    Some(json!(counts))
}

#[cfg(all(test, unix))]
#[path = "../../tests/port/support.rs"]
mod contract;
pub(super) fn support(p: &Paths) -> Result<Value, String> {
    collect(p, Instant::now() + Duration::from_secs(2))
}
fn collect(p: &Paths, deadline: Instant) -> Result<Value, String> {
    let (plugins, inventory_status) = inventory(&p.plugins);
    let mut complete = true;
    let mut latest = String::new();
    let mut stores = vec![];
    for (name, path, tables) in [
        (
            "core",
            &p.db,
            "exchanges ingest_file_state memories sessions thinking_blocks tool_uses",
        ),
        (
            "plugin-corpus",
            &p.corpus,
            "exchange_versions exchanges ingest_file_state ingest_file_state_versions memories session_versions sessions thinking_block_versions thinking_blocks tool_use_versions tool_uses",
        ),
        ("plugin-ops", &p.ops, "memories memory_records"),
        (
            "plugin-cron",
            &p.cron,
            "journeys legacy_run_logs legacy_runs",
        ),
    ] {
        let present = path.symlink_metadata().is_ok();
        let counts = observe(path, tables, deadline, &mut latest);
        let mut store = json!({"name":name,"present":present,"readable":counts.is_some()});
        if let Some(c) = counts {
            store["families"] = c;
        } else if present {
            complete = false;
        }
        stores.push(store);
    }
    complete &= Instant::now() < deadline;
    let ops = reader(&p.ops, deadline);
    let core = reader(&p.db, deadline);
    let corpus = reader(&p.corpus, deadline);
    let health = health::verdicts(
        &[ops.as_ref(), core.as_ref()],
        &[ops.as_ref(), corpus.as_ref(), core.as_ref()],
        &[core.as_ref(), corpus.as_ref()],
        deadline,
    );
    let cfg = db::config_toml(p)?;
    let mut flags = BTreeMap::new();
    for name in [
        "strict_input",
        "ask_missing_referent",
        "plugins",
        "vector",
        "cron",
        "artifact_refresh",
        "roca_ops",
        "release_redirects",
    ] {
        flags.insert(
            name,
            cfg.get("features")
                .and_then(|s| s.get(name))
                .and_then(|v| v.as_bool())
                .unwrap_or(matches!(name, "strict_input" | "ask_missing_referent")),
        );
    }
    let serving = cfg
        .get("layout")
        .and_then(|t| t.get("serving"))
        .and_then(|s| s.as_str())
        .unwrap_or("legacy-serving");
    let cron = reader(&p.cron, deadline);
    let mut migrations = Vec::new();
    for (name, conn) in [
        ("roca-corpus", corpus.as_ref()),
        ("roca-cron", cron.as_ref()),
        ("roca-ops", ops.as_ref()),
    ] {
        if let Some(conn) = conn {
            match ledger(conn, name) {
                Ok(entries) => migrations.extend(entries),
                Err(_) => complete = false,
            }
        }
    }
    let locked = Instant::now() >= deadline
        || (!complete
            && core.as_ref().is_some_and(|db| {
                db.query_row("PRAGMA schema_version", [], |r| r.get::<_, i64>(0))
                    .is_err_and(|e| {
                        matches!(
                            e.sqlite_error_code(),
                            Some(
                                rusqlite::ErrorCode::DatabaseBusy
                                    | rusqlite::ErrorCode::DatabaseLocked
                            )
                        )
                    })
            }));
    let federation = federation(stores, serving, migrations, complete, locked);
    let (agents, _) = ingest::agents(p)?;
    let mut doc = json!({"kind":"roca-support-report","generated_at":Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
    "identity":{"version":VERSION,"commit":COMMIT,"os":if cfg!(target_os="macos"){"darwin"}else{std::env::consts::OS},"arch":if cfg!(target_arch="aarch64"){"arm64"}else{"amd64"},"install_layout":if p.data==p.home.join(".roca"){"default-home"}else{"custom"},"binary_shape":"other"},
    "plugins":plugins,"plugin_inventory":inventory_status,"features":flags,
    "federation":federation,
    "health":health,"ingest":{"detected_agents":agents}});
    if !complete || !latest.is_empty() {
        doc["ingest"]["last_ingest_at"] = json!(if complete {
            latest.as_str()
        } else {
            "unreadable"
        });
    }
    if let Some(summary) = vector_summary(&p.plugins, deadline) {
        doc["vector"] = summary;
    }
    Ok(doc)
}

fn ledger(db: &Connection, plugin: &str) -> rusqlite::Result<Vec<Value>> {
    let mut q=db.prepare("SELECT migration,migration_state,coalesce(verification_digest,'')<>'' FROM plugin_migrations ORDER BY migration")?;
    q.query_map([], |r| {
        let name = r.get::<_, String>(0)?;
        let state = r.get::<_, String>(1)?;
        let ok = matches!(state.as_str(), "verified" | "verified-empty") && r.get::<_, bool>(2)?;
        Ok(json!({"plugin":plugin,"name":name,"state":state,"cutover_eligible":ok}))
    })?
    .collect()
}

fn federation(
    stores: Vec<Value>,
    serving: &str,
    migrations: Vec<Value>,
    complete: bool,
    locked: bool,
) -> Value {
    let checked = |plugin: &str, name: &str| {
        migrations
            .iter()
            .any(|m| m["plugin"] == plugin && m["name"] == name && m["cutover_eligible"] == true)
    };
    let eligible = complete
        && [
            ("roca-ops", "data2-memory-custody"),
            ("roca-ops", "data4-legacy-records"),
            ("roca-corpus", "corpus-archive-sessions"),
            ("roca-corpus", "corpus-archive-exchanges"),
            ("roca-corpus", "corpus-archive-tool-uses"),
            ("roca-corpus", "corpus-archive-thinking-blocks"),
            ("roca-corpus", "corpus-archive-ingest-file-state"),
            ("roca-corpus", "corpus-archive-reconciliation-v1"),
            ("roca-corpus", "data4-legacy-flow-patterns"),
            ("roca-cron", "data4-legacy-runs"),
            ("roca-cron", "data4-legacy-run-logs"),
        ]
        .iter()
        .all(|(p, m)| checked(p, m));
    let active = serving == "cutover" && eligible;
    let has_text = |store: &Value| {
        [
            "sessions",
            "exchanges",
            "thinking_blocks",
            "session_versions",
            "exchange_versions",
            "thinking_block_versions",
        ]
        .iter()
        .any(|name| store["families"][*name].as_u64().unwrap_or(0) > 0)
    };
    let custody = if stores[..2]
        .iter()
        .any(|s| s["present"] == true && s["readable"] == false)
    {
        "unknown"
    } else {
        match (!active && has_text(&stores[0]), has_text(&stores[1])) {
            (true, true) => "split",
            (true, false) => "legacy-core",
            (false, true) => "plugin-corpus",
            _ => "empty",
        }
    };
    let mode = if locked {
        "unknown"
    } else if !stores[1..].iter().any(|s| s["present"] == true) {
        if stores[0]["present"] == true {
            "legacy-only"
        } else {
            "uninitialized"
        }
    } else if !complete {
        "unknown"
    } else if active {
        "federated"
    } else if matches!(serving, "cutover" | "shadow-equal")
        || (!migrations.is_empty() && !eligible)
        || migrations
            .iter()
            .any(|m| m["state"] == "prepared" || m["state"] == "batch-in-progress")
    {
        "migrating"
    } else if custody == "empty" {
        "fresh"
    } else {
        "legacy-serving"
    };
    json!({"mode":mode,"serving":serving,"corpus_custody":custody,"cutover_eligible":eligible,"stores":stores,"migrations":migrations,"migrations_status":if complete{"complete"}else{"unreadable"}})
}

fn vector_summary(root: &Path, deadline: Instant) -> Option<Value> {
    let dir = root.join("roca-vector/state");
    let path = dir.join("vector.db");
    let meta = path.symlink_metadata().ok()?;
    let mut out = json!({"store_bytes":meta.len(),"model":"","dimensions":0,"chunks":{},"status":"unreadable"});
    if !meta.is_file() || Instant::now() >= deadline {
        return Some(out);
    }
    let completion = dir.join("completion.json");
    if completion
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 1024 * 1024)
        && let Ok(bytes) = fs::read(completion)
        && let Ok(doc) = serde_json::from_slice::<Value>(&bytes)
        && let Some(status) = doc["exit_status"].as_i64()
    {
        let mut delta = json!({"exit_status":status});
        for key in ["added", "updated", "removed", "unchanged", "chunks"] {
            delta[key] = json!(doc["counts"][key].as_i64().unwrap_or_default());
        }
        if let Some(dt) = doc["finished_at"]
            .as_str()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        {
            delta["finished_at"] = json!(
                dt.to_utc()
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
            );
        }
        out["last_delta"] = delta;
    }
    if let Some(db) = reader(&path, deadline) {
        let meta = |key: &str| {
            db.query_row("SELECT value FROM meta WHERE key=?", [key], |row| {
                row.get::<_, String>(0)
            })
            .ok()
        };
        if let Some(model) = meta("model")
            && let Some(dims) = meta("dimensions").and_then(|v| v.parse::<i64>().ok())
            && let Ok(mut stmt) =
                db.prepare("SELECT source_kind,count(*) FROM chunks GROUP BY source_kind")
            && let Ok(iter) =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            && let Ok(chunks) = iter.collect::<rusqlite::Result<BTreeMap<_, _>>>()
        {
            out["status"] = "complete".into();
            out["model"] = model.into();
            out["dimensions"] = dims.into();
            out["chunks"] = json!(chunks);
        }
    }
    Some(out)
}
