use super::{
    Args, Paths, Result, VERSION, author::Author, db, err, lookup, memory_table, print_json,
    registered, session, writable,
};
use chrono::{DateTime, SecondsFormat};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

const GUIDANCE: &str = concat!(
    "; accepted layers for this surface: user, feedback, project, pattern, pill, discovery, handoff, ",
    "handoff-retirement, handover, question, review, issue, protocol; example: layer=discovery content=\"found that X\""
);
pub(crate) fn guide(s: String) -> String {
    if s.contains("accepted layers for this surface") {
        s
    } else {
        s + GUIDANCE
    }
}

// Keep the migration lock through connection close. Concurrent store
// processes otherwise race between inspecting the layer registry's WAL
// and opening it, while the last writer checkpoints and removes the WAL.
fn open_store(paths: &Paths) -> Result<(Option<std::fs::File>, Connection)> {
    let guard = if paths.data.is_dir() {
        let file = crate::audit::prepare(paths).map_err(|e| e.to_string())?;
        file.lock().map_err(|e| e.to_string())?;
        Some(file)
    } else {
        None
    };
    Ok((guard, db::open(paths, false, true)?))
}

pub(super) fn cli(paths: &Paths, a: &Args, json: bool, ro: bool) -> Result<()> {
    let missing = ["content", "layer"]
        .iter()
        .filter(|k| !a.flags.contains_key(**k))
        .map(|k| format!("\"{k}\""))
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return Err(format!("required flag(s) {} not set", missing.join(", ")));
    }
    writable(ro, "store").map_err(guide)?;
    let (_guard, mut conn) = open_store(paths)?;
    let metadata = parse_metadata(a.get("metadata"))
        .map_err(|e| format!("--metadata is not a JSON object: {e}"))?;
    let by = Author::cli(a.get("agent"), a.get("model"));
    let result = write(&mut conn, paths, a, metadata, &by).map_err(guide)?;
    drop(conn);
    drop(_guard);
    if json {
        print_json(&result.value(&by));
    } else {
        println!("{}", result.text())
    }
    Ok(())
}

pub fn store_mcp(
    paths: &Paths,
    input: &Value,
    agent: &str,
    model: &str,
    ro: bool,
) -> Result<Value> {
    let by = Author::mcp(agent, model);
    let stored = store_request(paths, input, &by, ro)?;
    let mut meta = json!({"degraded":"","id":stored.id,"layer":stored.layer,"row_count":1,"skipped_duplicate":stored.skipped});
    if stored.skipped {
        meta["duplicate_source"] = json!(by.agent);
        meta["duplicate_surface"] = json!(by.surface);
        meta.as_object_mut().unwrap().sort_keys();
    }
    Ok(json!({"_meta":meta,"content":[{"type":"text","text":stored.text()}]}))
}

pub fn store_resident(paths: &Paths, input: &Value) -> Result<Value> {
    let identity = |key: &str| {
        input["authorship"][key]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown")
            .to_owned()
    };
    let by = Author {
        agent: identity("agent"),
        model: identity("model"),
        surface: identity("surface"),
    };
    Ok(store_request(paths, input, &by, false)?.value(&by))
}

fn store_request(paths: &Paths, input: &Value, by: &Author, ro: bool) -> Result<Stored> {
    writable(ro, "store").map_err(guide)?;
    let mut a = Args::default();
    for key in ["layer", "content", "origin", "project", "status"] {
        if let Some(v) = input[key].as_str() {
            a.flags.insert(key, v);
        }
    }
    if !input["supersedes"].is_null() {
        let raw = &input["supersedes"];
        let s = raw
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| raw.to_string());
        a.integer = s
            .trim()
            .parse()
            .map_err(|_| guide(format!("strconv.ParseInt: parsing {s:?}: invalid syntax")))?;
    }
    let metadata = if input["metadata"].is_null() {
        json!({})
    } else {
        input["metadata"].clone()
    };
    let (_guard, mut conn) = open_store(paths)?;
    write(&mut conn, paths, &a, metadata, by).map_err(guide)
}

