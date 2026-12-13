//! A Pi transcript is a tree. Only the ancestors of its last entry belong
//! to the current conversation, and a tool call keeps a turn open.
use super::*;

fn branch(entries: &[(usize, Value)]) -> Result<Vec<(usize, &Value)>, String> {
    let mut by_id = HashMap::new();
    let mut parents = HashSet::new();
    let mut roots = 0;
    for (record, v) in entries {
        let id = s(&v["id"]);
        if id.is_empty() {
            return Err("a Pi entry declares no id".into());
        }
        if by_id.insert(id, (*record, v)).is_some() {
            return Err(format!("duplicate Pi entry id: {id}"));
        }
        match v.get("parentId") {
            None => return Err(format!("the parent id is missing for {id}")),
            Some(Value::Null) => roots += 1,
            Some(Value::String(p)) if !p.is_empty() => {
                parents.insert(p.as_str());
            }
            _ => return Err(format!("invalid parent id for {id}")),
        }
    }
    let Some((_, last)) = entries.last() else {
        return Ok(vec![]);
    };
    if roots != 1 {
        return Err("ambiguous Pi tree roots".into());
    }
    for (_, v) in entries {
        if let Some(p) = v["parentId"].as_str()
            && !by_id.contains_key(p)
        {
            return Err(format!("missing parent for {}", s(&v["id"])));
        }
    }
    let mut id = s(&last["id"]);
    if parents.contains(id) {
        return Err("the final Pi entry is not an active leaf".into());
    }
    let mut seen = HashSet::new();
    let mut path = vec![];
    while let Some(&(number, v)) = by_id.get(id) {
        if !seen.insert(id) {
            return Err(format!("cycle at {id}"));
        }
        path.push((number, v));
        id = s(&v["parentId"]);
    }
    path.reverse();
    Ok(path)
}

#[derive(Default)]
struct Turn {
    exchange: Exchange,
    text: Vec<String>,
    pending: HashSet<String>,
    terminal: bool,
    invalid: bool,
}

