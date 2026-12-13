//! Optional shared vector process. Only sessions with vector enabled and a
//! local companion executable advertise the extra tool.
use super::{Paths, Result, Value, json, question};

#[path = "../vector_client.rs"]
mod wire;
use roca::platform::fs::MetadataExt;
use std::{env, path::PathBuf};
pub(super) use wire::{Client, private};
use wire::{Endpoint, RESPONSE_LIMIT, connect};

fn endpoint(p: &Paths) -> Endpoint<'_> {
    Endpoint {
        db: &p.db,
        data: &p.data,
        plugins: &p.plugins,
        state: p.data.join("plugins/roca-vector/state"),
    }
}
pub(super) fn sockets(p: &Paths) -> (PathBuf, PathBuf) {
    wire::sockets(&endpoint(p))
}
fn normalize(args: &Value) -> Value {
    let mut req = args.clone();
    req["query"] = json!(question(args));
    req
}
pub(super) static TOOL: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("vector-tool.json")).expect("vector schema")
});

fn payload() -> Option<PathBuf> {
    if let Ok(path) = env::var("ROCA_VECTOR_RESIDENT_BINARY")
        && !path.trim().is_empty()
    {
        return Some(PathBuf::from(path.trim()));
    }
    let adjacent = env::current_exe()
        .ok()?
        .with_file_name(roca::VECTOR_PROGRAM);
    if adjacent.is_file() {
        return Some(adjacent);
    }
    env::split_paths(&env::var_os("PATH")?)
        .filter(|d| d.is_absolute())
        .map(|d| d.join(roca::VECTOR_PROGRAM))
        .find(|path| {
            path.metadata()
                .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
        })
}

impl Client {
    fn consented(p: &Paths) -> Result<Option<Self>> {
        if !crate::distribution::feature(p, "vector") {
            return Ok(None);
        }
        let Some(binary) = payload() else {
            return Ok(None);
        };
        Self::from_stream(connect(&endpoint(p), Some(&binary), false)?, RESPONSE_LIMIT).map(Some)
    }
    pub(super) fn start(p: &Paths) -> Option<Self> {
        Self::consented(p).unwrap_or_else(|_| {
            eprintln!("notice: semantic search will load when first used");
            None
        })
    }
    pub(super) fn once(p: &Paths, args: &Value) -> Result<Value> {
        if !crate::distribution::feature(p, "vector") {
            return Err(
                "semantic search is disabled; enable features.vector in config.toml".into(),
            );
        }
        Self::current(&endpoint(p), payload().as_deref())?.raw(&normalize(args))
    }
    pub(super) fn query(&mut self, p: &Paths, args: &Value) -> Result<Value> {
        // The companion can be retired independently of an open MCP session.
        // Retry a read-only query once after a lost pipe, never a tool write.
        let args = &normalize(args);
        let raw = match self.raw(args) {
            Err(e) if e == "unexpected EOF" => {
                *self = Self::consented(p)?.ok_or("semantic search is not ready")?;
                self.raw(args)?
            }
            result => result?,
        };
        let text = if raw.is_null() {
            String::new()
        } else {
            raw.to_string()
        };
        Ok(json!({"content":[{"type":"text","text":text}]}))
    }
}

struct Query<'a> {
    db: Option<&'a str>,
    output: bool,
    request: Value,
}
fn parse_query(args: &[String]) -> Option<Query<'_>> {
    let mut tokens = args.iter();
    let mut positional = Vec::new();
    let (mut output, mut expand, mut min_score) = (false, false, 0.);
    let (mut db, mut databases) = (None, "");
    while let Some(arg) = tokens.next() {
        if arg == "--" {
            if positional.is_empty() {
                return None;
            }
            positional.extend(tokens.map(String::as_str));
            break;
        }
        let (key, provided) = arg
            .split_once('=')
            .map(|(k, v)| (k, Some(v)))
            .unwrap_or((arg, None));
        let boolean = || match provided {
            None | Some("true") | Some("1") => Some(true),
            Some("false") | Some("0") => Some(false),
            _ => None,
        };
        let mut text = || provided.or_else(|| tokens.next().map(String::as_str));
        match key {
            "--db-path" => db = Some(text()?),
            "--databases" => databases = text()?,
            "--min-score" => min_score = text()?.parse::<f64>().ok()?,
            "--expand-templates" => expand = boolean()?,
            "--json" => output = boolean()?,
            _ if key.starts_with('-') => return None,
            _ => positional.push(arg.as_str()),
        }
    }
    let ["query", query, tail @ ..] = positional.as_slice() else {
        return None;
    };
    let k = match tail {
        [] => 10,
        [k] => k.parse::<i64>().ok()?,
        _ => return None,
    };
    let request = json!({"query":query,"k":k,"databases":databases,"expand_templates":expand,"min_score":min_score});
    Some(Query {
        db,
        output,
        request,
    })
}
/// A registered vector query can use an existing resident. If startup fails
/// before any query was issued, the normal companion CLI remains available.
pub(crate) fn try_vector(args: &[String], companion: &std::path::Path) -> Option<Result<()>> {
    let Query {
        db,
        output,
        request: req,
    } = parse_query(args)?;
    let p = Paths::resolve(db).ok()?;
    if !crate::distribution::feature(&p, "vector") {
        return None;
    }
    let override_path = |key: &str, base: PathBuf| -> Option<PathBuf> {
        let raw = env::var(key).unwrap_or_default();
        if raw.trim().is_empty() {
            Some(base)
        } else {
            std::path::absolute(raw.trim()).ok()
        }
    };
    let plugins = override_path("ROCA_VECTOR_PLUGIN_ROOT", p.plugins.clone())?;
    if !plugins.join("vector-registry.json").is_file() {
        return None;
    }
    let endpoint = Endpoint {
        db: &p.db,
        data: &p.data,
        plugins: &plugins,
        state: override_path("ROCA_VECTOR_STATE_DIR", p.plugins.join("roca-vector/state"))?,
    };
    let started = std::time::Instant::now();
    let mut client = Client::current(&endpoint, Some(companion)).ok()?;
    Some(client.raw(&req).map(|result| {
        if let Some(doc) = wire::render(&req, &result, output, started.elapsed().as_millis()) {
            crate::print_json(&doc);
        }
    }))
}

#[cfg(test)]
#[path = "../../tests/cli/vector_parse.rs"]
mod cli_parse;
