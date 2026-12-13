//! Read-only imports from agent-owned SQLite stores. Never attach an external
//! store to the corpus connection or execute SQL taken from the source.
use super::*;
use rusqlite::types::ValueRef;
type ResultSet<T> = rusqlite::Result<T>;

fn rows(db: &Connection, sql: &str, args: &[&str]) -> ResultSet<Vec<Value>> {
    let mut query = db.prepare(sql)?;
    let names = query
        .column_names()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    query
        .query_map(rusqlite::params_from_iter(args), |r| {
            let mut v = json!({});
            for (i, name) in names.iter().enumerate() {
                v[name] = match r.get_ref(i)? {
                    ValueRef::Integer(v) => json!(v),
                    ValueRef::Real(v) => json!(v),
                    ValueRef::Text(b) => json!(String::from_utf8_lossy(b)),
                    _ => Value::Null,
                };
            }
            Ok(v)
        })?
        .collect()
}
fn stamp(ms: &Value) -> String {
    ms.as_f64()
        .map(|v| from_epoch(&json!(v / 1000.0)))
        .unwrap_or_default()
}
fn data(v: &Value) -> Value {
    serde_json::from_str(s(v)).unwrap_or_default()
}
fn text(v: &Value) -> String {
    if v.is_null() {
        String::new()
    } else if v.is_string() {
        s(v).into()
    } else {
        go_json(v)
    }
}
fn copy_fields(src: &Value, dest: &mut Value, fields: &[&str]) {
    for &key in fields {
        if !src[key].is_null() && src[key] != "" {
            dest[key] = src[key].clone();
        }
    }
}
pub(super) fn parse(t: &Target, report: &mut Value, dry: bool) -> Result<Records, String> {
    let db = db::connect(&t.path, true)?;
    let tx = db.unchecked_transaction().map_err(str_err)?;
    let mut records = Records::default();
    if t.agent == "cursor" {
        if dry {
            return Ok(records);
        }
        return cursor::parse(&tx, t).map_err(str_err);
    }
    let count = |table: &str| {
        tx.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap_or_default()
    };
    let plural = t.agent == "hermes";
    let messages = count(if plural { "messages" } else { "message" });
    let sessions = count(if plural { "sessions" } else { "session" });
    if t.agent == "opencode" {
        if let Err(e) = tx.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
            r.get::<_, i64>(0)
        }) {
            let text = if e.sqlite_error_code() == Some(rusqlite::ErrorCode::NotADatabase) {
                "file is not a database (26)".to_owned()
            } else {
                e.to_string()
            };
            push(
                &mut report["warnings"],
                json!(format!(
                    "OpenCode coverage could not read its store: open {:?} for reading: {text}",
                    t.path
                )),
            );
            return Err(text);
        }
        let mut store = json!({});
        for (table, field) in [
            ("session", "sessions"),
            ("message", "messages"),
            ("part", "parts"),
            ("todo", "todos"),
            ("lost_and_found", "lost_and_found"),
        ] {
            let exists = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?))",
                    [table],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(str_err)?;
            if exists {
                store[field] = json!(count(table));
            }
        }
        store.sort_all_objects();
        report["coverage"]["opencode"] = json!({"store":store,"extracted":{"exchanges":0,"sessions":0,"thinking_blocks":0,"tool_uses":0}});
    }
    if dry {
        return Ok(records);
    }
    report["seen"][t.agent] = json!({"sessions":sessions,"messages":messages});
    if plural {
        hermes(&tx, &mut records)
    } else {
        code(&tx, t, &mut records)
    }
    .map_err(str_err)?;
    if !records.coverage.is_null() {
        report["message_coverage"][t.agent] = records.coverage.clone();
    }
    Ok(records)
}

