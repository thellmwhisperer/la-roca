//! In-place upgrades for data bundles distributed before short memory IDs.
//! Keep source identity stable across the SQL memories and their sidecar.
use super::*;
use rusqlite::Result as SqlResult;

const MAX_SAFE: i64 = (1 << 53) - 1;

fn has_table(db: &Connection, name: &str) -> SqlResult<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)",
        [name],
        |row| row.get(0),
    )
}

pub(super) fn compact(db: &Connection) -> SqlResult<bool> {
    let oversized: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM memories WHERE id>?)",
        [MAX_SAFE],
        |r| r.get(0),
    )?;
    if !oversized {
        db.execute(
            "DELETE FROM sqlite_sequence WHERE name='memories' AND seq>?",
            [MAX_SAFE],
        )?;
        return Ok(false);
    }
    // Park the entire old key space below zero to avoid transient collisions.
    // Aliases still point to the old keys until the next UPDATE; validate
    // their foreign keys once the surrounding schema transaction commits.
    db.execute_batch("
        PRAGMA defer_foreign_keys=ON;
        DROP TRIGGER IF EXISTS memories_ai;
        DROP TRIGGER IF EXISTS memories_ad;
        DROP TRIGGER IF EXISTS memories_au;
        CREATE TEMP TABLE memory_id_map(old INTEGER PRIMARY KEY, new INTEGER UNIQUE NOT NULL);
        INSERT INTO memory_id_map SELECT id, row_number() OVER(ORDER BY created_at, id) FROM memories;
        UPDATE memories SET id=-id;
        UPDATE memories SET
            id=(SELECT new FROM memory_id_map WHERE old=-memories.id),
            legacy_id=(SELECT old FROM memory_id_map WHERE old=-memories.id);")?;
    if has_table(db, "memory_id_remaps")? {
        db.execute_batch(
            "UPDATE memory_id_remaps SET canonical_id=coalesce(
            (SELECT new FROM memory_id_map WHERE old=memory_id_remaps.canonical_id), canonical_id)",
        )?;
    }
    db.execute_batch("UPDATE memories SET supersedes=coalesce(
            (SELECT new FROM memory_id_map WHERE old=memories.supersedes), supersedes)
            WHERE supersedes IS NOT NULL;
        DROP TABLE memory_id_map;
        DELETE FROM sqlite_sequence WHERE name='memories';
        INSERT INTO sqlite_sequence(name,seq) SELECT 'memories',max(id) FROM memories HAVING max(id)>0;
        INSERT INTO memories_fts(memories_fts) VALUES ('rebuild');")?;
    for name in ["memories_ai", "memories_ad", "memories_au"] {
        let prefix = format!("CREATE TRIGGER IF NOT EXISTS {name}");
        let start = OPS.ddl.find(&prefix).expect("bundled FTS trigger");
        let end = OPS.ddl[start..].find("END;").expect("end of FTS trigger");
        db.execute_batch(&OPS.ddl[start..start + end + 4])?;
    }
    Ok(true)
}

fn locator(raw: &str, old: &str, stable: &str, new: &str) -> Option<String> {
    let mut decoded: Value = serde_json::from_str(raw).ok()?;
    if decoded["source_id"] != old && decoded["source_id"] != stable {
        return None;
    }
    let key = format!("memories\0{new}");
    let mut hash = Sha256::new();
    hash.update((key.len() as u64).to_be_bytes());
    hash.update(key.as_bytes());
    decoded["identity"] = json!(format!("{:x}", hash.finalize()));
    decoded["source_id"] = json!(new);
    decoded.sort_all_objects();
    Some(
        decoded
            .to_string()
            .replace('&', "\\u0026")
            .replace('<', "\\u003c")
            .replace('>', "\\u003e")
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029"),
    )
}

fn stale_legacy_ids(sidecar: &Connection, path: &Path) -> SqlResult<bool> {
    if !path.is_file() || !has_table(sidecar, "chunks")? {
        return Ok(false);
    }
    sidecar.execute("ATTACH DATABASE ? AS ops", [ro_uri(path)])?;
    let stale = (|| {
        let legacy:bool=sidecar.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('memories','ops') WHERE name='legacy_id')",[],|r|r.get(0))?;
        if !legacy {
            return Ok(false);
        }
        sidecar.query_row(
            "SELECT EXISTS (
        SELECT 1 FROM ops.memories m WHERE legacy_id IS NOT NULL AND id<>legacy_id
        AND EXISTS (SELECT 1 FROM chunks c WHERE c.source_kind='memories'
            AND c.source_id IN (CAST(m.legacy_id AS TEXT),'memories/'||m.legacy_id)))",
            [],
            |r| r.get(0),
        )
    })();
    sidecar.execute("DETACH DATABASE ops", [])?;
    stale
}

