use crate::{Invocation, db::Paths, escape};
use chrono::Utc;
use regex::Regex;
use roca::platform::fs::OpenOptionsExt;
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    fs::{File, OpenOptions},
    io::{Read, Write},
    sync::LazyLock,
};
thread_local! {pub static RESULT:RefCell<Value>=const {RefCell::new(Value::Null)};}
thread_local! {pub(crate) static RESIDENT_CALL:std::cell::Cell<bool>=const {std::cell::Cell::new(false)};}
pub fn id() -> String {
    let mut buf = [0u8; 12];
    if File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .is_err()
    {
        return format!(
            "qf_{:x}",
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        );
    }
    format!(
        "qf_{:024x}",
        u128::from_be_bytes([&[0; 4][..], &buf].concat().try_into().unwrap())
    )
}
pub fn clean(v: &mut Value) {
    static KEYS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new("(?i)(api[_-]?key|access[_-]?key|private[_-]?key|signing[_-]?key|session[_-]?key|token|password|passwd|secret|credential|authorization|cookie)").unwrap()
    });
    static SECRET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)\b(bearer\s+|(?:api[_-]?key|token|password|passwd|secret)\s*[:=])\s*[^\s,;]+",
        )
        .unwrap()
    });
    static OTHER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)\b(?:sk-[A-Za-z0-9_-]{8,}|gh[pousr]_[A-Za-z0-9_]{8,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{8,}|eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+|(?:AKIA|ASIA)[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{35})\b|-----BEGIN [^-]*PRIVATE KEY-----.*?-----END [^-]*PRIVATE KEY-----").unwrap()
    });
    match v {
        Value::Object(obj) => {
            obj.sort_keys();
            for (k, x) in obj {
                if KEYS.is_match(k) {
                    *x = json!("[REDACTED]")
                } else {
                    clean(x)
                }
            }
        }
        Value::Array(arr) => arr.iter_mut().for_each(clean),
        Value::String(s) => {
            *s = OTHER
                .replace_all(&SECRET.replace_all(s, "${1}[REDACTED]"), "[REDACTED]")
                .into_owned();
        }
        _ => (),
    }
}
fn kind(e: &str) -> &'static str {
    if e.starts_with("command exited with code")
        || e.starts_with("plugin ") && e.contains("exited with code")
    {
        "command_failure"
    } else if e.starts_with("the validated SQL exceeded the time limit") {
        "sql_execution_timeout"
    } else if [
        "MATCH ",
        "SQL parse error:",
        "Empty SQL",
        "the database refused this statement",
        "ambiguous column name",
        "Only SELECT",
        "Only one statement",
        "unqualified table",
        "no such column",
        "no such table",
        "LIMIT must",
        "Function ",
    ]
    .iter()
    .any(|s| e.starts_with(s))
    {
        "invalid_sql"
    } else if e.starts_with("no Roca database exists") {
        "not_initialized"
    } else if e.starts_with("unknown command") || e.starts_with("vector search is off") {
        "invalid_usage"
    } else if e.contains("permission denied") {
        "permission_denied"
    } else if e.contains("no such file or directory") {
        "not_found"
    } else if e.contains("interrupted") || e.contains("timed out") {
        "timeout"
    } else {
        "unclassified_error"
    }
}
pub(crate) fn prepare(paths: &Paths) -> std::io::Result<File> {
    prepare_in(&paths.data.join("logs"))
}

fn prepare_in(dir: &std::path::Path) -> std::io::Result<File> {
    std::fs::create_dir_all(dir)?;
    OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(roca::NOFOLLOW)
        .open(dir.join(".roca.lock"))
}

pub fn append(paths: &Paths, stream: &str, v: Value) -> std::io::Result<()> {
    prepare(paths)?;
    append_existing(paths, stream, v)
}
/// A server that outlives a purge cannot recreate the log directory or append
/// through a lock descriptor whose directory entry disappeared while waiting.
pub(crate) fn append_existing(paths: &Paths, stream: &str, v: Value) -> std::io::Result<()> {
    append_in(&paths.data.join("logs"), stream, v)
}

