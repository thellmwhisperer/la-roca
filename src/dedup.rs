//! Collapse historical sibling sessions. The temporary plan, chosen copies,
//! and their child rows live in a single SQLite snapshot. The normal table
//! triggers maintain the text index. Archived versions stay untouched.
mod exact;
mod opencode;
use crate::{
    Invocation,
    db::{self, Paths},
    ingest, print_json,
};
use rusqlite::{Connection, OptionalExtension, Result as SqlResult};
use serde_json::Value;
use std::{fs, io, path::Path};

fn present(db: &Connection, name: &str) -> SqlResult<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)",
        [name],
        |r| r.get(0),
    )
}
fn ensure_corpus(db: &Connection) -> Result<(), String> {
    let inspect = || -> SqlResult<Option<String>> {
        if !present(db, "plugin_schema")? {
            return Ok(None);
        }
        db.query_row(
            "SELECT plugin_name FROM plugin_schema WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .optional()
    };
    let owner = inspect()
        .map_err(|e| format!("inspect corpus database ownership: {e}"))?
        .unwrap_or_default();
    match owner.as_str() {
        "roca-corpus" => Ok(()),
        "" => Err(
            "the database declares no roca-corpus corpus identity; compact refuses to mutate it"
                .into(),
        ),
        _ => Err(format!(
            "the database belongs to {owner:?}, not the roca-corpus corpus"
        )),
    }
}

pub fn run(c: &Invocation, p: &Paths, ro: bool) -> Result<(), String> {
    if c.name == "dedup" {
        return exact::run(c, p);
    }
    if c.args.len() > 1 {
        return Err(format!(
            "accepts at most 1 arg(s), received {}",
            c.args.len()
        ));
    }
    let apply = c.has("apply");
    if apply && ro {
        return Err("dedup sessions refuses to write in read-only mode".into());
    }
    let path = if let Some(arg) = c.args.first() {
        std::path::absolute(arg).map_err(|e| e.to_string())?
    } else {
        p.data.join("plugins/roca-corpus/roca-corpus.db")
    };
    if c.has("opencode") {
        return opencode::run(c, &path, ro);
    }
    if [
        "undo",
        "backup-sha256",
        "backup-out",
        "backup",
        "expected-manifest",
        "run-id",
        "opencode",
    ]
    .iter()
    .any(|f| c.flag(f).is_some())
    {
        return Err("use --opencode for the verified OpenCode session merge".into());
    }
    let report = collapse(&path, apply)?;
    if c.has("json") {
        print_json(&report)
    } else {
        println!(
            "dedup sessions: {}",
            if apply { "applied" } else { "dry-run" }
        );
        let s = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let list = |v: &Value| {
            v.as_array()
                .unwrap()
                .iter()
                .map(s)
                .collect::<Vec<_>>()
                .join(" ")
        };
        for g in report["groups"].as_array().unwrap() {
            println!(
                "{}: {}; copies [{}]; keep {}; remove [{}]; exchanges to remove {}",
                s(&g["stem"]),
                s(&g["status"]),
                list(&g["session_ids"]),
                s(&g["keep"]),
                list(&g["remove"]),
                g["exchanges_to_remove"]
            );
        }
    }
    Ok(())
}
// The diagnostic lists candidates by stem but counts only rows that the
// dry run would remove. A sibling with a unique child can survive the plan.
pub(crate) fn removable(path: &Path) -> Option<(i64, i64)> {
    let plan = collapse(path, false).ok()?;
    let mut groups = 0;
    let mut extra = 0;
    for group in plan["groups"].as_array()? {
        let count = group["remove"].as_array()?.len() as i64;
        if count > 0 {
            groups += 1;
            extra += count;
        }
    }
    (extra > 0).then_some((groups, extra))
}

fn collapse(path: &Path, apply: bool) -> Result<Value, String> {
    if let Err(e) = fs::metadata(path) {
        let verb = if apply {
            "stat"
        } else {
            "inspect the bundled plugin database header: open"
        };
        let reason = if e.kind() == io::ErrorKind::NotFound {
            "no such file or directory".to_owned()
        } else {
            e.to_string()
        };
        return Err(format!("{verb} {}: {reason}", path.display()));
    }
    let mut db = db::connect(path, !apply)?;
    ensure_corpus(&db)?;
    let err = |e: rusqlite::Error| match e {
        rusqlite::Error::SqliteFailure(code, Some(reason))
            if code.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            format!("constraint failed: {reason} ({})", code.extended_code)
        }
        other => other.to_string(),
    };
    // A read-only database handle still allows writing TEMP tables. Restore
    // this distinction after the general-purpose reader enables query_only.
    if !apply {
        db.execute_batch("PRAGMA query_only=OFF").map_err(err)?
    }
    let tx = db.transaction().map_err(err)?;
    tx.execute_batch(include_str!("dedup/plan.sql"))
        .map_err(err)?;
    let result: String = tx
        .query_row(include_str!("dedup/report.sql"), [apply], |r| r.get(0))
        .map_err(err)?;
    let report = serde_json::from_str(&result).map_err(|e| e.to_string())?;
    if apply {
        move_rows(&tx).map_err(err)?
    }
    tx.commit().map_err(err)?;
    Ok(report)
}