fn hermes(db: &Connection, r: &mut Records) -> ResultSet<()> {
    for row in rows(db, "SELECT * FROM sessions ORDER BY started_at,id", &[])? {
        let mut ses = Session::new(s(&row["id"]), "hermes");
        ses.title = s(&row["title"]).into();
        ses.project = scan::base(s(&row["cwd"]));
        ses.started = from_epoch(&row["started_at"]);
        ses.ended = from_epoch(&row["ended_at"]);
        ses.meta = json!({"usage":{},"hermes":{}});
        for field in [
            "source",
            "model",
            "message_count",
            "tool_call_count",
            "input_tokens",
            "output_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
            "reasoning_tokens",
            "estimated_cost_usd",
            "actual_cost_usd",
            "cost_status",
            "billing_provider",
            "billing_mode",
            "end_reason",
            "handoff_state",
            "handoff_platform",
            "rewind_count",
        ] {
            if !row[field].is_null() {
                ses.meta["hermes"][field] = row[field].clone();
            }
        }
        // Billing is reported for the session. It cannot be divided among
        // exchanges without inventing a per-turn accounting record.
        for (column, key) in [
            ("input_tokens", "tokens_in"),
            ("output_tokens", "tokens_out"),
            ("reasoning_tokens", "tokens_reasoning"),
            ("actual_cost_usd", "cost_usd"),
            ("estimated_cost_usd", "cost_usd"),
        ] {
            if !row[column].is_null() && ses.meta["usage"][key].is_null() {
                ses.meta["usage"][key] = row[column].clone();
            }
        }
        ses.meta["model"] = json!(nullable(s(&row["model"])).unwrap_or("unknown"));
        if row["source"].is_string() {
            ses.meta["channel"] = row["source"].clone();
        }
        for msg in rows(
            db,
            "SELECT * FROM messages WHERE session_id=? ORDER BY timestamp,id",
            &[&ses.id],
        )? {
            if msg["active"] == 0 {
                continue;
            }
            let ts = from_epoch(&msg["timestamp"]);
            let content = s(&msg["content"]).trim();
            if row["ended_at"].is_null() && ts > ses.ended {
                ses.ended = ts.clone();
            }
            if msg["role"] == "assistant"
                && let Some(reason) = nullable(s(&msg["finish_reason"]))
            {
                inc(&mut ses.meta["hermes"]["finish_reasons"][reason], 1);
            }
            match s(&msg["role"]) {
                "user" => ses.exchanges.push(Exchange {
                    start: ts,
                    human: content.into(),
                    no_latency: true,
                    ..Exchange::default()
                }),
                "assistant" => {
                    if ses.exchanges.is_empty() {
                        ses.exchanges.push(Exchange {
                            no_latency: true,
                            ..Exchange::default()
                        });
                    }
                    let e = ses.exchanges.last_mut().unwrap();
                    if !e.agent.is_empty() && !content.is_empty() {
                        e.agent.push('\n');
                    }
                    e.agent.push_str(content);
                    e.end = ts;
                    if let Some(thought) = nullable(s(&msg["reasoning_content"])) {
                        e.thinking.push(thought.into());
                    }
                    for call in list(&data(&msg["tool_calls"])) {
                        let f = &call["function"];
                        e.tools.push(Tool {
                            name: s(&f["name"]).into(),
                            params: text(&f["arguments"]),
                            ..Tool::default()
                        });
                    }
                }
                _ => (),
            }
        }
        for e in &mut ses.exchanges {
            e.model = s(&row["model"]).into();
            e.provider = s(&row["billing_provider"]).into();
        }
        r.sessions.push(ses);
    }
    Ok(())
}

fn part_status(state: &Value) -> &str {
    state.as_str().unwrap_or_else(|| s(&state["status"]))
}

