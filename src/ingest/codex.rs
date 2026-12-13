//! Repair historical Codex split IDs before checking ingest watermarks. A
//! matching prefix is insufficient without source thread and rollout metadata.
use super::*;
use rusqlite::{Result as SqlResult, types::Value as Field};

struct Envelope {
    agent: String,
    fields: [Field; 6],
    metadata: String,
}

fn read(db: &Connection, id: &str) -> SqlResult<Option<Envelope>> {
    db.query_row(
        "SELECT source_agent, project, title, started_at, ended_at, duration_minutes,
            source_surface, metadata FROM sessions WHERE session_id=?",
        [id],
        |r| {
            Ok(Envelope {
                agent: r.get(0)?,
                fields: [
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ],
                metadata: r.get(7)?,
            })
        },
    )
    .optional()
}

fn prefer(base: &mut Value, stored: Value) {
    if let (Some(object), Value::Object(preferred)) = (base.as_object_mut(), &stored) {
        for (key, value) in preferred {
            prefer(
                object.entry(key.clone()).or_insert(Value::Null),
                value.clone(),
            );
        }
    } else {
        *base = stored;
    }
}

// Exchange numbers are local to a session. Renumber only colliding children.
// Keep session-level tools (NULL exchange_number) at session scope.
fn renumber(db: &Connection, old: &str, id: &str, meta: &mut Value) -> SqlResult<()> {
    let mut q = db.prepare(
        "SELECT session_id,exchange_number FROM exchanges WHERE session_id IN (?1,?2)
        UNION SELECT session_id,exchange_number FROM tool_uses WHERE session_id IN (?1,?2)
        UNION SELECT session_id,exchange_number FROM thinking_blocks WHERE session_id IN (?1,?2)
        ORDER BY exchange_number DESC",
    )?;
    let mut used = HashSet::new();
    let mut source = Vec::new();
    let mut next = 0;
    for row in q.query_map((old, id), |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?))
    })? {
        let (session, Some(number)) = row? else {
            continue;
        };
        next = next.max(number);
        if session == id {
            used.insert(number);
        } else {
            source.push(number);
        }
    }
    let mut moved = HashMap::new();
    for number in source {
        if !used.contains(&number) {
            continue;
        }
        next += 1;
        moved.insert(number, next);
        for table in ["exchanges", "tool_uses", "thinking_blocks"] {
            db.execute(
                &format!(
                    "UPDATE {table} SET exchange_number=? WHERE session_id=? AND exchange_number=?"
                ),
                (next, old, number),
            )?;
        }
    }
    for field in ["timestamp_owners", "source_turn_ids"] {
        if let Some(map) = meta.get_mut(field).and_then(Value::as_object_mut) {
            for (key, value) in std::mem::take(map) {
                let new = key
                    .parse::<i64>()
                    .ok()
                    .and_then(|k| moved.get(&k))
                    .map(i64::to_string)
                    .unwrap_or(key);
                map.insert(new, value);
            }
        }
    }
    if let Some(ids) = meta
        .get_mut("source_exchange_ids")
        .and_then(Value::as_object_mut)
    {
        for value in ids.values_mut() {
            let slot = if value.is_object() {
                let Some(n) = value.get_mut("exchange_number") else {
                    continue;
                };
                n
            } else {
                value
            };
            if let Some(new) = slot.as_i64().and_then(|n| moved.get(&n)) {
                *slot = json!(new);
            }
        }
    }
    Ok(())
}

