use super::*;
#[path = "subagent.rs"]
mod subagent;
fn content(v: &Value) -> String {
    if let Some(raw) = v.as_str() {
        return raw.into();
    }
    list(v)
        .iter()
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
fn timestamp(v: &Value) -> String {
    let text = s(v);
    if DateTime::parse_from_rfc3339(text).is_ok() {
        text.into()
    } else {
        String::new()
    }
}
fn usage(field: &mut Option<i64>, v: &Value) {
    if let Some(count) = v.as_i64() {
        *field = Some(field.unwrap_or(0) + count);
    }
}
fn append(dest: &mut String, text: &str) {
    if text.is_empty() {
        return;
    }
    if !dest.is_empty() {
        dest.push('\n');
    }
    dest.push_str(text);
}
fn first(source: &str, default: &str) -> String {
    if source.is_empty() {
        default.into()
    } else {
        source.into()
    }
}
fn set(v: &mut Value, k: &str, x: &Value) {
    if !x.is_null() && x != "" && v[k].is_null() {
        v[k] = x.clone();
    }
}
fn raw(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        s.into()
    } else if v.is_null() {
        String::new()
    } else {
        v.to_string()
    }
}
pub(super) fn parse(t: &Target, bytes: &[u8]) -> Result<Records, String> {
    let mut r = Records::default();
    let data = String::from_utf8_lossy(bytes);
    if matches!(t.kind, "hermes_memory" | "codex_memory_aggregate") {
        aggregate(t, &data, &mut r);
        return Ok(r);
    }
    if matches!(
        t.kind,
        "claude_memory" | "codex_file" | "glm_skill" | "zcode_memory" | "grok_memory"
    ) {
        markdown(t, &data, &mut r);
        return Ok(r);
    }
    if t.kind == "grok_session_metadata" {
        grok_summary(t, &serde_json::from_slice(bytes).map_err(str_err)?, &mut r);
        return Ok(r);
    }
    if t.kind == "session_metadata" {
        let Ok(m) = serde_json::from_slice::<Value>(bytes) else {
            r.discards.push(Discard::new(1, "invalid JSON", false));
            return Ok(r);
        };
        let id = first(s(&m["cliSessionId"]), s(&m["sessionId"]));
        if id.is_empty() {
            r.discards.push(Discard::new(
                1,
                "session metadata has no supported identity (cliSessionId or sessionId)",
                false,
            ));
            return Ok(r);
        }
        let mut session = Session::new(
            &id,
            if t.agent == "claude-cowork" {
                "cowork"
            } else {
                t.agent
            },
        );
        session.title = s(&m["title"]).trim().into();
        session.meta["entrypoint"] = json!(if session.agent == "cowork" {
            "claude-cowork"
        } else {
            "claude-desktop"
        });
        for (from, to) in [
            ("cwd", "cwd"),
            ("originCwd", "cwd"),
            ("sessionId", "local_session_id"),
            ("model", "model"),
            ("permissionMode", "permission_mode"),
            ("initialMessage", "initial_message"),
            ("createdAt", "created_at_ms"),
            ("lastActivityAt", "last_activity_at_ms"),
            ("processName", "process_name"),
            ("vmProcessName", "vm_process_name"),
            ("userSelectedFolders", "user_selected_folders"),
            ("enabledMcpTools", "enabled_mcp_tools"),
        ] {
            set(&mut session.meta, to, &m[from]);
        }
        if t.agent == "claude-desktop" && m["cliSessionId"].is_string() {
            let mut ids: HashSet<_> = list(&m["priorCliSessionIds"]).iter().map(s).collect();
            ids.insert(&id);
            loop {
                let before = ids.len();
                for edge in list(&m["rewindEdges"]) {
                    let child = s(&edge["child"]);
                    if !child.is_empty() && ids.contains(child) {
                        ids.insert(s(&edge["parent"]));
                    }
                }
                if before == ids.len() {
                    break;
                }
            }
            for old in ids {
                if !old.is_empty() && old != id {
                    session.meta["desktop_rewind_parents"][old] = json!(true);
                }
            }
        }
        if s(&session.meta["cwd"]).is_empty() {
            session.project = t
                .path
                .parent()
                .and_then(Path::file_name)
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
        }
        let epoch_ms = |value: &Value| {
            value
                .as_f64()
                .map(|x| from_epoch(&json!(x / 1000.0)))
                .unwrap_or_default()
        };
        session.started = epoch_ms(&m["createdAt"]);
        session.ended = epoch_ms(&m["lastActivityAt"]);
        r.sessions.push(session);
        return Ok(r);
    }
    let data = if t.kind == "pi_session" {
        if data.trim().is_empty() {
            return Err("empty Pi session".into());
        }
        let complete = data.rfind('\n').map_or(0, |n| n + 1);
        if !data[complete..].trim().is_empty() {
            r.deferred += 1
        }
        &data[..complete]
    } else {
        &data
    };
    if t.kind == "subagent" {
        match subagent::probe(data) {
            Some(true) => (),
            Some(false) => return Err("it is not a Claude subagent transcript".into()),
            None => {
                r.discards.push(Discard::new(
                    0,
                    "subagent shape could not be identified in the probe window",
                    false,
                ));
                return Ok(r);
            }
        }
    }
    let mut lines = Vec::new();
    for (i, line) in data
        .lines()
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .enumerate()
    {
        match serde_json::from_str::<Value>(line) {
            Ok(row)
                if t.kind == "claude_session"
                    && !row["type"].is_null()
                    && !row["type"].is_string() =>
            {
                r.discards.push(
                    Discard::new(i + 1, "invalid JSON: expected a string record type", false)
                        .category("invalid JSON"),
                )
            }
            Ok(row) => lines.push((i + 1, row)),
            Err(e) => {
                let reason = if e.is_eof() {
                    "unexpected end of JSON input".into()
                } else {
                    let ch = line
                        .chars()
                        .nth(e.column().saturating_sub(1))
                        .unwrap_or('?');
                    let what = if line.starts_with('{') {
                        "looking for beginning of object key string"
                    } else {
                        "looking for beginning of value"
                    };
                    format!("invalid character '{ch}' {what}")
                };
                r.discards.push(
                    Discard::new(i + 1, format!("invalid JSON: {reason}"), false).category(
                        if t.kind == "codex_history" {
                            "invalid Codex history JSON"
                        } else {
                            "invalid JSON"
                        },
                    ),
                );
            }
        }
    }
    match t.kind {
        "subagent" => subagent::read(t, &lines, &mut r),
        "claude_session" | "cowork_audit" => {
            if lines.is_empty() && !data.trim().is_empty() && t.kind == "claude_session" {
                return Err("the Claude transcript contains no valid JSON lines".into());
            }
            claude(t, &lines, &mut r);
        }
        "grok_session" => grok(t, &lines, &mut r),
        "antigravity_session" => antigravity(t, &lines, &mut r),
        "codex_session" => codex(t, &lines, &mut r),
        "codex_history" => history(&lines, &mut r),
        "pi_session" => pi::messages(t, &lines, &mut r)?,
        "qwen_code" => qwen_messages(t, &lines, &mut r)?,
        _ => return Err(format!("unsupported source {}", t.kind)),
    }
    Ok(r)
}
fn markdown(t: &Target, data: &str, r: &mut Records) {
    let mut agent = t.agent;
    let mut layer = "user".to_owned();
    let mut body = data.trim().to_owned();
    let mut meta = json!({"file_name":t.filename(),"file_path":t.path});
    match t.kind {
        "claude_memory" | "zcode_memory" => {
            if t.kind == "claude_memory" {
                agent = "claude-code";
            }
            layer.clear();
            let normalized = data.replace("\r\n", "\n");
            if let Some((header, text)) = normalized
                .strip_prefix("---\n")
                .and_then(|t| t.split_once("\n---\n"))
            {
                for line in header.lines() {
                    if let Some((key, val)) = line.split_once(':') {
                        let val = val.trim().trim_matches(['\'', '"']);
                        if val.is_empty() {
                            continue;
                        }
                        match key.trim() {
                            "type" => layer = val.into(),
                            "name" => meta["memory_name"] = json!(val),
                            "description" => meta["memory_description"] = json!(val),
                            _ => (),
                        }
                    }
                }
                body = text.trim().into();
            }
        }
        "codex_file" => {
            layer = "feedback".into();
            meta["source_type"] = json!(if t.filename().ends_with(".rules") {
                "rule"
            } else {
                "memory"
            });
        }
        "grok_memory" => layer.clear(),
        "glm_skill" => meta["source_type"] = json!("skill"),
        _ => (),
    }
    meta["_cron_source"] = json!(agent);
    if !body.is_empty() {
        r.memories.push(Memory {
            agent: agent.into(),
            layer,
            content: body,
            metadata: meta,
            project: t.project.clone(),
            ..Memory::default()
        });
    }
}
// A tool error can be reported *after* a new prompt. The previous exchange
// must be revisited unless the tail itself contains the matching call.
pub(super) fn can_append_claude(tail: &[u8]) -> bool {
    let mut calls = HashSet::new();
    for line in tail.split(|b| *b == b'\n') {
        if !line.windows(5).any(|chunk| chunk == b"tool_") {
            continue;
        }
        let Ok(event) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        for b in list(&event["message"]["content"]) {
            match s(&b["type"]) {
                "tool_use" => {
                    calls.insert(s(&b["id"]).to_owned());
                }
                "tool_result" if !calls.contains(s(&b["tool_use_id"])) => return false,
                _ => (),
            }
        }
    }
    true
}
fn claude(t: &Target, lines: &[(usize, Value)], r: &mut Records) {
    let mut ses = Session::new(t.filename().trim_end_matches(".jsonl"), t.agent);
    ses.project = t.project.clone();
    if t.kind == "cowork_audit" {
        let meta = t
            .path
            .parent()
            .and_then(|p| fs::read(p.with_extension("json")).ok())
            .and_then(|m| serde_json::from_slice::<Value>(&m).ok())
            .unwrap_or_default();
        ses.id = first(s(&meta["cliSessionId"]), s(&meta["sessionId"]));
        ses.project = t
            .path
            .parent()
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        ses.meta["entrypoint"] = json!("claude-cowork");
        ses.title = s(&meta["title"]).trim().into();
        set(&mut ses.meta, "initial_message", &meta["initialMessage"]);
    }
    let mut open = None;
    let mut after = false;
    let mut responses = 0;
    let mut backfill = HashMap::new();
    for (_, line) in lines {
        let msg = &line["message"];
        if t.kind == "claude_session" {
            set(&mut ses.meta, "cwd", &line["cwd"]);
            set(&mut ses.meta, "model", &msg["model"]);
        }
        if ses.id.is_empty() {
            ses.id = s(&line["session_id"]).into();
        }
        let ts = first(
            &timestamp(&line["_audit_timestamp"]),
            &timestamp(&line["timestamp"]),
        );
        let blocks = list(&msg["content"]);
        let text = content(&msg["content"]);
        match s(&line["type"]) {
            "user" | "summary" => {
                let mut has_result = false;
                for block in blocks.iter().filter(|v| v["type"] == "tool_result") {
                    has_result = true;
                    if block["is_error"] == true {
                        backfill.insert(
                            s(&block["tool_use_id"]),
                            content(&block["content"])
                                .chars()
                                .take(1000)
                                .collect::<String>(),
                        );
                    }
                }
                if has_result && text.is_empty() {
                    continue;
                }
                if let Some(turn) = open.take()
                    && responses > 0
                {
                    ses.exchanges.push(turn);
                }
                responses = 0;
                if line["type"] == "summary" {
                    after = true;
                    inc(&mut ses.meta["compactions"], 1);
                    continue;
                }
                open = Some(Exchange {
                    human: text,
                    start: ts,
                    compacted: after,
                    ..Exchange::default()
                });
                after = false;
            }
            "assistant" => {
                let Some(turn) = open.as_mut() else {
                    if !text.is_empty() || !blocks.is_empty() {
                        r.discards.push(Discard::new(
                            0,
                            "assistant content has no open human turn",
                            false,
                        ));
                    }
                    continue;
                };
                if turn.end.is_empty() {
                    turn.end = ts;
                }
                if turn.model.is_empty() {
                    turn.model = s(&msg["model"]).into();
                }
                let cost = &msg["usage"];
                for key in [
                    "input_tokens",
                    "cache_creation_input_tokens",
                    "cache_read_input_tokens",
                ] {
                    usage(&mut turn.tokens_in, &cost[key]);
                }
                usage(&mut turn.tokens_out, &cost["output_tokens"]);
                responses += blocks.len().max(usize::from(!text.is_empty()));
                append(&mut turn.agent, &text);
                for b in blocks {
                    match s(&b["type"]) {
                        "thinking" => turn.thinking.push(s(&b["thinking"]).into()),
                        "tool_use" => {
                            let args = raw(&b["input"]);
                            let args = if matches!(args.as_str(), "{}" | "[]" | "null") {
                                String::new()
                            } else {
                                args.chars().take(500).collect()
                            };
                            turn.tools.push(Tool {
                                id: s(&b["id"]).into(),
                                name: s(&b["name"]).into(),
                                params: args,
                                ..Tool::default()
                            });
                        }
                        _ => (),
                    }
                }
            }
            _ => (),
        }
    }
    if let Some(turn) = open {
        if responses > 0 {
            ses.exchanges.push(turn);
        } else {
            r.deferred += 1;
        }
    }
    for turn in &mut ses.exchanges {
        for tool in &mut turn.tools {
            if let Some(error) = backfill.get(tool.id.as_str()) {
                tool.failed = true;
                tool.error = error.clone();
            }
            tool.id.clear();
        }
    }
    ses.set_span();
    if t.kind != "cowork_audit" || !ses.exchanges.is_empty() {
        r.sessions.push(ses);
    }
}
fn prompt(id: &str, line: &Value) -> Exchange {
    let start = from_epoch(&line["ts"]);
    let human = s(&line["text"]).to_owned();
    let source_id = format!(
        "codex-history:{}",
        hash(go_json(&json!([id, start, human])))
    );
    Exchange {
        start,
        human,
        source_id,
        ..Exchange::default()
    }
}
fn history(lines: &[(usize, Value)], r: &mut Records) {
    let mut refs = HashMap::new();
    for (i, line) in lines {
        let id = s(&line["session_id"]);
        if !s(&line["type"]).is_empty() {
            r.discards.push(
                Discard::new(
                    *i,
                    format!(
                        "codex runtime record not ingested from history: {}",
                        s(&line["type"])
                    ),
                    true,
                )
                .category("codex runtime record not ingested from history"),
            );
            continue;
        }
        if id.is_empty()
            || line["ts"].as_f64().unwrap_or_default() <= 0.0
            || s(&line["text"]).trim().is_empty()
        {
            r.discards.push(
                Discard::new(*i, "Codex history record is not a valid prompt", false)
                    .category("invalid Codex history record"),
            );
            continue;
        }
        let index = refs.entry(id).or_insert_with(|| {
            r.sessions.push(Session::new(id, "codex"));
            r.sessions.len() - 1
        });
        let ses = &mut r.sessions[*index];
        let turn = prompt(id, line);
        if ses.started.is_empty() || ses.started > turn.start {
            ses.started = turn.start.clone();
        }
        if ses.ended < turn.start {
            ses.ended = turn.start.clone();
        }
        ses.exchanges.push(turn);
    }
}
fn tool_failed(raw: &str) -> bool {
    if let Ok(v) = serde_json::from_str::<Value>(raw)
        && let Some(code) = v["metadata"]["exit_code"].as_i64()
    {
        return code != 0;
    }
    raw.lines().any(|line| {
        line.trim()
            .strip_prefix("Process exited with code ")
            .and_then(|x| x.trim().parse::<i64>().ok())
            .is_some_and(|x| x != 0)
    })
}
fn codex(t: &Target, lines: &[(usize, Value)], r: &mut Records) {
    let mut ses = Session::new(t.filename().trim_end_matches(".jsonl"), t.agent);
    ses.owners = true;
    let mut open: Option<Exchange> = None;
    let mut at = 0;
    let mut history = Vec::new();
    let mut recovered = Vec::new();
    let mut human: Option<Exchange> = None;
    for (record, line) in lines {
        let p = &line["payload"];
        let kind = s(&line["type"]);
        let tag = s(&p["type"]);
        let ts = timestamp(&line["timestamp"]);
        if kind == "event_msg"
            && matches!(tag, "user_message" | "task_complete")
            && p["content"].is_object()
        {
            r.discards
                .push(Discard::new(*record, "invalid Codex event content", false));
            continue;
        }
        match (kind, tag) {
            ("session_meta", _) => {
                if !s(&p["id"]).is_empty() {
                    ses.id = s(&p["id"]).into();
                }
                ses.started = timestamp(&p["timestamp"]);
                for key in ["cwd", "cli_version", "model_provider"] {
                    set(&mut ses.meta, key, &p[key]);
                }
            }
            ("turn_context", _) => {
                for (key, field) in [("model", "model"), ("effort", "reasoning_effort")] {
                    if !s(&p[key]).is_empty() {
                        ses.meta[field] = p[key].clone();
                    }
                }
            }
            ("event_msg", "user_message") => {
                if let Some(turn) = open.take() {
                    r.discards.push(Discard::new(
                        at,
                        "turn superseded by a later question before it completed",
                        false,
                    ));
                    ses.orphans.extend(turn.tools);
                }
                at = *record;
                open = Some(Exchange {
                    human: s(&p["message"]).into(),
                    start: ts,
                    model: s(&ses.meta["model"]).into(),
                    provider: s(&ses.meta["model_provider"]).into(),
                    no_latency: true,
                    ..Exchange::default()
                });
            }
            ("event_msg", "agent_message") => {
                if let Some(turn) = open.as_mut() {
                    turn.agent = s(&p["message"]).into();
                }
            }
            ("event_msg", "task_complete") => {
                if let Some(mut turn) = open.take() {
                    turn.agent = first(s(&p["last_agent_message"]), &turn.agent);
                    turn.end = ts;
                    turn.turn_id = s(&p["turn_id"]).into();
                    ses.exchanges.push(turn);
                } else {
                    r.discards.push(Discard::new(
                        *record,
                        "completed turn has no user message",
                        false,
                    ));
                }
            }
            ("event_msg", "turn_aborted") => {
                if let Some(turn) = open.take() {
                    r.discards
                        .push(Discard::new(*record, "aborted turn", false));
                    ses.orphans.extend(turn.tools);
                }
            }
            ("event_msg", "token_count") => {
                if let Some(turn) = open.as_mut() {
                    let u = &p["info"]["last_token_usage"];
                    usage(&mut turn.tokens_in, &u["input_tokens"]);
                    usage(&mut turn.tokens_out, &u["output_tokens"]);
                    usage(&mut turn.reasoning, &u["reasoning_output_tokens"]);
                }
            }
            ("response_item", "reasoning") | ("event_msg", "agent_reasoning") => {
                let summary = list(&p["summary"])
                    .iter()
                    .filter_map(|part| part.as_str().or_else(|| part["text"].as_str()))
                    .collect::<Vec<_>>()
                    .join(" ");
                let thought = first(s(&p["text"]), &summary);
                if thought.trim().is_empty() && kind == "response_item" {
                    r.discards.push(Discard::new(
                        *record,
                        "codex reasoning kept no readable summary",
                        true,
                    ));
                } else if let Some(turn) = open.as_mut()
                    && !turn.thinking.contains(&thought)
                {
                    turn.thinking.push(thought);
                }
            }
            ("response_item", "function_call" | "custom_tool_call") => {
                let tool = Tool {
                    id: s(&p["call_id"]).into(),
                    name: s(&p["name"]).into(),
                    params: first(&raw(&p["arguments"]), s(&p["input"]))
                        .chars()
                        .take(500)
                        .collect(),
                    ..Tool::default()
                };
                if let Some(turn) = open.as_mut() {
                    turn.tools.push(tool);
                } else {
                    ses.orphans.push(tool);
                }
            }
            ("response_item", "function_call_output" | "custom_tool_call_output") => {
                let call = s(&p["call_id"]);
                let text = raw(&p["output"]);
                let found = open
                    .iter_mut()
                    .flat_map(|e| e.tools.iter_mut())
                    .chain(ses.orphans.iter_mut())
                    .find(|x| x.id == call);
                if let Some(tool) = found {
                    if tool_failed(&text) {
                        tool.failed = true;
                        tool.error = text.chars().take(1000).collect();
                    }
                } else {
                    r.discards.push(
                        Discard::new(
                            *record,
                            format!("tool verdict has unknown call_id: {call}"),
                            false,
                        )
                        .category("tool verdict has unknown call_id"),
                    );
                }
            }
            ("response_item", "message") => {
                let text = content(&p["content"]);
                if p["role"] == "user" {
                    human = Some(Exchange {
                        human: text,
                        start: ts,
                        model: s(&ses.meta["model"]).into(),
                        provider: s(&ses.meta["model_provider"]).into(),
                        no_latency: true,
                        ..Exchange::default()
                    });
                } else if p["role"] == "assistant"
                    && let Some(mut turn) = human.take()
                {
                    turn.end = ts;
                    turn.agent = text;
                    recovered.push(turn);
                }
            }
            ("", _)
                if !s(&line["text"]).trim().is_empty()
                    && line["ts"].as_f64().is_some_and(|q| q > 0.0) =>
            {
                history.push(prompt(&first(s(&line["session_id"]), &ses.id), line))
            }
            _ => {
                let (label, name) = match kind {
                    "event_msg" => ("event", tag),
                    "response_item" => ("response item", tag),
                    _ => ("record type", kind),
                };
                let category = format!("codex runtime {label} not ingested");
                r.discards.push(
                    Discard::new(
                        *record,
                        format!("{category}: {}", first(name, "unnamed")),
                        true,
                    )
                    .category(category),
                );
            }
        }
    }
    if let Some(open) = open {
        r.deferred += 1;
        ses.orphans.extend(open.tools);
    }
    if ses.exchanges.is_empty() {
        if human.is_some() {
            r.deferred += 1;
        }
        ses.exchanges = recovered;
    }
    if ses.exchanges.is_empty() {
        for turn in history {
            if ses.started.is_empty() || ses.started > turn.start {
                ses.started = turn.start.clone();
            }
            if ses.ended < turn.start {
                ses.ended = turn.start.clone();
            }
            ses.exchanges.push(turn);
        }
    }
    for turn in &ses.exchanges {
        if ses.ended < turn.end {
            ses.ended = turn.end.clone();
        }
    }
    r.sessions.push(ses);
}
#[path = "pi.rs"]
mod pi;
// Qwen may send several model messages and tool responses for one user turn.
// Only the final assistant reply, after every call has returned, closes it.
#[derive(Default)]
struct QwenTurn {
    exchange: Exchange,
    calls: HashMap<String, usize>,
    pending: usize,
    answered: bool,
}
impl QwenTurn {
    fn finish(self, ses: &mut Session, r: &mut Records) {
        if self.answered && self.pending == 0 {
            ses.exchanges.push(self.exchange);
        } else {
            r.deferred += 1;
        }
    }
    fn assistant(&mut self, line: &Value, parts: &[Value]) {
        let e = &mut self.exchange;
        let stamp = s(&line["timestamp"]);
        if stamp > e.end.as_str() {
            e.end = stamp.into();
        }
        if e.model.is_empty() {
            e.model = s(&line["model"]).into();
        }
        let u = &line["usageMetadata"];
        usage(&mut e.tokens_in, &u["promptTokenCount"]);
        usage(&mut e.tokens_out, &u["candidatesTokenCount"]);
        usage(&mut e.reasoning, &u["thoughtsTokenCount"]);
        self.answered = true;
        for part in parts {
            append(&mut e.agent, s(&part["text"]).trim());
            let call = &part["functionCall"];
            if !call.is_object() {
                continue;
            }
            self.answered = false;
            self.pending += 1;
            let id = s(&call["id"]);
            if !id.is_empty() {
                self.calls.insert(id.into(), e.tools.len());
            }
            let args = call["args"].to_string();
            e.tools.push(Tool {
                name: s(&call["name"]).into(),
                params: match args.as_str() {
                    "null" | "{}" | "[]" => String::new(),
                    _ => args.chars().take(500).collect(),
                },
                ..Tool::default()
            });
        }
    }
    fn result(&mut self, response: &Value, result: &Value) -> bool {
        let Some(index) = self.calls.remove(s(&response["id"])) else {
            return false;
        };
        self.pending -= 1;
        let tool = &mut self.exchange.tools[index];
        let status = s(&result["status"]);
        let error = first(&raw(&result["error"]), &raw(&response["response"]["error"]));
        tool.failed = (!status.is_empty() && status != "success") || !error.is_empty();
        if tool.failed {
            tool.error = first(&error, status).chars().take(1000).collect();
        }
        true
    }
}

