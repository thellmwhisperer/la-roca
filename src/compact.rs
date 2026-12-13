//! Verify the storage law before vacuuming a current corpus. A core database
//! has the same names for four tables. Those names do not prove ownership.
use crate::{
    Invocation,
    db::{self, Paths},
    print_json,
    sql::err,
};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn size(path: &Path) -> Result<i64, String> {
    let len = fs::metadata(path)
        .map_err(|e| {
            format!(
                "measure corpus database: stat {}: {}",
                path.display(),
                e.to_string()
                    .split(" (os error")
                    .next()
                    .unwrap_or("")
                    .to_lowercase()
            )
        })?
        .len();
    let mut wal = path.as_os_str().to_os_string();
    wal.push("-wal");
    let len = match fs::metadata(wal) {
        Ok(m) => len + m.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => len,
        Err(e) => return Err(format!("measure corpus database WAL: {e}")),
    };
    Ok(len as i64)
}

fn count(db: &rusqlite::Connection, table: &str) -> Result<i64, String> {
    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .map_err(err)
}

pub fn run(c: &Invocation, p: &Paths, ro: bool) -> Result<(), String> {
    if c.args.len() > 1 {
        return Err(format!(
            "accepts at most 1 arg(s), received {}",
            c.args.len()
        ));
    }
    if ro {
        return Err("compact refuses to write in read-only mode".into());
    }
    let target = match c.args.first() {
        Some(path) => std::path::absolute(PathBuf::from(path)).map_err(err)?,
        None => {
            p.db.parent()
                .unwrap_or(Path::new("."))
                .join("plugins/roca-corpus/roca-corpus.db")
        }
    };
    let before = size(&target)?;
    let first = db::connect(&target, true)?;
    if !first.table_exists(None, "plugin_schema").map_err(err)? {
        return Err(
            "the database declares no roca-corpus corpus identity; compact refuses to mutate it"
                .into(),
        );
    }
    let (owner, version) = first
        .query_row(
            "SELECT plugin_name,schema_version FROM plugin_schema WHERE singleton=1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .map_err(err)?;
    if version != 9 {
        return Err(format!(
            "refusing to migrate roca-corpus from schema {version} to 9: this binary did not install this home (set ROCA_ALLOW_HOME_MIGRATE=1 to override)"
        ));
    }
    if owner != "roca-corpus" {
        return Err(format!(
            "the database belongs to {owner:?}, not the roca-corpus corpus"
        ));
    }
    drop(first);
    let db = db::connect(&target, false)?;
    let rewritten = db::storage::prepare_compact(&db).map_err(err)?;
    let first = &db;
    let tables = [
        "sessions",
        "exchanges",
        "thinking_blocks",
        "tool_uses",
        "custody_memberships",
        "corpus_source_rows",
    ];
    let mut counts = vec![];
    for table in &tables {
        counts.push(count(first, table)?)
    }
    // Never claim a rewrite of a legacy archive that cannot be verified.
    let guards:i64=first.query_row("SELECT count(*) FROM sqlite_master WHERE type='index' AND name IN ('idx_sessions_exact_payload','idx_exchanges_exact_payload','idx_thinking_blocks_exact_payload','idx_memories_exact_payload') AND sql LIKE '%roca_payload_hash%'",[],|r|r.get(0)).map_err(err)?;
    if guards != 4 {
        return Err("compact could not install every hash-backed exact-payload guard".into());
    }
    let indexed: i64 = first
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name LIKE '%versions_fts' AND type='table'",
            [],
            |r| r.get(0),
        )
        .map_err(err)?;
    if indexed != 0 {
        return Err("compact left a version full-text index installed".into());
    }
    db::storage::vacuum(&db).map_err(err)?;
    for (i, table) in tables.iter().enumerate() {
        if count(&db, table)? != counts[i] {
            return Err(format!("current rows changed during compact: {table}"));
        }
    }
    let free: i64 = db
        .query_row("PRAGMA freelist_count", [], |r| r.get(0))
        .map_err(err)?;
    if free != 0 {
        return Err(format!("compact left VACUUM freelist at {free}"));
    }
    drop(db);
    let after = size(&target)?;
    let reclaimed = (before - after).max(0);
    if c.has("json") {
        let mut v = json!({});
        for (i, k) in tables.iter().enumerate() {
            v[*k] = json!(counts[i])
        }
        v["bytes_before"] = json!(before);
        v["bytes_after"] = json!(after);
        v["reclaimed_bytes"] = json!(reclaimed);
        v["already_applied"] = json!(!rewritten);
        v["version_fts_dropped"] = json!(indexed == 0);
        v["hash_indexes"] = json!(guards == 4);
        v["archive_rows_dropped"] = json!(counts[4] == 0 && counts[5] == 0);
        v["vacuum_freelist"] = json!(free);
        print_json(&v);
    } else {
        let mb = |bytes: i64| bytes as f64 / 1048576.;
        println!(
            "storage law: one current row per fact\ncurrent: sessions={} exchanges={} thinking={} tools={}\nsize: {:.1} MB -> {:.1} MB (reclaimed {:.1} MB)\nversion FTS: removed\npayload indexes: hash\nVACUUM freelist {free}\ncustody_memberships: archive source-to-digest map, {} rows\ncorpus_source_rows: archive coordinates, {} rows\nrewrite: {}",
            counts[0],
            counts[1],
            counts[2],
            counts[3],
            mb(before),
            mb(after),
            mb(reclaimed),
            counts[4],
            counts[5],
            if rewritten {
                "applied"
            } else {
                "already applied"
            }
        );
    }
    Ok(())
}