pub(super) fn reconcile(db: &mut Connection) -> Result<(), String> {
    let candidates = db
        .prepare(
            "SELECT session_id,metadata,json_extract(metadata,'$.codex_thread_id')
        FROM sessions WHERE source_agent='codex' AND json_valid(metadata) AND length(session_id)=36
        AND length(json_extract(metadata,'$.codex_thread_id'))=36
        AND session_id<>json_extract(metadata,'$.codex_thread_id')
        AND substr(session_id,1,35)=substr(json_extract(metadata,'$.codex_thread_id'),1,35)
        ORDER BY session_id",
        )
        .map_err(str_err)?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(str_err)?
        .collect::<SqlResult<Vec<_>>>()
        .map_err(str_err)?;
    if candidates.is_empty() {
        return Ok(());
    }
    let tx = db.transaction().map_err(str_err)?;
    tx.execute_batch("PRAGMA defer_foreign_keys=ON")
        .map_err(str_err)?;
    let remaps: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table'
        AND name='session_id_remaps')",
            [],
            |r| r.get(0),
        )
        .map_err(str_err)?;
    let mut pending = BTreeMap::new();
    for (old, original, id) in candidates {
        let Some(source) = read(&tx, &old).map_err(str_err)? else {
            continue;
        };
        if source.metadata != original {
            return Err("Codex session changed during identity repair".into());
        }
        let mut incoming: Value = serde_json::from_str(&source.metadata).map_err(str_err)?;
        let path = s(&incoming["codex_rollout_path"]);
        if path.is_empty() {
            continue;
        }
        let mut current = match pending.remove(&id) {
            Some(saved) => Some(saved),
            None => read(&tx, &id).map_err(str_err)?,
        };
        if let Some(target) = &mut current {
            let stored: Value = serde_json::from_str(&target.metadata).map_err(str_err)?;
            let thread = s(&stored["codex_thread_id"]);
            let rollout = s(&stored["codex_rollout_path"]);
            if target.agent != "codex"
                || (!thread.is_empty() && thread != id)
                || (!rollout.is_empty() && rollout != path)
            {
                return Err(format!(
                    "reconcile Codex session identity: source identity conflicts with existing thread {id}"
                ));
            }
            renumber(&tx, &old, &id, &mut incoming).map_err(str_err)?;
            prefer(&mut incoming, stored);
            target.metadata = sorted_json(&incoming);
            for (slot, donor) in target.fields.iter_mut().zip(&source.fields) {
                if *slot == Field::Null {
                    *slot = donor.clone();
                }
            }
        }
        for (table, column) in [
            ("exchanges", "session_id"),
            ("tool_uses", "session_id"),
            ("thinking_blocks", "session_id"),
            ("memories", "source_session"),
        ] {
            tx.execute(
                &format!("UPDATE {table} SET {column}=? WHERE {column}=?"),
                (&id, &old),
            )
            .map_err(str_err)?;
        }
        if remaps {
            tx.execute(
                "UPDATE session_id_remaps SET canonical_id=? WHERE canonical_id=?",
                (&id, &old),
            )
            .map_err(str_err)?;
        }
        if let Some(target) = current {
            tx.execute("DELETE FROM sessions WHERE session_id=?", [old])
                .map_err(str_err)?;
            pending.insert(id, target);
        } else {
            tx.execute(
                "UPDATE sessions SET session_id=? WHERE session_id=?",
                (&id, &old),
            )
            .map_err(str_err)?;
            pending.insert(id, source);
        }
    }
    // The exact-payload guard can reject a donor's envelope until every other
    // donor is gone. Apply all envelope changes after moving the children.
    for (id, session) in pending {
        let [project, title, start, end, duration, surface] = session.fields;
        tx.execute(
            "UPDATE sessions SET project=?,title=?,started_at=?,ended_at=?,duration_minutes=?,
            source_surface=?,metadata=? WHERE session_id=?",
            params![
                project,
                title,
                start,
                end,
                duration,
                surface,
                session.metadata,
                id
            ],
        )
        .map_err(str_err)?;
    }
    tx.commit().map_err(str_err)
}

// State carries the model for older rollouts whose history contains prompts
// alone. A thread total cannot be assigned to any single exchange.
pub(super) fn enrich_history(root: &Path, records: &mut Records) {
    let path = root.join("state_5.sqlite");
    if !path.is_file() {
        return;
    }
    let Ok(conn) = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return;
    };
    let Ok(mut q) = conn
        .prepare("SELECT coalesce(model,''),coalesce(model_provider,'') FROM threads WHERE id=?")
    else {
        return;
    };
    for session in &mut records.sessions {
        let Ok((model, provider)) = q.query_row([&session.id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        }) else {
            continue;
        };
        for e in &mut session.exchanges {
            e.model.clone_from(&model);
            e.provider.clone_from(&provider);
        }
    }
}