struct Stored {
    layer: String,
    id: i64,
    skipped: bool,
}
impl Stored {
    fn text(&self) -> String {
        format!(
            "{}stored: memory {} in layer {}",
            if self.skipped { "already " } else { "" },
            self.id,
            self.layer
        )
    }
    fn value(&self, by: &Author) -> Value {
        let mut v = json!({"id":self.id,"layer":self.layer});
        if self.skipped {
            v["skipped_duplicate"] = json!(true);
            v["duplicate_source"] = json!(by.agent);
            v["duplicate_surface"] = json!(by.surface);
        }
        v["version"] = json!(VERSION);
        v["source_sha"] = json!(crate::COMMIT);
        v
    }
}

fn parse_metadata(input: &str) -> Result<Value> {
    if input.is_empty() {
        return Ok(json!({}));
    }
    let mut stream = serde_json::Deserializer::from_str(input).into_iter::<Value>();
    let item = stream
        .next()
        .ok_or("EOF")?
        .map_err(|e| json_error(input, e))?;
    if item.is_null() {
        return Err("it is null".into());
    }
    if !item.is_object() {
        return Err(unmarshal_error(&item, "map[string]interface {}"));
    }
    if let Some(next) = stream.next() {
        let value = next.map_err(|e| json_error(input, e))?;
        if value.is_null() || value.is_object() {
            return Err("more than one JSON value".into());
        }
        return Err(unmarshal_error(&value, "struct {}"));
    }
    Ok(item)
}

fn unmarshal_error(value: &Value, dest: &str) -> String {
    let got = match value {
        Value::Number(_) => "number",
        Value::Bool(_) => "bool",
        Value::Array(_) => "array",
        _ => "string",
    };
    format!("json: cannot unmarshal {got} into Go value of type {dest}")
}

pub(crate) fn json_error(raw: &str, e: serde_json::Error) -> String {
    if e.is_eof() {
        return "unexpected EOF".into();
    }
    let line = raw
        .split('\n')
        .nth(e.line().saturating_sub(1))
        .unwrap_or_default();
    let i = e.column().saturating_sub(1);
    let c = line.get(i..).and_then(|s| s.chars().next()).unwrap_or(' ');
    let text = e.to_string();
    let hint = if text.starts_with("key must") || text.starts_with("trailing comma") && c == '}' {
        "looking for beginning of object key string"
    } else if text.starts_with("expected `:`") {
        "after object key"
    } else if text.starts_with("expected `,` or `}`") {
        "after object key:value pair"
    } else if text.starts_with("expected `,` or `]`") {
        "after array element"
    } else if text.starts_with("invalid escape") {
        "in string escape code"
    } else if text.starts_with("expected ident") {
        let prefix = line.get(..i).unwrap_or_default();
        for literal in ["true", "false", "null"] {
            for n in 1..literal.len() {
                if prefix.ends_with(&literal[..n]) {
                    let next = literal.as_bytes()[n] as char;
                    return format!(
                        "invalid character '{c}' in literal {literal} (expecting '{next}')"
                    );
                }
            }
        }
        "looking for beginning of value"
    } else {
        "looking for beginning of value"
    };
    format!("invalid character '{c}' {hint}")
}

fn expiry(value: &Value) -> Result<Option<String>> {
    if value.is_null() {
        return Ok(None);
    }
    let message = "metadata expires_at must be an RFC3339 string";
    let raw = value.as_str().ok_or(message)?;
    let normalized = raw.replacen(',', ".", 1);
    let parsed = DateTime::parse_from_rfc3339(&normalized)
        .ok()
        .filter(|_| raw.as_bytes().get(10) == Some(&b'T') && !raw.ends_with('z'))
        .ok_or_else(|| format!("{message}: {}", invalid_date(raw)))?;
    let stamp = parsed.to_utc().to_rfc3339_opts(SecondsFormat::Nanos, true);
    Ok(Some(format!(
        "{}Z",
        stamp
            .trim_end_matches('Z')
            .trim_end_matches('0')
            .trim_end_matches('.')
    )))
}