fn qwen_messages(t: &Target, lines: &[(usize, Value)], r: &mut Records) -> Result<(), String> {
    let mut ses = Session::new("", t.agent);
    ses.meta["source_path"] = json!(t.path);
    let mut open: Option<QwenTurn> = None;
    for (record, line) in lines {
        let reject = |reason: &str| Discard::new(*record, reason, false);
        let id = s(&line["sessionId"]);
        if id.is_empty() {
            r.discards
                .push(reject("Qwen Code record has no session id"));
            continue;
        }
        if ses.id.is_empty() {
            ses.id = id.into();
        } else if id != ses.id {
            r.discards
                .push(reject("Qwen Code record belongs to another session"));
            continue;
        }
        set(&mut ses.meta, "cwd", &line["cwd"]);
        if ses.project.is_empty() {
            ses.project = scan::base(s(&ses.meta["cwd"]));
        }
        set(&mut ses.meta, "git_branch", &line["gitBranch"]);
        set(&mut ses.meta, "qwen_version", &line["version"]);
        let parts = list(&line["message"]["parts"]);
        match s(&line["type"]) {
            "system" => r.discards.push(Discard::new(
                *record,
                "Qwen Code runtime system record not ingested",
                true,
            )),
            "user" => {
                if let Some(turn) = open.take() {
                    turn.finish(&mut ses, r)
                }
                let mut turn = QwenTurn::default();
                turn.exchange.start = s(&line["timestamp"]).into();
                for part in parts {
                    append(&mut turn.exchange.human, s(&part["text"]).trim());
                }
                if turn.exchange.human.is_empty() {
                    r.discards
                        .push(reject("Qwen Code user message has no readable text"));
                }
                open = Some(turn);
            }
            "assistant" => match &mut open {
                Some(turn) => turn.assistant(line, parts),
                None => r.discards.push(reject(
                    "Qwen Code assistant message arrived before a user message",
                )),
            },
            "tool_result" => {
                let Some(turn) = &mut open else {
                    r.discards.push(reject(
                        "Qwen Code tool result arrived before a user message",
                    ));
                    continue;
                };
                for part in parts {
                    let response = &part["functionResponse"];
                    if response.is_object() && !turn.result(response, &line["toolCallResult"]) {
                        r.discards
                            .push(reject("Qwen Code tool result has no matching call"));
                    }
                }
            }
            other => r.discards.push(reject(&format!(
                "unknown Qwen Code record type: {}",
                first(other, "unnamed")
            ))),
        }
    }
    if ses.id.is_empty() {
        return Err("the Qwen Code chat declares no session".into());
    }
    if let Some(turn) = open {
        turn.finish(&mut ses, r)
    }
    ses.set_span();
    r.sessions.push(ses);
    Ok(())
}