/// The integer IDs have changed but the text and existing embeddings have not.
/// Work on the ordinary SQLite tables only. No model or extension is needed.
pub(super) fn remap_sidecar(path: &Path, source: &Connection) -> SqlResult<usize> {
    let file = path.with_extension("vector.db");
    if !file.exists() {
        return Ok(0);
    }
    let mut sidecar = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    if !stale_legacy_ids(&sidecar, path)? {
        return Ok(0);
    }
    let tx = sidecar.transaction()?;
    let mut changed = 0;
    let sources = has_table(&tx, "sources")?;
    let mut mappings = source.prepare(
        "SELECT cast(legacy_id AS TEXT),cast(id AS TEXT)
        FROM memories WHERE legacy_id IS NOT NULL AND id<>legacy_id",
    )?;
    for pair in mappings.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (old, new) = pair?;
        let previous = format!("memories/{old}");
        let current = format!("memories/{new}");
        let present: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM chunks
            WHERE source_kind='memories' AND source_id=?)",
            [&current],
            |r| r.get(0),
        )?;
        if present {
            continue;
        }
        changed += tx.execute(
            "UPDATE chunks SET source_id=? WHERE source_kind='memories'
            AND source_id IN (?,?)",
            (&current, &previous, &old),
        )?;
        let mut query = tx.prepare(
            "SELECT id,locator FROM chunks WHERE source_kind='memories' AND source_id=?",
        )?;
        let entries = query
            .query_map([&current], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<SqlResult<Vec<_>>>()?;
        for (id, raw) in entries {
            if let Some(value) = locator(&raw, &old, &previous, &new) {
                tx.execute("UPDATE chunks SET locator=? WHERE id=?", (value, id))?;
            }
        }
        if sources {
            tx.execute(
                "UPDATE sources SET source_id=?1,raw_source_id=?2 WHERE source_kind='memories'
                AND (source_id IN (?3,?4) OR raw_source_id IN (?4,?3))",
                (&current, &new, &previous, &old),
            )?;
        }
    }
    tx.commit()?;
    Ok(changed)
}

pub(super) fn backfill(db: &Connection) -> SqlResult<()> {
    let mut rebuild = false;
    for table in ["sessions", "session_versions"] {
        if has_table(db, table)?
            && !db.query_row(
                "SELECT EXISTS (SELECT 1 FROM pragma_table_info(?) WHERE name='source_surface')",
                [table],
                |r| r.get::<_, bool>(0),
            )?
        {
            if table == "sessions" {
                db.execute_batch("DROP TRIGGER IF EXISTS sessions_ai; DROP TRIGGER IF EXISTS sessions_ad; DROP TRIGGER IF EXISTS sessions_au;")?;
                rebuild = true;
            }
            db.execute_batch(&format!("DROP TABLE IF EXISTS {table}_fts; ALTER TABLE {table} ADD COLUMN source_surface TEXT;"))?;
        }
    }
    let machine = crate::ingest::hostname();
    db.execute_batch(
        "DROP TRIGGER IF EXISTS sessions_au;
        DROP TRIGGER IF EXISTS exchanges_au;
        DROP TRIGGER IF EXISTS thinking_au;",
    )?;
    for table in ["sessions", "exchanges", "thinking_blocks", "tool_uses"] {
        let has_machine: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name='machine')",
            [table],
            |row| row.get(0),
        )?;
        if !has_machine {
            db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN machine TEXT"))?;
        }
        db.execute(
            &format!("UPDATE OR IGNORE {table} SET machine=? WHERE machine IS NULL"),
            [&machine],
        )?;
    }
    db.execute_batch(CORPUS.ddl)?;
    if rebuild {
        db.execute_batch("INSERT INTO sessions_fts(sessions_fts) VALUES ('rebuild')")?;
    }
    let legacy_grok:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM exchanges e
        JOIN sessions s ON s.session_id=e.session_id WHERE e.model IN ('grok-4.6-build','grok-4.5-build')
        AND (s.source_agent='grok' OR s.source_agent LIKE 'grok-%'))",[],|r|r.get(0))?;
    if legacy_grok {
        db.execute_batch("INSERT INTO exchanges_fts(exchanges_fts) VALUES ('rebuild')")?
    }
    provenance(db)
}
pub(in crate::db) fn provenance(db: &Connection) -> SqlResult<()> {
    for (source, harness) in [
        ("cowork", "Cowork"),
        ("claude-desktop", "Claude Desktop"),
        ("claude-web", "Claude Web"),
        ("chatgpt-web", "ChatGPT"),
        ("claude", "Claude Code"),
        ("codex", "Codex CLI"),
        ("cursor", "Cursor"),
        ("opencode", "OpenCode"),
        ("zcode", "ZCode"),
        ("pi", "Pi"),
        ("hermes", "Hermes"),
        ("grok", "Grok Build"),
    ] {
        let condition = match source {
            "cowork" => "source_agent IN ('cowork','claude-cowork')".into(),
            "claude" => "source_agent IN ('claude','claude-code')".into(),
            "claude-desktop" | "claude-web" | "chatgpt-web" | "cursor" => {
                format!("source_agent='{source}'")
            }
            _ => format!("(source_agent='{source}' OR source_agent LIKE '{source}-%')"),
        };
        for (table, extra) in [
            ("sessions", ""),
            (
                "memories",
                "AND origin='cron' AND json_extract(metadata,'$._cron_source') IS NOT NULL",
            ),
        ] {
            db.execute(
                &format!(
                    "UPDATE OR IGNORE {table} SET source_surface=?
                WHERE coalesce(source_surface,'')='' AND {condition} {extra}"
                ),
                [harness],
            )?;
        }
    }
    db.execute_batch(
        "UPDATE exchanges SET model=replace(model,'-build',''),
        provider=CASE provider WHEN 'xai' THEN NULL ELSE provider END
        WHERE model IN ('grok-4.6-build','grok-4.5-build')
        AND EXISTS (SELECT 1 FROM sessions WHERE sessions.session_id=exchanges.session_id
            AND sessions.source_surface='Grok Build')",
    )
}

#[cfg(test)]
#[path = "../../../tests/service/ops.rs"]
mod ops_tests;
