//! Use the shared vector resident before considering a local embedder. A
//! session owns one prewarm but re-reads scope and registry on every query.
use super::{
    engine::{Native, Policy},
    federation,
    setup::Directories,
    status,
};

use roca::platform::fs::OpenOptionsExt;
#[cfg(unix)]
use roca::platform::fs::PermissionsExt;
use roca::platform::{
    fs::{DirBuilderExt, MetadataExt},
    net::{UnixListener, UnixStream},
};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, Write},
    path::Path,
    process::{Command, Stdio},
    time::Instant,
};
use std::{sync::Mutex, thread, time::Duration};
#[path = "../../vector_client.rs"]
pub(super) mod wire;

type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

const NOT_INSTALLED: &str = "vector search is not installed; run `roca vector install`";

/// When a download has not completed, the pending session can still answer
/// with database-level notices. Other prewarm failures discard the session.
pub(super) struct Session<'a> {
    dir: &'a Directories,
    db: &'a str,
    #[cfg(test)]
    pending: Option<String>,
    engine: Option<Native>,
    prewarm: u128,
    #[cfg(test)]
    terminal: Box<dyn Fn() -> Option<String> + Sync + 'a>,
}
impl<'a> Session<'a> {
    #[cfg(test)]
    pub fn new(
        dir: &'a Directories,
        db: &'a str,
        warm: impl FnOnce() -> Result<Option<String>>,
        terminal: impl Fn() -> Option<String> + Sync + 'a,
    ) -> Result<Self> {
        let pending = warm()?;
        Ok(Self {
            dir,
            db,
            pending,
            engine: None,
            prewarm: 0,
            terminal: Box::new(terminal),
        })
    }

    pub(super) fn scope(&self, selection: &str) -> Result<Value> {
        let mut command = Command::new(super::setup::host());
        command.arg("--json");
        if !self.db.is_empty() {
            command.args(["--db-path", self.db]);
        }
        let mut child = command
            .arg("_vector-reader")
            .env("ROCA_READ_ONLY", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(err)?;
        let write = writeln!(
            child.stdin.take().unwrap(),
            "{}",
            json!({"scope":true,"databases":selection})
        );
        let out = child.wait_with_output().map_err(err)?;
        write.map_err(err)?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
        }
        let mut doc: Value = serde_json::from_slice(&out.stdout).map_err(err)?;
        if let Some(error) = doc["error"].as_str() {
            return Err(error.into());
        }
        Ok(doc["result"].take())
    }

    fn native(dir: &'a Directories, db: &'a str, warm: bool) -> Result<Self> {
        let started = Instant::now();
        let engine = Native::new(db, Policy::reader());
        if warm {
            match engine.embed(
                super::setup::MODEL,
                &["search_query: warmup".into()],
                "prewarm",
            ) {
                Ok(_) => {}
                Err(e) if e == "the embedding model is not downloaded" => {}
                Err(e) => return Err(e),
            }
        }
        Ok(Self {
            dir,
            db,
            engine: Some(engine),
            prewarm: started.elapsed().as_millis(),
            #[cfg(test)]
            pending: None,
            #[cfg(test)]
            terminal: Box::new(|| None),
        })
    }
    pub fn query(&self, req: &Value) -> Result<Value> {
        let scope = self.scope(s(&req["databases"]))?;
        let result = federation::query(self.dir, self.db, req, scope, |model, texts| {
            #[cfg(test)]
            if let Some(reason) = &self.pending {
                return Err(reason.clone());
            }
            self.engine
                .as_ref()
                .ok_or("embedding provider is unavailable")?
                .embed(model, texts, "query")
        })
        .map_err(err)?;
        #[cfg(test)]
        if let Some(reason) = (self.terminal)() {
            return Err(format!("resident is unusable: {reason}"));
        }
        Ok(result)
    }

