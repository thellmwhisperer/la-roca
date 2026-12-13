//! An exact duplicate is certified by the complete ordered payload. A shared
//! identity alone is a conflict for the report, never permission to delete.
use super::{
    Connection, Invocation, OptionalExtension, Path, Paths, Value, db, fs, io, present, print_json,
};
use rusqlite::{TransactionBehavior, params};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

type Result<T> = std::result::Result<T, String>;
type Sessions = BTreeMap<String, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

struct Spec {
    table: &'static str,
    id: &'static str,
    remap: &'static str,
    fts: &'static str,
    identity: &'static [&'static str],
    payload: Vec<String>,
    thinking: bool,
}
struct Mapping {
    table: &'static str,
    old: String,
    keep: String,
    digest: String,
}

fn specs(db: &Connection) -> Result<Vec<Spec>> {
    let mut specs = vec![];
    for (table, id, remap, fts, identity) in [
        (
            "sessions",
            "session_id",
            "session_id_remaps",
            "sessions_fts",
            &["source_agent", "title", "started_at"][..],
        ),
        (
            "exchanges",
            "id",
            "exchange_id_remaps",
            "exchanges_fts",
            &["session_id", "exchange_number"],
        ),
        (
            "thinking_blocks",
            "id",
            "thinking_block_id_remaps",
            "thinking_fts",
            &["session_id", "exchange_number", "full_text"],
        ),
        (
            "memories",
            "id",
            "memory_id_remaps",
            "memories_fts",
            &["layer", "project", "status", "content"],
        ),
    ] {
        if !present(db, table).map_err(err)? {
            continue;
        }
        let mut payload = vec![];
        let mut stmt = db
            .prepare("SELECT name FROM pragma_table_info(?) ORDER BY cid")
            .map_err(err)?;
        for column in stmt
            .query_map([table], |r| r.get::<_, String>(0))
            .map_err(err)?
        {
            let name = column.map_err(err)?;
            if name == id || (table == "memories" && name == "created_at") {
                continue;
            }
            if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err(format!("invalid column name {name:?}"));
            }
            payload.push(name);
        }
        let thinking=table=="thinking_blocks" && db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_index_list('thinking_blocks') WHERE name='idx_thinking_blocks_identity' AND \"unique\"=1)",[],|r|r.get(0)).map_err(err)?;
        specs.push(Spec {
            table,
            id,
            remap,
            fts,
            identity,
            payload,
            thinking,
        });
    }
    Ok(specs)
}

