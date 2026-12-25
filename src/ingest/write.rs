use super::*;
type WriteResult<T> = Result<T, Box<dyn std::error::Error>>;
#[derive(Default)]
#[cfg_attr(test, derive(Debug, PartialEq))]
pub(super) struct Records {
    pub sessions: Vec<Session>,
    pub memories: Vec<Memory>,
    pub discards: Vec<Discard>,
    pub deferred: usize,
    pub coverage: Value,
    pub append_only: bool,
}
#[derive(Default)]
#[cfg_attr(test, derive(Debug, PartialEq))]
pub(super) struct Session {
    pub id: String,
    pub agent: String,
    pub project: String,
    pub title: String,
    pub started: String,
    pub ended: String,
    pub meta: Value,
    pub scope: String,
    pub exchanges: Vec<Exchange>,
    pub orphans: Vec<Tool>,
    pub context: Vec<(&'static str, String)>,
    pub owners: bool,
}
#[derive(Default)]
#[cfg_attr(test, derive(Debug, PartialEq))]
pub(super) struct Exchange {
    pub number: Option<i64>,
    pub depth: String,
    pub human: String,
    pub agent: String,
    pub start: String,
    pub end: String,
    pub model: String,
    pub provider: String,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
    pub reasoning: Option<i64>,
    pub cost: Option<f64>,
    pub tools: Vec<Tool>,
    pub thinking: Vec<String>,
    pub compacted: bool,
    pub source_id: String,
    pub turn_id: String,
    pub fingerprint: String,
    pub signal: Option<usize>,
    pub metadata: Value,
    pub no_latency: bool,
}
#[derive(Default, Clone, PartialEq)]
#[cfg_attr(test, derive(Debug))]
pub(super) struct Tool {
    pub id: String,
    pub name: String,
    pub params: String,
    pub error: String,
    pub failed: bool,
    pub initiative: String,
}
#[derive(Default)]
#[cfg_attr(test, derive(Debug, PartialEq))]
pub(super) struct Memory {
    pub agent: String,
    pub layer: String,
    pub content: String,
    pub project: String,
    pub metadata: Value,
    pub created: String,
}
pub(super) fn surface(agent: &str) -> &str {
    match agent {
        "claude" | "claude-code" => "Claude Code",
        "claude-desktop" => "Claude Desktop",
        "claude-web" => "Claude Web",
        "codex" | "codex-cloud" => "Codex CLI",
        "chatgpt-web" => "ChatGPT",
        "pi" => "Pi",
        "glm" => "GLM",
        "grok" => "Grok Build",
        "qwen-code" => "Qwen Code",
        "cowork" => "Cowork",
        "opencode" => "OpenCode",
        "zcode" => "ZCode",
        "hermes" => "Hermes",
        "cursor" => "Cursor",
        "antigravity" => "Antigravity",
        _ => agent,
    }
}
pub(super) fn thinking_position(number: i64, total: usize) -> f64 {
    number as f64 / total as f64
}
impl Session {
    pub(super) fn duration(&self, kind: &str) -> Option<i64> {
        millis(&self.started, &self.ended)
            .filter(|&v| kind != "session_metadata" && v >= 0)
            .map(|ms| ms / 60000)
    }

