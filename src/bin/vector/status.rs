//! Inspect sidecars without loading an embedding model.
use super::setup::Directories;
use chrono::{DateTime, SecondsFormat, Utc};
use roca::platform::fs::MetadataExt;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[path = "compact.rs"]
pub(super) mod compact;

fn string<'a>(v: &'a V, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
pub(super) fn strings(v: &V, key: &str) -> Vec<String> {
    v[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect()
}
pub(super) fn registry(path: &Path) -> Result<Vec<V>, String> {
    let raw = fs::read(path).map_err(|e| {
        let why = if e.kind() == ErrorKind::NotFound {
            "no such file or directory".to_string()
        } else {
            e.to_string()
        };
        format!("read vector registry: open {}: {why}", path.display())
    })?;
    let parsed: V =
        serde_json::from_slice(&raw).map_err(|e| format!("read vector registry: {e}"))?;
    let version = parsed["schema"].as_i64().unwrap_or_default();
    if !matches!(version, 1 | 2) {
        return Err(format!("vector registry schema is {version}, want 1 or 2"));
    }
    let dbs = parsed["databases"].as_array().cloned().unwrap_or_default();
    let mut owners = HashSet::new();
    let mut files = BTreeMap::new();
    let plugin = regex::Regex::new("^[a-z0-9][a-z0-9-]*$").unwrap();
    let id = regex::Regex::new("^[A-Za-z_][A-Za-z0-9_]*$").unwrap();
    for db in &dbs {
        let (name, database, path) = (
            string(db, "plugin"),
            string(db, "database"),
            string(db, "path"),
        );
        let owner = format!("{name}/{database}");
        if !plugin.is_match(name) || !id.is_match(database) || !owners.insert(owner.clone()) {
            return Err(format!(
                "vector registry has invalid or repeated database {owner:?}"
            ));
        }
        if Path::new(path).file_name().and_then(|n| n.to_str()) != Some(path) {
            return Err(format!(
                "vector registry database {owner} has unsafe path {path:?}"
            ));
        }
        let ext = path
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "db" | "sqlite" | "sqlite3") {
            return Err(format!(
                "vector registry database {owner} has invalid SQLite path {path:?}"
            ));
        }
        let package = format!("{name}/{path}");
        if let Some(old) = files.insert(package.clone(), owner.clone()) {
            return Err(format!(
                "vector registry databases {old} and {owner} share path {package:?}"
            ));
        }
        if !id.is_match(string(db, "alias")) || db["tables"].as_array().is_none_or(|t| t.is_empty())
        {
            return Err(format!(
                "vector registry database {owner} needs an alias and tables"
            ));
        }
    }
    Ok(dbs)
}
pub(super) fn open_reader(path: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(
        crate::readonly::ro_uri(path),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )
}
pub(super) fn source_path(dir: &Directories, db: &V) -> PathBuf {
    dir.root.join(string(db, "plugin")).join(string(db, "path"))
}
pub(super) fn sidecar(source: &Path) -> PathBuf {
    source
        .with_extension("vector")
        .with_added_extension(source.extension().unwrap_or_default())
}
pub(super) fn owner(row: &V) -> String {
    let name = string(row, "plugin");
    match string(row, "database") {
        "" => name.to_string(),
        db => format!("{name}/{db}"),
    }
}
pub(super) fn fingerprint(fields: Vec<String>) -> String {
    let mut digest = Sha256::new();
    for field in fields {
        digest.update((field.len() as u64).to_be_bytes());
        digest.update(field);
    }
    format!("{:x}", digest.finalize())
}
pub(super) fn contract(db: &V) -> String {
    let version = "declared-surfaces-v2";
    let mut fields = vec![version.to_owned()];
    fields.extend(["plugin", "database", "alias"].map(|k| string(db, k).to_string()));
    for t in db["tables"].as_array().into_iter().flatten() {
        let mut f = vec![
            version.to_owned(),
            string(t, "name").to_owned(),
            string(t, "id_column").to_owned(),
        ];
        f.extend(strings(t, "time_columns"));
        if t["time_join"].is_object() {
            let join = &t["time_join"];
            f.extend(
                ["table", "local_column", "foreign_column"].map(|k| string(join, k).to_owned()),
            );
            f.extend(strings(join, "time_columns"));
        }
        f.extend(strings(t, "text_columns"));
        let cols = strings(t, "columns");
        if !cols.is_empty() {
            f.push("catalog".into());
            f.extend(cols)
        }
        let chunk = &t["chunking"];
        if !chunk["max_chars"].is_null() || !chunk["overlap_chars"].is_null() {
            f.extend([
                "chars".into(),
                chunk["max_chars"].as_u64().unwrap_or(1000).to_string(),
                chunk["overlap_chars"].as_u64().unwrap_or(400).to_string(),
            ]);
        } else {
            f.extend(["tokens", "250", "100"].map(str::to_owned))
        }
        fields.push(fingerprint(f));
    }
    fingerprint(fields)
}
pub(super) fn marker(path: &Path) -> Option<String> {
    let mut facts = Vec::new();
    for file in [path.to_owned(), suffixed(path, "-wal")] {
        let info = match fs::metadata(&file) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound && file == path => {
                return Some("missing".into());
            }
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        if file != path && info.len() == 0 {
            continue;
        }
        let identity = format!(
            "[{} {} {{{} {}}}]",
            info.dev(),
            info.ino(),
            info.ctime(),
            info.ctime_nsec()
        );
        facts.push(json!({"path":file,"size":info.len(),"mtime_ns":info.mtime()*1_000_000_000+info.mtime_nsec(),"identity":identity}));
    }
    Some(json!(facts).to_string())
}
pub(super) fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut p = path.as_os_str().to_os_string();
    p.push(suffix);
    p.into()
}
// A count is meaningful only for numeric, monotonic source identities from a
// completed build of this very contract. Never estimate from the chunk count.
fn pending_rows(path: &Path, db: &V, index: &Connection) -> Option<i64> {
    let source = open_reader(path).ok()?;
    source.busy_timeout(Duration::from_millis(250)).ok()?;
    let start = std::time::Instant::now();
    let mut total = 0i64;
    for table in db["tables"].as_array()? {
        let name = string(table, "name");
        let id = string(table, "id_column");
        let valid:bool=source.query_row("SELECT COUNT(*)=1 AND MAX(name=?2 AND upper(type)='INTEGER' AND pk=1) FROM pragma_table_info(?1) WHERE pk>0",[name,id],|r|r.get(0)).ok()?;
        if !valid {
            return None;
        }
        let max:i64=index.query_row("SELECT MAX(CAST(raw_source_id AS INTEGER)) FROM sources WHERE source_kind=? HAVING COUNT(*)>0 AND COUNT(*)=COUNT(CASE WHEN raw_source_id=CAST(CAST(raw_source_id AS INTEGER) AS TEXT) THEN 1 END)",[name],|r|r.get(0)).ok()?;
        let quote = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
        let count: i64 = source
            .query_row(
                &format!("SELECT COUNT(*) FROM {} WHERE {}>?", quote(name), quote(id)),
                [max],
                |r| r.get(0),
            )
            .ok()?;
        if start.elapsed() > Duration::from_secs(2) {
            return None;
        }
        total = total.checked_add(count)?;
    }
    Some(total)
}