fn expression(fields: &[impl AsRef<str>], sessions: &Sessions) -> String {
    let parts = fields
        .iter()
        .map(|field| {
            let key = field.as_ref();
            if matches!(key, "session_id" | "source_session") && !sessions.is_empty() {
                let mut s = format!("CASE {key}");
                for (old, new) in sessions {
                    s.push_str(&format!(
                        " WHEN '{}' THEN '{}'",
                        old.replace('\'', "''"),
                        new.replace('\'', "''")
                    ));
                }
                format!("{s} ELSE {key} END")
            } else {
                key.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("json_array({parts})")
}

fn count(db: &Connection, q: &str) -> Result<usize> {
    db.query_row(q, [], |r| Ok(r.get::<_, i64>(0)? as usize))
        .map_err(err)
}

fn mappings(db: &Connection, s: &Spec, sessions: &Sessions) -> Result<Vec<Mapping>> {
    let payload = expression(&s.payload, sessions);
    if s.table == "memories" {
        let invalid = count(
            db,
            "SELECT COUNT(*) FROM memories WHERE NOT json_valid(metadata)",
        )?;
        if invalid != 0 {
            return Err(format!(
                "memory exact dedup refuses {invalid} rows with invalid metadata JSON"
            ));
        }
        let late=count(db,&format!("WITH keyed AS (SELECT id,created_at,{payload} AS data FROM memories),
            groups AS (SELECT MIN(id) winner, MIN(created_at) earliest FROM keyed GROUP BY data HAVING COUNT(*)>1)
            SELECT COUNT(*) FROM groups JOIN keyed ON keyed.id=groups.winner WHERE keyed.created_at<>groups.earliest"))?;
        if late != 0 {
            return Err(format!(
                "memory exact dedup refuses {late} groups whose minimum ID is not the earliest row"
            ));
        }
    }
    let (identity, winner) = if s.thinking {
        (
            expression(
                &["session_id", "IFNULL(exchange_number, -1)", "full_text"],
                sessions,
            ),
            "MAX",
        )
    } else {
        (payload.clone(), "MIN")
    };
    let sql=format!("WITH keyed AS (SELECT {} AS record_id, {payload} AS data, {identity} AS k FROM {}),
        ranked AS (SELECT record_id,data,{winner}(record_id) OVER(PARTITION BY k) AS keep FROM keyed)
        SELECT CAST(record_id AS TEXT),CAST(keep AS TEXT),data FROM ranked WHERE record_id<>keep ORDER BY keep,record_id",s.id,s.table);
    let mut stmt = db
        .prepare(&sql)
        .map_err(|e| format!("map exact {} duplicates: {e}", s.table))?;
    stmt.query_map([], |row| {
        let data: String = row.get(2)?;
        Ok(Mapping {
            table: s.table,
            old: row.get(0)?,
            keep: row.get(1)?,
            digest: format!("{:x}", Sha256::digest(data)),
        })
    })
    .map_err(err)?
    .collect::<rusqlite::Result<Vec<_>>>()
    .map_err(err)
}

struct Counts {
    exact: usize,
    grouped: usize,
    losers: usize,
    conflicts: usize,
    ambiguous: usize,
}
fn summarize(db: &Connection, s: &Spec, sessions: &Sessions, maps: &[Mapping]) -> Result<Counts> {
    let exact = maps.iter().map(|m| &m.keep).collect::<BTreeSet<_>>().len();
    let sql=format!("SELECT COUNT(*), COALESCE(SUM(copies),0) FROM (
        SELECT {} k, COUNT(*) copies, COUNT(DISTINCT {}) variants FROM {} GROUP BY k HAVING variants>1)",
        expression(s.identity,sessions),expression(&s.payload,sessions),s.table);
    let (conflicts, ambiguous) = db
        .query_row(&sql, [], |r| {
            Ok((r.get::<_, i64>(0)? as usize, r.get::<_, i64>(1)? as usize))
        })
        .map_err(|e| format!("report ambiguous {} identities: {e}", s.table))?;
    Ok(Counts {
        exact,
        grouped: exact + maps.len(),
        losers: maps.len(),
        conflicts,
        ambiguous,
    })
}
fn inspect(db: &Connection, path: &Path) -> Result<Value> {
    let mut tables = vec![];
    let mut combined = vec![];
    let mut sessions = Sessions::new();
    for s in specs(db)? {
        let before = count(db, &format!("SELECT COUNT(*) FROM {}", s.table))?;
        let initial = mappings(db, &s, &Sessions::new())?;
        let obs = summarize(db, &s, &Sessions::new(), &initial)?;
        let maps = if sessions.is_empty() {
            initial
        } else {
            mappings(db, &s, &sessions)?
        };
        let plan = summarize(db, &s, &sessions, &maps)?;
        if s.table == "sessions" {
            sessions.extend(maps.iter().map(|m| (m.old.clone(), m.keep.clone())))
        }
        combined.extend(maps);
        tables.push(json!({"table":s.table,"before":before,"observed_exact_groups":obs.exact,"observed_grouped_rows":obs.grouped,
            "observed_losers":obs.losers,"observed_ambiguous_groups":obs.conflicts,"observed_ambiguous_rows":obs.ambiguous,
            "apply_exact_groups":plan.exact,"apply_grouped_rows":plan.grouped,"apply_losers":plan.losers,"after":before-plan.losers,
            "post_remap_ambiguous_groups":plan.conflicts,"post_remap_ambiguous_rows":plan.ambiguous}));
    }
    combined.sort_by(|a, b| (a.table, &a.keep, &a.old).cmp(&(b.table, &b.keep, &b.old)));
    let mut digest = Sha256::new();
    for m in combined {
        digest.update(format!(
            "{}\0{}\0{}\0{}\n",
            m.table, m.old, m.keep, m.digest
        ))
    }
    let tables = if tables.is_empty() {
        Value::Null
    } else {
        Value::Array(tables)
    };
    Ok(json!({"path":path,"manifest_sha256":format!("{:x}",digest.finalize()),"tables":tables}))
}
fn reader(path: &Path) -> Result<Connection> {
    if !path.is_file() {
        return Err("unable to open database file: out of memory (14)".into());
    }
    db::connect(path, true)
}
fn report(path: &Path) -> Result<Value> {
    inspect(&reader(path)?, path)
}
fn backup(path: &Path, target: &Path) -> Result<Value> {
    if target.as_os_str().to_string_lossy().trim().is_empty() {
        return Err("a backup destination is required".into());
    }
    if target.exists() {
        return Err(format!(
            "backup destination already exists: {}",
            target.display()
        ));
    }
    let absolute = std::path::absolute(target).map_err(err)?;
    if absolute == path {
        return Err("the backup and source are the same database".into());
    }
    let source = reader(path)?;
    source.execute_batch("PRAGMA query_only=OFF").map_err(err)?;
    source
        .execute("VACUUM INTO ?", [absolute.to_string_lossy()])
        .map_err(|e| format!("VACUUM INTO backup: {e}"))?;
    drop(source);
    let mut v = report(&absolute)?;
    let mut digest = Sha256::new();
    let n = io::copy(&mut fs::File::open(&absolute).map_err(err)?, &mut digest).map_err(err)?;
    v["file_sha256"] = json!(format!("{:x}", digest.finalize()));
    v["bytes"] = json!(n);
    let schema = count(&reader(&absolute)?, "PRAGMA schema_version")?;
    if schema > 0 {
        v["schema_version"] = json!(schema)
    }
    Ok(v)
}
fn persist(db: &Connection, s: &Spec, maps: &[Mapping], run: &str) -> Result<()> {
    for m in maps {
        if s.thinking {
            db.execute(
                "UPDATE thinking_block_id_remaps SET canonical_id=? WHERE canonical_id=?",
                params![m.keep, m.old],
            )
            .map_err(err)?;
        }
        let result = if s.table == "memories" {
            db.execute("INSERT INTO memory_id_remaps(old_id,canonical_id,dedup_run_id,payload_sha256,old_created_at)
                SELECT ?1,?2,?3,?4,created_at FROM memories WHERE id=?1",params![m.old,m.keep,run,m.digest])
        } else {
            db.execute(&format!("INSERT INTO {}(old_id,canonical_id,dedup_run_id,payload_sha256) VALUES (?,?,?,?)",s.remap),params![m.old,m.keep,run,m.digest])
        };
        result.map_err(|e| format!("record {} remap {} -> {}: {e}", s.table, m.old, m.keep))?;
    }
    Ok(())
}
fn remove(db: &Connection, s: &Spec, maps: &[Mapping]) -> Result<()> {
    for m in maps {
        let n = db
            .execute(
                &format!("DELETE FROM {} WHERE {}=?", s.table, s.id),
                [&m.old],
            )
            .map_err(err)?;
        if n != 1 {
            return Err(format!(
                "delete exact {} duplicate {} affected {n} rows",
                s.table, m.old
            ));
        }
    }
    Ok(())
}
fn consolidate(db: &Connection, specs: &[Spec], run: &str) -> Result<()> {
    let none = Sessions::new();
    if let Some(s) = specs.iter().find(|s| s.table == "sessions") {
        let maps = mappings(db, s, &none)?;
        persist(db, s, &maps, run)?;
        if let Some(thinking) = specs.iter().find(|s| s.thinking) {
            let sessions = maps
                .iter()
                .map(|m| (m.old.clone(), m.keep.clone()))
                .collect();
            let eliminated = mappings(db, thinking, &sessions)?;
            persist(db, thinking, &eliminated, run)?;
            remove(db, thinking, &eliminated)?;
        }
        for m in &maps {
            for (t, k) in [
                ("exchanges", "session_id"),
                ("thinking_blocks", "session_id"),
                ("tool_uses", "session_id"),
                ("memories", "source_session"),
            ] {
                if db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name=?)",
                        [t, k],
                        |r| r.get::<_, bool>(0),
                    )
                    .map_err(err)?
                {
                    db.execute(
                        &format!("UPDATE {t} SET {k}=? WHERE {k}=?"),
                        params![m.keep, m.old],
                    )
                    .map_err(|e| format!("remap {t}.{k} {}: {e}", m.old))?;
                }
            }
        }
        remove(db, s, &maps)?;
    }
    for s in specs.iter().filter(|s| s.table != "sessions") {
        let maps = mappings(db, s, &none)?;
        if s.table == "memories" {
            for m in &maps {
                db.execute(
                    "UPDATE memories SET supersedes=? WHERE supersedes=?",
                    params![m.keep, m.old],
                )
                .map_err(err)?;
            }
        }
        persist(db, s, &maps, run)?;
        remove(db, s, &maps)?;
    }
    Ok(())
}
fn verify(db: &Connection, specs: &[Spec]) -> Result<()> {
    for s in specs {
        let table = s.table;
        let fts = s.fts;
        if present(db, fts).map_err(err)? {
            db.execute_batch(&format!("INSERT INTO {fts}({fts}) VALUES ('rebuild')"))
                .map_err(err)?;
            let rows = count(db, &format!("SELECT count(*) FROM {table}"))?;
            let indexed = count(db, &format!("SELECT count(*) FROM {fts}"))?;
            if rows != indexed {
                return Err(format!(
                    "acceptance: {table}/FTS parity is {rows}/{indexed}"
                ));
            }
        }
        let name = format!("idx_{table}_exact_payload");
        let args = s
            .payload
            .iter()
            .map(|f| {
                format!(
                    "typeof({f}),CASE WHEN typeof({f}) = 'text' THEN CAST({f} AS BLOB) ELSE {f} END"
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let ddl = format!("CREATE UNIQUE INDEX {name} ON {table}(roca_payload_hash({args}))");
        let current: Option<String> = db
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='index' AND name=?",
                [&name],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)?;
        let normalized = |q: &str| {
            q.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
        };
        if !current
            .as_deref()
            .is_some_and(|q| normalized(q) == normalized(&ddl))
        {
            db.execute_batch(&format!("DROP INDEX IF EXISTS {name};{ddl}"))
                .map_err(err)?;
        }
        let groups = count(
            db,
            &format!(
                "SELECT COUNT(*) FROM (SELECT {} k FROM {table} GROUP BY k HAVING COUNT(*)>1)",
                expression(&s.payload, &Sessions::new())
            ),
        )?;
        if groups > 0 {
            return Err(format!(
                "acceptance: {table} still has {groups} exact duplicate groups"
            ));
        }
        let chained = count(
            db,
            &format!(
                "SELECT COUNT(*) FROM {} a JOIN {} b ON CAST(b.old_id AS TEXT)=CAST(a.canonical_id AS TEXT)",
                s.remap, s.remap
            ),
        )?;
        if chained > 0 {
            return Err(format!(
                "acceptance: {} contains {chained} chained remaps",
                s.remap
            ));
        }
        if table == "memories" {
            let n = count(
                db,
                "SELECT COUNT(*) FROM memories m WHERE m.supersedes IS NOT NULL AND NOT EXISTS (SELECT 1 FROM memories parent WHERE parent.id=m.supersedes)",
            )?;
            if n > 0 {
                return Err(format!(
                    "acceptance: memories has {n} orphaned supersedes references"
                ));
            }
        }
    }
    if count(db, "SELECT count(*) FROM pragma_foreign_key_check")? > 0 {
        return Err("acceptance: foreign_key_check reported a violation".into());
    }
    let errors = db
        .prepare("PRAGMA integrity_check")
        .map_err(err)?
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    if errors != ["ok"] {
        return Err(format!("acceptance: integrity_check = {errors:?}"));
    }
    Ok(())
}
fn apply(path: &Path, c: &Invocation) -> Result<Value> {
    let expected = c
        .flag("expected-manifest")
        .filter(|s| !s.trim().is_empty())
        .ok_or("apply requires the exact dry-run manifest SHA-256")?;
    let backup = c
        .flag("backup")
        .filter(|s| !s.trim().is_empty())
        .ok_or("apply requires a verified VACUUM INTO backup")?;
    if std::path::absolute(backup).map_err(err)? == path {
        return Err("the backup and apply target are the same database".into());
    }
    let original = report(Path::new(backup))
        .map_err(|e| format!("open the pre-apply backup read-only: {e}"))?;
    let validate = |r: &Value, prefix: &str| -> Result<()> {
        let actual = r["manifest_sha256"].as_str().unwrap();
        if actual == expected {
            Ok(())
        } else {
            Err(format!(
                "{prefix} manifest is {actual}, expected {expected}"
            ))
        }
    };
    validate(&original, "backup")?;
    let mut conn = db::connect(path, false)?;
    validate(&inspect(&conn, path)?, "dedup drift gate: database")?;
    let run = c
        .flag("run-id")
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            chrono::Utc::now()
                .format("dedup-%Y%m%dT%H%M%S.%9fZ")
                .to_string()
        });
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(err)?;
    validate(
        &inspect(&tx, path)?,
        "dedup drift gate under write lock: database",
    )?;
    let specs = specs(&tx)?;
    for statement in include_str!("../ingest/sql/remap_schema.sql")
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if statement.contains(" dedup_runs (") || specs.iter().any(|s| statement.contains(s.remap))
        {
            tx.execute_batch(statement).map_err(err)?;
        }
    }
    tx.execute_batch("DROP INDEX IF EXISTS idx_exchanges_session_number")
        .map_err(err)?;
    tx.execute(
        "INSERT INTO dedup_runs(run_id,manifest_sha256,started_at) VALUES (?,?,datetime('now'))",
        params![run, expected],
    )
    .map_err(|e| format!("record dedup run: {e}"))?;
    consolidate(&tx, &specs, &run)?;
    verify(&tx, &specs)?;
    tx.execute(
        "UPDATE dedup_runs SET committed_at=datetime('now') WHERE run_id=?",
        [&run],
    )
    .map_err(err)?;
    tx.commit().map_err(err)?;
    report(path)
}
pub(super) fn run(c: &Invocation, p: &Paths) -> Result<()> {
    let targets = if c.args.is_empty() {
        vec![
            p.data.join("plugins/roca-corpus/roca-corpus.db"),
            p.data.join("plugins/roca-ops/roca-ops.db"),
        ]
    } else {
        c.args
            .iter()
            .map(std::path::absolute)
            .collect::<io::Result<Vec<PathBuf>>>()
            .map_err(err)?
    };
    let applying = c.has("apply");
    let out = c.flag("backup-out").filter(|s| !s.is_empty());
    if applying && targets.len() != 1 {
        return Err("dedup apply accepts exactly one physical database per transaction".into());
    }
    if out.is_some() && targets.len() != 1 {
        return Err("--backup-out accepts exactly one physical database".into());
    }
    let mut document = json!({});
    let mode = if applying { "applied" } else { "dry-run" };
    if applying {
        let path = &targets[0];
        if !path.ends_with("roca-corpus/roca-corpus.db") && !path.ends_with("roca-ops/roca-ops.db")
        {
            return Err("dedup apply is restricted to the federated roca-corpus and roca-ops databases; the legacy roca.db is read-only evidence".into());
        }
        document["databases"] = json!([apply(path, c)?]);
    } else {
        let reports = targets
            .iter()
            .map(|p| report(p))
            .collect::<Result<Vec<_>>>()?;
        if let Some(out) = out {
            let copy = backup(&targets[0], Path::new(out))?;
            if copy["manifest_sha256"] != reports[0]["manifest_sha256"] {
                return Err(format!(
                    "backup drifted while it was created: {} != {}",
                    copy["manifest_sha256"].as_str().unwrap(),
                    reports[0]["manifest_sha256"].as_str().unwrap()
                ));
            }
            document["backup"] = copy;
        }
        document["databases"] = Value::Array(reports);
    }
    document["mode"] = json!(mode);
    if c.has("json") {
        print_json(&document);
        return Ok(());
    }
    println!("dedup: {mode}");
    for db in document["databases"].as_array().unwrap() {
        println!("database: {}", db["path"].as_str().unwrap());
        println!(
            "manifest_sha256: {}",
            db["manifest_sha256"].as_str().unwrap()
        );
        for t in db["tables"].as_array().into_iter().flatten() {
            println!(
                "  {}: observed exact groups={} grouped={} losers={}; observed ambiguous identity groups={} rows={}",
                t["table"].as_str().unwrap(),
                t["observed_exact_groups"],
                t["observed_grouped_rows"],
                t["observed_losers"],
                t["observed_ambiguous_groups"],
                t["observed_ambiguous_rows"]
            );
            println!(
                "    apply after session remap: exact groups={} grouped={} losers={} before={} after={}; remaining ambiguous groups={} rows={}",
                t["apply_exact_groups"],
                t["apply_grouped_rows"],
                t["apply_losers"],
                t["before"],
                t["after"],
                t["post_remap_ambiguous_groups"],
                t["post_remap_ambiguous_rows"]
            );
        }
    }
    if let Some(b) = document.get("backup") {
        println!(
            "backup: {} (read-only reopen and manifest verified)",
            b["path"].as_str().unwrap()
        );
        println!(
            "  sha256={} bytes={} schema_version={}",
            b["file_sha256"].as_str().unwrap(),
            b["bytes"],
            b["schema_version"]
        );
    }
    if !applying {
        println!(
            "drift gate: pass the database manifest exactly with --apply --expected-manifest, plus --backup"
        )
    }
    Ok(())
}