fn move_rows(tx: &Connection) -> SqlResult<()> {
    tx.execute_batch(include_str!("dedup/move.sql"))?;
    let remaps:String=tx.query_row("SELECT json_group_object(old_id,new_id) FROM session_collapse_map WHERE cross_id OR uncontained",[],|r|r.get(0))?;
    if remaps != "{}" {
        ingest::record_remaps(tx, &remaps)?
    }
    // A moved session may already be the canonical target of a still older
    // alias. Point that alias directly at the final surviving row.
    for (table, mapping, build) in [
        ("session_id_remaps", "session_collapse_map", ""),
        (
            "exchange_id_remaps",
            "exchange_collapse_map",
            include_str!("dedup/exchanges.sql"),
        ),
        (
            "thinking_block_id_remaps",
            "thinking_collapse_map",
            include_str!("dedup/thoughts.sql"),
        ),
    ] {
        if !present(tx, table)? {
            continue;
        }
        if !build.is_empty() {
            tx.execute_batch(build)?;
        }
        tx.execute_batch(&format!("UPDATE {table} SET canonical_id =
            (SELECT new_id FROM {mapping} WHERE old_id=canonical_id)
            WHERE canonical_id IN (SELECT old_id FROM {mapping} WHERE new_id IS NOT NULL);
            DELETE FROM {table} WHERE canonical_id IN (SELECT old_id FROM {mapping} WHERE new_id IS NULL);"))?;
    }
    if present(tx, "memories")? {
        // All columns other than row identity, source and timestamp are part
        // of the persisted payload, including future optional columns.
        let mut stmt=tx.prepare("SELECT name FROM pragma_table_info('memories') WHERE name NOT IN ('id','created_at','source_session')")?;
        let mut conditions = String::new();
        for name in stmt.query_map([], |r| r.get::<_, String>(0))? {
            let field = name?.replace('"', "\"\"");
            conditions.push_str(&format!(" AND duplicate.\"{field}\" IS kept.\"{field}\""));
        }
        tx.execute_batch(&format!(
            "CREATE TEMP TABLE memory_collapse_map AS
            SELECT duplicate.id AS old_id, MIN(kept.id) AS new_id FROM memories duplicate
            JOIN session_collapse_map sessions ON duplicate.source_session=sessions.old_id
            JOIN memories kept ON kept.source_session=sessions.new_id{conditions}
            GROUP BY duplicate.id;"
        ))?;
        if present(tx, "memory_id_remaps")? {
            tx.execute_batch(
                "UPDATE memory_id_remaps SET canonical_id =
                (SELECT new_id FROM memory_collapse_map WHERE old_id=canonical_id)
                WHERE canonical_id IN (SELECT old_id FROM memory_collapse_map);",
            )?;
        }
        tx.execute_batch(include_str!("dedup/memories.sql"))?;
    }
    for table in ["thinking_blocks", "tool_uses", "exchanges", "sessions"] {
        tx.execute_batch(&format!(
            "DELETE FROM {table} WHERE session_id IN (SELECT old_id FROM session_collapse_map);"
        ))?;
    }
    Ok(())
}
