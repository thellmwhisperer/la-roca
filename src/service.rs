//! Explicit maintenance operations for callers that own an ops store.
use chrono::{DateTime, Utc};
use rusqlite::Connection;

/// Delete only explicitly expired memories at or before the caller's cutoff.
/// Supply the ops database itself, never the core database or a read replica.
/// The service does not schedule this operation.
pub fn drain_roca_ops(ops: &mut Connection, before: DateTime<Utc>) -> rusqlite::Result<usize> {
    if ops.is_readonly("main")? {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let tx = ops.transaction()?;
    let enabled = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM plugin_schema WHERE singleton=1 AND plugin_name='roca-ops')",
        [],
        |r| r.get::<_, bool>(0),
    )?;
    if !enabled {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let removed = tx.execute(
        "DELETE FROM memories WHERE expires_at IS NOT NULL AND julianday(expires_at)<=julianday(?)",
        [before.to_rfc3339()],
    )?;
    tx.commit()?;
    Ok(removed)
}
