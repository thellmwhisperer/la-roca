//! Read the plugin-owned migration ledgers without taking a write lock.
use super::*;

const MEMORY: &str = "data2-memory-custody";
const ARCHIVE: &str = "corpus-archive-reconciliation-v1";
const LEGACY: [(&str, &str); 4] = [
    ("data4-legacy-records", "legacy_records"),
    ("data4-legacy-flow-patterns", "legacy_flow_patterns"),
    ("data4-legacy-runs", "legacy_runs"),
    ("data4-legacy-run-logs", "legacy_run_logs"),
];

fn state(path: &Path, name: &str) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    connect(path, true)
        .ok()?
        .query_row(
            "SELECT CASE WHEN coalesce(verification_digest,'')='' THEN 'prepared' ELSE migration_state END FROM plugin_migrations WHERE migration=?",
            [name],
            |r| r.get(0),
        )
        .ok()
}
pub(super) fn ledger_error(e: rusqlite::Error) -> String {
    let code = if e.sqlite_error_code() == Some(rusqlite::ErrorCode::NotADatabase) {
        " (26)"
    } else {
        ""
    };
    format!("inspect plugin migration ledger: {e}{code}")
}
pub(super) fn fenced(path: &Path) -> Res<bool> {
    if !path.is_file() {
        return Ok(false);
    }
    let db = connect(path, true)?;
    let present=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='plugin_migrations')",[],|row|row.get::<_,bool>(0)).map_err(ledger_error)?;
    if !present {
        return Ok(false);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM plugin_migrations WHERE migration=?)",
        [MEMORY],
        |row| row.get(0),
    )
    .map_err(ledger_error)
}
pub(super) fn require_ready(p: &Paths, store_only: bool) -> Res<()> {
    let ok = |path: &Path, name: &str| {
        matches!(
            state(path, name).as_deref(),
            Some("verified" | "verified-empty")
        )
    };
    if !ok(&p.ops, MEMORY) {
        return Err("DATA-2 memory custody is unfinished; run `roca migrate`".into());
    }
    if !store_only {
        if !ok(&p.corpus, ARCHIVE)
            || archive::TABLES
                .iter()
                .any(|t| !ok(&p.corpus, &t.migration()))
        {
            return Err("DATA-3 corpus custody is unfinished; run `roca migrate`".into());
        }
        for (db, (migration, _)) in [&p.ops, &p.corpus, &p.cron, &p.cron]
            .into_iter()
            .zip(LEGACY)
        {
            if !ok(db, migration) {
                return Err("DATA-4 legacy custody is unfinished; run `roca migrate`".into());
            }
        }
    }
    Ok(())
}

fn report(p: &Paths, as_json: bool) -> Res<()> {
    let mut ledgers = Vec::new();
    for (plugin, path) in [
        ("roca-ops", &p.ops),
        ("roca-corpus", &p.corpus),
        ("roca-cron", &p.cron),
    ] {
        let (mut present, mut schema, mut index, mut migrations) = (false, 0, 0, Vec::new());
        if path.is_file() {
            let db = connect(path, true)?;
            if db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='plugin_schema')",
                    [],
                    |r| r.get(0),
                )
                .map_err(err)?
            {
                if let Some((s, i)) = db
                    .query_row(
                        "SELECT schema_version,index_version FROM plugin_schema WHERE singleton=1",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(err)?
                {
                    schema = s;
                    index = i;
                    present = true;
                    let mut stmt = db
                        .prepare(
                            "SELECT migration,destination_table,migration_state,
                       (SELECT count(*) FROM custody_memberships c WHERE c.migration=m.migration),
                       (SELECT count(*) FROM migration_batches b WHERE b.migration=m.migration)
                       FROM plugin_migrations m ORDER BY migration",
                        )
                        .map_err(err)?;
                    migrations=stmt.query_map([],|r|Ok(json!({"migration":r.get::<_,String>(0)?,"destination_table":r.get::<_,String>(1)?,"state":r.get::<_,String>(2)?,"memberships":r.get::<_,i64>(3)?,"batches":r.get::<_,i64>(4)?}))).map_err(err)?.collect::<Result<Vec<_>,_>>().map_err(err)?;
                }
            }
        }
        if !as_json {
            if present {
                println!("{plugin}: schema {schema} index {index}");
            } else {
                println!("{plugin}: absent");
            }
            for entry in &migrations {
                let s = |key: &str| entry[key].as_str().unwrap_or_default();
                println!(
                    "  {} state={} destination={} memberships={} batches={}",
                    s("migration"),
                    s("state"),
                    s("destination_table"),
                    entry["memberships"],
                    entry["batches"]
                );
            }
        }
        ledgers.push(json!({"plugin":plugin,"present":present,"schema_version":schema,"index_version":index,"migrations":migrations}));
    }
    if as_json {
        crate::print_json(&json!({"ledgers":ledgers}));
    }
    Ok(())
}