    pub fn serve(&self, input: impl BufRead, mut output: impl Write) -> Result<()> {
        writeln!(output,"{}",json!({"kind":"progress","stage":"prewarm","message":"semantic search: preparing","total":1})).map_err(err)?;
        let ready = json!({"kind":"result","stage":"prewarm","message":"semantic search: ready","extra":{"accelerated":self.engine.as_ref().is_some_and(Native::accelerated),"prewarm_ms":self.prewarm,"query_options":["expand_templates","min_score"]}});
        writeln!(output, "{ready}").map_err(err)?;
        output.flush().map_err(err)?;
        for line in input.lines() {
            let line = line.map_err(err)?;
            if line.trim().is_empty() {
                continue;
            }
            if line.len() > 4 * 1024 * 1024 {
                return Err("bufio.Scanner: token too long".into());
            }
            let req: Value = match serde_json::from_str(&line) {
                Ok(r) => r,
                Err(e) => {
                    writeln!(output,"{}",json!({"kind":"error","stage":"query","error":e.to_string(),"message":e.to_string()})).map_err(err)?;
                    continue;
                }
            };
            let start = Instant::now();
            let result = self.query(&req);
            let ms = start.elapsed().as_millis();
            eprintln!("semantic search: answered query in {ms}ms");
            let id = req["id"].as_i64().unwrap_or(0);
            let response = match result {
                Ok(v) => {
                    json!({"elapsed_ms":ms,"id":id,"kind":"result","result":v,"stage":"query"})
                }
                Err(e) => {
                    json!({"elapsed_ms":ms,"error":e,"id":id,"kind":"error","message":e,"result":null,"stage":"query"})
                }
            };
            writeln!(output, "{}", super::delta::wire(&response)).map_err(err)?;
            output.flush().map_err(err)?;
        }
        Ok(())
    }
}
fn duration(value: &str) -> Option<Duration> {
    for (suffix, scale) in [("ms", 0.001), ("s", 1.), ("m", 60.), ("h", 3600.)] {
        if let Some(n) = value.strip_suffix(suffix) {
            let d = Duration::try_from_secs_f64(n.parse::<f64>().ok()? * scale).ok()?;
            return (!d.is_zero()).then_some(d);
        }
    }
    None
}
struct Socket<'a>(&'a Path, u64);
impl Drop for Socket<'_> {
    fn drop(&mut self) {
        if fs::symlink_metadata(self.0).is_ok_and(|m| m.ino() == self.1) {
            let _ = fs::remove_file(self.0);
        }
    }
}
pub fn serve(dir: &Directories, db: &str, args: &mut Vec<String>) -> Result<()> {
    let path = super::option(args, "--listen")?.unwrap_or_default();
    if path.is_empty() {
        return Session::native(dir, db, true)?.serve(io::stdin().lock(), io::stdout().lock());
    }
    let idle = super::option(args, "--idle")?
        .or_else(|| env::var("ROCA_VECTOR_RESIDENT_IDLE").ok())
        .and_then(|s| duration(&s))
        .unwrap_or(Duration::from_secs(300));
    let path = Path::new(&path);
    if UnixStream::connect(path).is_ok() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(err)?;
    }
    if wire::private(path, true) {
        fs::remove_file(path).map_err(err)?
    }
    let listener = UnixListener::bind(path).map_err(err)?;
    let _socket = Socket(path, fs::symlink_metadata(path).map_err(err)?.ino());
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(err)?;
    listener.set_nonblocking(true).map_err(err)?;
    let session = Session::native(dir, db, true)?;
    let activity = Mutex::new((0usize, Instant::now()));
    thread::scope(|scope| {
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    // Darwin can inherit O_NONBLOCK from the listener. A
                    // connection must wait for the next request between turns.
                    stream.set_nonblocking(false).map_err(err)?;
                    activity.lock().unwrap().0 += 1;
                    let (session, activity) = (&session, &activity);
                    scope.spawn(move || {
                        if let Ok(reader) = stream.try_clone() {
                            let _ = session.serve(io::BufReader::new(reader), stream);
                        }
                        let mut a = activity.lock().unwrap();
                        a.0 -= 1;
                        a.1 = Instant::now();
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    let (active, last) = *activity.lock().unwrap();
                    if active == 0 && last.elapsed() >= idle {
                        break Ok(());
                    }
                    thread::sleep(Duration::from_millis(10))
                }
                Err(e) => break Err(err(e)),
            }
        }
    })
}

pub(super) fn query(
    dir: &Directories,
    db: &str,
    req: &Value,
    json: bool,
    allow_resident: bool,
) -> Result<()> {
    let _guard = if super::read_only() {
        None
    } else {
        fs::create_dir_all(&dir.state).map_err(err)?;
        let guard = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(roca::NOFOLLOW)
            .open(dir.state.join(".relocation.lock"))
            .map_err(err)?;
        guard.lock_shared().map_err(err)?;
        Some(guard)
    };
    let registry = dir.root.join("vector-registry.json");
    if !registry.exists() {
        if !s(&req["databases"]).trim().is_empty() {
            return Err("--databases needs federated sidecars; run `roca vector install`".into());
        }
        return Err(NOT_INSTALLED.into());
    }
    status::registry(&registry)?;
    let instant = Instant::now();
    let endpoint = wire::Endpoint {
        db: Path::new(db),
        data: Path::new(db).parent().unwrap_or(Path::new(".")),
        plugins: &dir.root,
        state: dir.state.clone(),
    };
    let binary = env::var_os("ROCA_VECTOR_RESIDENT_BINARY")
        .filter(|v| !v.is_empty())
        .or_else(|| {
            env::current_exe()
                .ok()
                .filter(|p| p.file_name().is_some_and(|v| v == roca::VECTOR_PROGRAM))
                .map(|p| p.into_os_string())
        });
    let result = if allow_resident
        && let Ok(mut client) = wire::Client::current(&endpoint, binary.as_deref().map(Path::new))
    {
        client.raw(req)?
    } else {
        Session::native(dir, db, false)?.query(req)?
    };
    if let Some(doc) = wire::render(req, &result, json, instant.elapsed().as_millis()) {
        println!(
            "{}",
            format!("{doc:#}")
                .replace('&', r"\u0026")
                .replace('<', r"\u003c")
                .replace('>', r"\u003e")
        );
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../../tests/native/vector_resident.rs"]
mod probes;
