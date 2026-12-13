//! Reconcile only when the old content is still present in both the source
//! and the saved rows. The SQL in sql/ is shared with the Go store's sibling,
//! Desktop and exact-dedup migrations, including their remap table definitions.
use super::*;
use rusqlite::Result as SqlResult;
use rusqlite::fallible_iterator::FallibleIterator;

pub(super) use roca::incrementality::content_fingerprint as digest;

fn exists(db: &Connection, table: &str) -> SqlResult<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name=? AND type='table')",
        [table],
        |r| r.get(0),
    )
}

// All statements are static SQL. Bind identifiers and transcript data as
// parameters even for batches that refer to the same mapping multiple times.
fn run_plan(db: &Connection, source: &'static str, args: &[(&str, &str)]) -> SqlResult<()> {
    let mut batch = rusqlite::Batch::new(db, source);
    while let Some(mut q) = batch.next()? {
        for (name, arg) in args {
            if let Some(i) = q.parameter_index(name)? {
                q.raw_bind_parameter(i, arg)?;
            }
        }
        q.raw_execute()?;
    }
    Ok(())
}

pub(super) fn siblings(
    db: &Connection,
    t: &Target,
    records: &Records,
    live: &HashSet<String>,
) -> SqlResult<()> {
    if records.sessions.is_empty() {
        return Ok(());
    }
    let mut identities = json!({});
    let mut by_id = HashMap::new();
    for ses in &records.sessions {
        identities[&ses.id] =
            json!({"Agent":ses.agent,"Start":ses.started,"Title":ses.title,"Machine":t.machine});
        by_id.insert(ses.id.as_str(), ses);
    }
    let mut plan = BTreeMap::new();
    let mut rejected = HashSet::new();
    {
        let mut q = db.prepare(include_str!("sql/sibling_candidates.sql"))?;
        let mut rows = q.query([identities.to_string()])?;
        while let Some(row) = rows.next()? {
            let old: String = row.get(0)?;
            let id: String = row.get(1)?;
            let human = row.get::<_, Option<String>>(2)?.unwrap_or_default();
            let agent = row.get::<_, Option<String>>(3)?.unwrap_or_default();
            let Some(ses) = by_id.get(id.as_str()) else {
                continue;
            };
            if live.contains(&old)
                || (!human.is_empty() && !ses.exchanges.iter().any(|e| e.human.contains(&human)))
                || (!agent.is_empty() && !ses.exchanges.iter().any(|e| e.agent.contains(&agent)))
            {
                rejected.insert(old);
            } else {
                plan.insert(old, id);
            }
        }
    }
    plan.retain(|old, _| !rejected.contains(old));
    if plan.is_empty() {
        return Ok(());
    }
    let mapping = json!(plan).to_string();
    record_remaps(db, &mapping)?;
    run_plan(
        db,
        include_str!("sql/sibling_fold.sql"),
        &[("?1", &mapping)],
    )
}

pub(crate) fn record_remaps(db: &Connection, mapping: &str) -> SqlResult<()> {
    db.execute_batch(include_str!("sql/remap_schema.sql"))?;
    let random: Vec<u8> = db.query_row("SELECT randomblob(26)", [], |r| r.get(0))?;
    let mut run = String::from("ingest-");
    run.extend(
        random
            .iter()
            .map(|b| b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"[usize::from(b % 32)] as char),
    );
    let fields = [
        "source_agent",
        "project",
        "started_at",
        "ended_at",
        "duration_minutes",
        "title",
        "metadata",
        "source_surface",
    ];
    let payload=format!("roca_payload_hash({})",fields.iter().map(|col|format!(
        "typeof({col}),CASE WHEN typeof({col})='text' THEN CAST({col} AS BLOB) ELSE {col} END")).collect::<Vec<_>>().join(","));
    db.execute(&format!("INSERT INTO dedup_runs(run_id,manifest_sha256,started_at,committed_at)
        SELECT ?2,roca_payload_hash(json_group_array(json_array(plan.key,plan.value,{payload}) ORDER BY plan.key)),datetime('now'),datetime('now')
        FROM json_each(?1) plan JOIN sessions ON session_id=plan.key"),params![mapping,run])?;
    db.execute("DELETE FROM session_id_remaps WHERE old_id IN (SELECT key FROM json_each(?1) UNION SELECT value FROM json_each(?1))",[&mapping])?;
    db.execute("UPDATE session_id_remaps SET canonical_id=plan.value FROM json_each(?1) plan WHERE canonical_id=plan.key",[&mapping])?;
    db.execute(&format!("INSERT INTO session_id_remaps(old_id,canonical_id,dedup_run_id,payload_sha256)
        SELECT plan.key,plan.value,?2,{payload} FROM json_each(?1) plan JOIN sessions ON session_id=plan.key"),params![mapping,run])?;
    Ok(())
}

pub(super) fn desktop(db: &mut Connection) -> SqlResult<()> {
    let tx = db.transaction()?;
    let pairs = tx
        .prepare(include_str!("sql/desktop_pairs.sql"))?
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<SqlResult<Vec<_>>>()?;
    for (parent, child, payload) in pairs {
        let payload_hash = digest(&[&payload]);
        let manifest = digest(&[&parent, &child, &payload]);
        let args = [
            ("$parent", parent.as_str()),
            ("$child", child.as_str()),
            ("$payload", payload_hash.as_str()),
            ("$digest", manifest.as_str()),
        ];
        run_plan(&tx, include_str!("sql/desktop_plan.sql"), &args)?;
        if exists(&tx, "exchange_id_remaps")? {
            tx.execute("UPDATE exchange_id_remaps SET canonical_id=(SELECT keep_id FROM rewind_turns WHERE old_id=canonical_id)
                WHERE canonical_id IN (SELECT old_id FROM rewind_turns WHERE keep_id IS NOT NULL)",[])?;
        }
        if exists(&tx, "thinking_block_id_remaps")? {
            tx.execute("UPDATE thinking_block_id_remaps SET canonical_id=(
                SELECT MIN(c.id) FROM thinking_blocks p JOIN thinking_blocks c
                ON c.session_id=?2 AND c.full_text IS p.full_text
                AND c.exchange_number IS (SELECT new_number FROM rewind_turns WHERE old_number IS p.exchange_number)
                WHERE p.id=canonical_id)
                WHERE canonical_id IN (SELECT id FROM thinking_blocks WHERE session_id=?1)",params![parent,child])?;
        }
        run_plan(&tx, include_str!("sql/desktop_finish.sql"), &args)?;
    }
    tx.commit()
}

pub(super) fn reserve(db: &Connection, ses: &Session, meta: &mut Value) -> SqlResult<()> {
    let tail = n(&meta["desktop_rewind_tail"]);
    let last = ses
        .exchanges
        .last()
        .and_then(|turn| turn.number)
        .unwrap_or(ses.exchanges.len() as i64);
    if tail <= 0 || last < tail {
        return Ok(());
    }
    for table in ["exchanges", "tool_uses", "thinking_blocks"] {
        db.execute(&format!("UPDATE {table} SET exchange_number=-exchange_number WHERE session_id=? AND exchange_number>=?"),params![ses.id,tail])?;
        db.execute(&format!("UPDATE {table} SET exchange_number=?-exchange_number WHERE session_id=? AND exchange_number<=?"),params![last-tail+1,ses.id,-tail])?;
    }
    meta["desktop_rewind_tail"] = json!(last + 1);
    Ok(())
}
