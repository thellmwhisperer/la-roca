//! The manifest covers the selected sessions and all their live children.
//! Unrelated ingest activity does not invalidate a reviewed snapshot.
use super::{Connection, Invocation, Path, Value, db, ensure_corpus, print_json};
use serde_json::json;
use sha2::{Digest, Sha256};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn count(db: &Connection, sql: &str) -> Result<i64> {
    Ok(db.query_row(sql, [], |r| r.get(0))?)
}

fn plan(db: &Connection) -> Result<Value> {
    db.execute_batch(include_str!("opencode_plan.sql"))?;
    let mut stats = json!({});
    for (key, sql) in [
        ("pairs", "SELECT count(*) FROM oc_pair"),
        (
            "unpaired",
            "SELECT count(*) FROM sessions s WHERE source_agent='opencode' AND session_id GLOB 'opencode:*' AND session_id<>'opencode:'||json_extract(metadata,'$.native_session_id') AND NOT EXISTS(SELECT 1 FROM oc_pair p WHERE p.old=s.session_id)",
        ),
        (
            "missing_message",
            "SELECT count(*) FROM oc_msg m JOIN oc_pair p ON m.sid=p.old LEFT JOIN oc_turn t ON t.old=m.sid AND t.num=m.num WHERE t.target IS NULL",
        ),
        (
            "missing_row",
            "SELECT count(*) FROM oc_turn t WHERE NOT EXISTS(SELECT 1 FROM exchanges e WHERE e.session_id=t.old AND e.exchange_number=t.num)",
        ),
        (
            "duplicate_numbers",
            "SELECT count(*) FROM (SELECT target FROM oc_x WHERE target IS NOT NULL GROUP BY target HAVING count(*)>1)",
        ),
        (
            "extra_human",
            "SELECT count(*) FROM oc_x x JOIN exchanges a ON a.id=x.id JOIN exchanges b ON b.id=x.target WHERE coalesce(a.human_text,'')<>'' AND a.human_text IS NOT b.human_text",
        ),
        (
            "extra_agent",
            "SELECT count(*) FROM oc_x x JOIN exchanges a ON a.id=x.id JOIN exchanges b ON b.id=x.target WHERE coalesce(a.agent_text,'')<>'' AND a.agent_text IS NOT b.agent_text",
        ),
        (
            "different_agent",
            "SELECT count(*) FROM oc_x x JOIN exchanges a ON a.id=x.id JOIN exchanges b ON b.id=x.target WHERE coalesce(a.agent_text,'')<>'' AND coalesce(b.agent_text,'')<>'' AND a.agent_text<>b.agent_text",
        ),
        (
            "text_conflicts",
            "SELECT count(*) FROM oc_x x JOIN exchanges a ON a.id=x.id JOIN exchanges b ON b.id=x.target WHERE (coalesce(a.human_text,'')<>'' AND coalesce(b.human_text,'')<>'' AND replace(a.human_text,char(10),'')<>replace(b.human_text,char(10),'')) OR (coalesce(a.agent_text,'')<>'' AND coalesce(b.agent_text,'')<>'' AND replace(a.agent_text,char(10),'')<>replace(b.agent_text,char(10),''))",
        ),
        (
            "legacy_thoughts",
            "SELECT count(*) FROM oc_turn t JOIN thinking_blocks a ON a.session_id=t.old AND a.exchange_number=t.num WHERE t.target IS NULL",
        ),
        (
            "legacy_tools",
            "SELECT count(*) FROM oc_turn t JOIN tool_uses a ON a.session_id=t.old AND a.exchange_number=t.num WHERE t.target IS NULL",
        ),
        (
            "memories",
            "SELECT count(*) FROM memories WHERE source_session IN (SELECT old FROM oc_pair)",
        ),
        (
            "parent_refs",
            "SELECT count(*) FROM sessions WHERE json_valid(metadata) AND json_extract(metadata,'$.parent_session_id') IN (SELECT old FROM oc_pair)",
        ),
    ] {
        stats[key] = count(db, sql)?.into();
    }
    let mut sha = Sha256::new();
    sha.update(include_bytes!("opencode_plan.sql"));
    sha.update(serde_json::to_vec(&stats)?);
    for (name, fk, pk, action) in [
        ("sessions", "session_id", "session_id", "oc_pair"),
        ("exchanges", "session_id", "id", "oc_x"),
        ("thinking_blocks", "session_id", "id", "oc_b"),
        ("tool_uses", "session_id", "id", "oc_t"),
        ("memories", "source_session", "id", ""),
    ] {
        let sql = format!(
            "SELECT roca_payload_hash({}) FROM {name} a WHERE a.{fk} IN (SELECT sid FROM oc_scope) ORDER BY a.{pk}",
            fields(db, name, "a")?
        );
        let mut stmt = db.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        sha.update(name.as_bytes());
        while let Some(r) = rows.next()? {
            sha.update(r.get_ref(0)?.as_str()?.as_bytes());
        }
        if !action.is_empty() && name != "sessions" {
            let expected = count(
                db,
                &format!(
                    "SELECT count(*) FROM {name} WHERE session_id IN (SELECT old FROM oc_pair)"
                ),
            )?;
            let planned = count(db, &format!("SELECT count(*) FROM {action}"))?;
            let moved = count(
                db,
                &format!("SELECT count(*) FROM {action} WHERE target IS NULL"),
            )?;
            stats[name] = json!({"old":expected,"unresolved":expected-planned,"move":moved,"merge":planned-moved});
        }
    }
    let mut stmt = db.prepare("SELECT * FROM oc_counts ORDER BY old")?;
    let pairs = stmt
        .query_map([], |r| {
            let counts = |i| -> rusqlite::Result<[i64; 3]> {
                Ok([r.get(i)?, r.get(i + 1)?, r.get(8 + (i - 2) / 2)?])
            };
            Ok(
                json!({"old":r.get::<_,String>(0)?,"keep":r.get::<_,String>(1)?,
            "exchanges":counts(2)?,"thinking_blocks":counts(4)?,"tool_uses":counts(6)?}),
            )
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    sha.update(serde_json::to_vec(&pairs)?);
    Ok(
        json!({"manifest_sha256":format!("{:x}",sha.finalize()),"stats":stats,"counts":["old","native","added"],"pairs":pairs}),
    )
}
fn fields(db: &Connection, table: &str, alias: &str) -> Result<String> {
    let mut stmt = db.prepare("SELECT name FROM pragma_table_info(?) ORDER BY cid")?;
    let cols = stmt
        .query_map([table], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(cols
        .iter()
        .map(|k| format!("{alias}.\"{}\"", k.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(","))
}
fn inspect(path: &Path) -> Result<Value> {
    let mut conn = db::connect(path, true)?;
    ensure_corpus(&conn)?;
    conn.execute_batch("PRAGMA query_only=OFF; PRAGMA temp_store=MEMORY;")?;
    let tx = conn.transaction()?;
    plan(&tx)
}
fn check_manifest(v: &Value, expected: &str) -> Result<()> {
    if expected.len() != 64 || v["manifest_sha256"] != expected {
        return Err("OpenCode manifest mismatch, repeat the dry run".into());
    }
    Ok(())
}
fn snapshot(path: &Path, out: &Path, expected: &str) -> Result<Value> {
    use roca::platform::fs::OpenOptionsExt;
    use std::{fs, io};
    let dest = std::path::absolute(out)?;
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&dest)?;
    let db = db::connect(path, true)?;
    ensure_corpus(&db)?;
    db.execute_batch("PRAGMA query_only=OFF; PRAGMA temp_store=MEMORY;")?;
    db.execute("VACUUM INTO ?", [dest.to_string_lossy()])?;
    file.sync_all()?;
    drop(db);
    let copy = inspect(&dest)?;
    check_manifest(&copy, expected)?;
    let check: String =
        db::connect(&dest, true)?.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if check != "ok" {
        return Err(format!("backup check: {check}").into());
    }
    let mut sha = Sha256::new();
    let bytes = io::copy(&mut fs::File::open(&dest)?, &mut sha)?;
    Ok(
        json!({"path":dest,"file_sha256":format!("{:x}",sha.finalize()),"bytes":bytes,"quick_check":check,"manifest_sha256":expected}),
    )
}
fn execute(c: &Invocation, path: &Path, ro: bool) -> Result<Value> {
    if !path.is_file() {
        return Err("expected an existing corpus".into());
    }
    if c.has("apply") && c.has("undo") {
        return Err("choose apply or undo".into());
    }
    if ro && (c.has("apply") || c.has("undo") || c.flag("backup-out").is_some()) {
        return Err("OpenCode writes disabled in read-only mode".into());
    }
    if c.has("apply") || c.has("undo") {
        return write(c, path);
    }
    if c.flag("backup").is_some() || c.flag("run-id").is_some() {
        return Err("use --apply for an existing backup and run ID".into());
    }
    let mut report = inspect(path)?;
    if let Some(sha) = c.flag("expected-manifest") {
        check_manifest(&report, sha)?;
    }
    if let Some(out) = c.flag("backup-out") {
        report["backup"] = snapshot(
            path,
            Path::new(out),
            report["manifest_sha256"].as_str().unwrap(),
        )?;
    }
    report["applied"] = json!(false);
    Ok(report)
}
pub(super) fn run(c: &Invocation, path: &Path, ro: bool) -> std::result::Result<(), String> {
    let v = execute(c, path, ro).map_err(|e| e.to_string())?;
    print_json(&v);
    Ok(())
}
use roca::platform::fs::MetadataExt;
use rusqlite::{TransactionBehavior, params};

const REMAPS: [(&str, &str, &str, &str, &str); 4] = [
    ("sessions", "session_id_remaps", "oc_pair", "old", "keep"),
    ("exchanges", "exchange_id_remaps", "oc_x", "id", "target"),
    (
        "thinking_blocks",
        "thinking_block_id_remaps",
        "oc_b",
        "id",
        "target",
    ),
    ("tool_uses", "tool_use_id_remaps", "oc_t", "id", "target"),
];

fn scope_hash(db: &Connection) -> Result<String> {
    let mut sha = Sha256::new();
    for (name, fk, pk) in [
        ("sessions", "session_id", "session_id"),
        ("exchanges", "session_id", "id"),
        ("thinking_blocks", "session_id", "id"),
        ("tool_uses", "session_id", "id"),
        ("memories", "source_session", "id"),
    ] {
        let sql = format!(
            "SELECT roca_payload_hash({}) FROM {name} a WHERE a.{fk} IN (SELECT sid FROM oc_scope) ORDER BY a.{pk}",
            fields(db, name, "a")?
        );
        let mut stmt = db.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        sha.update(name.as_bytes());
        while let Some(r) = rows.next()? {
            sha.update(r.get_ref(0)?.as_str()?.as_bytes());
        }
    }
    Ok(format!("{:x}", sha.finalize()))
}

fn save_links(db: &Connection, run: &str, expected: &str) -> Result<()> {
    db.execute_batch(include_str!("../ingest/sql/remap_schema.sql"))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS tool_use_id_remaps (
        old_id INTEGER PRIMARY KEY,canonical_id INTEGER NOT NULL,
        dedup_run_id TEXT NOT NULL REFERENCES dedup_runs(run_id),payload_sha256 TEXT NOT NULL,
        mapped_at TEXT NOT NULL DEFAULT (datetime('now')));
        CREATE TABLE IF NOT EXISTS opencode_merges (
          run_id TEXT PRIMARY KEY REFERENCES dedup_runs(run_id),post_sha TEXT,undone_at TEXT);
        CREATE TABLE IF NOT EXISTS opencode_prior_refs(
          run_id TEXT,kind TEXT,ref TEXT,prior TEXT,PRIMARY KEY(run_id,kind,ref));",
    )?;
    db.execute(
        "INSERT INTO dedup_runs(run_id,manifest_sha256,started_at) VALUES (?,?,datetime('now'))",
        [run, expected],
    )?;
    db.execute("INSERT INTO opencode_merges(run_id) VALUES(?)", [run])?;
    db.execute("INSERT INTO opencode_prior_refs SELECT ?,'parent',s.session_id,p.old FROM sessions s
        JOIN oc_pair p ON json_valid(s.metadata) AND json_extract(s.metadata,'$.parent_session_id')=p.old",[run])?;
    for (name, table, map, old, dest) in REMAPS {
        let pk = if name == "sessions" {
            "session_id"
        } else {
            "id"
        };
        db.execute_batch(&format!(
            "CREATE INDEX IF NOT EXISTS idx_{table}_canonical ON {table}(canonical_id)"
        ))?;
        db.execute(
            &format!(
                "INSERT INTO opencode_prior_refs SELECT ?,'{table}',a.old_id,a.canonical_id
            FROM {table} a JOIN {map} m ON a.canonical_id=m.{old} WHERE m.{dest} IS NOT NULL"
            ),
            [run],
        )?;
        db.execute_batch(&format!(
            "UPDATE {table} AS a SET canonical_id=m.{dest} FROM {map} m
            WHERE a.canonical_id=m.{old} AND m.{dest} IS NOT NULL"
        ))?;
        db.execute(
            &format!(
                "INSERT INTO {table}(old_id,canonical_id,dedup_run_id,payload_sha256)
            SELECT m.{old},m.{dest},?,roca_payload_hash({}) FROM {map} m JOIN {name} a
              ON a.{pk}=m.{old} WHERE m.{dest} IS NOT NULL",
                fields(db, name, "a")?
            ),
            [run],
        )?;
    }
    Ok(())
}

fn validate_plan(r: &Value) -> Result<()> {
    let s = &r["stats"];
    if s["pairs"] == 0
        || [
            "unpaired",
            "missing_message",
            "missing_row",
            "text_conflicts",
        ]
        .iter()
        .any(|k| s[k] != 0)
        || ["exchanges", "thinking_blocks", "tool_uses"]
            .iter()
            .any(|k| s[k]["unresolved"] != 0)
    {
        return Err("no complete unambiguous OpenCode merge plan".into());
    }
    Ok(())
}

fn verify_rows(db: &Connection) -> Result<()> {
    if count(
        db,
        "SELECT count(*) FROM sessions WHERE session_id IN (SELECT old FROM oc_pair)",
    )? != 0
        || count(
            db,
            "SELECT count(*) FROM memories WHERE source_session IN (SELECT old FROM oc_pair)",
        )? != 0
        || count(
            db,
            "SELECT count(*) FROM sessions WHERE json_valid(metadata) AND json_extract(metadata,'$.parent_session_id') IN (SELECT old FROM oc_pair)",
        )? != 0
    {
        return Err("an obsolete session reference survived".into());
    }
    for (name, key) in [
        ("exchanges", "x"),
        ("thinking_blocks", "b"),
        ("tool_uses", "t"),
    ] {
        if count(db,&format!("SELECT count(*) FROM oc_counts p WHERE
           (SELECT count(*) FROM {name} WHERE session_id=p.keep)<>p.keep_{key}+p.add_{key}
           OR EXISTS(SELECT 1 FROM {name} WHERE session_id=p.old)"))?!=0 ||
           count(db,&format!("SELECT count(*) FROM oc_{key} m LEFT JOIN {name} x ON x.id=coalesce(m.target,m.id)
               WHERE x.id IS NULL OR x.session_id IS NOT m.keep OR x.exchange_number IS NOT m.dest"))?!=0 {
            return Err(format!("{name} per-session verification failed").into());
        }
    }
    Ok(())
}

// Rows transferred with their own IDs must remain byte-for-byte identical
// except for the two coordinates that identify the surviving parent turn.
fn moved_hash(db: &Connection) -> Result<String> {
    let mut sha = Sha256::new();
    for (table, map) in [
        ("exchanges", "oc_x"),
        ("thinking_blocks", "oc_b"),
        ("tool_uses", "oc_t"),
    ] {
        let mut stmt=db.prepare("SELECT name FROM pragma_table_info(?) WHERE name NOT IN ('session_id','exchange_number') ORDER BY cid")?;
        let columns = stmt
            .query_map([table], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let fields = columns
            .iter()
            .map(|k| format!("a.\"{}\"", k.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(",");
        let mut stmt=db.prepare(&format!("SELECT roca_payload_hash({fields}) FROM {map} m JOIN {table} a ON a.id=m.id WHERE m.target IS NULL ORDER BY m.id"))?;
        let mut rows = stmt.query([])?;
        sha.update(table.as_bytes());
        while let Some(row) = rows.next()? {
            sha.update(row.get_ref(0)?.as_str()?.as_bytes());
        }
    }
    Ok(format!("{:x}", sha.finalize()))
}
fn merge(db: &Connection, run: &str, expected: &str) -> Result<Value> {
    let mut r = plan(db)?;
    check_manifest(&r, expected)?;
    validate_plan(&r)?;
    // Every mapped transcript must fit a single native row. Never infer this
    // from the exchange number or discard conflicting non-empty text.
    if count(db,"SELECT count(*) FROM (SELECT x.target FROM oc_x x JOIN exchanges e ON e.id=x.id
        WHERE x.target IS NOT NULL GROUP BY x.target HAVING count(DISTINCT nullif(e.human_text,''))>1 OR count(DISTINCT nullif(e.agent_text,''))>1)")?!=0 {
        return Err("multiple incompatible texts for one message".into());
    }
    let preserved = moved_hash(db)?;
    save_links(db, run, expected)?;
    // Whitespace differences are equivalent for alignment, but the original
    // line breaks are still recoverable independently of the full snapshot.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS opencode_text_variants(
        run_id TEXT REFERENCES opencode_merges(run_id),old_id INTEGER,canonical_id INTEGER,
        human_text TEXT,agent_text TEXT,PRIMARY KEY(run_id,old_id));",
    )?;
    let variants=db.execute("INSERT INTO opencode_text_variants
        SELECT ?,x.id,x.target,a.human_text,a.agent_text FROM oc_x x
        JOIN exchanges a ON a.id=x.id JOIN exchanges b ON b.id=x.target
        WHERE (coalesce(a.human_text,'')<>'' AND coalesce(b.human_text,'')<>'' AND a.human_text<>b.human_text)
        OR (coalesce(a.agent_text,'')<>'' AND coalesce(b.agent_text,'')<>'' AND a.agent_text<>b.agent_text)",[run])?;
    r["text_variants"] = variants.into();
    db.execute_batch(include_str!("opencode_apply.sql"))?;
    verify_rows(db)?;
    if moved_hash(db)? != preserved {
        return Err("transferred payload mismatch".into());
    }
    r["moved_payload_sha256"] = json!(preserved);
    let sha = scope_hash(db)?;
    db.execute(
        "UPDATE opencode_merges SET post_sha=? WHERE run_id=?",
        params![sha, run],
    )?;
    db.execute(
        "UPDATE dedup_runs SET committed_at=datetime('now') WHERE run_id=?",
        [run],
    )?;
    r["post_sha256"] = json!(sha);
    r["applied"] = true.into();
    r["run_id"] = run.into();
    Ok(r)
}
fn write(c: &Invocation, path: &Path) -> Result<Value> {
    if c.flag("backup-out").is_some() {
        return Err("create the backup in a separate dry run".into());
    }
    let required = |k| {
        c.flag(k)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("missing --{k}"))
    };
    let expected = required("expected-manifest")?;
    let run = required("run-id")?;
    let backup = Path::new(required("backup")?);
    let orig = path.metadata()?;
    let b = backup.metadata()?;
    if (orig.dev(), orig.ino()) == (b.dev(), b.ino()) {
        return Err("backup must be independent".into());
    }
    if let Some(sha) = c.flag("backup-sha256") {
        let mut actual = Sha256::new();
        std::io::copy(&mut std::fs::File::open(backup)?, &mut actual)?;
        if sha != format!("{:x}", actual.finalize()) {
            return Err("backup SHA-256 mismatch".into());
        }
    }
    let copy = inspect(backup)?;
    check_manifest(&copy, expected)?;
    validate_plan(&copy)?;
    let mut conn = db::connect(path, false)?;
    ensure_corpus(&conn)?;
    conn.execute_batch(
        "PRAGMA temp_store=MEMORY; PRAGMA synchronous=FULL; PRAGMA cache_size=-131072;",
    )?;
    if c.has("undo") {
        conn.execute(
            "ATTACH DATABASE ? AS snapshot",
            [crate::readonly::ro_uri(&std::path::absolute(backup)?)],
        )?;
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = if c.has("undo") {
        undo(&tx, run, expected, &copy)?
    } else {
        merge(&tx, run, expected)?
    };
    tx.commit()?;
    Ok(result)
}

// Restore only the affected session set. Refuse to overwrite later ingestion,
// even when the operator supplies an otherwise valid full-database backup.
fn undo(db: &Connection, run: &str, expected: &str, backup: &Value) -> Result<Value> {
    let post:String=db.query_row("SELECT post_sha FROM opencode_merges m JOIN dedup_runs d USING(run_id)
        WHERE m.run_id=? AND d.manifest_sha256=? AND m.undone_at IS NULL AND d.committed_at IS NOT NULL",
        [run,expected],|r|r.get(0))?;
    db.execute_batch(
        "CREATE TEMP TABLE oc_scope(sid TEXT PRIMARY KEY);
                      CREATE TEMP TABLE oc_before(old TEXT PRIMARY KEY,keep TEXT UNIQUE);",
    )?;
    db.execute(
        "INSERT INTO oc_before SELECT json_extract(value,'$.old'),json_extract(value,'$.keep')
        FROM json_each(?)",
        [backup["pairs"].to_string()],
    )?;
    db.execute_batch(
        "INSERT INTO oc_scope SELECT old FROM oc_before UNION ALL SELECT keep FROM oc_before;",
    )?;
    if post != scope_hash(db)? {
        return Err("OpenCode scope changed after the merge; cannot undo safely".into());
    }
    db.execute_batch("PRAGMA defer_foreign_keys=ON;
        INSERT INTO main.sessions(rowid,session_id,source_agent,project,started_at,ended_at,duration_minutes,title,metadata,source_surface,machine)
        SELECT rowid,session_id,source_agent,project,started_at,ended_at,duration_minutes,title,metadata,source_surface,machine
        FROM snapshot.sessions WHERE session_id IN (SELECT old FROM oc_before);")?;
    for (_, table, _, _, _) in REMAPS {
        db.execute(
            &format!("DELETE FROM main.{table} WHERE dedup_run_id=?"),
            [run],
        )?;
        db.execute(
            &format!(
                "UPDATE main.{table} AS a SET canonical_id=r.prior
            FROM opencode_prior_refs r WHERE r.run_id=? AND r.kind='{table}' AND a.old_id=r.ref"
            ),
            [run],
        )?;
    }
    let expected_refs: i64 = db.query_row(
        "SELECT count(*) FROM opencode_prior_refs WHERE run_id=? AND kind='parent'",
        [run],
        |r| r.get(0),
    )?;
    let refs = db.execute(
        "UPDATE main.sessions AS s SET metadata=json_set(s.metadata,'$.parent_session_id',r.prior)
        FROM opencode_prior_refs r JOIN oc_before o ON o.old=r.prior
        WHERE r.run_id=? AND r.kind='parent' AND s.session_id=r.ref AND
        json_extract(s.metadata,'$.parent_session_id')=o.keep",
        [run],
    )?;
    if refs as i64 != expected_refs {
        return Err("parent links changed after merge".into());
    }
    db.execute_batch("UPDATE main.memories AS m SET source_session=b.source_session,source_sequence=b.source_sequence
        FROM snapshot.memories b WHERE m.id=b.id AND b.source_session IN (SELECT old FROM oc_before);")?;
    for table in ["tool_uses", "thinking_blocks", "exchanges"] {
        db.execute_batch(&format!("DELETE FROM main.{table} WHERE session_id IN (SELECT sid FROM oc_scope);
            INSERT INTO main.{table} SELECT * FROM snapshot.{table} WHERE session_id IN (SELECT sid FROM oc_scope);"))?;
    }
    db.execute_batch("DROP TABLE temp.oc_scope;")?;
    db.execute("DELETE FROM opencode_text_variants WHERE run_id=?", [run])?;
    let restored = plan(db)?;
    check_manifest(&restored, expected)?;
    db.execute(
        "UPDATE opencode_merges SET undone_at=datetime('now') WHERE run_id=?",
        [run],
    )?;
    Ok(
        json!({"undone":true,"run_id":run,"restored_manifest":expected,"pairs":restored["stats"]["pairs"]}),
    )
}

#[cfg(test)]
mod tests;