pub(super) fn path_decode(input: &str) -> String {
    let mut result = vec![];
    let mut rest = input.as_bytes();
    while !rest.is_empty() {
        if rest[0] == b'%'
            && rest.len() >= 3
            && let Ok(hex) = std::str::from_utf8(&rest[1..3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            result.push(byte);
            rest = &rest[3..];
        } else {
            result.push(rest[0]);
            rest = &rest[1..];
        }
    }
    String::from_utf8_lossy(&result).into_owned()
}

fn grok_summary(t: &Target, data: &Value, r: &mut Records) {
    let id = if t.path.ends_with("summary.json") {
        t.path
            .parent()
            .and_then(Path::file_name)
            .and_then(|p| p.to_str())
            .unwrap_or_else(|| s(&data["info"]["id"]))
    } else {
        s(&data["info"]["id"])
    };
    if id.is_empty() {
        r.discards.push(Discard::new(
            1,
            "grok session metadata has no identity (info.id)",
            false,
        ));
        return;
    }
    let mut ses = Session::new(id, "grok");
    ses.title = s(&data["generated_title"]).trim().into();
    ses.started = timestamp(&data["created_at"]);
    ses.ended = first(
        &timestamp(&data["last_active_at"]),
        &timestamp(&data["updated_at"]),
    );
    set(&mut ses.meta, "cwd", &data["info"]["cwd"]);
    set(&mut ses.meta, "model", &data["current_model_id"]);
    for k in [
        "git_root_dir",
        "git_remotes",
        "head_commit",
        "head_branch",
        "agent_name",
        "sandbox_profile",
        "reasoning_effort",
        "session_summary",
        "request_id",
        "last_turn_summary",
        "last_turn_summary_prompt",
    ] {
        set(&mut ses.meta, k, &data[k]);
    }
    for k in ["num_messages", "num_chat_messages", "chat_format_version"] {
        ses.meta[k] = json!(n(&data[k]));
    }
    r.sessions.push(ses);
}
fn grok(t: &Target, lines: &[(usize, Value)], r: &mut Records) {
    let parent = t.path.parent().unwrap_or(Path::new(""));
    let mut ses = Session::new(
        &parent.file_name().unwrap_or_default().to_string_lossy(),
        "grok",
    );
    if let Ok(bytes) = fs::read(parent.join("summary.json"))
        && let Ok(summary) = serde_json::from_slice::<Value>(&bytes)
    {
        ses.title = s(&summary["generated_title"]).trim().into();
    }
    if let Some(dir) = parent.parent().and_then(Path::file_name) {
        let cwd = path_decode(&dir.to_string_lossy());
        if cwd.starts_with('/') {
            ses.project = scan::base(&cwd);
            ses.meta["cwd"] = json!(cwd);
        }
    }
    let mut tools = HashMap::<String, usize>::new();
    for (record, line) in lines {
        let update = &line["params"]["update"];
        let kind = s(&update["sessionUpdate"]);
        let ts = from_epoch(&line["timestamp"]);
        let block = &update["content"];
        let text = s(&block["text"]);
        let excluded = |what: &str, name: &str| {
            let category = format!("grok {what} not ingested");
            Discard::new(
                *record,
                format!("{category}: {}", first(name, "unnamed")),
                true,
            )
            .category(category)
        };
        if line["method"] == "_x.ai/session/update" {
            r.discards.push(excluded("runtime update", kind));
            continue;
        }
        if line["method"] != "session/update" {
            r.discards.push(Discard::new(
                *record,
                format!(
                    "unknown Grok update method: {}",
                    first(s(&line["method"]), "unnamed")
                ),
                false,
            ));
            continue;
        }
        let attachment = |actor: &str| {
            if !block.is_object() {
                Discard::new(*record, format!("invalid Grok {actor} content"), false)
            } else {
                excluded(
                    &format!("{actor} attachment"),
                    &first(s(&block["type"]), s(&block["mimeType"])),
                )
            }
        };
        if kind == "user_message_chunk" {
            let index = raw(&update["_meta"]["promptIndex"]);
            let source_id = if index.is_empty() {
                String::new()
            } else {
                format!("grok-prompt:{index}")
            };
            if ses.exchanges.last().is_none_or(|e| {
                if source_id.is_empty() {
                    !e.end.is_empty()
                } else {
                    e.source_id != source_id
                }
            }) {
                tools.clear();
                ses.exchanges.push(Exchange {
                    start: ts,
                    source_id,
                    model: s(&update["_meta"]["modelId"])
                        .trim_end_matches("-build")
                        .into(),
                    ..Exchange::default()
                });
            }
            if block["type"] == "text" {
                ses.exchanges.last_mut().unwrap().human.push_str(text);
            } else {
                r.discards.push(attachment("user"));
            }
            continue;
        }
        if !matches!(
            kind,
            "agent_message_chunk"
                | "agent_thought_chunk"
                | "tool_call"
                | "tool_call_update"
                | "plan"
        ) {
            r.discards.push(Discard::new(
                *record,
                format!("unknown Grok content update: {}", first(kind, "unnamed")),
                false,
            ));
            continue;
        }
        let Some(e) = ses.exchanges.last_mut() else {
            let reason = if kind == "tool_call_update" {
                format!(
                    "grok tool update arrived before any user prompt: {}",
                    first(s(&update["toolCallId"]), "unnamed")
                )
            } else {
                "grok content update arrived before any user prompt".into()
            };
            r.discards.push(Discard::new(*record, reason, false));
            continue;
        };
        match kind {
            "agent_message_chunk" | "agent_thought_chunk" if block["type"] != "text" => {
                r.discards
                    .push(attachment(if kind == "agent_thought_chunk" {
                        "agent thought"
                    } else {
                        "agent"
                    }));
                continue;
            }
            "agent_message_chunk" | "agent_thought_chunk" if text.is_empty() => continue,
            "agent_message_chunk" => e.agent.push_str(text),
            "agent_thought_chunk" => {
                if e.thinking.is_empty() {
                    e.thinking.push(String::new());
                }
                e.thinking[0].push_str(text);
            }
            "tool_call" | "tool_call_update" => {
                let id = s(&update["toolCallId"]);
                if kind == "tool_call" {
                    let name = first(
                        &first(
                            s(&update["_meta"]["x.ai/tool"]["name"]),
                            s(&update["_meta"]["tool"]["name"]),
                        ),
                        &first(s(&update["kind"]), s(&update["title"])),
                    );
                    if !id.is_empty() {
                        tools.insert(id.into(), e.tools.len());
                    }
                    e.tools.push(Tool {
                        name,
                        params: raw(&update["rawInput"]).chars().take(500).collect(),
                        ..Tool::default()
                    });
                }
                let index = if kind == "tool_call" {
                    Some(e.tools.len() - 1)
                } else {
                    tools.get(id).copied()
                };
                if index.is_none() {
                    r.discards.push(Discard::new(
                        *record,
                        format!("tool update has unknown toolCallId: {id}"),
                        false,
                    ));
                } else if let Some(i) = index
                    && matches!(s(&update["status"]), "failed" | "error")
                {
                    e.tools[i].failed = true;
                    let joined = list(block)
                        .iter()
                        .map(|v| s(&v["content"]))
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n");
                    e.tools[i].error =
                        first(&raw(&update["rawOutput"]), &first(&joined, &raw(block)))
                            .chars()
                            .take(1000)
                            .collect();
                }
            }
            "plan" => e.thinking.push(
                list(&update["entries"])
                    .iter()
                    .map(|item| s(&item["content"]))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            _ => continue,
        }
        if ts > e.end {
            e.end = ts;
        }
    }
    if ses.exchanges.last().is_some_and(|e| {
        e.end.is_empty() && e.agent.is_empty() && e.tools.is_empty() && e.thinking.is_empty()
    }) {
        r.deferred += 1;
        ses.exchanges.pop();
    }
    for e in &mut ses.exchanges {
        e.fingerprint = export::fingerprint(e, true);
    }
    ses.set_span();
    r.sessions.push(ses);
}

fn antigravity(t: &Target, lines: &[(usize, Value)], r: &mut Records) {
    let Some(conversation) = t
        .path
        .ancestors()
        .nth(3)
        .and_then(Path::file_name)
        .and_then(|v| v.to_str())
    else {
        return;
    };
    let mut ses = Session::new(&format!("antigravity:{conversation}"), "antigravity");
    for (_, step) in lines {
        let body = s(&step["content"]);
        let ts = s(&step["created_at"]);
        match s(&step["type"]) {
            "USER_INPUT" => {
                let request = body
                    .split_once("<USER_REQUEST>")
                    .map(|(_, part)| part.split("</USER_REQUEST>").next().unwrap_or(""))
                    .unwrap_or(body);
                ses.exchanges.push(Exchange {
                    human: request.trim().into(),
                    start: ts.into(),
                    ..Exchange::default()
                });
            }
            "PLANNER_RESPONSE" => {
                let Some(turn) = ses.exchanges.last_mut() else {
                    continue;
                };
                append(&mut turn.agent, body.trim());
                if ts > turn.end.as_str() {
                    turn.end = ts.into();
                }
                turn.model = first(s(&step["model"]), &turn.model);
                usage(&mut turn.tokens_in, &step["input_tokens"]);
                usage(&mut turn.tokens_out, &step["output_tokens"]);
                if let Some(text) = nullable(s(&step["thinking"]).trim()) {
                    turn.thinking.push(text.into());
                }
                for call in list(&step["tool_calls"]) {
                    turn.tools.push(Tool {
                        name: s(&call["name"]).into(),
                        params: raw(&call["args"]),
                        ..Tool::default()
                    });
                }
            }
            _ => (),
        }
    }
    if let Some(root) = t.path.ancestors().nth(5) {
        let mut preview = String::new();
        let summary = root.join("conversation_summaries.db");
        if summary.is_file() && let Ok(conn)=db::connect(&summary,true) &&
            let Ok((title,hint,uris))=conn.query_row("SELECT title,preview,workspace_uris FROM conversation_summaries WHERE conversation_id=?",[conversation],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?))){
            ses.title=title.trim().into();preview=hint.trim().into();
            if let Ok(workspaces)=serde_json::from_str::<Vec<String>>(&uris)&&let Some(path)=workspaces.first().and_then(|s|s.strip_prefix("file://")){
                ses.meta["cwd"]=json!(path_decode(path));
            }
        }
        if ses.title.is_empty()
            && let Ok(body) = fs::read_to_string(
                root.join("annotations")
                    .join(format!("{conversation}.pbtxt")),
            )
            && let Some((_, value)) = body.split_once("title:")
            && let Some(Ok(title)) = serde_json::Deserializer::from_str(value.trim_start())
                .into_iter::<String>()
                .next()
        {
            ses.title = title.trim().into();
        }
        if ses.title.is_empty() {
            ses.title = preview;
        }
    }
    ses.set_span();
    r.sessions.push(ses);
}