fn lock_state(path: &Path) -> &'static str {
    use roca::platform::fs::OpenOptionsExt;
    let file = match File::options()
        .read(true)
        .write(true)
        .custom_flags(roca::NOFOLLOW)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return "absent",
        Err(_) => return "error",
    };
    match file.try_lock() {
        Ok(()) => "unheld",
        Err(std::fs::TryLockError::WouldBlock) => "held",
        Err(_) => "error",
    }
}

#[cfg(windows)]
pub(super) use roca::platform::process_start;
#[cfg(target_os = "macos")]
pub(super) fn process_start(pid: i32) -> Option<String> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid];
    // Darwin kinfo_proc begins with the extern_proc start timeval. Use
    // aligned storage and reject missing or truncated records.
    let mut storage = [0_u64; 256];
    let mut size = std::mem::size_of_val(&storage);
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            4,
            storage.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    } != 0
        || size < std::mem::size_of::<libc::timeval>()
    {
        return None;
    }
    let start = unsafe { std::ptr::read_unaligned(storage.as_ptr().cast::<libc::timeval>()) };
    Some((start.tv_sec as i128 * 1_000_000_000 + start.tv_usec as i128 * 1_000).to_string())
}
#[cfg(target_os = "linux")]
pub(super) fn process_start(pid: i32) -> Option<String> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    Some(format!(
        "{}:{}",
        boot.trim(),
        stat.rsplit_once(')')?.1.split_whitespace().nth(19)?
    ))
}
fn worker(dir: &Path) -> V {
    let mut result = json!({"running":false,"pid":null,"backend":null,"database":null});
    let path = dir.join(".worker");
    let claim = fs::read_to_string(&path).unwrap_or_default();
    let parts = claim.split_whitespace().collect::<Vec<_>>();
    let [pid, run, start] = parts.as_slice() else {
        return result;
    };
    let Ok(pid) = pid.parse::<i32>() else {
        return result;
    };
    if pid <= 0
        || process_start(pid).as_deref() != Some(start)
        || lock_state(&path) != "held"
        || fs::read_to_string(path).ok().as_ref() != Some(&claim)
    {
        return result;
    }
    result["running"] = json!(true);
    result["pid"] = json!(pid);
    if let Some(info) = fs::read(dir.join(".worker-status.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice::<V>(&raw).ok())
        && info["pid"] == pid
        && string(&info, "run_id") == *run
    {
        let backend = string(&info, "backend").trim().to_lowercase();
        if matches!(backend.as_str(), "cpu" | "metal") {
            result["backend"] = json!(backend)
        }
        let db = string(&info, "database").trim();
        if !db.is_empty() {
            result["database"] = json!(db)
        }
    }
    result
}
fn file_facts(path: &Path) -> Option<(u64, String)> {
    let meta = fs::metadata(path).ok()?;
    let (mut size, mut last) = (meta.len(), meta.modified().ok()?);
    for suffix in ["-wal", "-shm"] {
        if let Ok(m) = fs::metadata(suffixed(path, suffix)) {
            size += m.len();
            last = last.max(m.modified().ok()?);
        }
    }
    Some((
        size,
        DateTime::<Utc>::from(last).to_rfc3339_opts(SecondsFormat::Secs, true),
    ))
}
fn stale_ops_ids(path: &Path, side: &Path) -> rusqlite::Result<bool> {
    let db = if suffixed(path, "-journal").exists() {
        Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        )?
    } else {
        open_reader(path)?
    };
    db.busy_timeout(Duration::from_secs(2))?;
    let legacy: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('memories') WHERE name='legacy_id')",
        [],
        |r| r.get(0),
    )?;
    if !legacy {
        return Ok(false);
    }
    db.execute(
        "ATTACH DATABASE ? AS vectors",
        [crate::readonly::ro_uri(side)],
    )?;
    db.query_row("SELECT EXISTS(SELECT 1 FROM main.memories m WHERE m.legacy_id IS NOT NULL AND m.id<>m.legacy_id AND EXISTS(SELECT 1 FROM vectors.chunks c WHERE c.source_kind='memories' AND c.source_id IN (CAST(m.legacy_id AS TEXT),'memories/'||m.legacy_id)))",[],|r|r.get(0))
}

