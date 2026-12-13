//! Account exports keep their own message identities. Never infer a project
//! name from the export directory, which is only a transport.
use super::*;
fn pick<'a>(v: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter()
        .map(|&k| s(&v[k]).trim())
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}
fn clean(mut meta: Value) -> Value {
    if let Some(obj) = meta.as_object_mut() {
        obj.retain(|_, v| !v.is_null() && *v != "");
    }
    meta
}
fn text(blocks: &Value) -> String {
    if blocks.is_string() {
        return s(blocks).trim().into();
    }
    list(blocks)
        .iter()
        .map(|p| if p.is_string() { s(p) } else { s(&p["text"]) })
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}
pub(super) fn fingerprint(e: &Exchange, openai: bool) -> String {
    let mut projection = json!({"human_text":e.human,"agent_text":e.agent,"human_timestamp":e.start,"agent_timestamp":e.end});
    if openai {
        projection["provenance"] = json!({"Model":e.model,"Provider":e.provider,"TokensIn":null,"TokensOut":null,"TokensReasoning":null,"CostUSD":null});
    } else if !e.metadata.is_null() {
        projection["metadata"] = e.metadata.clone();
    }
    hash(go_json(&projection))
}
pub(super) fn parse(t: &Target, bytes: &[u8]) -> Result<Records, String> {
    let file: Value = serde_json::from_slice(bytes).map_err(str_err)?;
    let mut result = Records::default();
    match t.kind {
        "claude_web_conversations" => {
            let mut offset = 0;
            for item in list(&file) {
                claude(item, false, offset, &mut result);
                offset += list(&item["chat_messages"]).len();
            }
        }
        "claude_web_memories" => memories(t, list(&file), &mut result),
        "claude_web_projects" => projects(t, &file, &mut result),
        "claude_web_design_chats" => claude(&file, true, 0, &mut result),
        "chatgpt_web_conversations" => {
            let mut offset = 0;
            for (i, item) in list(&file).iter().enumerate() {
                if !item.is_object()
                    || ["create_time", "update_time"]
                        .iter()
                        .any(|&k| !item[k].is_null() && !item[k].is_number())
                {
                    let ty = if item.is_object() {
                        "string"
                    } else {
                        json_type(item)
                    };
                    result.discards.push(Discard::new(offset+1,format!("conversation {} is unreadable: json: cannot unmarshal {ty} into a ChatGPT conversation",i+1),false).category("ChatGPT conversation is unreadable"));
                    continue;
                }
                offset += chatgpt(item, offset, &mut result);
            }
        }
        "chatgpt_codex" => {
            for (i, item) in list(&file).iter().enumerate() {
                if !cloud_shape(t.agent, item) {
                    result.discards.push(
                        Discard::new(
                            i + 1,
                            format!(
                                "conversation {} is unreadable: expected Codex id and turns",
                                i + 1
                            ),
                            false,
                        )
                        .category("ChatGPT Codex conversation is unreadable"),
                    );
                    continue;
                }
                cloud(item, i + 1, &mut result);
            }
        }
        _ => return Err(format!("unsupported export {}", t.kind)),
    }
    Ok(result)
}
fn cloud_shape(agent: &str, doc: &Value) -> bool {
    agent == "codex-cloud" && doc.get("id").is_some() && doc.get("turns").is_some()
}
fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Number(_) => "number",
        Value::Object(_) => "object",
        Value::Array(_) => "array",
        Value::Bool(_) => "bool",
        Value::String(_) => "string",
        Value::Null => "null",
    }
}
fn chatgpt(doc: &Value, offset: usize, r: &mut Records) -> usize {
    let mut ses = Session::new(s(&doc["conversation_id"]).trim(), "chatgpt-web");
    let mapping = &doc["mapping"];
    let nodes = mapping.as_object().map(|m| m.len()).unwrap_or_default();
    if ses.id.is_empty() {
        r.discards.push(Discard::new(
            offset + 1,
            "conversation has no conversation_id",
            false,
        ));
        return nodes;
    }
    ses.scope = "chatgpt_web".into();
    ses.title = s(&doc["title"]).trim().into();
    ses.started = from_epoch(&doc["create_time"]);
    ses.ended = from_epoch(&doc["update_time"]);
    if doc["gizmo_type"] == "snorlax" {
        ses.project = s(&doc["gizmo_id"]).trim().into();
    }
    let mut meta = json!({"created_at":ses.started,"updated_at":ses.ended});
    for key in [
        "default_model_slug",
        "current_node",
        "gizmo_type",
        "gizmo_id",
        "conversation_template_id",
        "memory_scope",
    ] {
        meta[key] = json!(s(&doc[key]).trim());
    }
    ses.meta = clean(meta);
    let mut keys = mapping
        .as_object()
        .into_iter()
        .flat_map(|o| o.keys().map(String::as_str))
        .collect::<Vec<_>>();
    keys.sort_unstable();
    let mut ordered = Vec::new();
    let mut visited = HashSet::new();
    let roots = keys
        .iter()
        .copied()
        .filter(|key| mapping.get(s(&mapping[*key]["parent"])).is_none());
    for root in roots.chain(keys.iter().copied()) {
        let mut queue = vec![root];
        while let Some(k) = queue.pop() {
            if !visited.insert(k) {
                continue;
            }
            let Some(node) = mapping.get(k) else { continue };
            ordered.push(k);
            queue.extend(
                list(&node["children"])
                    .iter()
                    .rev()
                    .filter_map(Value::as_str),
            );
        }
    }
    let mut skipped = HashSet::new();
    let mut by_id = HashMap::new();
    for (idx, &k) in ordered.iter().enumerate() {
        let node = &mapping[k];
        let id = nullable(s(&node["id"])).unwrap_or(k);
        let msg = &node["message"];
        let role = s(&msg["author"]["role"]);
        let record = offset + idx + 1;
        let reason = if let Some((first, _)) = by_id.get(id) {
            Some(
                Discard::new(
                    record,
                    format!("message id {id} is duplicated (first seen at record {first})"),
                    false,
                )
                .category("message id is duplicated"),
            )
        } else if !node["children"].is_null()
            && (!node["children"].is_array()
                || list(&node["children"]).iter().any(|item| !item.is_string()))
        {
            Some(
                Discard::new(
                    record,
                    format!(
                        "node {id} has unreadable children: json: cannot unmarshal {}",
                        json_type(&node["children"])
                    ),
                    false,
                )
                .category("ChatGPT conversation node has unreadable children"),
            )
        } else if !msg.is_null() && !msg.is_object() {
            Some(
                Discard::new(
                    record,
                    format!(
                        "message {id} is unreadable: json: cannot unmarshal {}",
                        json_type(msg)
                    ),
                    false,
                )
                .category("ChatGPT message is unreadable"),
            )
        } else if msg.is_null() {
            Some(Discard::new(
                record,
                "empty ChatGPT conversation node",
                true,
            ))
        } else if msg["metadata"]["is_visually_hidden_from_conversation"] == true {
            Some(
                Discard::new(record, format!("hidden ChatGPT message {id}"), true)
                    .category("hidden ChatGPT message"),
            )
        } else if matches!(role, "system" | "tool") {
            Some(
                Discard::new(record, format!("ChatGPT {role} message {id}"), true)
                    .category(format!("ChatGPT {role} message")),
            )
        } else if !matches!(role, "user" | "assistant") {
            Some(
                Discard::new(
                    record,
                    format!("message {id} has unsupported author role {role:?}"),
                    false,
                )
                .category("message has unsupported author role"),
            )
        } else if text(&msg["content"]["parts"]).is_empty() {
            Some(
                Discard::new(record, format!("empty ChatGPT {role} message {id}"), true)
                    .category(format!("empty ChatGPT {role} message")),
            )
        } else {
            None
        };
        if let Some(reason) = reason {
            skipped.insert(k);
            r.discards.push(reason);
        }
        by_id.entry(id).or_insert((idx + 1, k));
    }
    for k in ordered {
        let node = &mapping[k];
        let msg = &node["message"];
        if skipped.contains(k) || msg["author"]["role"] != "assistant" {
            continue;
        }
        let mut p = s(&node["parent"]);
        let mut path = HashSet::new();
        while !p.is_empty() && path.insert(p) {
            if mapping.get(p).is_none()
                && let Some((_, alias)) = by_id.get(p)
            {
                p = alias;
            }
            if !skipped.contains(p) {
                break;
            }
            p = s(&mapping[p]["parent"]);
        }
        let parent = &mapping[p]["message"];
        if parent["author"]["role"] != "user" || skipped.contains(p) {
            continue;
        }
        let m = &msg["metadata"];
        let signal = usize::from(!msg["update_time"].is_null())
            + usize::from(!msg["end_turn"].is_null())
            + [
                &msg["status"],
                &msg["channel"],
                &m["model_slug"],
                &m["request_id"],
                &m["turn_exchange_id"],
            ]
            .iter()
            .filter(|x| !s(x).trim().is_empty())
            .count();
        let mut e = Exchange {
            source_id: nullable(s(&node["id"])).unwrap_or(k).into(),
            human: text(&parent["content"]["parts"]),
            agent: text(&msg["content"]["parts"]),
            start: from_epoch(&parent["create_time"]),
            end: from_epoch(&msg["create_time"]),
            model: nullable(s(&m["model_slug"]))
                .unwrap_or(s(&doc["default_model_slug"]))
                .into(),
            provider: "openai".into(),
            signal: Some(signal),
            ..Exchange::default()
        };
        e.fingerprint = fingerprint(&e, true);
        ses.exchanges.push(e);
    }
    r.sessions.push(ses);
    nodes
}
fn cloud(doc: &Value, record: usize, r: &mut Records) {
    let mut ses = Session::new(s(&doc["id"]), "codex-cloud");
    ses.title = s(&doc["title"]).into();
    ses.scope = "codex_cloud".into();
    ses.owners = true;
    ses.started = from_epoch(&doc["create_time"]);
    ses.ended = from_epoch(&doc["update_time"]);
    ses.meta = json!({"archived":doc["archived"]==true});
    let turns = list(&doc["turns"]);
    let users = turns
        .iter()
        .filter(|u| u["role"] == "user" && !s(&u["id"]).trim().is_empty())
        .map(|u| (s(&u["id"]), u))
        .collect::<HashMap<_, _>>();
    let body = |items: &Value| {
        list(items)
            .iter()
            .filter(|v| v["type"] == "message")
            .flat_map(|v| list(&v["content"]))
            .filter(|b| b["content_type"] == "text")
            .map(|v| s(&v["text"]).trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    };
    for a in turns.iter().filter(|u| u["role"] == "assistant") {
        let Some(u) = users.get(s(&a["previous_turn_id"])) else {
            continue;
        };
        let signal = [
            "branch",
            "branch_name",
            "external_pull_request_id",
            "previous_turn_id",
            "pull_request_status",
            "turn_status",
        ]
        .into_iter()
        .filter(|k| !s(&a[*k]).trim().is_empty())
        .count()
            + usize::from(!list(&a["output_items"]).is_empty())
            + usize::from(!a["create_time"].is_null());
        let mut e = Exchange {
            source_id: s(&a["id"]).into(),
            human: body(&u["input_items"]),
            agent: body(&a["output_items"]),
            start: from_epoch(&u["create_time"]),
            end: from_epoch(&a["create_time"]),
            signal: Some(signal),
            ..Exchange::default()
        };
        if e.human.is_empty() || e.agent.is_empty() {
            let (role, id) = if e.human.is_empty() {
                ("user", s(&u["id"]))
            } else {
                ("assistant", s(&a["id"]))
            };
            let category = format!("empty ChatGPT Codex {role} turn");
            r.discards
                .push(Discard::new(record, format!("{category} {id}"), true).category(category));
            continue;
        }
        e.fingerprint = fingerprint(&e, true);
        ses.exchanges.push(e);
    }
    r.sessions.push(ses);
}
fn claude(doc: &Value, design: bool, offset: usize, r: &mut Records) {
    let mut ses = Session::new(s(&doc["uuid"]), "claude-web");
    ses.scope = "claude_web".into();
    ses.title = s(&doc[if design { "title" } else { "name" }]).trim().into();
    ses.started = s(&doc["created_at"]).into();
    ses.ended = s(&doc["updated_at"]).into();
    ses.meta = json!({"created_at":ses.started,"updated_at":ses.ended});
    ses.meta["name"] = json!(ses.title);
    ses.meta["summary"] = json!(s(&doc["summary"]).trim());
    if design {
        ses.project = s(&doc["project"]["uuid"]).into();
        ses.meta["project_uuid"] = json!(ses.project);
        ses.meta["project_name"] = doc["project"]["name"].clone();
    } else {
    }
    ses.meta = clean(ses.meta);
    let messages = list(&doc[if design { "messages" } else { "chat_messages" }]);
    let sender = if design { "role" } else { "sender" };
    let human = if design { "user" } else { "human" };
    let body = |v: &Value| {
        if design {
            nullable(s(&v["content"]))
                .unwrap_or(s(&v["content"]["content"]))
                .trim()
                .into()
        } else {
            nullable(s(&v["text"]).trim())
                .map(str::to_string)
                .unwrap_or_else(|| text(&v["content"]))
        }
    };
    let mut parents = HashMap::new();
    let mut invalid = HashMap::new();
    if !design {
        for (i, m) in messages.iter().enumerate() {
            let id = s(&m["uuid"]);
            let role = s(&m[sender]);
            let pos = offset + i + 1;
            let problem = if id.is_empty() {
                Some(Discard::new(pos, "message has no uuid", false))
            } else if parents.contains_key(id) {
                Some(
                    Discard::new(pos, format!("message uuid {id} is duplicated"), false)
                        .category("message uuid is duplicated"),
                )
            } else if !matches!(role, "human" | "assistant") {
                Some(
                    Discard::new(
                        pos,
                        format!("message {id} has unsupported sender {role:?}"),
                        false,
                    )
                    .category("message has unsupported sender"),
                )
            } else if body(m).is_empty() {
                Some(
                    Discard::new(pos, format!("{role} message {id} has no text"), false)
                        .category(format!("{role} message has no text")),
                )
            } else {
                None
            };
            if let Some(d) = problem {
                invalid.insert(i, d);
            } else {
                parents.insert(id, m);
            }
        }
        // Finish each predecessor chain once. A node pointing into a cycle
        // may still have readable descendants; only the loop itself is bad.
        let mut seen = HashSet::new();
        let mut cycles = HashSet::new();
        for &root in parents.keys() {
            let mut chain = vec![];
            let mut cur = root;
            while let Some(msg) = parents.get(cur) {
                if !seen.insert(cur) {
                    if let Some(start) = chain.iter().position(|&id| id == cur) {
                        cycles.extend(chain[start..].iter().copied());
                    }
                    break;
                }
                chain.push(cur);
                cur = s(&msg["parent_message_uuid"]);
            }
        }
        for (i, m) in messages.iter().enumerate() {
            let id = s(&m["uuid"]);
            if cycles.contains(id) {
                parents.remove(id);
                invalid.entry(i).or_insert_with(|| {
                    Discard::new(
                        offset + i + 1,
                        format!("message {id} has a cyclic parent chain"),
                        false,
                    )
                    .category("message has a cyclic parent chain")
                });
            }
        }
    }
    for (i, m) in messages.iter().enumerate() {
        if let Some(d) = invalid.remove(&i) {
            r.discards.push(d);
            continue;
        }
        if m[sender] != "assistant" {
            continue;
        }
        let u = if design {
            i.checked_sub(1).map(|j| &messages[j])
        } else {
            parents.get(s(&m["parent_message_uuid"])).copied()
        };
        let Some(u) = u.filter(|v| v[sender] == human) else {
            continue;
        };
        let mut meta = Value::Null;
        for (role, msg) in [("assistant", m), ("human", u)] {
            for key in ["attachments", "files"] {
                let values = list(&msg[key])
                    .iter()
                    .map(|v| pick(v, &["file_name", "filename", "name"]))
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>();
                if !values.is_empty() {
                    meta[format!("{role}_{key}")] = json!(values);
                }
            }
        }
        let mut e = Exchange {
            source_id: s(&m["uuid"]).into(),
            human: body(u),
            agent: body(m),
            start: s(&u["created_at"]).into(),
            end: s(&m["created_at"]).into(),
            metadata: meta,
            ..Exchange::default()
        };
        e.fingerprint = fingerprint(&e, false);
        ses.exchanges.push(e);
    }
    if !design {
        ses.exchanges
            .sort_by(|a, b| (&a.end, &a.source_id).cmp(&(&b.end, &b.source_id)));
    }
    r.sessions.push(ses);
}
fn memory(
    t: &Target,
    path: String,
    content: &str,
    project: &str,
    created: &str,
    mut meta: Value,
) -> Memory {
    meta["_cron_source"] = json!("claude-web");
    meta["file_path"] = json!(path);
    meta["export_file_path"] = json!(t.path);
    meta["file_name"] = json!(t.filename());
    let layer = if t.kind == "claude_web_projects" {
        "project"
    } else {
        "user"
    };
    Memory {
        agent: "claude-web".into(),
        layer: layer.into(),
        project: project.into(),
        content: content.trim().into(),
        created: created.into(),
        metadata: clean(meta),
    }
}
fn memories(t: &Target, docs: &[Value], r: &mut Records) {
    for (i, doc) in docs.iter().enumerate() {
        let account = s(&doc["account_uuid"]);
        if doc.get("conversations_memory").is_some()
            || doc.get("project_memories").is_some()
            || doc.get("memory_files").is_some()
        {
            if !s(&doc["conversations_memory"]).trim().is_empty() {
                r.memories.push(memory(
                    t,
                    format!("memory-account:{account}"),
                    s(&doc["conversations_memory"]),
                    "",
                    "",
                    json!({"account_uuid":account,"memory_kind":"conversations_memory"}),
                ));
            }
            let unreadable = |key: &str| {
                let reason = format!("claude-web {key} is unreadable");
                Discard::new(i + 1, reason.clone(), false).category(reason)
            };
            if !doc["project_memories"].is_null() && !doc["project_memories"].is_object() {
                r.discards.push(unreadable("project_memories"));
            }
            if let Some(obj) = doc["project_memories"].as_object() {
                let mut keys = obj.keys().collect::<Vec<_>>();
                keys.sort();
                for uuid in keys {
                    r.memories.push(memory(t,format!("memory-project:{uuid}"),s(&obj[uuid]),uuid,"",json!({"account_uuid":account,"memory_kind":"project_memory","project_uuid":uuid})));
                }
            }
            if !doc["memory_files"].is_null() && !doc["memory_files"].is_array() {
                r.discards.push(unreadable("memory_files"));
            }
            for file in list(&doc["memory_files"]) {
                if !file.is_object() {
                    r.discards.push(unreadable("memory_files"));
                    continue;
                }
                let name = s(&file["path"]);
                r.memories.push(memory(t,format!("memory-file:{name}"),s(&file["content"]),"",s(&file["updated_at"]),
                    json!({"account_uuid":account,"memory_kind":"memory_file","memory_file_path":name,"updated_at":file["updated_at"]})));
            }
        } else {
            let uuid = pick(doc, &["uuid", "id"]);
            let path = if uuid.is_empty() {
                format!("{}#memory=entry-{}", t.path.display(), i + 1)
            } else {
                format!("memory-uuid:{uuid}")
            };
            let content = if doc.is_string() {
                s(doc)
            } else {
                pick(doc, &["memory", "content", "text"])
            };
            r.memories.push(memory(
                t,
                path,
                content,
                "",
                pick(doc, &["created_at", "updated_at"]),
                json!({"memory_uuid":uuid,"updated_at":doc["updated_at"]}),
            ));
        }
    }
}
fn projects(t: &Target, doc: &Value, r: &mut Records) {
    let id = s(&doc["uuid"]);
    let mut meta = doc.clone();
    meta.as_object_mut().map(|x| x.shift_remove("docs"));
    meta["memory_kind"] = json!("project_entity");
    r.memories.push(memory(
        t,
        format!("project-entity:{id}"),
        pick(doc, &["description", "name", "prompt_template"]),
        id,
        s(&doc["created_at"]),
        meta,
    ));
    for d in list(&doc["docs"]) {
        let uuid = s(&d["uuid"]);
        let name = s(&d["filename"]);
        let meta = json!({"memory_kind":"project_doc","project_uuid":id,"filename":name,"uuid":uuid,"created_at":d["created_at"]});
        r.memories.push(memory(
            t,
            format!("project-doc:{uuid}"),
            s(&d["content"]),
            id,
            s(&d["created_at"]),
            meta,
        ));
    }
}

#[cfg(test)]
#[allow(non_snake_case)]
#[path = "../../tests/ingesta/exports.rs"]
mod tests;