pub fn migrate(p: &Paths, read_only: bool, status: bool, as_json: bool) -> Res<()> {
    if status {
        return report(p, as_json);
    }
    if read_only {
        return Err("roca migrate requires writable databases".into());
    }
    for b in [bundles::OPS, bundles::CORPUS, bundles::CRON] {
        bundles::ensure(p, b)?;
    }
    if require_ready(p, false).is_err() {
        run(p, as_json)?;
    }
    require_ready(p, false)?;
    if as_json {
        crate::print_json(&json!({"verified":true}));
    } else {
        println!("migration: verified");
    }
    Ok(())
}

mod archive;
mod legacy;
mod memories;
use rusqlite::{params, params_from_iter, types::Value as Cell};

const OPS: &str = "plugin:roca-ops";
const CORE: &str = "core";
const CORPUS: &str = "plugin:roca-corpus";
struct Snapshot {
    source: &'static str,
    db: Connection,
    hash: String,
}

fn snapshot(
    p: &Paths,
    source: &'static str,
    path: &Path,
    ready: bool,
    log: &dyn Fn(String) -> Res<()>,
) -> Res<Snapshot> {
    let dir = p.data.join("backups/data-split");
    mkdir(&dir)?;
    let name = source.replace(':', "-");
    let file = dir.join(format!(".{name}-schema6-index2.snapshot.db"));
    if file.exists() {
        let db = connect(&file, true)?;
        if integrity(&db).is_ok() {
            if !ready {
                log(format!(
                    "stage=data2-snapshot source={source} detail=reusing the existing {source} memory snapshot: it passes integrity_check"
                ))?;
            }
            return Ok(Snapshot {
                source,
                db,
                hash: hash_file(&file)?,
            });
        }
    }
    if ready {
        return Err(format!(
            "the verified {source} memory snapshot is missing: stat {}: no such file or directory",
            file.display()
        ));
    }
    log(format!(
        "stage=data2-snapshot source={source} detail=freezing the first {source} memory snapshot"
    ))?;
    if !path.is_file() {
        return Err(format!(
            "open {source} memory source: inspect the bundled plugin database header: open {}: no such file or directory",
            path.display()
        ));
    }
    freeze(source, path, &file)
}

