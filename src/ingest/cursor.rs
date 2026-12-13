//! Cursor has two unrelated formats. In the composer database a header list
//! selects the visible branch. A store.db session orders JSON messages by
//! digest references in protobuf lists, including overlapping history windows.
use super::*;
use rusqlite::Result as SqlResult;

fn time(v: &Value) -> String {
    from_epoch(&json!(n(v) as f64 / 1000.0))
}
fn field(dest: &mut Value, key: &str, value: &Value) {
    if let Some(text) = nullable(s(value)) {
        dest[key] = json!(text);
    }
}
fn join(text: &mut String, part: &str) {
    if part.trim().is_empty() {
        return;
    }
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(part.trim());
}
fn finish(ses: &mut Session, current: &mut Option<Exchange>, digest: &mut Sha256, r: &mut Records) {
    if let Some(mut e) = current.take() {
        e.fingerprint = format!("{:x}", std::mem::take(digest).finalize());
        if !e.agent.is_empty() || !e.tools.is_empty() || !e.thinking.is_empty() {
            ses.exchanges.push(e);
        } else if ses.meta["status"] == "none" {
            r.deferred += 1
        } else {
            r.discards.push(Discard::new(
                0,
                "Cursor turn has no assistant output",
                false,
            ));
        }
    }
}
fn rows(db: &Connection, sql: &str) -> SqlResult<Vec<(String, Vec<u8>)>> {
    db.prepare(sql)?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect()
}
fn bubble(e: &mut Exchange, b: &Value) {
    join(&mut e.agent, s(&b["text"]));
    if let Some(at) = nullable(s(&b["createdAt"])) {
        e.end = at.into();
    }
    if let Some(text) = nullable(s(&b["thinking"]["text"]).trim()) {
        e.thinking.push(text.into());
    }
    let call = &b["toolFormerData"];
    if let Some(name) = nullable(s(&call["name"]).trim()) {
        let error = s(&call["error"]).trim();
        let params =
            nullable(s(&call["params"]).trim()).unwrap_or_else(|| s(&call["rawArgs"]).trim());
        e.tools.push(Tool {
            name: name.into(),
            params: params.chars().take(1000).collect(),
            failed: !error.is_empty() || s(&call["status"]).eq_ignore_ascii_case("error"),
            error: error.chars().take(1000).collect(),
            ..Tool::default()
        });
    }
    let signal = e.signal.get_or_insert(0);
    if let Some(model) = nullable(s(&b["modelInfo"]["modelName"]).trim()) {
        if e.model.is_empty() {
            *signal += 1;
        }
        e.model = model.into();
    }
    for (field, slot) in [
        ("inputTokens", &mut e.tokens_in),
        ("outputTokens", &mut e.tokens_out),
    ] {
        let count = n(&b["tokenCount"][field]);
        if count > 0 {
            *slot.get_or_insert(0) += count;
            *signal += 1;
        }
    }
}
fn state(db: &Connection, r: &mut Records) -> SqlResult<()> {
    let has = |name: &str| {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)",
            [name],
            |r| r.get::<_, bool>(0),
        )
    };
    if has("cursorDiskKV")? {
        let mut bubbles = BTreeMap::new();
        let mut composers = vec![];
        for (i,(key,bytes)) in rows(db,"SELECT key, CAST(value AS BLOB) FROM cursorDiskKV WHERE key LIKE 'composerData:%' OR key LIKE 'bubbleId:%' ORDER BY key")?.into_iter().enumerate(){
            if key.starts_with("composerData:"){composers.push((i+1,key,bytes));}else{bubbles.insert(key,(i+1,bytes));}
        }
        let mut referenced = HashSet::new();
        for (record, key, bytes) in composers {
            let Ok(c) = serde_json::from_slice::<Value>(&bytes) else {
                r.discards.push(
                    Discard::new(record, "Cursor composer is malformed JSON", false)
                        .category("malformed Cursor composer"),
                );
                continue;
            };
            let id = nullable(s(&c["composerId"]))
                .unwrap_or_else(|| key.trim_start_matches("composerData:"));
            let headers = list(&c["fullConversationHeadersOnly"]);
            if id.is_empty() {
                r.discards.push(Discard::new(
                    record,
                    "Cursor composer has no identity",
                    false,
                ));
                continue;
            }
            if headers.is_empty() {
                r.discards.push(Discard::new(
                    record,
                    "Cursor composer has no conversation headers",
                    true,
                ));
                continue;
            }
            let mut ses = Session::new(&format!("cursor:{id}"), "cursor");
            ses.scope = "cursor".into();
            ses.title = nullable(s(&c["name"]).trim())
                .unwrap_or_else(|| s(&c["subtitle"]).trim())
                .into();
            ses.started = time(&c["createdAt"]);
            ses.ended = time(&c["lastUpdatedAt"]);
            ses.meta = json!({"native_composer_id":id});
            field(&mut ses.meta, "status", &c["status"]);
            field(&mut ses.meta, "mode", &c["unifiedMode"]);
            if let Some(parent) = nullable(s(&c["parentComposerId"])) {
                ses.meta["parent_session_id"] = json!(format!("cursor:{parent}"));
            }
            let mut current = None;
            let mut digest = Sha256::new();
            for (i, h) in headers.iter().enumerate() {
                let bid = s(&h["bubbleId"]);
                let key = format!("bubbleId:{id}:{bid}");
                let Some((rec, raw)) = bubbles.get(&key) else {
                    r.discards.push(Discard::new(
                        i + 1,
                        "Cursor conversation header points to a missing bubble",
                        false,
                    ));
                    continue;
                };
                referenced.insert(key);
                let Ok(b) = serde_json::from_slice::<Value>(raw) else {
                    r.discards.push(
                        Discard::new(*rec, "Cursor bubble is malformed JSON", false)
                            .category("malformed Cursor bubble"),
                    );
                    continue;
                };
                if ses.project.is_empty() {
                    let path = list(&b["workspaceUris"])
                        .iter()
                        .find_map(|uri| s(uri).strip_prefix("file://"))
                        .unwrap_or_else(|| s(&b["workspaceProjectDir"]));
                    ses.project = scan::base(&local::path_decode(path));
                }
                match n(&h["type"]) {
                    1 => {
                        finish(&mut ses, &mut current, &mut digest, r);
                        current = Some(Exchange {
                            source_id: bid.into(),
                            human: s(&b["text"]).trim().into(),
                            start: s(&b["createdAt"]).into(),
                            signal: Some(0),
                            ..Exchange::default()
                        });
                    }
                    2 => {
                        if let Some(e) = &mut current {
                            bubble(e, &b)
                        } else {
                            r.discards.push(Discard::new(
                                *rec,
                                "Cursor assistant bubble has no open user turn",
                                false,
                            ));
                            continue;
                        }
                    }
                    _ => {
                        r.discards.push(Discard::new(
                            *rec,
                            "Cursor conversation header has an unsupported bubble type",
                            true,
                        ));
                        continue;
                    }
                }
                digest.update(raw);
                digest.update([0]);
            }
            finish(&mut ses, &mut current, &mut digest, r);
            ses.set_span();
            if !ses.exchanges.is_empty() {
                r.sessions.push(ses);
            }
        }
        for (key, (record, _)) in bubbles {
            if !referenced.contains(&key) {
                r.discards.push(Discard::new(
                    record,
                    "Cursor bubble is outside the active conversation headers",
                    true,
                ));
            }
        }
    }
    if has("ItemTable")? {
        for (key, raw) in rows(
            db,
            "SELECT key, CAST(value AS BLOB) FROM ItemTable WHERE key IN ('aiService.prompts','aiService.generations') ORDER BY key",
        )? {
            if let Ok(entries) = serde_json::from_slice::<Vec<Value>>(&raw) {
                let kind = key.trim_start_matches("aiService.");
                for i in 1..=entries.len() {
                    r.discards.push(Discard::new(
                        i,
                        format!("Cursor workspace {kind} repeat the composer store"),
                        true,
                    ));
                }
            } else {
                r.discards.push(
                    Discard::new(0, "Cursor workspace AI history is malformed", false)
                        .category("malformed Cursor workspace AI history"),
                );
            }
        }
    }
    Ok(())
}

