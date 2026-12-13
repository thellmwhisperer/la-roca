//! MCP protocol and the built-in tools. A Session belongs to one client,
//! including either per-request identity or the initialize handshake.
mod cli;
use crate::packages::playground;
mod companion;
pub(crate) mod config;
mod resident;
mod status;
mod vector;
use crate::{Invocation, VERSION, audit, db::Paths, health, memory, search, sql};
use chrono::Utc;
pub(crate) use cli::try_resident;
pub(crate) use resident::{call as call_resident, retire};
pub use resident::{resident_status, serve};
use serde_json::{Value, json};
pub use status::status;
use std::{sync::LazyLock, time::Instant};
pub(crate) use vector::try_vector;

type Result<T> = std::result::Result<T, String>;
static TOOLS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("mcp/tools.json")).expect("tool declarations")
});
const INSTRUCTIONS: &str = "La Roca is local semantic memory for agent fleets: it answers natural-language questions about what the agents on this machine have left behind. Search with roca_vector_query (fast, semantic). Use roca_query only when exact terms matter. Use roca_exec for checked SQL. Write back what is worth remembering with roca_store. The optional playground plugin adds roca_sql and roca_explore.";

fn string(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn scrub_path(message: &str, path: &str) -> String {
    if path.is_empty() {
        message.to_owned()
    } else {
        message.replace(path, "the database")
    }
}
fn number(v: &Value) -> usize {
    v.as_u64().unwrap_or_default() as usize
}
fn question(v: &Value) -> &str {
    ["query", "question", "text"]
        .iter()
        .map(|k| string(&v[k]).trim())
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}
fn search_request(v: &Value) -> Invocation {
    let mut query = Invocation {
        name: "query".into(),
        args: vec![question(v).to_owned()],
        ..Default::default()
    };
    for k in [
        "max_chars",
        "require_both",
        "databases",
        "project",
        "since",
        "oversample",
        "no_templates",
    ] {
        if !v[k].is_null() {
            let val = if v[k].is_string() {
                string(&v[k]).to_owned()
            } else {
                v[k].to_string()
            };
            query.flags.insert(k.replace('_', "-"), val);
        }
    }
    if let Some(top) = ["top", "k", "limit"]
        .iter()
        .map(|k| number(&v[k]))
        .find(|&n| n > 0)
    {
        query.flags.insert("top".into(), top.to_string());
    }
    query
}

fn names(keys: &[&str]) -> String {
    let quoted = keys.iter().map(|k| format!("{k:?}")).collect::<Vec<_>>();
    format!("[{}]", quoted.join(" "))
}

fn validate(schema: &Value, args: &Value) -> Result<()> {
    const PREFIX: &str = "validating \"arguments\": validating root: ";
    let properties = &schema["properties"];
    let fields = args
        .as_object()
        .ok_or_else(|| format!("{PREFIX}expected object"))?;
    let missing = schema["required"]
        .as_array()
        .iter()
        .flat_map(|a| a.iter())
        .map(string)
        .filter(|k| !fields.contains_key(*k))
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return Err(format!(
            "{PREFIX}required: missing properties: {}",
            names(&missing)
        ));
    }
    let mut extra = Vec::new();
    for (key, v) in fields {
        let want = &properties[key]["type"];
        if want.is_null() {
            extra.push(key.as_str());
            continue;
        }
        let kind = match v {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::String(_) => "string",
            Value::Object(_) => "object",
            Value::Array(_) => "array",
            Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
            Value::Number(_) => "number",
        };
        if want != kind && !want.as_array().is_some_and(|a| a.iter().any(|t| t == kind)) {
            let val = match v {
                Value::Null => "<invalid reflect.Value>".into(),
                Value::String(s) => s.clone(),
                _ => v.to_string(),
            };
            let wanted = if let Some(types) = want.as_array() {
                names(&types.iter().map(string).collect::<Vec<_>>())
            } else {
                want.to_string()
            };
            return Err(format!(
                "{PREFIX}validating /properties/{key}: type: {val} has type {kind:?}, want {wanted}"
            ));
        }
    }
    if !extra.is_empty() && schema["additionalProperties"] == false {
        extra.sort_unstable();
        return Err(format!(
            "{PREFIX}unexpected additional properties {}",
            names(&extra)
        ));
    }
    Ok(())
}

struct Session<'a> {
    paths: &'a Paths,
    read_only: bool,
    agent: String,
    warned: bool,
    vector: Option<vector::Client>,
    service: &'a resident::Resident,
}

fn protocol_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

const PROTOCOLS: [&str; 5] = [
    "2026-07-28",
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];
fn server_info() -> Value {
    json!({"name":"roca","title":"La Roca","description":"Local semantic memory for agent fleets","version":VERSION})
}
fn capabilities() -> Value {
    json!({"logging":{},"tools":{"listChanged":true}})
}