fn freeze(source: &'static str, path: &Path, file: &Path) -> Res<Snapshot> {
    let original = connect(path, true)?;
    let temp = file.with_extension(format!("db.{}.partial", std::process::id()));
    let result = (|| -> Res<()> {
        original
            .execute_batch("PRAGMA query_only=OFF")
            .map_err(err)?;
        original
            .execute("VACUUM INTO ?", [temp.to_string_lossy()])
            .map_err(err)?;
        #[cfg(unix)]
        fs::set_permissions(&temp, fs::Permissions::from_mode(0o600)).map_err(err)?;
        let db = connect(&temp, true)?;
        integrity(&db)?;
        if count(&db, "memories")? != count(&original, "memories")? {
            return Err(format!("{source} memory snapshot verification failed"));
        }
        fs::rename(&temp, file).map_err(err)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result?;
    Ok(Snapshot {
        source,
        db: connect(file, true)?,
        hash: hash_file(file)?,
    })
}
fn hash_file(path: &Path) -> Res<String> {
    let mut reader = fs::File::open(path).map_err(err)?;
    let mut hash = Sha256::new();
    io::copy(&mut reader, &mut hash).map_err(err)?;
    Ok(format!("{:x}", hash.finalize()))
}
fn integrity(db: &Connection) -> Res<()> {
    let result = db
        .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
        .map_err(err)?;
    if result != "ok" {
        return Err(format!("integrity_check = {result:?}"));
    }
    Ok(())
}
fn count(db: &Connection, table: &str) -> Res<i64> {
    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .map_err(err)
}
fn field(hash: &mut Sha256, s: &str) {
    hash.update((s.len() as u64).to_be_bytes());
    hash.update(s.as_bytes());
}
mod ledger;
use ledger::{Batch, prepare_ledger, seal};
pub(super) use ledger::{installed_version, prepare_schema};

fn run(p: &Paths, as_json: bool) -> Res<()> {
    let log = |s: String| {
        if as_json {
            eprintln!("{s}")
        } else {
            println!("{s}")
        }
        Ok(())
    };
    run_with(p, &log)
}
fn run_with(p: &Paths, log: &dyn Fn(String) -> Res<()>) -> Res<()> {
    let dir = p.data.join("logs");
    mkdir(&dir)?;
    let lock = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(dir.join(".roca.lock"))
        .map_err(err)?;
    lock.lock().map_err(err)?;
    if require_ready(p, false).is_ok() {
        return Ok(());
    }
    log(
        "stage=data2-snapshot detail=freezing and importing memory custody from the three sources"
            .into(),
    )?;
    let sources = import_memories(p, log, 250)?;
    if !matches!(state(&p.corpus, ARCHIVE).as_deref(), Some("verified")) {
        log("stage=data3-corpus detail=merging the frozen core and corpus snapshots into corpus custody".into())?;
        archive::import(&connect(&p.corpus, false)?, [&sources[2], &sources[1]])
            .map_err(|e| format!("prepare DATA-3 corpus custody: {e}"))?;
    }
    // An interrupted memory import can reopen DATA-2 alone. Rebuilding the
    // already verified DATA-4 destinations would also rewrite FTS segments.
    if [&p.ops, &p.corpus, &p.cron, &p.cron]
        .into_iter()
        .zip(LEGACY)
        .all(|(db, (name, _))| {
            matches!(
                state(db, name).as_deref(),
                Some("verified" | "verified-empty")
            )
        })
    {
        return Ok(());
    }
    log("stage=data4-legacy detail=importing legacy orphans beside corpus custody".into())?;
    legacy::import(p, &sources[1].db).map_err(|e| format!("prepare DATA-4 legacy custody: {e}"))
}

fn import_memories(
    p: &Paths,
    log: &dyn Fn(String) -> Res<()>,
    batch_size: usize,
) -> Res<Vec<Snapshot>> {
    let already = matches!(
        state(&p.ops, MEMORY).as_deref(),
        Some("verified" | "verified-empty")
    );
    let ops = connect(&p.ops, false)?;
    prepare_ledger(&ops, MEMORY, "memory_records")?;
    let sources = [(OPS, &p.ops), (CORE, &p.db), (CORPUS, &p.corpus)]
        .into_iter()
        .map(|(name, path)| snapshot(p, name, path, already, log))
        .collect::<Res<Vec<_>>>()
        .map_err(|e| format!("prepare DATA-2 memory custody: {e}"))?;
    if !already {
        memories::import(&ops, &sources, log, batch_size)
            .map_err(|e| format!("prepare DATA-2 memory custody: {e}"))?;
    }
    Ok(sources)
}
#[cfg(test)]
#[allow(non_snake_case)]
#[path = "../../tests/ingesta/split.rs"]
mod split;