fn bounded_inspect(db: &V, budget: Duration, task: impl FnOnce(V) -> V + Send + 'static) -> V {
    let (send, receive) = std::sync::mpsc::channel();
    if !budget.is_zero() {
        let row = db.clone();
        std::thread::spawn(move || {
            let _ = send.send(task(row));
        });
        if let Ok(value) = receive.recv_timeout(budget) {
            return value;
        }
    }
    json!({"plugin":db["plugin"],"database":db["database"],"tables":db["tables"].as_array().into_iter().flatten().map(|v|&v["name"]).collect::<Vec<_>>(),"state":"unknown","index_lock":"unknown","candidate_chunks":null,"embedded_chunks":null,"sidecar_bytes":null,"last_write":null,"compact_recommended":false})
}

fn inspect(dir: &Directories, db: &V, worker: &V) -> V {
    let path = source_path(dir, db);
    let side = sidecar(&path);
    let names = db["tables"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| &t["name"])
        .collect::<Vec<_>>();
    let mut row = json!({"plugin":db["plugin"],"database":db["database"],"tables":names,
        "embedded_chunks":null,"candidate_chunks":null});
    let mut facts = file_facts(&side);
    let mut status = if matches!(side.try_exists(), Ok(false)) {
        "empty"
    } else {
        "unknown"
    };
    let mut pages = None;
    let mut recommended = false;
    if let Ok(mut conn) = open_reader(&side)
        && conn.busy_timeout(Duration::from_secs(2)).is_ok()
        && let Ok(tx) = conn.transaction()
        && let Ok(count) = tx
            .query_row("SELECT count(*) FROM ann_embeddings_rowids", [], |r| {
                r.get::<_, i64>(0)
            })
            .or_else(|_| tx.query_row("SELECT count(*) FROM chunks", [], |r| r.get(0)))
        && let Ok(mut stmt) = tx.prepare("SELECT key,value FROM meta")
        && let Ok(rows) =
            stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        && let Ok(data) = rows.collect::<rusqlite::Result<BTreeMap<_, _>>>()
    {
        facts = file_facts(&side);
        row["embedded_chunks"] = json!(count);
        pages = tx
            .query_row("SELECT count(*) FROM embeddings_vector_chunks00", [], |r| {
                r.get::<_, i64>(0)
            })
            .ok();
        recommended = pages.is_some_and(|n| n > ((count + 1023) / 1024) * 4);
        let get = |k: &str| data.get(k).map(String::as_str).unwrap_or_default();
        let stored = get("contract");
        let source = get("source_marker");
        status = if !stored.is_empty() && stored != contract(db) {
            "outdated"
        } else if !get("source_fingerprint").is_empty() {
            match marker(&path) {
                Some(current) if !stored.is_empty() && !source.is_empty() => {
                    if current != source {
                        "outdated"
                    } else {
                        if get("completed_generation") == source {
                            row["candidate_chunks"] =
                                json!(get("completed_chunks").parse::<u64>().ok());
                        }
                        "complete"
                    }
                }
                _ => "unknown",
            }
        } else if string(worker, "database") == owner(db) {
            "building"
        } else if count == 0 {
            "empty"
        } else {
            "unknown"
        };
        if status == "outdated" {
            if stored == contract(db)
                && !source.is_empty()
                && get("completed_generation") == source
                && get("progress_identity") == "source-v1"
            {
                row["candidate_chunks"] = json!(pending_rows(&path, db, &tx));
            }
            if row["candidate_chunks"].is_null() {
                row["candidates"] = json!("not counted")
            }
        }
    }
    if db["plugin"] == "roca-ops" && !matches!(status, "unknown" | "empty") {
        match stale_ops_ids(&path, &side) {
            Err(_) => status = "unknown",
            Ok(true) => status = "invalid",
            Ok(false) => (),
        }
    }
    row["sidecar_bytes"] = json!(facts.as_ref().map(|v| v.0));
    row["last_write"] = json!(facts.map(|v| v.1));
    row["state"] = json!(status);
    row["index_lock"] = json!(lock_state(&suffixed(&side, ".index.lock")));
    row["compact_recommended"] = json!(recommended);
    if pages.is_some() {
        row["embedding_pages"] = json!(pages)
    }
    row
}