impl Session<'_> {
    fn tools(&self) -> Vec<&'static Value> {
        let mut available = TOOLS.iter().collect::<Vec<_>>();
        if playground::available(self.paths) {
            available.extend(playground::TOOLS.iter());
        }
        available.sort_by_key(|tool| string(&tool["name"]));
        if self.vector.is_some() {
            available.insert(0, &*vector::TOOL);
        }
        available
    }
    fn respond(&mut self, req: &Value) -> Option<Value> {
        let id = req.get("id")?;
        let params = &req["params"];
        let method = string(&req["method"]);
        // The newer protocol advertises the version and identity on each
        // request. Earlier clients negotiate once per initialize handshake.
        let meta = &params["_meta"];
        let requested = string(&meta["io.modelcontextprotocol/protocolVersion"]);
        if !requested.is_empty() && !PROTOCOLS.contains(&requested) {
            return Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32022,
                "message":"unsupported protocol version","data":{"supported":PROTOCOLS,"requested":requested}}}));
        }
        let modern = requested == PROTOCOLS[0];
        if modern {
            self.agent =
                memory::canonical(string(&meta["io.modelcontextprotocol/clientInfo"]["name"]));
        }
        let result = match method {
            "server/discover" if modern => json!({"resultType":"complete",
                "_meta":{"io.modelcontextprotocol/serverInfo":server_info()},"ttlMs":0,
                "cacheScope":"public","supportedVersions":PROTOCOLS,"capabilities":capabilities(),
                "instructions":INSTRUCTIONS}),
            "initialize" if !modern => {
                let version = match string(&params["protocolVersion"]) {
                    v @ ("2024-11-05" | "2025-03-26" | "2025-06-18") => v,
                    _ => "2025-11-25",
                };
                self.agent = memory::canonical(string(&params["clientInfo"]["name"]));
                json!({"capabilities":capabilities(),"instructions":INSTRUCTIONS,
                    "protocolVersion":version,"serverInfo":server_info()})
            }
            "ping" | "logging/setLevel" if !modern => json!({}),
            "tools/list" if modern => json!({"resultType":"complete",
                "_meta":{"io.modelcontextprotocol/serverInfo":server_info()},
                "ttlMs":0,"cacheScope":"public","tools":self.tools()}),
            "tools/list" => json!({"ttlMs":0,"cacheScope":"public","tools":self.tools()}),
            "tools/call" => match self.call(params) {
                Ok(mut v) if modern => {
                    v["_meta"]["io.modelcontextprotocol/serverInfo"] = server_info();
                    v["_meta"].as_object_mut()?.sort_keys();
                    v["resultType"] = json!("complete");
                    v.as_object_mut()?.sort_keys();
                    v
                }
                Ok(v) => v,
                Err(msg) => return Some(protocol_error(id, -32602, &msg)),
            },
            _ => {
                return Some(protocol_error(
                    id,
                    -32601,
                    &format!("method not found: {method:?}"),
                ));
            }
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
    fn call(&mut self, params: &Value) -> Result<Value> {
        let ts = Utc::now();
        let start = Instant::now();
        let name = string(&params["name"]);
        let empty = json!({});
        let args = params.get("arguments").unwrap_or(&empty);
        let def = self.tools().into_iter().find(|tool| tool["name"] == name);
        let outcome = match def {
            None => Err(format!("unknown tool {name:?}")),
            Some(def) => validate(&def["inputSchema"], args)
                .and_then(|()| self.invoke(name, args))
                .map_err(|e| {
                    let e = scrub_path(&e, &self.paths.db.to_string_lossy());
                    if name == "roca_store" {
                        memory::guide(e)
                    } else {
                        e
                    }
                }),
        };
        let rows = outcome
            .as_ref()
            .map_or(0, |v| number(&v["_meta"]["row_count"]));
        let mut record = json!({"timestamp":ts.to_rfc3339_opts(chrono::SecondsFormat::AutoSi,true),"duration_ms":start.elapsed().as_millis(),
            "args":args,"source":"mcp","tool":name,"ok":outcome.is_ok(),"row_count":rows});
        match name {
            "roca_store" => {
                record["agent"] = json!(self.agent);
                record["surface"] = json!("mcp");
                let origin = string(&args["origin"]).trim();
                record["origin"] = json!(if origin.is_empty() { "agent" } else { origin });
            }
            "roca_exec" if !string(&args["sql"]).is_empty() => record["sql"] = args["sql"].clone(),
            "roca_query" | "roca_explore" | "roca_sql" | "roca_vector_query" => {
                if name != "roca_vector_query" {
                    record["model_sql"] = json!("");
                }
                let q = question(args);
                if !q.is_empty() {
                    record["question"] = json!(q);
                }
            }
            _ => (),
        }
        let mut outcome = outcome;
        if let Err(err) = audit_call(self.paths, record, &mut outcome, def.is_some())
            && !self.warned
        {
            eprintln!("warning: MCP calls are not being written to the execution log: {err}");
            self.warned = true;
        }
        match outcome {
            Ok(mut v) => {
                if let Some(s) = v["content"][0]["text"].as_str() {
                    v["content"][0]["text"] = json!(s.replace(
                        self.paths.data.to_string_lossy().as_ref(),
                        "the data directory"
                    ));
                }
                Ok(v)
            }
            Err(msg) => {
                if def.is_none() {
                    Err(msg)
                } else {
                    Ok(json!({"content":[{"type":"text","text":msg}],"isError":true}))
                }
            }
        }
    }
    fn invoke(&mut self, name: &str, args: &Value) -> Result<Value> {
        let p = self.paths;
        let ro = self.read_only;
        let project = string(&args["project"]);
        let (meta, text) = match name {
            "roca_vector_query" => {
                return self
                    .vector
                    .as_mut()
                    .ok_or("semantic search is not ready")?
                    .query(p, args);
            }
            "roca_explore" | "roca_sql" => return playground::call(p, ro, name, args),
            "roca_store" => return memory::store_mcp(p, args, &self.agent, "unknown", ro),
            "roca_handoff_latest" => return memory::handoff_mcp(p, project),
            "roca_pill_show" => return memory::pill_mcp(p, project, string(&args["slug"])),
            "roca_health" => {
                let v = health::report(p, ro, number(&args["max_rows"]))?;
                let n: usize = v["checks"]
                    .as_object()
                    .into_iter()
                    .flat_map(|m| m.values())
                    .filter_map(|c| c["rows"].as_array())
                    .map(Vec::len)
                    .sum();
                (json!({"degraded":"","row_count":n}), health::text(&v))
            }
            "roca_exec" => {
                let v = sql::execute(p, ro, string(&args["sql"]), number(&args["max_chars"]), -1)?;
                (
                    json!({"degraded":"","row_count":v["row_count"]}),
                    sql::text(&v, true),
                )
            }
            "roca_query" => {
                let q = question(args);
                if q.is_empty() {
                    return Err("a query is required".into());
                }
                let v = self.service.search(&search_request(args), ro)?;
                (
                    json!({"degraded":"","engines":v["engines"],"question":q,"row_count":v["row_count"]}),
                    search::text(&v, true),
                )
            }
            _ => return Err(format!("unknown tool {name:?}")),
        };
        Ok(json!({"_meta":meta,"content":[{"type":"text","text":text}]}))
    }
}