fn append_in(dir: &std::path::Path, stream: &str, mut v: Value) -> std::io::Result<()> {
    use roca::platform::fs::MetadataExt;
    clean(&mut v);
    let path = dir.join(".roca.lock");
    let lock = OpenOptions::new()
        .append(true)
        .custom_flags(roca::NOFOLLOW)
        .open(&path)?;
    lock.lock()?;
    let held = lock.metadata()?;
    let current = std::fs::metadata(path)?;
    if (held.dev(), held.ino()) != (current.dev(), current.ino()) {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    let mut f = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(roca::NOFOLLOW)
        .open(dir.join(format!(
            "{}-{}.jsonl",
            stream,
            Utc::now().format("%Y-%m-%d")
        )))?;
    writeln!(f, "{}", escape(v.to_string()))?;
    // Retention is per stream. Never prune a linked directory.
    if !dir.is_symlink()
        && let Ok(entries) = std::fs::read_dir(dir)
    {
        use chrono::Datelike;
        let today = Utc::now().date_naive();
        let first = today.with_day(1).unwrap() - chrono::Months::new(3);
        let cutoff = first + chrono::Days::new(today.day0() as u64);
        let mut keep = vec![];
        for entry in entries.flatten() {
            let file = entry.file_name();
            let Some(tail) = file
                .to_str()
                .and_then(|f| f.strip_prefix(&format!("{stream}-")))
                .and_then(|f| f.strip_suffix(".jsonl"))
            else {
                continue;
            };
            if tail
                .get(..10)
                .and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
                .is_some_and(|d| d < cutoff)
            {
                let _ = std::fs::remove_file(entry.path());
            } else {
                keep.push(entry.path())
            }
        }
        if keep.len() > 200 {
            keep.sort_by_cached_key(|p| {
                (
                    p.symlink_metadata().and_then(|m| m.modified()).ok(),
                    p.clone(),
                )
            });
            for path in &keep[..keep.len() - 200] {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    Ok(())
}
pub fn record(
    paths: &Paths,
    cli: &Invocation,
    started: chrono::DateTime<Utc>,
    failure: Option<(&str, &str)>,
) -> std::io::Result<()> {
    let cmd = &cli.name;
    let via_resident = RESIDENT_CALL.with(|slot| slot.replace(false));
    let mut data = json!({"timestamp":started.to_rfc3339_opts(chrono::SecondsFormat::AutoSi,true),"ok":failure.is_none(),"duration_ms":(Utc::now()-started).num_milliseconds()});
    if let Some((e, _)) = failure {
        data["error"] = json!(e);
        let category = kind(e);
        data["error_type"] = json!(if via_resident
            && matches!(category, "invalid_sql" | "sql_execution_timeout")
        {
            "unclassified_error"
        } else {
            category
        });
    }
    let mut result = RESULT.with(|v| v.take());
    let mut run = data.clone();
    run["result"] = result.clone();
    if let Some(obj) = result.as_object_mut() {
        obj.remove("rows");
        obj.remove("interpretation");
    }
    if !result.is_null() {
        data["result"] = result
    }
    if let Some((_, id)) = failure {
        data["correlation_id"] = json!(id)
    }
    data["source"] = json!("cli");
    data["flags"] = json!(cli.flags);
    data["command"] = json!(if cmd.is_empty() { "root" } else { cmd });
    data["args"] = if via_resident && cli.args.is_empty() {
        Value::Null
    } else {
        json!(cli.args)
    };
    data["database_path"] = json!(paths.db);
    data["exit_code"] = json!(
        cli.exit_code
            .unwrap_or_else(|| i32::from(failure.is_some()))
    );
    data["row_count"] = json!(0);
    if cmd == "query" && !cli.args.is_empty() {
        data["question"] = json!(cli.args.join(" "))
    }
    if let Some(sql) = &cli.cleaned_sql {
        crate::packages::playground::audit(&mut data, sql);
    }
    // A purge is recorded before taking the removal lock. The logger owns
    // retention in its destination, but the purge must never traverse a link.
    if cmd == "uninstall" && cli.prelogged {
        let logs = paths.data.join("logs");
        if logs.is_symlink() {
            let home = paths.home.canonicalize()?;
            let Ok(dir) = logs.canonicalize() else {
                return Ok(());
            };
            if dir == home || !dir.starts_with(home) || !dir.is_dir() {
                return Ok(());
            }
            prepare_in(&dir)?;
            return append_in(&dir, "executions", data);
        }
    }
    append(paths, "executions", data)?;
    match cmd.as_str() {
        "init" => append(paths, "migrations", run),
        "ingest" => append(paths, "ingest", run),
        _ => Ok(()),
    }
}