fn help(worker: &V, rows: &[V]) -> Vec<String> {
    let mut lines =
        vec!["Run `roca vector status --json` for the complete result envelope".to_owned()];
    if worker["running"] != true
        && rows.iter().any(|r| {
            let state = string(r, "state");
            state.eq_ignore_ascii_case("missing")
                || (state != "complete"
                    && (r["embedded_chunks"] == 0
                        || (r["embedded_chunks"].is_null() && state == "empty")))
        })
    {
        lines.push("Run `roca vector install` to start or resume embedding".to_owned())
    }
    for (label, key, value) in [
        (
            "Run `roca vector compact` to reclaim empty embedding pages on ",
            "compact_recommended",
            json!(true),
        ),
        ("index.lock is held on ", "index_lock", json!("held")),
        (
            "could not inspect index.lock on ",
            "index_lock",
            json!("error"),
        ),
    ] {
        let list = rows
            .iter()
            .filter(|r| r[key] == value)
            .map(owner)
            .collect::<Vec<_>>();
        if !list.is_empty() {
            lines.push(format!("{label}{}", list.join(", ")))
        }
    }
    lines
}
#[cfg(test)]
pub use super::resident::wire::query_help;
fn cell(text: &str) -> String {
    let s = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if matches!(s.as_str(), "" | "true" | "false" | "null")
        || s.starts_with(['-', '#'])
        || s.contains([',', ':', '"', '\\', '[', ']', '{', '}'])
        || s.parse::<f64>().is_ok()
    {
        json!(s).to_string()
    } else {
        s
    }
}
fn render(worker: &V, rows: &[V], help: &[String]) -> String {
    let running = if worker["running"] == true {
        "running"
    } else {
        "not running"
    };
    let pid = worker["pid"]
        .as_i64()
        .map(|n| n.to_string())
        .unwrap_or_else(|| "unknown".to_owned());
    let mut out = format!(
        "worker: {running} · pid {pid} · backend {} · database {}",
        worker["backend"].as_str().unwrap_or("unknown"),
        worker["database"].as_str().unwrap_or("unknown")
    );
    let fields = [
        "plugin",
        "database",
        "tables",
        "embedded_chunks",
        "candidate_chunks",
        "sidecar_bytes",
        "last_write",
        "state",
        "index_lock",
        "compact_recommended",
    ];
    out.push_str(&format!(
        "\ndatabases[{}]{{{}}}:",
        rows.len(),
        fields.join(",")
    ));
    for row in rows {
        let values = fields.map(|k| match k {
            "tables" => cell(&strings(row, k).join(" ")),
            "index_lock" if string(row, k).is_empty() => "unknown".to_owned(),
            "candidate_chunks" if row[k].is_null() && !string(row, "candidates").is_empty() => {
                cell(string(row, "candidates"))
            }
            "compact_recommended" => row[k].as_bool().unwrap_or(false).to_string(),
            _ => row[k]
                .as_str()
                .map(cell)
                .unwrap_or_else(|| row[k].to_string()),
        });
        out.push_str(&format!("\n  {}", values.join(",")));
    }
    if !help.is_empty() {
        out.push_str(&format!("\nhelp[{}]:", help.len()));
        for line in help {
            out.push_str(&format!("\n  - {}", cell(line)))
        }
    }
    out
}