// Only errors returned to a client name an audit record. A usable degraded
// answer keeps the reason in the log without changing the visible answer.
fn audit_call(
    paths: &Paths,
    mut record: Value,
    outcome: &mut Result<Value>,
    known: bool,
) -> std::io::Result<()> {
    let surfaced = match outcome {
        Ok(v) => {
            let meta = &v["_meta"];
            if matches!(
                string(&record["tool"]),
                "roca_explore" | "roca_sql" | "roca_query"
            ) {
                for (key, value) in meta.as_object().into_iter().flatten() {
                    if !matches!(
                        key.as_str(),
                        "engines" | "source" | "tool" | "ok" | "args" | "correlation_id"
                    ) && !value.is_null()
                        && value != ""
                        && value != false
                    {
                        record[key] = value.clone();
                    }
                }
            }
            let surfaced = v["isError"] == true;
            let degraded = string(&meta["degraded"]);
            if surfaced || !degraded.is_empty() {
                record["ok"] = json!(false);
                let e = [string(&meta["error"]), string(&v["content"][0]["text"])]
                    .into_iter()
                    .find(|s| !s.is_empty());
                if let Some(message) = e {
                    record["error"] = json!(scrub_path(message, &paths.db.to_string_lossy()));
                }
                record["error_type"] = json!(
                    [string(&meta["error_type"]), degraded]
                        .into_iter()
                        .find(|s| !s.is_empty())
                        .unwrap_or("tool_error")
                );
            }
            surfaced
        }
        Err(e) => {
            record["error"] = json!(e);
            record["error_type"] = json!(if known {
                "tool_error"
            } else {
                "unclassified_error"
            });
            true
        }
    };
    let id = surfaced.then(audit::id);
    if let Some(token) = &id {
        record["correlation_id"] = json!(token);
    }
    audit::append_existing(paths, "executions", record)?;
    if let Some(token) = id {
        let append = |s: &str| format!("{}\ncorrelation_id: {token}", s.trim_end_matches('\n'));
        match outcome {
            Ok(v) => {
                if let Some(msg) = v["content"][0]["text"].as_str() {
                    v["content"][0]["text"] = json!(append(msg))
                }
            }
            Err(msg) if known => *msg = append(msg),
            Err(msg) => msg.push_str(&format!(" (correlation_id: {token})")),
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/service/auditing.rs"]
mod auditing_tests;