// Each thread or block has a durable identity under the original path.
fn aggregate(t: &Target, data: &str, r: &mut Records) {
    let path = t.path.to_string_lossy();
    if t.kind == "hermes_memory" {
        let user =
            regex::Regex::new(r"(?i)\b(i am|my name|lives in|based in|identity|biography)\b")
                .unwrap();
        let feedback = regex::Regex::new(
            r"(?i)\b(prefer|prefers|review|expect|expects|never|do not|don't|wants|hate|hates)\b",
        )
        .unwrap();
        for block in data
            .replace("\r\n", "\n")
            .split('§')
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            let layer = if user.is_match(block) {
                "user"
            } else if feedback.is_match(block) {
                "feedback"
            } else {
                "pattern"
            };
            let digest = hash(block);
            let meta = json!({"_cron_source":"hermes","aggregate_file_path":path,"block_hash":digest,"file_name":t.filename(),"file_path":format!("{path}#block={digest}")});
            r.memories.push(Memory {
                agent: t.agent.into(),
                layer: layer.into(),
                content: block.into(),
                metadata: meta,
                ..Memory::default()
            });
        }
        return;
    }
    let heading = regex::Regex::new(r"(?m)^## Thread `([^`\r\n]+)`[ \t]*$").unwrap();
    let boundaries = heading.captures_iter(data).collect::<Vec<_>>();
    for (i, cap) in boundaries.iter().enumerate() {
        let end = boundaries
            .get(i + 1)
            .map(|n| n.get(0).unwrap().start())
            .unwrap_or(data.len());
        let block = data[cap.get(0).unwrap().start()..end].trim();
        let field = |name: &str| {
            block
                .lines()
                .find_map(|line| line.strip_prefix(name))
                .unwrap_or("")
                .trim()
        };
        let stamp = field("updated_at:");
        if DateTime::parse_from_rfc3339(stamp).is_err() {
            r.discards.push(Discard::new(
                i + 1,
                "thread block has no valid updated_at timestamp",
                false,
            ));
            continue;
        }
        let id = &cap[1];
        let mut meta = json!({"_cron_source":"codex","aggregate_file_path":path,"file_name":t.filename(),"file_path":format!("{path}#thread={id}"),"source_type":"memory","thread_id":id,"updated_at":stamp});
        let cwd = field("cwd:");
        if !cwd.is_empty() {
            meta["cwd"] = json!(cwd);
        }
        r.memories.push(Memory {
            agent: t.agent.into(),
            layer: "feedback".into(),
            content: block.into(),
            created: stamp.into(),
            project: t.project.clone(),
            metadata: meta,
        });
    }
}