fn invalid_date(raw: &str) -> String {
    let mut rest = raw;
    let label = format!("parsing time {raw:?}");
    for (index, part) in [
        "2006", "-", "01", "-", "02", "T", "15", ":", "04", ":", "05", "Z07:00",
    ]
    .iter()
    .enumerate()
    {
        let piece = rest.get(..part.len()).unwrap_or_default();
        if index % 2 == 0 && piece.len() == part.len() && piece.bytes().all(|c| c.is_ascii_digit())
        {
            let n = piece.parse::<u32>().unwrap_or_default();
            let issue = match index {
                2 if !(1..=12).contains(&n) => Some("month"),
                4 if !(1..=31).contains(&n) => Some("day"),
                6 if n > 23 => Some("hour"),
                8 if n > 59 => Some("minute"),
                10 if n > 59 => Some("second"),
                _ => None,
            };
            if let Some(issue) = issue {
                return format!("{label}: {issue} out of range");
            }
        } else if piece != *part {
            if index == 11 && rest.starts_with('Z') {
                if rest.len() > 1 {
                    return format!("{label}: extra text: {:?}", &rest[1..]);
                }
                break;
            }
            return format!(
                "{label} as \"2006-01-02T15:04:05Z07:00\": cannot parse {rest:?} as {part:?}"
            );
        }
        rest = &rest[part.len()..];
    }
    format!("{label}: day out of range")
}

fn valid_origin(origin: &str) -> bool {
    matches!(origin, "agent" | "human" | "cron")
        || origin.strip_prefix("plugin:").is_some_and(|name| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || "-_.".contains(c))
        })
}

