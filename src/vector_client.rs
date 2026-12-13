//! Private Unix transport shared by the MCP host and the vector CLI.
use serde_json::{Value, json};
type Result<T> = std::result::Result<T, String>;
fn string(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

#[cfg(unix)]
use roca::platform::fs::MetadataExt;
use roca::platform::{
    fs::{DirBuilderExt, OpenOptionsExt},
    net::UnixStream,
    process::CommandExt,
};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(super) struct Endpoint<'a> {
    pub db: &'a Path,
    pub data: &'a Path,
    pub plugins: &'a Path,
    pub state: PathBuf,
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub(super) fn sockets(p: &Endpoint<'_>) -> (PathBuf, PathBuf) {
    let override_path = env::var("ROCA_VECTOR_RESIDENT_SOCKET").unwrap_or_default();
    let path = override_path.trim();
    if !path.is_empty() {
        return (path.into(), format!("{path}.lock").into());
    }
    let dir = p.data.join("vector-resident");
    (dir.join("resident.sock"), dir.join("resident.lock"))
}

pub(crate) fn private(path: &Path, socket: bool) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| {
        let kind = if socket {
            roca::socket_file(&m)
        } else {
            m.is_dir()
        };
        // SAFETY: geteuid takes no input and cannot fail.
        #[cfg(windows)]
        return kind;
        #[cfg(unix)]
        {
            kind && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0
        }
    })
}

fn dial(path: &Path) -> Option<UnixStream> {
    if !private(path, true) {
        return None;
    }
    UnixStream::connect(path).ok()
}

pub(super) fn connect(
    p: &Endpoint<'_>,
    binary: Option<&Path>,
    current: bool,
) -> Result<UnixStream> {
    let (mut path, mut lock) = sockets(p);
    if current {
        path.as_mut_os_string().push(".current");
        lock.as_mut_os_string().push(".current");
    }
    if path.as_os_str().len() >= 100 {
        return Err("semantic search resident socket path is too long".into());
    }
    let dir = path.parent().ok_or("no socket directory")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(err)?;
    if !private(dir, false) {
        return Err(
            "semantic search resident directory must be owned by the current user and private"
                .into(),
        );
    }
    if let Some(stream) = dial(&path) {
        return Ok(stream);
    }
    let binary = binary.ok_or("semantic search resident is not listening")?;
    let guard = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(roca::NOFOLLOW)
        .open(lock)
        .map_err(err)?;
    guard.lock().map_err(err)?;
    if let Some(stream) = dial(&path) {
        return Ok(stream);
    }
    let logs = p.data.join("logs");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&logs)
        .map_err(err)?;
    let log = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(roca::NOFOLLOW)
        .open(logs.join("vector-resident.log"))
        .map_err(err)?;
    let mut cmd = Command::new(binary);
    cmd.arg("--db-path")
        .arg(&p.db)
        .args(["_resident", "--listen"])
        .arg(&path)
        .env("ROCA_VECTOR_PLUGIN_ROOT", &p.plugins)
        .env("ROCA_VECTOR_STATE_DIR", &p.state);
    let current = env::current_exe().map_err(err)?;
    let host = if binary == current {
        Path::new("roca")
    } else {
        &current
    };
    host_binary(
        &mut cmd,
        host,
        env::var("ROCA_VECTOR_ROCA_BINARY").as_deref().unwrap_or(""),
    );
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(err)?)
        .stderr(log)
        .process_group(0)
        .spawn()
        .map_err(err)?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if let Some(stream) = dial(&path) {
            thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(stream);
        }
        // The process can start a detached setup worker and exit. Retain
        // the startup lock for the full socket grace period in that case,
        // so the fallback CLI doesn't race this worker's state directory.
        thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    Err("wait for semantic search resident: timed out".into())
}

pub(super) fn host_binary(command: &mut Command, default: &Path, existing: &str) {
    if existing.trim().is_empty() {
        command.env("ROCA_VECTOR_ROCA_BINARY", default);
    }
}