// Parse only the two fields required to reconstruct the message order.
// Reject malformed lengths before allocating or slicing a field payload.
fn varint(buf: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, tail) = buf.split_first()?;
        *buf = tail;
        if shift == 63 && byte > 1 {
            return None;
        }
        value |= u64::from(byte & 127) << shift;
        if byte < 128 {
            return Some(value);
        }
    }
    None
}
fn children(mut raw: &[u8]) -> Option<(u64, Vec<String>)> {
    let mut ids = vec![];
    let mut stamp = 0;
    while !raw.is_empty() {
        let tag = varint(&mut raw)?;
        let field = tag >> 3;
        if field == 0 {
            return None;
        }
        match tag & 7 {
            0 => {
                let value = varint(&mut raw)?;
                if field == 26 {
                    stamp = value;
                }
            }
            1 => raw = raw.get(8..)?,
            2 => {
                let size = usize::try_from(varint(&mut raw)?).ok()?;
                let (value, tail) = raw.split_at_checked(size)?;
                if field == 1 && size == 32 {
                    ids.push(value.iter().map(|b| format!("{b:02x}")).collect());
                }
                raw = tail;
            }
            5 => raw = raw.get(4..)?,
            _ => return None,
        }
    }
    (!ids.is_empty()).then_some((stamp, ids))
}
fn ordered<'a>(
    blobs: &'a BTreeMap<String, Vec<u8>>,
    root: &str,
    r: &mut Records,
) -> Vec<(usize, String, &'a [u8], Value)> {
    let mut sequences = blobs
        .iter()
        .filter_map(|(key, raw)| {
            children(raw).map(|(time, kids)| (time, std::cmp::Reverse(kids.len()), key, kids))
        })
        .collect::<Vec<_>>();
    sequences.sort();
    if !root.is_empty() && !sequences.iter().any(|entry| entry.2 == root) {
        let reason = if blobs.contains_key(root) {
            "Cursor latest Merkle root blob is not a valid list"
        } else {
            "Cursor latest Merkle root blob is missing"
        };
        r.discards
            .push(Discard::new(0, reason, false).category(reason));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (_, _, _, ids) in sequences {
        for id in ids {
            if !seen.insert(id.clone()) {
                continue;
            }
            let record = seen.len();
            let Some(raw) = blobs.get(&id) else {
                r.discards.push(
                    Discard::new(record, "Cursor Merkle child blob is missing", false)
                        .category("Cursor Merkle child blob is missing"),
                );
                continue;
            };
            let Ok(msg) = serde_json::from_slice::<Value>(raw) else {
                r.discards.push(
                    Discard::new(
                        record,
                        "Cursor Merkle child blob is not a valid message",
                        false,
                    )
                    .category("Cursor Merkle child blob is not a valid message"),
                );
                continue;
            };
            out.push((record, id, raw.as_slice(), msg));
        }
    }
    out
}
fn store(db: &Connection, t: &Target, r: &mut Records) -> SqlResult<()> {
    let blobs = rows(db, "SELECT id, CAST(data AS BLOB) FROM blobs")?
        .into_iter()
        .collect::<BTreeMap<_, _>>();
    let meta = db
        .query_row(
            "SELECT CAST(value AS TEXT) FROM meta WHERE key='0'",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .unwrap_or_default();
    let bytes = meta
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            if pair.len() != 2 {
                None
            } else {
                u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()
            }
        })
        .collect::<Option<Vec<_>>>();
    let mut malformed = |reason: &str| {
        r.discards
            .push(Discard::new(0, reason, false).category(reason));
        Value::Null
    };
    let info = match bytes {
        None => malformed("invalid Cursor store metadata hex"),
        Some(bytes) if bytes.is_empty() => Value::Null,
        Some(bytes) => serde_json::from_slice::<Value>(&bytes)
            .unwrap_or_else(|_| malformed("invalid Cursor store metadata JSON")),
    };
    let sidecar = fs::read(t.path.with_file_name("meta.json"))
        .ok()
        .map(|raw| {
            serde_json::from_slice::<Value>(&raw)
                .unwrap_or_else(|_| malformed("invalid Cursor sidecar JSON"))
        })
        .unwrap_or_default();
    let native = nullable(s(&info["agentId"]))
        .unwrap_or_else(|| {
            t.path
                .parent()
                .and_then(Path::file_name)
                .and_then(|f| f.to_str())
                .unwrap_or_default()
        })
        .trim_start_matches("cursor:");
    let mut ses = Session::new(&format!("cursor:{native}"), "cursor");
    ses.scope = "cursor".into();
    ses.project = scan::base(s(&sidecar["cwd"]));
    ses.title = nullable(s(&info["name"]).trim())
        .unwrap_or_else(|| s(&sidecar["title"]).trim())
        .into();
    ses.started = time(&info["createdAt"]);
    if ses.started.is_empty() {
        ses.started = time(&sidecar["createdAtMs"]);
    }
    ses.ended = time(&sidecar["updatedAtMs"]);
    for (a, b) in [
        ("agentId", "native_agent_id"),
        ("mode", "mode"),
        ("approvalMode", "approval_mode"),
    ] {
        field(&mut ses.meta, b, &info[a]);
    }
    if let Some(parent) = nullable(s(&info["subagentInfo"]["parentAgentId"])) {
        ses.meta["parent_session_id"] = json!(format!("cursor:{parent}"));
    }
    let mut current = None;
    let mut digest = Sha256::new();
    for (record, id, raw, msg) in ordered(&blobs, s(&info["latestRootBlobId"]), r) {
        let body = &msg["content"];
        let role = s(&msg["role"]);
        let excluded = match role {
            "system" => "Cursor system prompt is not conversation content",
            "user" if !body.is_array() => "Cursor injected context is not a user turn",
            "assistant" if current.is_none() => "Cursor assistant message has no open user turn",
            "tool" if current.is_none() => "Cursor tool result has no open user turn",
            "user" | "assistant" | "tool" => "",
            _ => "Cursor store message has an unsupported role",
        };
        if !excluded.is_empty() {
            r.discards.push(Discard::new(record, excluded, true));
            continue;
        }
        let texts = |kind: &str| {
            list(body)
                .iter()
                .filter(|part| part["type"] == kind)
                .map(|part| s(&part["text"]).trim())
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        if role == "user" {
            let human = texts("text");
            if human.is_empty() {
                r.discards.push(Discard::new(
                    record,
                    "Cursor user message has no text",
                    true,
                ));
                continue;
            }
            finish(&mut ses, &mut current, &mut digest, r);
            current = Some(Exchange {
                source_id: nullable(s(&msg["id"])).unwrap_or(&id).into(),
                signal: Some(0),
                human,
                ..Exchange::default()
            });
        } else if role == "assistant"
            && let Some(e) = &mut current
        {
            join(&mut e.agent, s(body));
            join(&mut e.agent, &texts("text"));
            let thought = texts("reasoning");
            if !thought.is_empty() {
                e.thinking.push(thought);
            }
            for call in list(body).iter().filter(|part| part["type"] == "tool-call") {
                let args = &call["args"];
                let params = if args.is_null() {
                    String::new()
                } else if args.is_string() {
                    s(args).trim().into()
                } else {
                    go_json(args)
                };
                e.tools.push(Tool {
                    name: s(&call["toolName"]).into(),
                    params: params.chars().take(1000).collect(),
                    ..Tool::default()
                });
            }
        }
        digest.update(raw);
        digest.update([0]);
    }
    finish(&mut ses, &mut current, &mut digest, r);
    if !native.is_empty() && !ses.exchanges.is_empty() {
        r.sessions.push(ses);
    }
    Ok(())
}

fn detect(db: &Connection, t: &Target) -> bool {
    let table = |name: &str| {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)",
            [name],
            |r| r.get::<_, bool>(0),
        )
        .unwrap_or(false)
    };
    if t.kind == "cursor_store" {
        return t.filename() == "store.db" && table("blobs");
    }
    if !matches!(t.filename(), "state.vscdb" | "ai-code-tracking.db") {
        return false;
    }
    if table("ai_code_hashes") && table("tracking_state") {
        return true;
    }
    table("ItemTable")&&table("cursorDiskKV")&&db.query_row("SELECT EXISTS(SELECT 1 FROM cursorDiskKV WHERE key LIKE 'composerData:%' OR key LIKE 'bubbleId:%') OR EXISTS(SELECT 1 FROM ItemTable WHERE key IN ('aiService.prompts','aiService.generations'))",[],|r|r.get(0)).unwrap_or(false)
}
pub(super) fn unclaimed() -> Records {
    Records {
        discards: vec![Discard::new(
            0,
            "file is not claimed by the registered parser",
            true,
        )],
        ..Default::default()
    }
}

pub(super) fn parse(db: &Connection, t: &Target) -> SqlResult<Records> {
    if !detect(db, t) {
        return Ok(unclaimed());
    }
    let mut records = Records::default();
    if t.kind == "cursor_store" {
        store(db, t, &mut records)?
    } else {
        state(db, &mut records)?
    }
    Ok(records)
}
#[cfg(test)]
#[allow(non_snake_case)]
#[path = "../../tests/ingesta/cursor.rs"]
mod tests;