impl Turn {
    fn finish(self, session: &mut Session, records: &mut Records) {
        if !self.terminal || self.invalid || !self.pending.is_empty() {
            records.deferred += 1;
            return;
        }
        let mut e = self.exchange;
        e.agent = self.text.join("\n");
        let mut projection =
            json!({"user":e.source_id,"human":e.human,"agent":null,"thinking":null,"tools":null});
        if !self.text.is_empty() {
            projection["agent"] = json!(self.text)
        }
        if !e.thinking.is_empty() {
            projection["thinking"] = json!(e.thinking)
        }
        for tool in &mut e.tools {
            push(
                &mut projection["tools"],
                json!([
                    tool.id,
                    tool.name,
                    tool.params,
                    if tool.failed { "error" } else { "ok" }
                ]),
            );
            tool.id.clear();
        }
        e.fingerprint = hash(go_json(&projection));
        session.exchanges.push(e);
    }
    fn assistant(&mut self, m: &Value, stamp: String, n: usize, r: &mut Records) {
        let e = &mut self.exchange;
        e.model = first(s(&m["model"]), &e.model);
        e.provider = first(s(&m["provider"]), &e.provider);
        let u = &m["usage"];
        for key in ["input", "cacheRead", "cacheWrite"] {
            usage(&mut e.tokens_in, &u[key]);
        }
        usage(&mut e.tokens_out, &u["output"]);
        usage(&mut e.reasoning, &u["reasoning"]);
        if let Some(cost) = u["cost"]["total"].as_f64() {
            *e.cost.get_or_insert(0.) += cost;
        }
        self.terminal = matches!(s(&m["stopReason"]), "stop" | "length" | "error" | "aborted");
        e.end = stamp;
        let body = &m["content"];
        if let Some(text) = body.as_str()
            && !text.trim().is_empty()
        {
            self.text.push(text.trim().into());
        }
        for b in list(body) {
            match s(&b["type"]) {
                "text" => {
                    let text = s(&b["text"]).trim();
                    if !text.is_empty() {
                        self.text.push(text.into())
                    }
                }
                "thinking" => {
                    let text = s(&b["thinking"]).trim();
                    if text.is_empty() || b["redacted"] == true || b["encrypted"] == true {
                        r.discards.push(Discard::new(
                            n,
                            "Pi thinking block has no readable text",
                            true,
                        ));
                    } else {
                        e.thinking.push(text.into())
                    }
                }
                "toolCall" => {
                    let id = s(&b["id"]);
                    if id.is_empty() || e.tools.iter().any(|t| t.id == id) {
                        self.invalid = true;
                        continue;
                    }
                    let args = raw(&b["arguments"]);
                    self.pending.insert(id.to_owned());
                    e.tools.push(Tool {
                        id: id.into(),
                        name: s(&b["name"]).into(),
                        params: if args == "{}" || args == "[]" {
                            String::new()
                        } else {
                            args.chars().take(500).collect()
                        },
                        ..Tool::default()
                    });
                }
                _ => r
                    .discards
                    .push(Discard::new(n, "Pi assistant block is not text", true)),
            }
        }
    }
    fn tool(&mut self, m: &Value, id: &str) {
        if m["role"] == "bashExecution" {
            let failed = m["cancelled"] == true || m["exitCode"].as_i64().is_some_and(|v| v != 0);
            self.exchange.tools.push(Tool {
                id: format!("bash:{id}"),
                initiative: String::new(),
                name: "bash".into(),
                params: s(&m["command"]).chars().take(500).collect(),
                failed,
                error: if failed {
                    "tool_error".into()
                } else {
                    String::new()
                },
            });
        } else {
            let call = s(&m["toolCallId"]);
            if !self.pending.remove(call) {
                self.invalid = true;
                return;
            }
            if let Some(tool) = self.exchange.tools.iter_mut().find(|t| t.id == call)
                && m["isError"] == true
            {
                tool.failed = true;
                tool.error = "tool_error".into();
            }
        }
    }
}
pub(super) fn messages(
    t: &Target,
    lines: &[(usize, Value)],
    r: &mut Records,
) -> Result<(), String> {
    let Some(((_, head), entries)) = lines.split_first() else {
        return Err("the Pi session has no complete header".into());
    };
    if head["type"] != "session" {
        return Err("the first complete row is not a Pi session header".into());
    }
    let version = head["version"].as_i64().unwrap_or(0);
    if version != 3 {
        return Err(format!("unsupported Pi session version: {version}"));
    }
    let id = s(&head["id"]);
    if id.is_empty() {
        return Err("the Pi session declares no id".into());
    }
    let cwd = s(&head["cwd"]);
    if !(cwd.starts_with(['/', '\\'])
        || cwd.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && matches!(cwd.get(1..3), Some(":/" | ":\\")))
    {
        return Err("the Pi session's cwd is not absolute".into());
    }
    let mut ses = Session::new(&format!("pi:{id}"), t.agent);
    ses.project = scan::base(cwd);
    ses.meta = json!({"source":"pi","native_session_id":id,"source_path":t.path,"format_version":version,"cwd":cwd});
    set(&mut ses.meta, "parent_session", &head["parentSession"]);
    let active = branch(entries)?;
    let last = active.last().map_or(head, |(_, v)| *v);
    if !entries.is_empty() {
        ses.meta["source_high_water_id"] = last["id"].clone();
    }
    set(
        &mut ses.meta,
        "source_high_water_at",
        &json!(timestamp(&last["timestamp"])),
    );
    let mut open: Option<Turn> = None;
    let mut compacted = false;
    for (n, v) in active {
        let typ = s(&v["type"]);
        match typ {
            "custom_message" | "branch_summary" | "compaction" => {
                let depth = match typ {
                    "custom_message" => "context",
                    "compaction" => {
                        compacted = true;
                        "compact"
                    }
                    _ => "branch",
                };
                let text = if typ == "custom_message" {
                    content(&v["content"])
                } else {
                    s(&v["summary"]).to_string()
                };
                if !text.trim().is_empty() {
                    ses.context.push((depth, text.trim().into()));
                }
                continue;
            }
            "session_info" => {
                ses.title = s(&v["name"]).trim().into();
                continue;
            }
            "message" => (),
            _ => {
                r.discards
                    .push(Discard::new(n, format!("Pi {typ} entry is metadata"), true));
                continue;
            }
        }
        let m = &v["message"];
        let stamp = first(&timestamp(&m["timestamp"]), &timestamp(&v["timestamp"]));
        match s(&m["role"]) {
            "user" => {
                if let Some(turn) = open.take() {
                    turn.finish(&mut ses, r)
                }
                for block in list(&m["content"]) {
                    if block["type"] == "image" {
                        r.discards
                            .push(Discard::new(n, "Pi image block is not text", true));
                    }
                }
                open = Some(Turn {
                    exchange: Exchange {
                        human: content(&m["content"]),
                        start: stamp,
                        source_id: s(&v["id"]).into(),
                        compacted,
                        ..Exchange::default()
                    },
                    ..Turn::default()
                });
                compacted = false;
            }
            "assistant" => {
                if let Some(turn) = open.as_mut() {
                    turn.assistant(m, stamp, n, r)
                }
            }
            "toolResult" | "bashExecution" if m["exclude"] != true => {
                if let Some(turn) = open.as_mut() {
                    turn.tool(m, s(&v["id"]))
                }
            }
            _ => r.discards.push(Discard::new(
                n,
                "Pi message not included in conversation",
                true,
            )),
        }
    }
    if let Some(turn) = open {
        turn.finish(&mut ses, r)
    }
    ses.set_span();
    r.sessions.push(ses);
    Ok(())
}