fn code(db: &Connection, t: &Target, r: &mut Records) -> ResultSet<()> {
    let z = t.agent == "zcode";
    let migration = db
        .query_row(
            "SELECT id FROM schema_migration ORDER BY time_applied DESC LIMIT 1",
            [],
            |r| r.get::<_, String>(0),
        )
        .unwrap_or_default();
    r.coverage = json!({"seen":0,"converted":0,"skipped_by_reason":{}});
    for row in rows(db, "SELECT * FROM session ORDER BY time_created,id", &[])? {
        let id = s(&row["id"]);
        let mut ses = Session::new(&format!("{}:{id}", t.agent), t.agent);
        ses.scope = t.agent.into();
        ses.project = scan::base(s(&row["directory"]).trim());
        // Go reads the title from ZCode only. Never backfill an OpenCode title.
        if z {
            ses.title = s(&row["title"]).into();
        }
        ses.started = stamp(&row["time_created"]);
        ses.ended = stamp(&row["time_updated"]);
        ses.meta = json!({"native_session_id":id,"session_directory":row["directory"],"source_db":t.path,"updated_at":ses.ended});
        copy_fields(
            &row,
            &mut ses.meta,
            &["project_id", "parent_id", "version", "agent"],
        );
        if z {
            copy_fields(&row, &mut ses.meta, &["workspace_id", "slug", "task_type"]);
            if !migration.is_empty() {
                ses.meta["latest_schema_migration"] = json!(migration);
            }
        } else {
            if let Ok(path) = db.query_row(
                "SELECT worktree FROM project WHERE id=?",
                [s(&row["project_id"])],
                |r| r.get::<_, String>(0),
            ) {
                let project = scan::base(path.trim());
                if !project.is_empty() {
                    ses.project = project;
                }
                if !path.is_empty() {
                    ses.meta["project_worktree"] = json!(path);
                }
            }
            for todo in rows(
                db,
                "SELECT * FROM todo WHERE session_id=? ORDER BY position",
                &[id],
            )
            .unwrap_or_default()
            {
                let mut meta = json!({"created_at":stamp(&todo["time_created"]),"updated_at":stamp(&todo["time_updated"])});
                copy_fields(
                    &todo,
                    &mut meta,
                    &["content", "status", "priority", "position"],
                );
                push(&mut ses.meta["todos"], meta);
            }
        }
        let mut parts = HashMap::<String, Vec<(String, Value)>>::new();
        let ordered = |table: &str| {
            let order = if z {
                "sequence,time_created,id"
            } else {
                "time_created,id"
            };
            rows(
                db,
                &format!("SELECT * FROM {table} WHERE session_id=? ORDER BY {order}"),
                &[id],
            )
        };
        let mut compaction = None;
        for part in ordered("part")? {
            let doc = data(&part["data"]);
            if !z
                && doc["type"] == "compaction"
                && let Some(at) = part["time_created"].as_i64()
            {
                compaction = Some(compaction.map_or(at, |prev: i64| prev.min(at)));
            }
            parts
                .entry(s(&part["message_id"]).into())
                .or_default()
                .push((s(&part["id"]).into(), doc));
        }
        for record in ordered("message")? {
            let mid = s(&record["id"]);
            let msg = data(&record["data"]);
            let blocks = parts.remove(mid).unwrap_or_default();
            inc(&mut r.coverage["seen"], 1);
            let sem = &msg["semantics"];
            let role = s(&msg["role"]);
            let reason = if z && sem["kind"] == "timeline_event" {
                "timeline telemetry"
            } else if z
                && (msg["synthetic"] == true
                    || sem["uiVisibility"] == "hidden"
                    || sem["transcriptVisibility"] == "hidden")
            {
                "synthetic or hidden message"
            } else if !matches!(role, "user" | "assistant") {
                "unsupported message role"
            } else if role == "assistant"
                && (msg["time"]["completed"].is_null()
                    || blocks.iter().any(|(_, b)| {
                        b["type"] == "tool"
                            && matches!(part_status(&b["state"]), "running" | "pending")
                    }))
            {
                "assistant message still being written"
            } else if z && s(&msg["modelID"]).is_empty() && s(&msg["model"]["modelID"]).is_empty() {
                "message declares no model"
            } else {
                ""
            };
            if !reason.is_empty() {
                inc(&mut r.coverage["skipped_by_reason"][reason], 1);
                if reason == "assistant message still being written" {
                    r.deferred += 1;
                } else if reason == "message declares no model" {
                    r.discards.push(
                        Discard::new(0, format!("ZCode message {mid} declares no model"), false)
                            .category("ZCode message declares no model"),
                    );
                } else {
                    r.discards.push(Discard::new(
                        0,
                        format!("{} {reason}", if z { "ZCode" } else { "OpenCode" }),
                        true,
                    ));
                }
                continue;
            }
            let model = if z && s(&msg["modelID"]).is_empty() {
                &msg["model"]
            } else {
                &msg
            };
            let mut e = Exchange {
                source_id: mid.into(),
                compacted: compaction.is_some_and(|at| at <= n(&record["time_created"])),
                model: s(&model["modelID"]).into(),
                provider: s(&model["providerID"]).into(),
                cost: msg["cost"].as_f64(),
                ..Exchange::default()
            };
            let tok = &msg["tokens"];
            for entry in [&tok["input"], &tok["cache"]["read"], &tok["cache"]["write"]] {
                if let Some(v) = entry.as_f64() {
                    *e.tokens_in.get_or_insert(0) += v.round() as i64;
                }
            }
            e.tokens_out = tok["output"].as_i64();
            e.reasoning = tok["reasoning"].as_i64();
            let mut paragraphs = vec![];
            let mut patches = vec![];
            let mut projection = vec![];
            for (name, b) in blocks {
                let kind = s(&b["type"]);
                let state = &b["state"];
                let status = part_status(state);
                let params = if z {
                    text(&state["input"])
                } else if state["input"].is_null() {
                    String::new()
                } else {
                    state["input"].to_string().chars().take(500).collect()
                };
                let error = if z {
                    text(&state["error"])
                } else {
                    match &state["error"] {
                        Value::Null => String::new(),
                        Value::String(msg) => msg.clone(),
                        value => value.to_string(),
                    }
                    .chars()
                    .take(1000)
                    .collect()
                };
                let mut value = if z || matches!(kind, "text" | "reasoning") {
                    s(&b["text"]).to_string()
                } else {
                    String::new()
                };
                match kind {
                    "text" if !value.is_empty() => paragraphs.push(value.clone()),
                    "reasoning" if !value.is_empty() => e.thinking.push(value.clone()),
                    "patch" if !z => {
                        let files = list(&b["files"]).iter().map(s).collect::<Vec<_>>();
                        let mut patch = String::from("[patch");
                        if let Some(hash) = nullable(s(&b["hash"])) {
                            patch.push(' ');
                            patch.push_str(hash);
                        }
                        patch.push(']');
                        for file in &files {
                            patch.push('\n');
                            patch.push_str(file);
                        }
                        patches.push(patch);
                        value = format!("{}\0{}", s(&b["hash"]), files.join("\0"));
                    }
                    "tool" if matches!(status, "completed" | "error") => e.tools.push(Tool {
                        name: s(&b["tool"]).into(),
                        params: params.clone(),
                        error: error.clone(),
                        failed: status == "error",
                        ..Tool::default()
                    }),
                    "step-start" | "step-finish" if !z => {
                        r.discards
                            .push(Discard::new(0, "OpenCode step telemetry", true))
                    }
                    _ => (),
                }
                projection.push(json!([
                    name,
                    kind,
                    value,
                    s(&b["tool"]),
                    status,
                    params,
                    error
                ]));
            }
            e.fingerprint = message_fingerprint(mid, &msg, projection, z);
            if !z {
                let content = paragraphs.join("\n");
                paragraphs.clear();
                if !content.is_empty() {
                    paragraphs.push(content);
                }
                if role == "assistant" {
                    paragraphs.extend(patches);
                    if paragraphs.is_empty() {
                        paragraphs.extend(
                            e.tools
                                .iter()
                                .filter(|tool| !tool.name.is_empty())
                                .map(|tool| format!("[tool {}]", tool.name)),
                        );
                    }
                } else {
                    e.model.clear();
                    e.provider.clear();
                    e.cost = None;
                    e.tokens_in = None;
                    e.tokens_out = None;
                    e.reasoning = None;
                }
            }
            if role == "user" {
                e.human = paragraphs.join("\n\n");
                e.start = stamp(
                    msg["time"]
                        .get("created")
                        .unwrap_or(&record["time_created"]),
                );
            } else {
                e.agent = paragraphs.join("\n\n");
                e.end = stamp(
                    msg["time"]
                        .get("completed")
                        .unwrap_or(&record["time_updated"]),
                );
            }
            ses.exchanges.push(e);
            inc(&mut r.coverage["converted"], 1);
        }
        r.sessions.push(ses);
    }
    Ok(())
}

