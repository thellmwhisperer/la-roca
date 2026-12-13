use super::*;
pub(super) fn classify(name: &str) -> &'static str {
    if name.contains("aside_question") {
        "aside_question"
    } else if name.contains("compact") {
        "compact"
    } else {
        "subagent"
    }
}
pub(super) fn probe(data: &str) -> Option<bool> {
    let mut result = None;
    for raw in data.lines().filter(|l| !l.trim().is_empty()).take(50) {
        let Ok(v) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        if matches!(s(&v["type"]), "user" | "assistant" | "system")
            && v["message"].is_object()
            && (!s(&v["agentId"]).is_empty() || !s(&v["sessionId"]).is_empty())
        {
            return Some(true);
        }
        result = Some(false);
    }
    result
}
fn flush(open: Option<(usize, Exchange)>, session: &mut Session, r: &mut Records) {
    if let Some((n, e)) = open {
        if e.agent.is_empty() {
            r.discards.push(Discard::new(
                n,
                "human turn with no answer to pair it with",
                false,
            ));
        } else {
            session.exchanges.push(e)
        }
    }
}
pub(super) fn read(t: &Target, lines: &[(usize, Value)], r: &mut Records) {
    let Some((number, line)) = lines.first() else {
        return;
    };
    let child = s(&line["agentId"]);
    let parent = s(&line["sessionId"]);
    let id = first(child, parent);
    if id.is_empty() {
        r.discards.push(Discard::new(
            *number,
            "subagent record declares no session identity",
            false,
        ));
        return;
    }
    let mut session = Session::new(&id, t.agent);
    session.project = t.project.clone();
    if !child.is_empty() && !parent.is_empty() {
        session.meta["parent_session_id"] = json!(parent);
    }
    let kind = classify(t.filename());
    session.meta["source_type"] = json!(kind);
    let mut open: Option<(usize, Exchange)> = None;
    for (n, v) in lines {
        let msg = &v["message"];
        let body = content(&msg["content"]);
        let typ = s(&v["type"]);
        if kind == "compact" {
            if typ != "system" {
                r.discards.push(
                    Discard::new(*n, format!("unsupported compact record: {typ}"), false)
                        .category("unsupported compact record"),
                );
            } else if body.is_empty() {
                r.discards.push(Discard::new(
                    *n,
                    "compact record has no readable content",
                    false,
                ));
            } else {
                session.context.push(("compact", body))
            }
            continue;
        }
        if typ != "assistant" || body.is_empty() {
            flush(open.take(), &mut session, r);
        }
        let ts = timestamp(&v["timestamp"]);
        if body.is_empty() {
            r.discards.push(Discard::new(
                *n,
                "subagent record has no readable content",
                false,
            ));
            continue;
        }
        match typ {
            "user" => {
                open = Some((
                    *n,
                    Exchange {
                        human: body,
                        start: ts,
                        ..Exchange::default()
                    },
                ))
            }
            "assistant" => {
                let Some((_, e)) = open.as_mut() else {
                    r.deferred += 1;
                    r.discards.push(Discard::new(
                        *n,
                        "answer with no human turn to pair it with",
                        false,
                    ));
                    continue;
                };
                append(&mut e.agent, &body);
                if !ts.is_empty() {
                    e.end = ts
                }
                if e.model.is_empty() {
                    e.model = s(&msg["model"]).into();
                }
                for k in [
                    "input_tokens",
                    "cache_creation_input_tokens",
                    "cache_read_input_tokens",
                ] {
                    usage(&mut e.tokens_in, &msg["usage"][k]);
                }
                usage(&mut e.tokens_out, &msg["usage"]["output_tokens"]);
            }
            _ => r.discards.push(
                Discard::new(*n, format!("unsupported subagent record: {typ}"), false)
                    .category("unsupported subagent record"),
            ),
        }
    }
    if open.as_ref().is_some_and(|(_, e)| e.agent.is_empty()) {
        r.deferred += 1
    }
    flush(open, &mut session, r);
    if !session.exchanges.is_empty() || !session.context.is_empty() {
        session.set_span();
        r.sessions.push(session)
    }
}
