//! Read-only imports from agent-owned SQLite stores. Never attach an external
//! store to the corpus connection or execute SQL taken from the source.
use super::*;
use rusqlite::types::ValueRef;
type ResultSet<T> = rusqlite::Result<T>;

pub(super) fn rows(db: &Connection, sql: &str, args: &[&str]) -> ResultSet<Vec<Value>> {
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
    if t.agent == "cursor" {
        use std::io::Read;
        let mut header = [0; 16];
        let mut file = fs::File::open(&t.path).map_err(str_err)?;
        if file.read_exact(&mut header).is_err() || &header != b"SQLite format 3\0" {
            return Ok(cursor::unclaimed());
        }
    }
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
    let (source, required) = match t.agent {
        "hermes" => (
            "Hermes",
            &[
                ("messages", "timestamp"),
                ("messages", "session_id"),
                ("sessions", "started_at"),
            ][..],
        ),
        v => (
            if v == "zcode" { "ZCode" } else { "OpenCode" },
            &[
                ("part", "data"),
                ("message", "data"),
                ("session", "time_created"),
            ][..],
        ),
    };
    for (table, column) in required {
        if !tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name=?)",
                [table, column],
                |r| r.get::<_, bool>(0),
            )
            .map_err(str_err)?
        {
            return Err(format!("{source} table {table} is missing column {column}"));
        }
    }
    if plural {
        hermes(&tx, &mut records)
    } else {
        code(&tx, t, &mut records)
    }
    .map_err(str_err)?;
    if t.agent == "opencode" && !t.companion_paths.is_empty() {
        let mut evidence = telegram(&t.companion_paths, report);
        for session in &mut records.sessions {
            if let Some(entries) = evidence.remove(s(&session.meta["native_session_id"])) {
                session.meta["channel"] = json!("telegram");
                session.meta["channel_provenance"]["opencode_telegram_bot"]["evidence"] = entries;
            }
        }
    }
    if !records.coverage.is_null() {
        report["message_coverage"][t.agent] = records.coverage.clone();
    }
    Ok(records)
}

fn telegram(paths: &[PathBuf], report: &mut Value) -> HashMap<String, Value> {
    use regex::Regex;
    use std::io::{BufRead, BufReader};
    let session = Regex::new(r"\bid=(ses_[A-Za-z0-9_-]+)").unwrap();
    let inline=Regex::new(r"\d{4}-\d{2}-\d{2}(?:[T ][0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?(?:Z|[+-][0-9]{2}:?[0-9]{2})?)?").unwrap();
    let day = Regex::new(r"\d{4}-\d{2}-\d{2}").unwrap();
    let mut evidence = HashMap::new();
    for path in paths {
        let mut read = || -> std::io::Result<()> {
            let file = fs::File::open(path)?;
            let fallback = day
                .find(path.file_name().and_then(|p| p.to_str()).unwrap_or(""))
                .map_or("", |m| m.as_str());
            for (i, line) in BufReader::new(file).lines().enumerate() {
                let line = line?;
                let date = inline.find(&line).map_or(fallback, |m| m.as_str());
                for (occurrence, m) in session.captures_iter(&line).enumerate() {
                    let id = &m[1];
                    let key = hash(format!("{}\0{}\0{occurrence}\0{id}", path.display(), i + 1));
                    let obj: &mut Value = evidence.entry(id.to_string()).or_default();
                    obj[key] = json!({"log_file":path,"line_date":date});
                }
            }
            Ok(())
        };
        if let Err(e) = read()
            && e.kind() != std::io::ErrorKind::NotFound
        {
            push(
                &mut report["warnings"],
                json!(format!(
                    "OpenCode Telegram bot log {} could not be read: {e}",
                    path.display()
                )),
            );
        }
    }
    evidence
}