// Serialize the parser's typed projection in declaration order. Irrelevant
// fields, such as internal event payloads, must not change message identity.
fn message_fingerprint(id: &str, msg: &Value, parts: Vec<Value>, z: bool) -> String {
    let mut m = json!({"role":s(&msg["role"]),"parentID":s(&msg["parentID"]),"time":{"created":msg["time"]["created"],"completed":msg["time"]["completed"]}});
    if z {
        let model = &msg["model"];
        m["model"] = if model.is_null() {
            Value::Null
        } else {
            json!({"providerID":s(&model["providerID"]),"modelID":s(&model["modelID"]),"variant":s(&model["variant"])})
        };
    }
    for k in ["modelID", "providerID"] {
        m[k] = json!(s(&msg[k]));
    }
    m["cost"] = msg["cost"].clone();
    let t = &msg["tokens"];
    m["tokens"] = if t.is_null() {
        Value::Null
    } else {
        let cache = if t["cache"].is_null() {
            Value::Null
        } else {
            json!({"read":t["cache"]["read"],"write":t["cache"]["write"]})
        };
        json!({"input":t["input"],"output":t["output"],"reasoning":t["reasoning"],"cache":cache})
    };
    if z {
        m["synthetic"] = json!(msg["synthetic"] == true);
        for k in ["origin", "kind", "uiVisibility", "transcriptVisibility"] {
            m["semantics"][k] = json!(s(&msg["semantics"][k]));
        }
    }
    hash(go_json(&json!({"id":id,"message":m,"parts":parts})))
}