pub(super) const RESPONSE_LIMIT: u64 = 64 << 20;
const OPTIONS: &str = "semantic search resident does not support query options; restart the resident to use the updated companion";

pub(crate) struct Client {
    stream: UnixStream,
    messages: std::sync::mpsc::Receiver<Result<Value>>,
    next: u64,
    options: Option<Value>,
}
impl Drop for Client {
    fn drop(&mut self) {
        // Wake the status reader even when prewarm has not produced a line.
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

fn decode(reader: &mut BufReader<UnixStream>, limit: u64) -> Result<Value> {
    use std::io::Read;
    let mut raw = Vec::new();
    let bytes = reader
        .take(limit)
        .read_until(b'\n', &mut raw)
        .map_err(err)?;
    if bytes == 0 {
        return Err("unexpected EOF".into());
    }
    if bytes as u64 == limit && !raw.ends_with(b"\n") {
        return Err("semantic search response is too large to read; retry with a smaller k or without --expand-templates".into());
    }
    serde_json::from_slice(&raw).map_err(|e| format!("semantic search protocol: {e}"))
}

impl Client {
    pub(super) fn from_stream(stream: UnixStream, limit: u64) -> Result<Self> {
        let mut reader = BufReader::new(stream.try_clone().map_err(err)?);
        let (tx, messages) = std::sync::mpsc::sync_channel(8);
        thread::spawn(move || {
            loop {
                match decode(&mut reader, limit) {
                    Ok(msg) if msg["kind"] == "progress" => {
                        if !string(&msg["message"]).trim().is_empty() {
                            eprintln!("{}", string(&msg["message"]));
                        }
                    }
                    Ok(msg) => {
                        if tx.send(Ok(msg)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        break;
                    }
                }
            }
        });
        Ok(Self {
            stream,
            messages,
            next: 0,
            options: None,
        })
    }
    fn answer(&mut self, stage: &str) -> Result<Value> {
        loop {
            let msg = self.messages.recv().map_err(|_| "unexpected EOF")??;
            let kind = string(&msg["kind"]);
            if !matches!(kind, "error" | "result") {
                return Err(format!(
                    "semantic search protocol: unknown message {kind:?}"
                ));
            }
            if msg["stage"] != stage || (stage != "prewarm" && msg["id"] != self.next) {
                continue;
            }
            if kind == "error" || !string(&msg["error"]).is_empty() {
                return Err([string(&msg["error"]), string(&msg["message"])]
                    .into_iter()
                    .find(|v| !v.trim().is_empty())
                    .unwrap_or(if stage == "prewarm" {
                        "semantic search is not ready"
                    } else {
                        "semantic search failed"
                    })
                    .into());
            }
            return Ok(msg);
        }
    }
    fn ready(&mut self) -> Result<()> {
        if self.options.is_none() {
            self.options = Some(self.answer("prewarm")?["extra"]["query_options"].take());
        }
        Ok(())
    }
    fn supports(&self, key: &str) -> bool {
        self.options
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|options| options.iter().any(|v| v == key))
    }
    pub(super) fn current(p: &Endpoint<'_>, binary: Option<&Path>) -> Result<Self> {
        let mut path = sockets(p).0;
        path.as_mut_os_string().push(".current");
        let mut client = if let Some(stream) = dial(&path) {
            Self::from_stream(stream, RESPONSE_LIMIT)?
        } else {
            let mut first = Self::from_stream(connect(p, binary, false)?, RESPONSE_LIMIT)?;
            first.ready()?;
            if first.supports("expand_templates") && first.supports("min_score") {
                return Ok(first);
            }
            drop(first);
            Self::from_stream(connect(p, binary, true)?, RESPONSE_LIMIT)?
        };
        client.ready()?;
        Ok(client)
    }
    pub(super) fn raw(&mut self, args: &Value) -> Result<Value> {
        self.ready()?;
        let q = string(&args["query"]).trim();
        if q.is_empty() {
            return Err("a query is required".into());
        }
        let k = ["k", "limit", "top"]
            .into_iter()
            .filter_map(|key| args[key].as_i64())
            .find(|&v| v != 0)
            .unwrap_or(10);
        if !(1..=100).contains(&k) {
            return Err("k must be between 1 and 100".into());
        }
        let mut req = json!({"query":q,"op":"query","k":k});
        for key in ["expand_templates", "min_score"] {
            if args[key] == true || args[key].as_f64().is_some_and(|f| f != 0.) {
                if !self.supports(key) {
                    return Err(OPTIONS.into());
                }
                req[key] = args[key].clone();
            }
        }
        self.next += 1;
        req["id"] = json!(self.next);
        if !string(&args["databases"]).trim().is_empty() {
            req["databases"] = args["databases"].clone();
        }
        req.as_object_mut().unwrap().sort_keys();
        writeln!(self.stream, "{req}").map_err(|e| match e.kind() {
            std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset => {
                "unexpected EOF".into()
            }
            _ => err(e),
        })?;
        Ok(self.answer("query")?["result"].take())
    }
}

pub fn query_help(hits: &[Value]) -> Vec<String> {
    help_from(hits.iter())
}

fn help_from<'a>(hits: impl Iterator<Item = &'a Value>) -> Vec<String> {
    let mut lines = Vec::new();
    for hit in hits {
        let [alias, table, id, key] =
            ["alias", "table", "id", "id_column"].map(|k| string(&hit[k]));
        let columns = hit["text_columns"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        if [alias, table, id, key].contains(&"") || columns.is_empty() {
            continue;
        }
        lines.push(format!("Run `roca exec \"SELECT {} FROM {alias}.{table} WHERE {key} = '{}'\" --max-chars 2000` to read a hit in full",columns.join(", "),id.replace('\'',"''")));
        break;
    }
    lines.push(
        "Run the same query with `--databases <one>` to narrow, or a larger k to widen".to_owned(),
    );
    lines
}

pub(super) fn render(req: &Value, v: &Value, json: bool, elapsed: u128) -> Option<Value> {
    let hits = v["results"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let groups = v["database_results"].as_array().into_iter().flatten();
    let help = if v["mixed_models"] == true {
        help_from(
            hits.iter().chain(
                groups
                    .clone()
                    .flat_map(|row| row["results"].as_array().into_iter().flatten()),
            ),
        )
    } else {
        query_help(hits)
    };
    if json {
        let doc = json!({"database_results":v["database_results"],"databases":v["databases"],
            "elapsed_ms":elapsed,"help":help,"k":req["k"],"mixed_models":v["mixed_models"]==true,
            "model":string(&v["model"]),"notices":v["notices"],"query":req["query"],"results":v["results"],
            "vector_executed":v["vector_executed"]==true});
        return Some(doc);
    }
    for notice in v["notices"].as_array().into_iter().flatten() {
        eprintln!("notice: {}", string(notice));
    }
    if v["mixed_models"] == true {
        for group in groups {
            println!(
                "database {} · model {}",
                string(&group["database"]),
                string(&group["model"])
            );
            print_hits(
                group["results"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
            );
        }
    } else {
        print_hits(hits);
    }
    if !help.is_empty() {
        println!("help[{}]:", help.len());
        for line in help {
            // These hints all contain commas or SQL quotes, which require
            // quoting in TOON even when the result set is empty.
            let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
            println!("  - {}", json!(line));
        }
    }
    None
}

fn print_hits(hits: &[Value]) {
    for hit in hits {
        let rank = &hit["rank"];
        let score = hit["score"].as_f64().unwrap_or_default();
        if string(&hit["database"]).is_empty() {
            println!(
                "{rank}. {score:.3} · {} · {}",
                string(&hit["source"]),
                string(&hit["source_id"])
            );
        } else {
            println!(
                "{rank}. {score:.3} · database={} · table={} · id={}",
                string(&hit["database"]),
                string(&hit["table"]),
                string(&hit["id"])
            );
        }
        let text = string(&hit["text"])
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        println!(
            "   {}{}",
            text.chars().take(500).collect::<String>(),
            if text.chars().count() > 500 {
                "…"
            } else {
                ""
            }
        );
    }
}