    pub fn new(id: &str, agent: &str) -> Self {
        Self {
            id: id.into(),
            agent: agent.into(),
            meta: json!({}),
            ..Self::default()
        }
    }
    pub fn set_span(&mut self) {
        if self.started.is_empty() {
            self.started = self
                .exchanges
                .iter()
                .map(|x| x.start.as_str())
                .filter(|x| !x.is_empty())
                .min()
                .unwrap_or("")
                .into();
        }
        if self.ended.is_empty() {
            self.ended = self
                .exchanges
                .iter()
                .map(|x| x.end.as_str())
                .filter(|x| !x.is_empty())
                .max()
                .unwrap_or("")
                .into();
        }
    }
}
// The native key is authoritative. Never derive an OpenCode key by matching
// a prefix, a displayed title or the numeric suffix of a sibling.
fn opencode_identity(ses: &mut Session, remote: Option<&str>) -> WriteResult<()> {
    let native = nullable(s(&ses.meta["native_session_id"]))
        .ok_or("OpenCode session missing native_session_id")?;
    ses.id = format!("opencode:{native}");
    if let Some(parent) = nullable(s(&ses.meta["parent_id"])) {
        let prefix = remote.map(|name| format!("{name}/")).unwrap_or_default();
        ses.meta["parent_session_id"] = json!(format!("{prefix}opencode:{parent}"));
    }
    Ok(())
}

pub(super) fn qualify_id(machine: &str, id: &str) -> String {
    if machine.is_empty() {
        id.into()
    } else {
        format!("{machine}/{id}")
    }
}
pub(super) fn persist(
    db: &mut Connection,
    t: &Target,
    records: &mut Records,
    fp: &str,
    digest: &str,
    len: usize,
    prior: Option<&str>,
    live: &HashSet<String>,
    ops: Option<&Connection>,
) -> WriteResult<Value> {
    let mut counts = source_counts();
    let tx = db.transaction()?;
    let prior = prior
        .and_then(|m| serde_json::from_str::<Value>(m).ok())
        .unwrap_or_default();
    let mut cursors: BTreeMap<String, usize> = if records.append_only {
        serde_json::from_value(prior["exchange_cursors"].clone()).unwrap_or_default()
    } else {
        BTreeMap::new()
    };
    for ses in &mut records.sessions {
        if t.agent == "opencode" {
            opencode_identity(ses, t.remote.then_some(t.machine.as_str()))?;
        }
        if ses.id.is_empty() {
            records
                .discards
                .push(Discard::new(0, "session has no identity", false));
            continue;
        }
        if !ses.exchanges.is_empty() {
            *cursors.entry(ses.id.clone()).or_default() += ses.exchanges.len();
        }
        if t.remote {
            ses.id = qualify_id(&t.machine, &ses.id);
        }
        if ses.project.is_empty()
            && !t.kind.starts_with("chatgpt_")
            && !t.kind.starts_with("claude_web_")
        {
            let cwd = s(&ses.meta["cwd"]);
            ses.project = if !cwd.is_empty() && !cwd.starts_with("/sessions/") {
                scan::base(cwd)
            } else if t.kind == "codex_history" {
                t.path
                    .parent()
                    .and_then(Path::file_name)
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            } else {
                t.project.clone()
            };
        }
        let old = prior["exchange_cursors"][&ses.id].as_u64().unwrap_or(0) as usize;
        save_session(&tx, t, ses, &mut counts, old, records.append_only)?;
    }
    reconcile::siblings(&tx, t, records, live)?;
    if !t.remote {
        for m in &mut records.memories {
            if t.kind == "codex_memory_aggregate" && m.project.is_empty() {
                m.project = scan::base(s(&m.metadata["cwd"]));
            }
            if m.agent == "hermes" && reserved_hermes(&tx, ops, m, &mut counts)? {
                continue;
            }
            save_memory(&tx, m, &mut counts, t.observed_project)?;
        }
    }
    if t.kind == "hermes_memory" && !t.remote {
        let observed: Vec<_> = records
            .memories
            .iter()
            .map(|m| s(&m.metadata["block_hash"]))
            .collect();
        let removed=tx.execute(r#"UPDATE memories SET status='resolved',metadata=json_patch(metadata,'{"superseded":true}')
            WHERE status='active' AND json_extract(metadata,'$.aggregate_file_path')=?
            AND coalesce(json_extract(metadata,'$.block_hash'),'') NOT IN (SELECT value FROM json_each(?))"#,
            params![t.path.to_string_lossy(),json!(observed).to_string()])?;
        inc(&mut counts["memories_updated"], removed as i64);
    }
    let mut summary = json!({"byte_offset":len,"exchanges":counts["exchanges"],"memories":n(&counts["memories_inserted"])+n(&counts["memories_updated"]),"message_coverage":records.coverage,"sessions":counts["sessions"]});
    if t.appendable() {
        summary["exchange_cursor"] = json!(cursors.values().max().copied().unwrap_or_default());
        summary["exchange_cursors"] = json!(cursors);
        summary["last_exchange_complete"] = json!(records.deferred == 0);
        summary["machine"] = json!(t.machine);
        summary["parser_version"] = json!(t.version());
        summary["prefix_digest"] = json!(digest);
    }
    summary.sort_all_objects();
    summary["message_coverage"] = records.coverage.clone();
    t.state(&tx, fp, None, &go_json(&summary))?;
    tx.commit()?;
    Ok(counts)
}
/// Only the explicitly reserved, active Hermes rows can be identified
/// by content. Ordinary rows from other sources retain their independence.
fn reserved_hermes(
    db: &Connection,
    ops: Option<&Connection>,
    m: &Memory,
    counts: &mut Value,
) -> rusqlite::Result<bool> {
    let key = s(&m.metadata["file_path"]);
    if db.query_row("SELECT EXISTS(SELECT 1 FROM memories WHERE json_extract(metadata,'$._cron_source')='hermes' AND json_extract(metadata,'$.file_path')=?)",[key],|r|r.get::<_,bool>(0))?{return Ok(false);}
    let lookup = |db: &Connection| {
        db.query_row("SELECT id FROM memories WHERE id BETWEEN 1152921504606847051 AND 1152921504606847059 AND content=? AND status='active' ORDER BY id LIMIT 1",[&m.content],|r|r.get::<_,i64>(0)).optional()
    };
    if let Some(id) = lookup(db)? {
        db.execute("UPDATE memories SET metadata=?,source_agent=coalesce(nullif(source_agent,''),'hermes'),source_surface=coalesce(source_surface,'Hermes') WHERE id=?",(sorted_json(&m.metadata),id))?;
        inc(&mut counts["memories_updated"], 1);
        return Ok(true);
    }
    if let Some(store) = ops
        && lookup(store)?.is_some()
    {
        inc(&mut counts["memories_unchanged"], 1);
        return Ok(true);
    }
    Ok(false)
}
fn save_memory(
    db: &Connection,
    m: &Memory,
    counts: &mut Value,
    observed: bool,
) -> rusqlite::Result<()> {
    save_memory_with_origin(
        db,
        m,
        counts,
        if m.agent == "hermes" { "agent" } else { "cron" },
        observed,
    )
}
fn save_memory_with_origin(
    db: &Connection,
    m: &Memory,
    counts: &mut Value,
    origin: &str,
    observed: bool,
) -> rusqlite::Result<()> {
    if m.content.is_empty() {
        return Ok(());
    }
    let source = s(&m.metadata["_cron_source"]);
    let path = s(&m.metadata["file_path"]);
    let old=db.query_row("SELECT id,content,coalesce(json_extract(metadata,'$.updated_at'),''),coalesce(project,'') FROM memories WHERE json_extract(metadata,'$._cron_source')=? AND json_extract(metadata,'$.file_path')=? ORDER BY id LIMIT 1",
        params![source,path],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?))).optional()?;
    let metadata = sorted_json(&m.metadata);
    let status = if let Some((id, content, updated, project)) = old {
        let incoming = s(&m.metadata["updated_at"]);
        let latest = source == "claude-web" && incoming.as_bytes() > updated.as_bytes();
        let stale = source == "claude-web"
            && !incoming.is_empty()
            && incoming.as_bytes() < updated.as_bytes();
        if stale
            || (content == m.content
                && !latest
                && !((project.is_empty() || (observed && project != m.project))
                    && !m.project.is_empty()))
        {
            "memories_unchanged"
        } else {
            db.execute("UPDATE memories SET content=?, metadata=?, project=coalesce(?,project), created_at=coalesce(?,created_at) WHERE id=?",
                params![m.content,metadata,nullable(&m.project),nullable(&m.created),id])?;
            "memories_updated"
        }
    } else {
        let layer = if matches!(
            m.layer.as_str(),
            "user"
                | "feedback"
                | "project"
                | "reference"
                | "session"
                | "handoff"
                | "pattern"
                | "decision"
                | "pill"
                | "task"
        ) {
            m.layer.as_str()
        } else {
            "pattern"
        };
        let changed=db.execute("INSERT INTO memories(layer,content,metadata,origin,source_agent,source_surface,project,status,created_at)
            VALUES(?,?,?,?,?,?,?,'active',coalesce(?,datetime('now'))) ON CONFLICT DO NOTHING",
            params![layer,m.content,metadata,origin,m.agent,surface(&m.agent),nullable(&m.project),nullable(&m.created)])?;
        if changed > 0 {
            "memories_inserted"
        } else {
            "memories_unchanged"
        }
    };
    inc(&mut counts[status], 1);
    Ok(())
}
// A paired legacy row has to be split into message rows. Claim exact
// bindings first, so another message with the same timestamp cannot take it.
fn prepare_opencode(
    db: &Connection,
    ses: &Session,
    meta: &mut Value,
    c: &mut Value,
) -> WriteResult<()> {
    let data = &mut meta["opencode"];
    let Some(ids) = data["source_exchange_ids"].as_object().cloned() else {
        return Ok(());
    };
    let mut owned = HashSet::new();
    let mut obsolete = HashSet::new();
    let mut incoming = ses.exchanges.iter().collect::<Vec<_>>();
    incoming.sort_by_key(|e| data["source_exchange_fingerprints"][&e.source_id] != e.fingerprint);
    let mut keep = HashSet::new();
    for e in incoming {
        if let Some(number) = ids.get(&e.source_id).and_then(Value::as_i64)
            && owned.insert(number)
        {
            keep.insert(e.source_id.as_str());
        }
    }
    for (key, value) in ids {
        if keep.contains(key.as_str()) {
            continue;
        }
        for k in ["source_exchange_ids", "source_exchange_fingerprints"] {
            if let Some(map) = data[k].as_object_mut() {
                map.shift_remove(&key);
            }
        }
        if let Some(number) = value.as_i64()
            && !owned.contains(&number)
        {
            obsolete.insert(number);
        }
    }
    for number in obsolete {
        for table in ["tool_uses", "thinking_blocks", "exchanges"] {
            let removed = db.execute(
                &format!("DELETE FROM {table} WHERE session_id=? AND exchange_number=?"),
                params![ses.id, number],
            )?;
            if table == "exchanges" {
                inc(&mut c["exchanges_deleted"], removed as i64);
            }
        }
    }
    Ok(())
}
pub(super) fn save_session(
    db: &Connection,
    t: &Target,
    ses: &mut Session,
    c: &mut Value,
    prior: usize,
    append_only: bool,
) -> WriteResult<()> {
    let id = &ses.id;
    let old=db.query_row("SELECT coalesce(started_at,''),coalesce(ended_at,''),coalesce(metadata,'{}') FROM sessions WHERE session_id=?",[id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).optional()?;
    let mut meta = json!({});
    let mut next = 1;
    let mut history = anchors::History::default();
    let mut harness = surface(&ses.agent).to_owned();
    if ses.agent == "hermes"
        && let Some(channel) = nullable(s(&ses.meta["channel"]))
    {
        harness.push('/');
        harness.push_str(channel);
    }

    let patch = old.is_some()
        && (matches!(t.kind, "session_metadata" | "claude_session") || t.agent == "codex");
    if let Some((start, end, old_meta)) = old {
        let older_web_snapshot = ses.agent == "claude-web" && !end.is_empty() && ses.ended < end;
        if older_web_snapshot {
            if let Some(obj) = ses.meta.as_object_mut() {
                for key in ["updated_at", "summary", "name"] {
                    obj.shift_remove(key);
                }
            }
        }
        let snapshot = (ses.agent == "claude-web" && !older_web_snapshot)
            || matches!(
                t.kind,
                "session_metadata" | "grok_session_metadata" | "cowork_audit"
            )
            || t.is_database();
        let continued = append_only || (!ses.started.is_empty() && ses.started == start);
        if !append_only
            && (t.kind == "codex_history" || ses.exchanges.iter().any(|e| e.source_id.is_empty()))
        {
            history = anchors::History::read(db, id)?;
        }
        if !snapshot {
            if !start.is_empty() && (!continued || ses.started.is_empty() || start < ses.started) {
                ses.started = start;
            }
            if !end.is_empty() && (!continued || end > ses.ended) {
                ses.ended = end;
            }
        }
        meta = serde_json::from_str(&old_meta).unwrap_or_else(|_| json!({}));
        if t.agent == "opencode"
            && let Some(held) = nullable(s(&meta["native_session_id"]))
            && held != s(&ses.meta["native_session_id"])
        {
            return Err("OpenCode session key belongs to a different native session".into());
        }
        if ses.agent == "opencode" {
            let incoming = s(&ses.meta["updated_at"]);
            if !incoming.is_empty() && incoming < s(&meta["updated_at"]) {
                return Ok(());
            }
            prepare_opencode(db, ses, &mut meta, c)?;
            if let Some(evidence) = ses
                .meta
                .pointer_mut("/channel_provenance/opencode_telegram_bot/evidence")
                .and_then(Value::as_object_mut)
                && let Some(previous) =
                    meta["channel_provenance"]["opencode_telegram_bot"]["evidence"].as_object()
            {
                evidence.extend(previous.clone());
            }
        }
        reconcile::reserve(db, ses, &mut meta)?;
        next = db.query_row(
            "SELECT coalesce(max(exchange_number),0)+1 FROM (
               SELECT exchange_number FROM exchanges WHERE session_id=?1
               UNION ALL SELECT exchange_number FROM thinking_blocks WHERE session_id=?1
               UNION ALL SELECT exchange_number FROM tool_uses WHERE session_id=?1)",
            [id],
            |r| r.get::<_, i64>(0),
        )?;
        let update = || {
            db.execute("UPDATE sessions SET
            source_agent=CASE WHEN ?1 THEN ?2 ELSE source_agent END,
            source_surface=CASE WHEN ?1 THEN ?3 ELSE coalesce(source_surface,?3) END,
            project=CASE WHEN ?1 THEN coalesce(?4,project) ELSE coalesce(project,?4) END,
            started_at=coalesce(?5,started_at),ended_at=coalesce(?6,ended_at),duration_minutes=CASE WHEN ?11 THEN coalesce(?7,duration_minutes) ELSE coalesce(duration_minutes,?7) END,
            machine=coalesce(machine,?8),title=CASE WHEN (?1 AND ?2='claude-web') OR trim(coalesce(title,''))='' THEN coalesce(?9,title) ELSE title END
            WHERE session_id=?10",
            params![snapshot,ses.agent,harness,nullable(&ses.project),nullable(&ses.started),nullable(&ses.ended),
                ses.duration(t.kind),t.machine,nullable(&ses.title),id,snapshot||continued])
        };
        if let Err(error) = update() {
            if !error.to_string().contains("idx_sessions_exact_payload") {
                return Err(error.into());
            }
            // A refreshed Codex history session keeps its partial envelope.
            if t.kind != "codex_history" {
                meta["session_id"] = json!(id);
                db.execute(
                    "UPDATE sessions SET metadata=? WHERE session_id=?",
                    params![sorted_json(&meta), id],
                )?;
                update()?;
            }
        }
        inc(&mut c["sessions_updated"], 1);
    } else {
        let insert = |meta: &Value| {
            db.execute("INSERT INTO sessions(session_id,source_agent,source_surface,project,started_at,ended_at,duration_minutes,title,metadata,machine) VALUES(?,?,?,?,?,?,?,?,?,?) ON CONFLICT(session_id) DO NOTHING",
            params![id,ses.agent,harness,nullable(&ses.project),nullable(&ses.started),nullable(&ses.ended),ses.duration(t.kind),nullable(&ses.title),sorted_json(meta),t.machine])
        };
        let mut inserted = insert(&meta);
        if let Err(err) = &inserted
            && err.to_string().contains("idx_sessions_exact_payload")
        {
            if ses.agent == "claude"
                && ses.exchanges.is_empty()
                && ses.context.is_empty()
                && ses.orphans.is_empty()
            {
                return Ok(());
            }
            // The index leaves session_id out: another session has this envelope.
            meta["session_id"] = json!(id);
            inserted = insert(&meta);
        }
        let inserted = inserted.map_err(|err| format!("register the session {id}: {err}"))?;
        if inserted == 0 {
            return Ok(());
        }
        inc(&mut c["sessions"], 1);
    }
    if let Some(obj) = ses.meta.as_object() {
        for (k, v) in obj {
            meta[k] = v.clone();
        }
    }
    // Older writers left an exchange number without a fingerprint. Preserve
    // the binding and supply the empty fingerprint in both stored maps.
    if ses.scope.is_empty()
        && ses.exchanges.iter().any(|e| !e.source_id.is_empty())
        && let Some(ids) = meta["source_exchange_ids"].as_object().cloned()
    {
        for (key, value) in ids {
            let Some(n) = value
                .as_i64()
                .or_else(|| value["exchange_number"].as_i64())
                .filter(|n| *n > 0)
            else {
                continue;
            };
            let fingerprint = if value.is_number() {
                s(&meta["source_exchange_fingerprints"][&key])
            } else {
                s(&value["fingerprint"])
            }
            .to_owned();
            meta["source_exchange_ids"][&key] =
                json!({"exchange_number":n,"fingerprint":fingerprint});
            meta["source_exchange_fingerprints"][&key] = json!(fingerprint);
        }
    }
    let total = ses.exchanges.len() + if append_only { prior } else { 0 };
    for (i, e) in ses.exchanges.iter().enumerate() {
        let mut number = if !e.source_id.is_empty() {
            let data = if ses.scope.is_empty() {
                &meta
            } else {
                &meta[&ses.scope]
            };
            let held = &data["source_exchange_ids"][&e.source_id];
            held.as_u64()
                .or_else(|| held["exchange_number"].as_u64())
                .map(|x| x as i64)
                .unwrap_or(next)
        } else {
            e.number.unwrap_or(i as i64 + 1)
        };
        if number == next && ses.agent == "codex-cloud" && next > 1 {
            if let Some(held)=db.query_row("SELECT exchange_number FROM exchanges WHERE session_id=? AND human_text=? AND agent_text=? ORDER BY exchange_number LIMIT 1",params![id,e.human,e.agent],|row|row.get::<_,i64>(0)).optional()?{
                number=held;
            }
        }
        let latency = if e.no_latency {
            None
        } else {
            millis(&e.start, &e.end).filter(|x| *x >= 0)
        };
        let mut matched = None;
        if !append_only
            && (e.source_id.is_empty() || (t.kind == "codex_history" && number >= next))
            && !matches!(
                ses.agent.as_str(),
                "opencode" | "claude-web" | "chatgpt-web"
            )
        {
            let revision = matches!(
                t.kind,
                "claude_session" | "cowork_audit" | "subagent" | "qwen_code" | "grok_session"
            ) && (number <= prior as i64 || meta["source_exchange_ids"].is_object());
            match history.find(number, e, t.agent == "codex") {
                anchors::Match::Found(row, held) => {
                    number = held.unwrap_or_default();
                    matched = Some(row);
                }
                anchors::Match::Conflict if !revision => {
                    if t.kind == "codex_session" {
                        ses.orphans.extend(e.tools.iter().cloned());
                    }
                    inc(&mut c["anchor_conflicts"], 1);
                    continue;
                }
                _ if !revision && number < next => number = next,
                _ => (),
            }
        }
        let mut stored = if let Some(row) = matched {
            Some((row, e.human.clone(), e.agent.clone()))
        } else if number < next {
            db.query_row("SELECT id,coalesce(human_text,''),coalesce(agent_text,'') FROM exchanges WHERE session_id=? AND exchange_number=?",params![id,number],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).optional()?
        } else {
            None
        };
        if t.agent == "hermes"
            && stored
                .as_ref()
                .is_some_and(|(_, h, a)| h != &e.human || a != &e.agent)
        {
            number = next;
            stored = None;
        }
        if let Some((row, human, agent)) = stored {
            if human == e.human && agent == e.agent {
                if prior == 0 && !e.source_id.is_empty() {
                    inc(&mut c["exchanges_unchanged"], 1);
                }
                let unmatched=t.kind=="codex_session" && !append_only && !e.tools.is_empty() &&
                    db.query_row("SELECT (agent_text IS NOT NULL OR agent_timestamp IS NOT NULL)
                    AND NOT EXISTS (SELECT 1 FROM tool_uses WHERE session_id=? AND exchange_number=?) FROM exchanges WHERE id=?",params![id,number,row],|r|r.get::<_,bool>(0))?;
                if unmatched {
                    ses.orphans.extend(e.tools.iter().cloned());
                }
                if unmatched || number == 0 || reconcile_tools(db, id, number, &e.tools)? {
                    if number == 0 {
                        inc(&mut c["thinking_blocks_discarded"], e.thinking.len() as i64);
                    } else if !e.thinking.is_empty() {
                        write_thinking(db, t, id, number, total, e, c)?;
                    }
                    let (start,end)=db.query_row("SELECT coalesce(human_timestamp,?1),coalesce(agent_timestamp,?2) FROM exchanges WHERE id=?3",params![e.start,e.end,row],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?;
                    let effective = millis(&start, &end).filter(|v| *v >= 0);
                    if ses.owners {
                        for (field, value) in
                            [("human_timestamp", &e.start), ("agent_timestamp", &e.end)]
                        {
                            let owner = &mut meta["timestamp_owners"][number.to_string()][field];
                            if !value.is_empty() && owner["status"] == "unknown" {
                                *owner = json!({"source":ses.agent,"status":"observed"});
                            }
                        }
                    }
                    let data = if ses.scope.is_empty() {
                        &mut meta
                    } else {
                        &mut meta[&ses.scope]
                    };
                    let known = data["source_exchange_signal"][&e.source_id].as_u64();
                    let richer = matches!((e.signal,known),(Some(current),Some(held)) if current as u64>held);
                    if richer {
                        data["source_exchange_signal"][&e.source_id] = json!(e.signal);
                        data["source_exchange_fingerprints"][&e.source_id] = json!(e.fingerprint);
                    }
                    let provenance = if richer {
                        "model=coalesce(?,model),provider=coalesce(?,provider),tokens_in=coalesce(?,tokens_in),tokens_out=coalesce(?,tokens_out),tokens_reasoning=coalesce(?,tokens_reasoning),cost_usd=coalesce(?,cost_usd)"
                    } else {
                        "model=coalesce(model,?),provider=coalesce(provider,?),tokens_in=coalesce(tokens_in,?),tokens_out=coalesce(tokens_out,?),tokens_reasoning=coalesce(tokens_reasoning,?),cost_usd=coalesce(cost_usd,?)"
                    };
                    db.execute(&format!("UPDATE exchanges SET agent_text=coalesce(agent_text,?),human_timestamp=coalesce(human_timestamp,?),
                        agent_timestamp=coalesce(agent_timestamp,?),response_latency_ms=coalesce(response_latency_ms,?),
                        is_after_compaction=max(coalesce(is_after_compaction,0),?),{provenance} WHERE id=?"),
                        params![nullable(&e.agent),nullable(&e.start),nullable(&e.end),effective,e.compacted,nullable(&e.model),nullable(&e.provider),e.tokens_in,e.tokens_out,e.reasoning,e.cost,row])?;
                    continue;
                }
            } else if !matches!(
                t.kind,
                "claude_session" | "cowork_audit" | "subagent" | "qwen_code" | "grok_session"
            ) && !(ses.agent == "opencode"
                && !human.is_empty()
                && !agent.is_empty()
                && (e.agent.is_empty() || e.human.is_empty()))
            {
                if t.kind == "codex_session" {
                    ses.orphans.extend(e.tools.iter().cloned());
                }
                inc(&mut c["exchanges_changed"], 1);
                continue;
            }
            if db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='exchange_versions')",
                [],
                |r| r.get::<_, bool>(0),
            )? {
                db.execute("INSERT OR IGNORE INTO exchange_versions (version_digest,session_id,exchange_number) VALUES(?,?,?)",params![reconcile::digest(&[id,&number.to_string(),&human,&agent]),id,number])?;
            }
            db.execute(
                "DELETE FROM thinking_blocks WHERE session_id=? AND exchange_number=?",
                params![id, number],
            )?;
            db.execute(
                "DELETE FROM tool_uses WHERE session_id=? AND exchange_number=?",
                params![id, number],
            )?;
            db.execute("UPDATE exchanges SET is_after_compaction=?,human_text=?,agent_text=?,human_timestamp=?,agent_timestamp=?,response_latency_ms=?,model=?,provider=?,tokens_in=?,tokens_out=?,tokens_reasoning=?,cost_usd=? WHERE id=?",
                params![e.compacted,nullable(&e.human),nullable(&e.agent),nullable(&e.start),nullable(&e.end),latency,nullable(&e.model),nullable(&e.provider),e.tokens_in,e.tokens_out,e.reasoning,e.cost,row])?;
            inc(&mut c["exchanges_changed"], 1);
        } else {
            let changed=db.execute("INSERT OR IGNORE INTO exchanges(session_id,exchange_number,is_after_compaction,human_text,agent_text,human_timestamp,agent_timestamp,response_latency_ms,model,provider,tokens_in,tokens_out,tokens_reasoning,cost_usd,machine)
                VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![id,number,e.compacted,nullable(&e.human),nullable(&e.agent),nullable(&e.start),nullable(&e.end),latency,nullable(&e.model),nullable(&e.provider),e.tokens_in,e.tokens_out,e.reasoning,e.cost,t.machine])?;
            if changed == 0 {
                continue;
            }
            inc(&mut c["exchanges"], 1);
        }
        next = next.max(number + 1);
        write_thinking(db, t, id, number, total, e, c)?;
        tools(db, t, id, Some(number), &e.tools, &mut meta, c)?;
        if ses.owners {
            for (key, val) in [("human_timestamp", &e.start), ("agent_timestamp", &e.end)] {
                meta["timestamp_owners"][number.to_string()][key] = if val.is_empty() {
                    json!({"status":"unknown"})
                } else {
                    json!({"source":ses.agent,"status":"observed"})
                };
            }
        }
        if !e.turn_id.is_empty() {
            meta["source_turn_ids"][number.to_string()] = json!(e.turn_id);
        }
        if !e.source_id.is_empty() {
            let data = if ses.scope.is_empty() {
                &mut meta
            } else {
                &mut meta[&ses.scope]
            };
            data["source_exchange_ids"][&e.source_id] = if ses.scope.is_empty() {
                json!({"exchange_number":number,"fingerprint":e.fingerprint})
            } else {
                json!(number)
            };
            data["source_exchange_fingerprints"][&e.source_id] = json!(e.fingerprint);
            if let Some(signal) = e.signal {
                data["source_exchange_signal"][&e.source_id] = json!(signal);
            }
            if !e.metadata.is_null() {
                data["exchange_metadata"][&e.source_id] = e.metadata.clone();
            }
        }
    }
    for (depth, text) in &ses.context {
        let inserted=db.execute("INSERT OR IGNORE INTO thinking_blocks(session_id,depth,word_count,full_text,machine)
            SELECT ?1,?2,?3,?4,?5 WHERE NOT EXISTS (SELECT 1 FROM thinking_blocks WHERE session_id=?1 AND depth=?2 AND full_text=?4 AND exchange_number IS NULL)",
            params![id,depth,text.split_whitespace().count() as i64,text,t.machine])?;
        inc(&mut c["thinking_blocks"], inserted as i64);
    }
    if prior > 0 && total > prior {
        let stored: i64 = db.query_row(
            "SELECT count(DISTINCT exchange_number) FROM exchanges WHERE session_id=?",
            [id],
            |r| r.get(0),
        )?;
        db.execute("UPDATE thinking_blocks SET position_in_session=CAST(exchange_number AS REAL)/?1 WHERE session_id=?2
            AND exchange_number IS NOT NULL AND position_in_session IS NOT CAST(exchange_number AS REAL)/?1",params![stored,id])?;
    }
    // A metadata-only Codex rollout has no authority over session-level calls
    // restored from an older thread, including after split ID reconciliation.
    let metadata_only = ses.agent == "codex" && ses.exchanges.is_empty() && ses.context.is_empty();
    if ((t.kind != "codex_session" || metadata_only) && ses.orphans.is_empty())
        || append_only
        || replace_orphans(db, id, &ses.orphans, &mut meta)?
    {
        tools(db, t, id, None, &ses.orphans, &mut meta, c)?;
    }
    if !meta.is_null() && meta != json!({}) {
        let update = |meta: &Value| {
            db.execute(
                if patch {
                    "UPDATE sessions SET metadata=json_patch(coalesce(metadata, '{}'), ?) WHERE session_id=?"
                } else {
                    "UPDATE sessions SET metadata=? WHERE session_id=?"
                },
                params![
                    if prior > 0 {
                        go_json(meta)
                    } else {
                        sorted_json(meta)
                    },
                    id
                ],
            )
        };
        if let Err(e) = update(&meta) {
            if e.sqlite_error_code() != Some(rusqlite::ErrorCode::ConstraintViolation)
                || !e.to_string().contains("idx_sessions_exact_payload")
            {
                return Err(e.into());
            }
            // Another session has this envelope and this metadata.
            meta["session_id"] = json!(id);
            update(&meta)?;
        }
    }
    Ok(())
}
// Re-reading a growing rollout returns the entire list of unattached
// calls. Compare the ordered projection including call identity, not just
// command text. A completed turn can move a call into an exchange.
fn replace_orphans(
    db: &Connection,
    id: &str,
    desired: &[Tool],
    meta: &mut Value,
) -> rusqlite::Result<bool> {
    let mut q=db.prepare("SELECT id,tool_name,coalesce(tool_params_summary,''),coalesce(error_message,''),coalesce(had_error,0),coalesce(initiative_type,'') FROM tool_uses WHERE session_id=? AND exchange_number IS NULL ORDER BY id")?;
    let stored = q
        .query_map([id], |r| {
            let key = r.get::<_, i64>(0)?.to_string();
            let tool = Tool {
                id: s(&meta["source_tool_ids"][&key]).into(),
                name: r.get(1)?,
                params: r.get(2)?,
                error: r.get(3)?,
                failed: r.get(4)?,
                initiative: r.get(5)?,
            };
            Ok((key, tool))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if stored.iter().map(|(_, v)| v).eq(desired.iter()) {
        return Ok(false);
    }
    if !stored.is_empty() {
        db.execute(
            "DELETE FROM tool_uses WHERE session_id=? AND exchange_number IS NULL",
            [id],
        )?;
        for (key, tool) in stored {
            if !tool.id.is_empty() {
                meta["source_tool_ids"][key] = Value::Null;
            }
        }
    }
    Ok(true)
}
// A late failure enriches a previously successful call. A shortened input
// must not erase any calls already captured for this exchange.
fn reconcile_tools(db: &Connection, id: &str, number: i64, new: &[Tool]) -> WriteResult<bool> {
    let mut q = db.prepare(
        "SELECT tool_name,coalesce(tool_params_summary,''),had_error,initiative_type FROM tool_uses
            WHERE session_id=? AND exchange_number=? ORDER BY id",
    )?;
    let stored = q
        .query_map(params![id, number], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| {
            let message = if e.sqlite_error_code() == Some(rusqlite::ErrorCode::Unknown) {
                format!("SQL logic error: {e} (1)")
            } else {
                e.to_string()
            };
            format!("read the attached tools of {id}: {message}")
        })?;
    if stored.len() != new.len() {
        return Ok(stored.len() > new.len());
    }
    Ok(!stored
        .iter()
        .zip(new)
        .any(|((name, params, failed), tool)| {
            name == &tool.name && params == &tool.params && !*failed && tool.failed
        }))
}
fn tools(
    db: &Connection,
    t: &Target,
    id: &str,
    number: Option<i64>,
    tools: &[Tool],
    meta: &mut Value,
    c: &mut Value,
) -> rusqlite::Result<()> {
    for tool in tools {
        let inserted=db.execute("INSERT OR IGNORE INTO tool_uses(session_id,exchange_number,tool_name,tool_params_summary,had_error,error_message,machine,initiative_type) VALUES(?,?,?,?,?,?,?,?)",
            params![id,number,tool.name,nullable(&tool.params),tool.failed,nullable(&tool.error),t.machine,nullable(&tool.initiative)])?;
        inc(&mut c["tool_uses"], inserted as i64);
        if inserted > 0 && !tool.id.is_empty() {
            meta["source_tool_ids"][db.last_insert_rowid().to_string()] = json!(tool.id);
        }
    }
    Ok(())
}

#[cfg(test)]
mod opencode_tests {
    use super::*;
    #[test]
    fn full_native_suffix_and_parent_survive() {
        let mut ses = Session::new("opencode:ses_ABC1", "opencode");
        ses.meta = json!({"native_session_id":"ses_ABC8","parent_id":"ses_ABC1"});
        opencode_identity(&mut ses, None).unwrap();
        assert_eq!(ses.id, "opencode:ses_ABC8");
        assert_eq!(ses.meta["parent_session_id"], "opencode:ses_ABC1");
        opencode_identity(&mut ses, Some("remote")).unwrap();
        assert_eq!(ses.meta["parent_session_id"], "remote/opencode:ses_ABC1");
        ses.meta = json!({});
        assert!(opencode_identity(&mut ses, None).is_err());
    }
    #[test]
    fn full_snapshot_keeps_unmapped_history() -> WriteResult<()> {
        let db = Connection::open_in_memory()?;
        crate::db::sqlite_functions(&db)?;
        db.execute_batch(include_str!("../db/schema/corpus.sql"))?;
        db.execute_batch(
            r#"
        INSERT INTO sessions(session_id,source_agent,started_at,metadata)
            VALUES('opencode:abc8','opencode','2026','{"native_session_id":"abc8"}');
        INSERT INTO exchanges(session_id,exchange_number,human_text,agent_text,agent_timestamp)
            VALUES('opencode:abc8',1,'combined question','old answer','2026');
        INSERT INTO tool_uses(session_id,exchange_number,tool_name)
            VALUES('opencode:abc8',1,'old-tool');
        INSERT INTO thinking_blocks(session_id,exchange_number,full_text)
            VALUES('opencode:abc8',1,'legacy notes');
        "#,
        )?;
        let target = Target {
            kind: "opencode_database",
            agent: "opencode",
            ..Default::default()
        };
        for _ in 0..2 {
            let mut snapshot = Session::new("opencode:abc8", "opencode");
            snapshot.scope = "opencode".into();
            snapshot.meta = json!({"native_session_id":"abc8"});
            snapshot.started = "2026".into();
            snapshot.exchanges.push(Exchange {
                source_id: "msg-1".into(),
                agent: "current answer".into(),
                end: "2027".into(),
                ..Default::default()
            });
            save_session(&db, &target, &mut snapshot, &mut json!({}), 0, false)?;
        }
        for (table, condition) in [
            ("exchanges", "exchange_number=1 AND agent_text='old answer'"),
            (
                "thinking_blocks",
                "exchange_number=1 AND full_text='legacy notes'",
            ),
            ("tool_uses", "exchange_number=1 AND tool_name='old-tool'"),
            (
                "exchanges",
                "exchange_number=2 AND agent_text='current answer'",
            ),
        ] {
            let sql = format!(
                "SELECT count(*) FROM {table} WHERE session_id='opencode:abc8' AND {condition}"
            );
            assert_eq!(db.query_row(&sql, [], |r| r.get::<_, i64>(0))?, 1, "{sql}");
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(non_snake_case)]
#[path = "../../tests/ingesta/writer.rs"]
mod tests;

fn write_thinking(
    db: &Connection,
    t: &Target,
    id: &str,
    number: i64,
    total: usize,
    e: &Exchange,
    c: &mut Value,
) -> WriteResult<()> {
    for text in &e.thinking {
        let inserted=db.execute("INSERT OR IGNORE INTO thinking_blocks(session_id,exchange_number,position_in_session,word_count,is_after_compaction,full_text,machine,depth) VALUES(?,?,?,?,?,?,?,?)",
                params![id,number,if t.agent=="opencode"{number as f64}else{thinking_position(number,total)},text.split_whitespace().count() as i64,e.compacted,text,t.machine,nullable(&e.depth)])?;
        inc(&mut c["thinking_blocks"], inserted as i64);
    }
    Ok(())
}