pub fn run(dir: &Directories, cmd: &str, as_json: bool) -> Result<(), String> {
    let path = dir.root.join("vector-registry.json");
    if cmd == "compact" {
        let dbs = if path.exists() {
            Some(registry(&path)?)
        } else {
            None
        };
        return compact::execute(dir, dbs, as_json);
    }
    let dbs = registry(&path)?;
    let worker = worker(&dir.state);
    let start = std::time::Instant::now();
    let rows = dbs
        .iter()
        .map(|db| {
            let worker = worker.clone();
            let dir = Directories {
                root: dir.root.clone(),
                state: dir.state.clone(),
            };
            bounded_inspect(
                db,
                Duration::from_secs(8)
                    .saturating_sub(start.elapsed())
                    .min(Duration::from_secs(5)),
                move |db| inspect(&dir, &db, &worker),
            )
        })
        .collect::<Vec<_>>();
    let help = help(&worker, &rows);
    if as_json {
        println!(
            "{:#}",
            json!({"databases":rows,"help":help,"worker":worker})
        );
    } else {
        println!("{}", render(&worker, &rows, &help))
    }
    Ok(())
}

#[test]
fn help_respects_worker_status() {
    let rows = [json!({"state":"missing"})];
    for running in [true, false] {
        let lines = help(&json!({"running":running}), &rows);
        assert_eq!(lines.iter().any(|s| s.contains("vector install")), !running);
    }
    let hits = [
        json!({"alias":"fixture","table":"sessions","text_columns":["title"],"id_column":"id","id":"a'b"}),
    ];
    assert!(query_help(&hits)[0].contains("WHERE id = 'a''b'"));
}

#[cfg(all(test, unix))]
#[path = "../../../tests/port/status.rs"]
mod contract_tests;

#[cfg(all(test, unix))]
#[path = "../../../tests/service/registry.rs"]
mod registry_tests;