fn write(
    conn: &mut Connection,
    paths: &Paths,
    a: &Args,
    mut metadata: Value,
    by: &Author,
) -> Result<Stored> {
    let layer = a.get("layer").trim();
    if layer.is_empty() {
        return Err("a layer is required to store a memory".into());
    }
    let content = a.get("content").trim();
    if content.is_empty() {
        return Err("the content of the memory is required".into());
    }
    let origin = match a.get("origin").trim() {
        "" => "agent",
        s => s,
    };
    if !valid_origin(origin) {
        return Err(format!(
            "origin {origin:?} is not one of human, agent, cron or plugin:<name>"
        ));
    }
    let status = match a.get("status").trim() {
        "" => "active",
        s => s,
    };
    if !matches!(status, "active" | "pending" | "resolved") {
        return Err(format!(
            "status {status:?} is not one of active, pending, resolved"
        ));
    }
    let layer = registered(paths, layer)?;
    for key in ["agent", "model", "surface"] {
        if metadata.get(key).is_some() {
            return Err(format!(
                "metadata key {key:?} is reserved: a memory's identity is system stamped into its own authorship columns, never taken from the metadata. Name the writer with `roca store --agent <harness> --model <model>` and store the rest under another key"
            ));
        }
    }
    let table = memory_table(paths);
    let ops = table != "main.memories";
    let expires = if ops {
        expiry(&metadata["expires_at"])?
    } else {
        None
    };
    metadata.sort_all_objects();
    let metadata = crate::escape(metadata.to_string());
    if layer == "handoff" {
        by.check_handoff(origin)?
    }
    let project = Some(a.get("project")).filter(|v| !v.is_empty());
    let mut supersedes = (a.integer != 0).then_some(a.integer);
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(err)?;
    if ops && let Some(id) = supersedes {
        let found=lookup(&tx,"SELECT id FROM plugin_roca_ops.memories WHERE id=?1 OR legacy_id=?1",id)?
            .or(lookup(&tx,"SELECT m.id FROM plugin_roca_ops.memory_id_remaps a
                            JOIN plugin_roca_ops.memories m ON m.id=a.canonical_id WHERE a.old_id=?",id)?);
        if found.is_none() {
            return Err(format!(
                "memory {id} is not an operational memory: with features.roca_ops enabled a new memory supersedes only what roca-ops itself holds"
            ));
        }
        supersedes = found;
    }
    let heads = if layer == "handoff" && status == "active" && project.is_some() {
        session::current(&tx, table, project)?
    } else {
        vec![]
    };
    let automatic = if supersedes.is_none() {
        heads.first()
    } else {
        None
    };
    if let Some(current) = automatic {
        supersedes = Some(current.id)
    }
    let schema = if ops { "plugin_roca_ops" } else { "main" };
    let provenance=tx.query_row(&format!("SELECT COUNT(*) FROM {schema}.pragma_table_info('memories') WHERE name='provenance'"),
        [],|r|r.get::<_,i64>(0)).map_err(err)?>0;
    let source = if by.surface == "cli" {
        "source_agent"
    } else {
        "lower(source_agent)"
    };
    let mut sql = format!(
        "SELECT id FROM {table}
        WHERE layer IS ?1 AND content IS ?2 AND metadata IS ?3 AND origin IS ?4
          AND {source} IS ?5 AND source_model IS ?6 AND source_surface IS ?7
          AND source_session IS NULL AND source_sequence IS NULL
          AND project IS ?8 AND status IS ?9 AND supersedes IS ?10"
    );
    if provenance {
        sql.push_str(" AND provenance IS NULL")
    }
    if ops {
        sql.push_str(" AND expires_at IS ?11")
    }
    sql.push_str(" ORDER BY id LIMIT 1");
    let identical = |prev: Option<i64>| -> Result<Option<i64>> {
        let mut existing = None;
        for agent in by.aliases() {
            let args = params![
                layer, content, metadata, origin, agent, by.model, by.surface, project, status,
                prev, expires
            ];
            let id = tx
                .query_row(&sql, &args[..if ops { 11 } else { 10 }], |r| {
                    r.get::<_, i64>(0)
                })
                .optional()
                .map_err(|e| format!("look for an identical memory: {}", err(e)))?;
            if let Some(id) = id {
                existing = Some(existing.map_or(id, |old: i64| old.min(id)))
            }
        }
        Ok(existing)
    };

    // Repeating an automatic handoff compares against the current head's
    // predecessor first, before planning a new link. A retry keeps its id.
    let mut duplicate = None;
    if let Some(current) = automatic
        && identical(current.supersedes)? == Some(current.id)
    {
        duplicate = Some(current.id);
    }
    if duplicate.is_none() {
        duplicate = identical(supersedes)?
    }
    let mut keep = heads
        .iter()
        .find(|r| Some(r.id) == supersedes)
        .map(|r| r.id);
    if keep.is_none() && duplicate.is_some() {
        keep = heads.first().map(|r| r.id)
    }
    for head in heads.iter().rev().filter(|r| Some(r.id) != keep) {
        tx.execute(&format!("INSERT INTO {table}
            (layer,content,origin,source_agent,source_model,source_surface,project,status,supersedes)
            VALUES ('handoff-retirement','retired a parallel current handoff','agent','unknown','unknown','unknown',?,'resolved',?)"),
            params![project,head.id]).map_err(|e|format!("retire a parallel current handoff: {}",err(e)))?;
    }
    let id = if let Some(id) = duplicate {
        id
    } else {
        // Older databases still have a three-origin check. Keep compatibility
        // restricted to this validated insert and restore before commit.
        let plugin = origin.starts_with("plugin:");
        if plugin {
            tx.execute_batch("PRAGMA ignore_check_constraints=ON")
                .map_err(err)?
        }
        let args = params![
            layer, content, metadata, origin, by.agent, by.model, by.surface, project, status,
            supersedes, expires
        ];
        let columns = "layer,content,metadata,origin,source_agent,source_model,source_surface,project,status,supersedes";
        let sql = if ops {
            format!("INSERT INTO {table} ({columns},expires_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)")
        } else {
            format!("INSERT INTO {table} ({columns}) VALUES (?,?,?,?,?,?,?,?,?,?)")
        };
        let inserted = tx.execute(&sql, &args[..if ops { 11 } else { 10 }]);
        if plugin {
            tx.execute_batch("PRAGMA ignore_check_constraints=OFF")
                .map_err(err)?
        }
        inserted.map_err(|e| format!("store the memory: {}", err(e)))?;
        tx.last_insert_rowid()
    };
    tx.commit().map_err(err)?;
    Ok(Stored {
        layer,
        id,
        skipped: duplicate.is_some(),
    })
}
#[test]
#[allow(non_snake_case)]
fn TestStoreRendersTheIdentityLine() {
    let mut item = Stored {
        id: 42,
        layer: "discovery".into(),
        skipped: false,
    };
    assert_eq!(item.text(), "stored: memory 42 in layer discovery");
    item.skipped = true;
    assert_eq!(item.text(), "already stored: memory 42 in layer discovery");
}