#[derive(Default)]
struct HermesIntel {
    usage: HashMap<String, Vec<Value>>,
    routes: Vec<Value>,
    by_key: HashMap<String, Vec<usize>>,
    by_id: HashMap<String, Vec<usize>>,
    prompts: HashMap<String, Value>,
}
impl HermesIntel {
    fn read(db: &Connection) -> ResultSet<Self> {
        let mut intel = Self::default();
        let optional = |table: &str| -> ResultSet<_> {
            if db.table_exists(None, table)? {
                rows(db, &format!("SELECT * FROM {table}"), &[])
            } else {
                Ok(vec![])
            }
        };
        for usage in optional("session_model_usage")? {
            let Some(id) = nullable(s(&usage["session_id"])) else {
                continue;
            };
            let mut entry = json!({});
            for field in [
                "model",
                "billing_provider",
                "billing_base_url",
                "api_call_count",
                "input_tokens",
                "output_tokens",
                "cache_read_tokens",
                "cache_write_tokens",
                "reasoning_tokens",
                "estimated_cost_usd",
                "actual_cost_usd",
                "cost_source",
                "first_seen",
                "last_seen",
            ] {
                if usage[field].is_null() {
                    continue;
                }
                let key = match field {
                    "billing_provider" => "provider",
                    "billing_base_url" => "api_base",
                    "api_call_count" => "requests",
                    "input_tokens" => "tokens_in",
                    "output_tokens" => "tokens_out",
                    "cost_source" => "pricing_source",
                    x => x,
                };
                entry[key] = usage[field].clone();
            }
            intel.usage.entry(id.to_owned()).or_default().push(entry);
        }
        for row in optional("gateway_routing")? {
            let mut entry = data(&row["entry_json"]);
            if !entry.is_object() {
                entry = json!({});
            }
            for field in ["scope", "session_key", "updated_at"] {
                if !row[field].is_null() {
                    entry[field] = row[field].clone();
                }
            }
            if let Some(k) = nullable(s(&row["session_key"])) {
                intel
                    .by_key
                    .entry(k.into())
                    .or_default()
                    .push(intel.routes.len());
            }
            if let Some(id) = nullable(s(&entry["session_id"])) {
                intel
                    .by_id
                    .entry(id.into())
                    .or_default()
                    .push(intel.routes.len());
            }
            intel.routes.push(entry);
        }
        for row in optional("system_prompts")? {
            if let Some(key) = nullable(s(&row["hash"])) {
                let prompt = s(&row["prompt"]);
                intel.prompts.insert(key.into(),json!({"hash":key,"preview":prompt.chars().take(240).collect::<String>(),"bytes":prompt.len()}));
            }
        }
        Ok(intel)
    }
    fn attach(&self, row: &Value, ses: &mut Session) {
        if let Some(usage) = self.usage.get(&ses.id) {
            ses.meta["model_usage"] = json!(usage);
        }
        let mut seen = HashSet::new();
        let keys = self.by_key.get(s(&row["session_key"]));
        for &i in keys.into_iter().chain(self.by_id.get(&ses.id)).flatten() {
            if seen.insert(i) {
                push(&mut ses.meta["routing"], self.routes[i].clone());
            }
        }
        if let Some(prompt) = self.prompts.get(s(&row["system_prompt_hash"])) {
            ses.meta["system_prompt"] = prompt.clone();
        }
    }
}
fn hermes(db: &Connection, r: &mut Records) -> ResultSet<()> {
    let intel = HermesIntel::read(db)?;
    for (tables, reason) in [
        (
            &["messages_fts", "messages_fts_trigram"][..],
            "Hermes FTS shadow tables are not conversation content",
        ),
        (
            &[
                "session_turn_leases",
                "compression_locks",
                "gateway_hygiene_state",
                "async_delegations",
            ][..],
            "Hermes locks and leases are not conversation content",
        ),
    ] {
        for &table in tables {
            if db.table_exists(None, table)?
                && db.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table})"), [], |r| {
                    r.get::<_, bool>(0)
                })?
            {
                r.discards.push(Discard::new(0, reason, true));
                break;
            }
        }
    }

    for row in rows(db, "SELECT * FROM sessions ORDER BY started_at,id", &[])? {
        let mut ses = Session::new(s(&row["id"]), "hermes");
        ses.title = s(&row["title"]).into();
        ses.project = scan::base(s(&row["cwd"]));
        ses.started = from_epoch(&row["started_at"]);
        ses.ended = from_epoch(&row["ended_at"]);
        ses.meta = json!({"usage":{},"hermes":{}});
        intel.attach(&row, &mut ses);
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
        let mut pending = HashMap::<String, (String, String)>::new();
        let mut by_name = HashMap::<String, String>::new();
        let mut answered = false;
        let closed = !row["ended_at"].is_null();
        let order = if db.prepare("SELECT id FROM messages").is_ok() {
            "timestamp,id"
        } else {
            "timestamp"
        };
        for msg in rows(
            db,
            &format!("SELECT * FROM messages WHERE session_id=? ORDER BY {order}"),
            &[&ses.id],
        )? {
            if msg["active"] == 0 {
                continue;
            }
            let ts = from_epoch(&msg["timestamp"]);
            let content = s(&msg["content"]).trim();
            if !closed && ts > ses.ended {
                ses.ended = ts.clone();
            }
            if msg["role"] == "assistant"
                && let Some(reason) = nullable(s(&msg["finish_reason"]))
            {
                inc(&mut ses.meta["hermes"]["finish_reasons"][reason], 1);
            }
            match s(&msg["role"]) {
                "user" => {
                    finish_hermes(&mut ses, r, closed, answered);
                    pending.clear();
                    by_name.clear();
                    answered = false;
                    ses.exchanges.push(Exchange {
                        start: ts,
                        human: content.into(),
                        no_latency: true,
                        ..Default::default()
                    });
                }
                "assistant" => {
                    let thought = s(&msg["reasoning_content"]).trim();
                    let calls = data(&msg["tool_calls"]);
                    if thought.is_empty()
                        && content.is_empty()
                        && !list(&calls)
                            .iter()
                            .any(|x| !s(&x["function"]["name"]).is_empty())
                    {
                        continue;
                    }
                    let Some(e) = ses.exchanges.last_mut() else {
                        r.discards.push(
                            Discard::new(
                                0,
                                format!(
                                    "Hermes session {}: assistant content has no open human turn",
                                    ses.id
                                ),
                                false,
                            )
                            .category("Hermes assistant content has no open human turn"),
                        );
                        continue;
                    };
                    answered = true;
                    if !content.is_empty() {
                        e.agent = content.into();
                        e.end = ts;
                    }
                    if !thought.is_empty() {
                        e.thinking.push(thought.into());
                    }
                    for call in list(&calls) {
                        let f = &call["function"];
                        let name = s(&f["name"]);
                        if name.is_empty() {
                            continue;
                        }
                        let args = text(&f["arguments"]);
                        let summary =
                            if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&args) {
                                let mut fields = obj.keys().collect::<Vec<_>>();
                                fields.sort();
                                fields
                                    .iter()
                                    .take(3)
                                    .map(|k| format!("{}={}", k, text(&obj[*k])))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            } else {
                                args
                            }
                            .chars()
                            .take(200)
                            .collect::<String>();
                        by_name.insert(name.into(), summary.clone());
                        if let Some(id) =
                            nullable(s(&call["id"])).or_else(|| nullable(s(&call["call_id"])))
                        {
                            pending.insert(id.into(), (name.into(), summary));
                        }
                    }
                }
                "tool" => {
                    if let Some(e) = ses.exchanges.last_mut() {
                        answered = true;
                        let reported = nullable(s(&msg["tool_name"])).unwrap_or("unknown");
                        let (name, params) = pending
                            .get(s(&msg["tool_call_id"]))
                            .cloned()
                            .unwrap_or_else(|| {
                                (
                                    reported.to_owned(),
                                    by_name.get(reported).cloned().unwrap_or_default(),
                                )
                            });
                        let result = data(&msg["content"]);
                        let truth = |v: &Value| {
                            !v.is_null() && v != false && v != "" && v.as_f64() != Some(0.)
                        };
                        let error = if truth(&result["error"]) {
                            text(&result["error"])
                        } else if truth(&result["isError"])
                            || result["exit_code"].as_f64().is_some_and(|x| x != 0.)
                        {
                            content.into()
                        } else {
                            String::new()
                        };
                        e.tools.push(Tool {
                            name,
                            params,
                            failed: !error.is_empty(),
                            error: error.chars().take(500).collect(),
                            ..Default::default()
                        });
                    }
                }
                _ => (),
            }
        }
        finish_hermes(&mut ses, r, closed, answered);
        for e in &mut ses.exchanges {
            e.model = s(&row["model"]).into();
            e.provider = s(&row["billing_provider"]).into();
        }
        r.sessions.push(ses);
    }
    Ok(())
}

