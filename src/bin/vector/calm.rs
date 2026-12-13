//! Avoid competing with a running ingest. Older hosts only have a log and
//! lock file, newer cron installations expose active journeys.
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags};
use std::{
    env, fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn journeys(path: &Path) -> Result<Option<bool>> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::ZERO)?;
    let mut tables = db.prepare(
        "SELECT name FROM sqlite_master WHERE type='table' AND lower(name) LIKE '%journey%'",
    )?;
    let mut recognized = false;
    for row in tables.query_map([], |r| r.get::<_, String>(0))? {
        let name = row?;
        let mut cols = db.prepare("SELECT lower(name) FROM pragma_table_info(?) ORDER BY cid")?;
        let names = cols
            .query_map([&name], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let Some(status) = names
            .iter()
            .find(|n| matches!(n.as_str(), "status" | "state"))
        else {
            continue;
        };
        recognized = true;
        let mut sql = format!(
            "SELECT EXISTS(SELECT 1 FROM \"{}\" WHERE lower(\"{status}\") IN ('running','started','in_progress','active')",
            name.replace('"', "\"\"")
        );
        if let Some(c) = names.iter().find(|n| {
            matches!(
                n.as_str(),
                "command" | "operation" | "action" | "task" | "name" | "kind"
            )
        }) {
            sql += &format!(" AND lower(\"{c}\") LIKE '%ingest%'")
        }
        sql.push(')');
        if db.query_row(&sql, [], |r| r.get::<_, bool>(0))? {
            return Ok(Some(true));
        }
    }
    Ok(recognized.then_some(false))
}
fn blocker(data: &Path, paths: &[PathBuf], now: DateTime<Utc>) -> Result<Option<String>> {
    let logs = data.join("logs");
    let lock = logs.join(".roca.lock");
    if lock.try_exists()? {
        let f = fs::File::open(&lock)?;
        match f.try_lock() {
            Ok(()) => (),
            Err(fs::TryLockError::WouldBlock) => {
                return Ok(Some(format!("core write lock {}", lock.display())));
            }
            Err(e) => return Err(e.into()),
        }
    }
    for p in paths {
        if p.try_exists()?
            && let Some(busy) = journeys(p)?
        {
            return Ok(busy.then(|| format!("active roca-cron ingest journeys in {}", p.display())));
        }
    }
    if !logs.try_exists()? {
        return Ok(None);
    }
    let mut latest = None;
    for e in fs::read_dir(&logs)? {
        let p = e?.path();
        if p.file_name()
            .and_then(|f| f.to_str())
            .is_some_and(|s| s.starts_with("ingest-") && s.ends_with(".jsonl"))
        {
            latest = latest.max(Some(p))
        }
    }
    let Some(path) = latest else { return Ok(None) };
    let f = fs::File::open(path)?;
    let mut end = DateTime::<Utc>::from(f.metadata()?.modified()?);
    let mut last = None;
    for line in BufReader::new(f).lines() {
        let s = line?;
        if !s.trim().is_empty() {
            last = Some(s)
        }
    }
    let Some(raw) = last else { return Ok(None) };
    let v: serde_json::Value = serde_json::from_str(&raw)?;
    if let Some(ts) = v["timestamp"].as_str() {
        let start = ts.parse::<DateTime<Utc>>()?;
        let ms = v["duration_ms"].as_i64().unwrap_or_default();
        if let Some(t) = start.checked_add_signed(chrono::TimeDelta::milliseconds(ms.max(0))) {
            end = end.max(t)
        }
    }
    Ok((now - end < chrono::TimeDelta::seconds(2))
        .then(|| format!("core ingest activity in {}", logs.display())))
}
fn until(data: &Path, paths: &[PathBuf], limit: Duration) -> Result<()> {
    let start = Instant::now();
    while let Some(reason) = blocker(data, paths, Utc::now())? {
        let left = limit.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Err(format!("timed out waiting for {reason}").into());
        }
        std::thread::sleep(left.min(Duration::from_secs(1)))
    }
    Ok(())
}
pub(super) fn wait(db: &str) -> Result<()> {
    let Some(data) = Path::new(db).parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Ok(());
    };
    let mut paths = env::var_os("ROCA_CRON_JOURNEY_DB")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .into_iter()
        .collect::<Vec<_>>();
    paths
        .extend(["journeys.db", "cron/journeys.db", "roca-cron/journeys.db"].map(|s| data.join(s)));
    let home = roca::home();
    if !home.as_os_str().is_empty() {
        paths.extend(
            [
                ".roca-cron",
                ".local/share/roca-cron",
                "Library/Application Support/roca-cron",
            ]
            .map(|s| home.join(s).join("journeys.db")),
        )
    }
    until(data, &paths, Duration::from_secs(300))
}
#[cfg(all(test, unix))]
#[path = "../../../tests/port/calm.rs"]
mod contract;
