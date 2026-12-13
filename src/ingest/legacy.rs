//! Import the pre-federation store without updating an existing session or
//! attaching the foreign file to either writable database.
use super::*;
use rusqlite::{params_from_iter, types::Value as Cell};
const SOURCE: &str = "legacy-store";
const SURFACE: &str = "Legacy store";
const BAD_TOOL: &str = "tool references a missing exchange";
const EXCLUDED: &[(&str, &str)] = &[
    ("flow_patterns", "derived flow patterns"),
    ("garden_channels", "garden records"),
    ("garden_memberships", "garden records"),
    ("garden_messages", "garden records"),
    ("garden_read_cursors", "garden records"),
    ("garden_voice_leases", "garden records"),
    ("ingest_file_state", "ingest state"),
    ("layers", "layer registry"),
    ("layer_stats", "layer statistics"),
    ("messages", "unused message rows"),
    ("proposal_annotations", "proposals"),
    ("proposals", "proposals"),
    ("queryplan_teach_examples", "query-plan examples"),
    ("run_logs", "run history"),
    ("runs", "run history"),
];
const SESSION: &str = "session_id,source_agent,source_surface,project,started_at,ended_at,duration_minutes,title,metadata,machine";
const TURN: &str = "session_id,exchange_number,is_after_compaction,human_text,agent_text,human_timestamp,agent_timestamp,response_latency_ms,model,provider,tokens_in,tokens_out,tokens_reasoning,cost_usd,machine";
const TOOL: &str = "session_id,exchange_number,tool_name,tool_params_summary,had_error,error_message,initiative_type,machine";
const THINK: &str = "session_id,exchange_number,position_in_session,depth,caution_ratio,word_count,is_after_compaction,full_text,machine";
const MEMORY: &str = "layer,content,metadata,origin,source_agent,source_model,source_surface,source_session,source_sequence,project,status,created_at";
#[derive(Default)]
struct Material {
    sessions: Vec<Value>,
    exchanges: Vec<Value>,
    thinking: Vec<Value>,
    tools: Vec<Value>,
    memories: Vec<Value>,
    discards: Vec<Discard>,
}
fn metadata(v: &Value) -> Value {
    serde_json::from_str::<Value>(s(&v["metadata"]))
        .ok()
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}
fn read(path: &Path) -> Result<Material, String> {
    let db = db::connect(path, true)?;
    let tx = db.unchecked_transaction().map_err(str_err)?;
    project(&tx).map_err(str_err)
}
fn project(db: &Connection) -> rusqlite::Result<Material> {
    let mut result = Material::default();
    let mut ids = HashMap::new();
    for mut row in foreign::rows(
        db,
        "SELECT rowid AS rid,* FROM sessions ORDER BY started_at,session_id,rowid",
        &[],
    )? {
        let mut id = s(&row["session_id"]).to_owned();
        if id.is_empty() {
            id = format!("legacy-store:empty-session:{}", row["rid"]);
            row["session_id"] = json!(id);
        }
        ids.insert(id, result.sessions.len());
        row["source_surface"] = json!(SURFACE);
        row["metadata"] = metadata(&row);
        result.sessions.push(row);
    }
    let mut turns = HashMap::new();
    let mut numbers = vec![0i64; ids.len()];
    for mut row in foreign::rows(
        db,
        "SELECT * FROM exchanges ORDER BY session_id, exchange_number, id",
        &[],
    )? {
        let id = s(&row["session_id"]);
        let Some(&index) = ids.get(id) else {
            result.discards.push(Discard::new(
                0,
                "exchange references a missing session",
                false,
            ));
            continue;
        };
        numbers[index] += 1;
        let number = numbers[index];
        turns
            .entry((id.to_string(), n(&row["exchange_number"])))
            .or_insert(number);
        let source_id = row["id"].to_string();
        result.sessions[index]["metadata"][SOURCE]["source_exchange_ids"][source_id] =
            json!(number);
        row["exchange_number"] = json!(number);
        result.exchanges.push(row);
    }
    for (table, reason) in [
        ("tool_uses", "tool references a missing session"),
        (
            "thinking_blocks",
            "thinking block references a missing session",
        ),
    ] {
        let thought = table == "thinking_blocks";
        let order = if thought {
            "position_in_session,id"
        } else {
            "id"
        };
        for mut row in foreign::rows(
            db,
            &format!("SELECT * FROM {table} ORDER BY session_id,exchange_number,{order}"),
            &[],
        )? {
            let id = s(&row["session_id"]);
            if !ids.contains_key(id) {
                result.discards.push(Discard::new(0, reason, false));
                continue;
            }
            let turn = row["exchange_number"]
                .as_i64()
                .and_then(|n| turns.get(&(id.to_string(), n)));
            if !thought && !row["exchange_number"].is_null() && turn.is_none() {
                result.discards.push(Discard::new(0, BAD_TOOL, false));
                continue;
            }
            row["exchange_number"] = json!(turn);
            if thought {
                let position = row["position_in_session"].as_f64().unwrap_or(0.0)
                    + n(&row["id"]) as f64 * 1e-12;
                row["position_in_session"] = json!(position);
                result.thinking.push(row);
            } else {
                result.tools.push(row);
            }
        }
    }
    for mut row in foreign::rows(db, "SELECT * FROM memories ORDER BY id", &[])? {
        if s(&row["content"]).trim().is_empty() {
            result.discards.push(Discard::new(
                0,
                "legacy store memory has empty content",
                true,
            ));
            continue;
        }
        let mut meta = metadata(&row);
        meta["_cron_source"] = json!(SOURCE);
        meta["file_path"] = json!(format!("legacy-store:memory:{}", row["id"]));
        meta["legacy_memory_id"] = row["id"].clone();
        if n(&row["supersedes"]) != 0 {
            meta["legacy_supersedes"] = row["supersedes"].clone();
        }
        row["metadata"] = meta;
        row["source_surface"] = json!(SURFACE);
        if s(&row["origin"]).is_empty() {
            row["origin"] = json!("cron");
        }
        result.memories.push(row);
    }
    for &(table, description) in EXCLUDED {
        if db.table_exists(None, table)? {
            let rows: i64 =
                db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
            result.discards.extend(
                (0..rows).map(|_| Discard::new(0, format!("legacy store {description}"), true)),
            );
        }
    }
    Ok(result)
}
fn cell(v: &Value) -> Cell {
    match v {
        Value::Number(num) => num
            .as_i64()
            .map(Cell::Integer)
            .or_else(|| num.as_f64().map(Cell::Real))
            .unwrap_or(Cell::Null),
        Value::String(a) if !a.is_empty() => Cell::Text(a.clone()),
        Value::Object(_) => Cell::Text(go_json(v)),
        _ => Cell::Null,
    }
}
fn insert(
    db: &Connection,
    t: &str,
    cols: &str,
    v: &Value,
    machine: &str,
) -> rusqlite::Result<bool> {
    let args = cols
        .split(',')
        .map(|k| {
            if k == "machine" {
                Cell::Text(machine.into())
            } else {
                cell(&v[k])
            }
        })
        .collect::<Vec<_>>();
    let query = format!(
        "INSERT INTO {t}({cols}) VALUES(?{}) ON CONFLICT DO NOTHING",
        ",?".repeat(args.len() - 1)
    );
    Ok(db.prepare_cached(&query)?.execute(params_from_iter(args))? > 0)
}
fn save_memories(db: &Connection, items: &[Value], counts: &mut Value) -> rusqlite::Result<()> {
    let tx = db.unchecked_transaction()?;
    let mut inserted = 0;
    for m in items {
        let existing:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM memories WHERE json_extract(metadata,'$._cron_source')='legacy-store' AND json_extract(metadata,'$.file_path')=?)",[s(&m["metadata"]["file_path"])],|r|r.get(0))?;
        if !existing && insert(&tx, "memories", MEMORY, m, "")? {
            inserted += 1;
        }
    }
    tx.execute("UPDATE memories AS m SET supersedes=(SELECT prior.id FROM memories prior
 WHERE json_extract(prior.metadata,'$._cron_source')='legacy-store' AND json_extract(prior.metadata,'$.legacy_memory_id')=json_extract(m.metadata,'$.legacy_supersedes') LIMIT 1)
 WHERE supersedes IS NULL AND json_extract(m.metadata,'$._cron_source')='legacy-store' AND json_extract(m.metadata,'$.legacy_supersedes') IS NOT NULL",[])?;
    tx.commit()?;
    counts["memories_inserted"] = json!(inserted);
    counts["memories_unchanged"] = json!(items.len() - inserted);
    Ok(())
}
fn save_sessions(
    db: &Connection,
    items: &Material,
    machine: &str,
    counts: &mut Value,
) -> rusqlite::Result<()> {
    let mut keep = HashSet::new();
    for row in &items.sessions {
        // Claim the original identity before adding the local exchange map.
        // A collision at this step skips all children of the imported alias.
        let mut claim = row.clone();
        claim["metadata"] = json!({});
        if insert(db, "sessions", SESSION, &claim, machine)? {
            let id = s(&row["session_id"]);
            keep.insert(id);
            db.execute(
                "UPDATE sessions SET metadata=? WHERE session_id=?",
                (go_json(&row["metadata"]), id),
            )?;
        }
    }
    counts["sessions"] = json!(keep.len());
    counts["sessions_skipped"] = json!(items.sessions.len() - keep.len());
    for (table, cols, rows) in [
        ("exchanges", TURN, &items.exchanges),
        ("thinking_blocks", THINK, &items.thinking),
        ("tool_uses", TOOL, &items.tools),
    ] {
        for row in rows {
            if keep.contains(s(&row["session_id"])) && insert(db, table, cols, row, machine)? {
                inc(&mut counts[table], 1);
            }
        }
    }
    Ok(())
}
pub(super) fn ingest(
    db: &Connection,
    ops: Option<&Connection>,
    t: &Target,
    fp: &str,
    out: &mut Value,
    st: &mut Stats,
) -> Result<(), String> {
    let items = match read(&t.path) {
        Ok(items) => items,
        Err(e) => {
            fail(out, t, &e);
            st.errors += 1;
            t.state(db, fp, Some(&e), "{}").map_err(str_err)?;
            skip(out, &t.path, "read or parse failed");
            return Ok(());
        }
    };
    let mut counts = source_counts();
    let write = (|| -> Result<(), String> {
        if let Some(store) = ops {
            save_memories(store, &items.memories, &mut counts).map_err(str_err)?;
        }
        let tx = db.unchecked_transaction().map_err(str_err)?;
        let mut landed = counts.clone();
        save_sessions(&tx, &items, &t.machine, &mut landed).map_err(str_err)?;
        if ops.is_some() || items.memories.is_empty() {
            t.state(&tx, fp, None, &go_json(&landed)).map_err(str_err)?;
        }
        tx.commit().map_err(str_err)?;
        counts = landed;
        Ok(())
    })();
    if let Err(e) = write {
        t.state(db, fp, Some(&e), "{}").map_err(str_err)?;
        fail(out, t, &e);
        st.errors += 1;
        st.writes_failed += 1;
        inc(&mut out["write_failed"], 1);
        skip(out, &t.path, "write failed");
    } else {
        inc(&mut out["coverage"]["files"]["ingested"], 1);
    }
    for item in items.discards {
        if !item.excluded {
            st.discarded += 1;
        }
        discard(out, t, item);
    }
    record_written(out, t, &counts, st);
    Ok(())
}
#[cfg(test)]
#[allow(non_snake_case)]
#[path = "../../tests/ingesta/legacy.rs"]
mod tests;