fn finish_hermes(ses: &mut Session, records: &mut Records, closed: bool, answered: bool) {
    if let Some(last) = ses.exchanges.last_mut() {
        if answered && last.agent.is_empty() {
            last.agent = if last.thinking.is_empty() {
                "[tool use]"
            } else {
                "[thinking only]"
            }
            .into();
        }
        if !closed && !answered {
            ses.exchanges.pop();
            records.deferred += 1;
        }
    }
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
    let mut ids = std::collections::HashSet::new();
    for row in rows(db, "SELECT * FROM session ORDER BY time_created,id", &[])? {
        let id = s(&row["id"]);
        if !ids.insert(id.to_owned()) {
            r.discards.push(Discard::new(
                0,
                format!("{}: duplicate session {id}", t.agent),
                false,
            ));
            continue;
        }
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
        let messages = ordered("message")?;
        let blocks = ordered("part")?;
        if let Some(record) = messages
            .iter()
            .chain(&blocks)
            .find(|record| !data(&record["data"]).is_object())
        {
            r.discards.push(Discard::new(
                0,
                format!(
                    "{} session {id}: malformed_json in {}",
                    if z { "ZCode" } else { "OpenCode" },
                    s(&record["id"])
                ),
                false,
            ));
            continue;
        }
        for part in blocks {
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
        for record in messages {
            let mid = s(&record["id"]);
            let msg = data(&record["data"]);
            let blocks = parts.remove(mid).unwrap_or_default();
            inc(&mut r.coverage["seen"], 1);
            let sem = &msg["semantics"];
            let role = s(&msg["role"]);
            let unsupported = format!("unsupported message role: {role}");
            let reason = if z && sem["kind"] == "timeline_event" {
                "timeline telemetry"
            } else if z
                && (msg["synthetic"] == true
                    || sem["uiVisibility"] == "hidden"
                    || sem["transcriptVisibility"] == "hidden")
            {
                "synthetic or hidden message"
            } else if !matches!(role, "user" | "assistant") {
                unsupported.as_str()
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
                } else if z {
                    let label = if reason == "timeline telemetry" {
                        "timeline message"
                    } else {
                        reason
                    };
                    r.discards
                        .push(Discard::new(0, format!("ZCode {label}"), true));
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
                    "step-start" | "step-finish" => r.discards.push(Discard::new(
                        0,
                        if z {
                            "ZCode step telemetry"
                        } else {
                            "OpenCode step telemetry"
                        },
                        true,
                    )),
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
            if z && role == "assistant" && paragraphs.is_empty() {
                paragraphs.extend(
                    e.tools
                        .iter()
                        .filter(|tool| !tool.name.is_empty())
                        .map(|tool| format!("[tool {}]", tool.name)),
                );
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
#[cfg(test)]
#[allow(non_snake_case)]
#[path = "../../tests/ingesta/foreign.rs"]
mod tests;
