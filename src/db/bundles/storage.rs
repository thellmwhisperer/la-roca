//! Upgrade only the copy of an archive owned by this corpus. The caller
//! holds the transaction across schema, alias and current-row changes.
use super::*;
use rusqlite::Result as SqlResult;

fn exists(db: &Connection, name: &str) -> SqlResult<bool> {
    db.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name=?)",
        [name],
        |r| r.get(0),
    )
}

// Earlier identity keys included position. Keep the most recent observed
// position and retarget references before deleting any duplicate thought.
pub(super) fn thinking(db: &Connection) -> SqlResult<()> {
    if !exists(db, "thinking_blocks")? || exists(db, "idx_thinking_blocks_identity")? {
        return Ok(());
    }
    db.execute_batch("CREATE TEMP TABLE thinking_redirect AS
        SELECT id, max(id) OVER(PARTITION BY session_id,ifnull(exchange_number,-1),full_text) AS winner FROM thinking_blocks;
        DELETE FROM thinking_redirect WHERE id=winner;
        CREATE UNIQUE INDEX temp.redirect_id ON thinking_redirect(id);")?;
    if exists(db, "thinking_block_id_remaps")? {
        db.execute_batch(
            "UPDATE thinking_block_id_remaps
            SET canonical_id=(SELECT winner FROM thinking_redirect WHERE id=canonical_id)
            WHERE canonical_id IN (SELECT id FROM thinking_redirect);",
        )?;
    }
    db.execute_batch(
        "DELETE FROM thinking_blocks WHERE id IN (SELECT id FROM thinking_redirect);
        DROP TABLE thinking_redirect;",
    )
}

const PAYLOADS: [(&str, &[&str]); 4] = [
    ("session_versions", &["title", "metadata"]),
    ("exchange_versions", &["human_text", "agent_text"]),
    ("thinking_block_versions", &["full_text"]),
    (
        "tool_use_versions",
        &["tool_params_summary", "error_message"],
    ),
];

fn column(db: &Connection, table: &str, name: &str) -> SqlResult<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name=?)",
        (table, name),
        |r| r.get(0),
    )
}

pub(super) fn rewrite(db: &Connection, drop_archive: bool) -> SqlResult<bool> {
    let current=drop_archive && db.query_row("SELECT EXISTS(SELECT 1 FROM sessions UNION ALL SELECT 1 FROM exchanges UNION ALL SELECT 1 FROM thinking_blocks UNION ALL SELECT 1 FROM tool_uses)",[],|r|r.get::<_,bool>(0))?;
    let prune=current && db.query_row("SELECT EXISTS(SELECT 1 FROM custody_memberships UNION ALL SELECT 1 FROM corpus_source_rows)",[],|r|r.get::<_,bool>(0))?;
    let mut needed = prune;
    for (table, columns) in PAYLOADS {
        if exists(db, table)? {
            needed |= exists(db, &format!("{table}_fts"))? || !column(db, table, "observed_at")?;
            for name in columns {
                needed |= column(db, table, name)?;
            }
        }
    }
    if !needed {
        return Ok(false);
    }
    for prefix in [
        "session",
        "exchange",
        "thinking_block",
        "tool_use",
        "ingest_file_state",
    ] {
        db.execute_batch(&format!(
            "DROP VIEW IF EXISTS {prefix}_version_memberships;
            DROP TABLE IF EXISTS {prefix}_versions_fts;"
        ))?;
    }
    if prune {
        db.execute_batch(
            "DELETE FROM custody_memberships; DELETE FROM corpus_source_rows;
            DELETE FROM ingest_file_state_heads; DELETE FROM ingest_file_state_versions;",
        )?;
    } else if exists(db, "plugin_migrations")? {
        db.execute("UPDATE plugin_migrations SET migration_state='prepared',verification_digest=NULL,verified_at=NULL,updated_at=datetime('now') WHERE migration='corpus-archive-reconciliation-v1'",[])?;
    }
    for (table, columns) in PAYLOADS {
        if !exists(db, table)? {
            continue;
        }
        if prune {
            db.execute_batch(&format!("DELETE FROM {table}"))?;
        }
        for name in columns {
            if column(db, table, name)? {
                db.execute_batch(&format!("ALTER TABLE {table} DROP COLUMN {name}"))?;
            }
        }
        if !column(db, table, "observed_at")? {
            db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN observed_at TEXT"))?;
        }
        db.execute_batch(&format!(
            "UPDATE {table} SET observed_at=datetime('now') WHERE coalesce(observed_at,'')=''"
        ))?;
    }
    Ok(true)
}

pub(crate) fn prepare_compact(db: &Connection) -> SqlResult<bool> {
    let tx = db.unchecked_transaction()?;
    // Install guards before migrating. A failed unique constraint rolls
    // everything back, including any pending alias rewrites.
    hash_indexes(&tx)?;
    thinking(&tx)?;
    let changed = rewrite(&tx, true)?;
    tx.execute_batch(CORPUS.ddl)?;
    hash_indexes(&tx)?;
    tx.commit()?;
    Ok(changed)
}

pub(crate) fn vacuum(db: &Connection) -> SqlResult<()> {
    db.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")
}
#[cfg(test)]
#[allow(non_snake_case)]
#[path = "../../../tests/ingesta/storage.rs"]
mod tests;
