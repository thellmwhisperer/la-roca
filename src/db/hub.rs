//! Temporary compatibility views for the cutover reader.
use super::*;

pub(crate) const PROBE: &str = "SELECT 1 FROM memories LIMIT 0";

pub(super) fn install(db: &Connection) -> Res<()> {
    db.execute_batch(include_str!("schema/hub.sql"))
        .map_err(err)?;
    db.prepare(PROBE)
        .map_err(|e| format!("smoke the federation compatibility route: {e}"))?
        .exists([])
        .map_err(err)?;
    Ok(())
}
pub(super) fn rollback(paths: &Paths, reason: &str) -> Res<()> {
    let restore = || -> Res<()> {
        let old = fs::read_to_string(&paths.config).map_err(err)?;
        let next = config::set(&old, "layout", "serving", "legacy-serving".into())?;
        save(&paths.config, next)
    };
    restore()
        .map_err(|e| format!("cutover reopen failed: {reason}; roll back the serving marker: {e}"))
}
/// Only legacy full-text requests need these views. Forward each FTS5
/// handle so ranking continues to use the owner's inverted index.
pub(crate) fn search_views(db: &Connection) -> Res<()> {
    db.execute_batch("PRAGMA query_only=OFF").map_err(err)?;
    let result=db.execute_batch("CREATE TEMP VIEW IF NOT EXISTS memories_fts AS
 SELECT c.id AS rowid,f.content,f.memory_records_fts AS memories_fts,f.rank
 FROM plugin_roca_ops.memory_records_fts AS f
 JOIN plugin_roca_ops.memory_compatibility AS c ON c.physical_id=f.rowid WHERE c.source_database='core';
 CREATE TEMP VIEW IF NOT EXISTS exchanges_fts AS SELECT rowid,human_text,agent_text,exchanges_fts,rank FROM plugin_roca_corpus.exchanges_fts;
 CREATE TEMP VIEW IF NOT EXISTS thinking_fts AS SELECT rowid,full_text,thinking_fts,rank FROM plugin_roca_corpus.thinking_fts;
 CREATE TEMP VIEW IF NOT EXISTS sessions_fts AS SELECT rowid,title,project,sessions_fts,rank FROM plugin_roca_corpus.sessions_fts;
 CREATE TEMP VIEW IF NOT EXISTS search_state AS SELECT 'lexical_index' AS key,'built' AS value;");
    db.execute_batch("PRAGMA query_only=ON").map_err(err)?;
    result.map_err(err)
}