#[cfg(test)]
#[allow(non_snake_case)]
#[path = "../../tests/ingesta/parsers.rs"]
mod tests;

// Keep the parser's header, provider and branch resolution when selecting a
// tail. A cursor never licenses a partial write if its session has disappeared.
pub(super) fn project_tail(
    db: &Connection,
    t: &Target,
    data: &[u8],
    prior: &Value,
    records: &mut Records,
) {
    let Some(offset) = prior["byte_offset"].as_u64().map(|v| v as usize) else {
        return;
    };
    if !t.appendable()
        || offset >= data.len()
        || prior["last_exchange_complete"] != true
        || prior["parser_version"] != t.version()
        || prior["prefix_digest"] != hash(&data[..offset])
        || t.remote
    {
        return;
    }
    let tail = &data[offset..];
    let Some(first) = tail
        .split(|&b| b == b'\n')
        .find(|s| !s.trim_ascii().is_empty())
        .and_then(|v| serde_json::from_slice::<Value>(v).ok())
    else {
        return;
    };
    let can_use = match t.kind {
        "antigravity_session" => first["type"] == "USER_INPUT",
        "codex_history" => first["session_id"].is_string(),
        "claude_session" | "subagent" | "cowork_audit" => {
            first["type"] == "user" && can_append_claude(tail)
        }
        "qwen_code" => first["type"] == "user",
        "pi_session" => first["message"]["role"] == "user",
        "grok_session" => first["params"]["update"]["sessionUpdate"] == "user_message_chunk",
        "codex_session" => first["payload"]["type"] == "user_message" && codex_tail(tail),
        _ => false,
    };
    if !can_use {
        return;
    }
    let cursor = |id: &str| prior["exchange_cursors"][id].as_u64().unwrap_or(0) as usize;
    let mut history = if t.kind == "codex_history" {
        parse(t, tail).ok()
    } else {
        None
    };
    let source = history.as_ref().unwrap_or(records);
    for session in &source.sessions {
        let count = cursor(&session.id);
        if count > 0
            && !db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sessions WHERE session_id=?)",
                    [&session.id],
                    |row| row.get::<_, bool>(0),
                )
                .unwrap_or_default()
        {
            return;
        }
        if history.is_none() && session.exchanges.len() <= count {
            return;
        }
    }
    if let Some(new) = history.take() {
        *records = new;
    } else {
        let lines = data[..offset].iter().filter(|&&b| b == b'\n').count();
        records.discards.retain(|d| d.record > lines);
        for d in &mut records.discards {
            d.record -= lines;
        }
        for session in &mut records.sessions {
            session.exchanges.drain(..cursor(&session.id));
            if t.kind == "codex_session" {
                session.orphans.clear();
            }
        }
    }
    for session in &mut records.sessions {
        let n = cursor(&session.id);
        for (i, e) in session.exchanges.iter_mut().enumerate() {
            e.number = Some((n + i + 1) as i64);
        }
    }
    records.append_only = true;
}
fn codex_tail(data: &[u8]) -> bool {
    let mut calls = HashSet::new();
    let mut open = false;
    for line in data
        .split(|&b| b == b'\n')
        .filter(|s| !s.trim_ascii().is_empty())
    {
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            return false;
        };
        let p = &v["payload"];
        match s(&p["type"]) {
            "user_message" if open => return false,
            "user_message" => open = true,
            "turn_aborted" => return false,
            "task_complete" => open = false,
            "function_call" | "custom_tool_call" if open => {
                calls.insert(s(&p["call_id"]).to_string());
            }
            "function_call" | "custom_tool_call" => return false,
            "function_call_output" | "custom_tool_call_output"
                if !calls.contains(s(&p["call_id"])) =>
            {
                return false;
            }
            _ => (),
        }
    }
    !open
}
