//! The stdio process owns no database. Each connection runs a session in
//! the resident, and only requests explicitly refused as unexecuted can retry.
use super::*;
use crate::{db, escape};
#[cfg(unix)]
use roca::platform::fs::PermissionsExt;
use roca::platform::{
    fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    net::{UnixListener, UnixStream},
    process::CommandExt,
};
use std::{
    env, fs,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

const RETIRED: &str = "resident retired; request not run";
const DISCONNECTED: &str = "resident disconnected; request outcome is unknown";
type Stream = BufReader<UnixStream>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub(super) fn socket(p: &Paths) -> PathBuf {
    let override_path = env::var("ROCA_RESIDENT_SOCKET").unwrap_or_default();
    if override_path.trim().is_empty() {
        p.data.join("resident/resident.sock")
    } else {
        PathBuf::from(override_path.trim())
    }
}

pub fn serve(c: &Invocation, p: &Paths, ro: bool) -> Result<()> {
    let path = socket(p);
    if c.has("resident") {
        run(p, ro, &path)
    } else {
        proxy(p, ro, &path)
    }
}

fn private_dir(path: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|e| format!("create resident directory: {e}"))
}

#[derive(PartialEq)]
struct Home {
    config: Option<Vec<u8>>,
    binary: Option<(u64, u64, u64, i64, i64)>,
}
impl Home {
    fn read(p: &Paths) -> Self {
        Self::snapshot(&p.config, env::current_exe().ok().as_deref())
    }
    fn snapshot(config: &Path, executable: Option<&Path>) -> Self {
        let config = fs::read(config).ok();
        let binary = executable
            .and_then(|path| fs::metadata(path).ok())
            .map(|m| (m.dev(), m.ino(), m.size(), m.mtime(), m.mtime_nsec()));
        Self { config, binary }
    }
}
pub(super) struct Resident {
    open_writers: usize,
    readers: std::sync::Mutex<std::collections::BTreeMap<PathBuf, rusqlite::Connection>>,
    p: Paths,
    ro: bool,
    home: Home,
    retired: AtomicBool,
    socket: PathBuf,
    inode: u64,
    clients: AtomicUsize,
    started: chrono::DateTime<Utc>,
}
pub fn resident_status(p: &Paths) -> Option<Value> {
    let mut c = dial(p, true, &socket(p)).ok()??;
    c.get_ref()
        .set_read_timeout(Some(Duration::from_secs(1)))
        .ok()?;
    send(&c, &json!({"op":"status"})).ok()?;
    read(&mut c).ok()?.get("result").cloned()
}

fn wal_sizes(root: &Path, dir: &Path, out: &mut std::collections::BTreeMap<String, u64>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let Ok(t) = entry.file_type() else { continue };
        if t.is_dir() {
            wal_sizes(root, &path, out)
        } else if t.is_file()
            && path.extension().is_some_and(|s| s == "db-wal")
            && let Ok(meta) = entry.metadata()
            && let Ok(relative) = path.strip_prefix(root)
        {
            out.insert(relative.display().to_string(), meta.len());
        }
    }
}

pub(super) fn call(p: &Paths, op: &str, args: &Value) -> Option<Result<Value>> {
    let mut conn = match dial(p, false, &socket(p)) {
        Ok(Some(c)) => c,
        Ok(None) => return None,
        Err(e) if e.contains("socket path is too long") => return None,
        Err(e) => return Some(Err(e)),
    };
    Some((|| {
        send(&conn, &json!({"op":op,"args":args}))?;
        let mut reply = read(&mut conn)?;
        if let Some(e) = reply["error"].as_str() {
            return Err(e.to_owned());
        }
        Ok(reply["result"].take())
    })())
}
impl Resident {
    pub(super) fn search(&self, c: &Invocation, ro: bool) -> Result<Value> {
        let mut readers = self.readers.lock().map_err(err)?;
        if !readers.contains_key(&self.p.db) {
            readers.insert(self.p.db.clone(), db::open_search(&self.p, ro)?);
        }
        let out = search::query_on(c, &self.p, &readers[&self.p.db], ro)?;
        // Keep the reader for each plugin supplying hits open for this
        // resident's lifetime, just as the individual plugin stores do.
        if !self.ro {
            for hit in out["hits"].as_array().into_iter().flatten() {
                let path = match string(&hit["database"]) {
                    "ops" => &self.p.ops,
                    "corpus" => &self.p.corpus,
                    _ => continue,
                };
                if !readers.contains_key(path) {
                    readers.insert(path.clone(), db::connect(path, true)?);
                }
            }
        }
        Ok(out)
    }
    fn status(&self) -> Value {
        let cfg = db::config_toml(&self.p).unwrap_or_default();
        let vector = cfg
            .get("features")
            .and_then(|f| f.get("vector"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let serving = cfg
            .get("layout")
            .and_then(|v| v.get("serving"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("legacy-serving");
        let mut wal = std::collections::BTreeMap::new();
        wal_sizes(&self.p.data, &self.p.data, &mut wal);
        json!({"pid":std::process::id(),"started_at":self.started.to_rfc3339_opts(chrono::SecondsFormat::AutoSi,true),"uptime_ms":(Utc::now()-self.started).num_milliseconds(),
          "attached_clients":self.clients.load(Ordering::Acquire),"open_connections":self.open_writers + self.readers.lock().map(|r| r.len()).unwrap_or(0),
          "wal_bytes":wal,"version":VERSION,"commit":crate::COMMIT,"config_path":self.p.config,"vector":vector,"roca_ops":db::ops_enabled(&self.p),"serving":serving})
    }
    fn admit(&self) -> bool {
        if self.retired.load(Ordering::Acquire) || STOP.load(Ordering::Acquire) {
            return false;
        }
        if self.home.binary.is_some() && Home::read(&self.p) == self.home {
            return true;
        }
        if !self.retired.swap(true, Ordering::AcqRel) {
            self.unlink();
        }
        false
    }
    fn unlink(&self) {
        if fs::symlink_metadata(&self.socket)
            .is_ok_and(|m| m.ino() == self.inode && roca::socket_file(&m))
        {
            let _ = fs::remove_file(&self.socket);
        }
    }

    fn handle(&self, mut conn: Stream) -> Result<()> {
        let mut session = Session {
            paths: &self.p,
            read_only: self.ro,
            agent: "unknown".into(),
            warned: false,
            vector: None,
            service: self,
        };
        let mut first = true;
        let mut handshake = true;
        let mut companions = None;
        loop {
            let mut line = String::new();
            if conn.read_line(&mut line).map_err(err)? == 0 {
                break;
            }
            if line.trim().is_empty() {
                continue;
            }
            let req: Value = serde_json::from_str(&line).map_err(err)?;
            if handshake && req["op"] == "connect" {
                handshake = false;
                let db = string(&req["db_path"]);
                let error = if !self.admit() {
                    Some(RETIRED)
                } else if !db.is_empty() && std::path::absolute(db).map_err(err)? != self.p.db {
                    Some("resident is serving a different database")
                } else {
                    None
                };
                if let Some(e) = error {
                    return send(&conn, &json!({"error":e}));
                }
                session.read_only |= req["read_only"] == true;
                send(&conn, &json!({"result":{}}))?;
                continue;
            }
            handshake = false;
            if first && req["op"].is_string() {
                let reply = match self.command(string(&req["op"]), &req["args"], session.read_only)
                {
                    Ok(v) => json!({"result":v}),
                    Err(e) => json!({"error":e}),
                };
                return send(&conn, &reply);
            }
            if first {
                session.vector = vector::Client::start(&self.p);
            }
            first = false;
            let reply = if !self.admit() {
                req.get("id").map(|id| protocol_error(id, -32000, RETIRED))
            } else {
                companions.get_or_insert_with(|| companion::Set::start(&self.p));
                session.respond(&req)
            };
            if let Some(response) = reply {
                send(&conn, &response)?;
            }
        }
        Ok(())
    }
    fn command(&self, op: &str, args: &Value, ro: bool) -> Result<Value> {
        // The local CLI uses exported field names in its transport. Metadata
        // keys are arbitrary client data and must keep their original spelling.
        let mut input = json!({});
        for (key, value) in args.as_object().into_iter().flat_map(|a| a.iter()) {
            let lower = key.to_ascii_lowercase();
            let key = match lower.as_str() {
                "maxchars" => "max_chars",
                "maxrows" => "max_rows",
                "requireboth" => "require_both",
                _ => &lower,
            };
            if value.is_null() || (key == "project" && value == "") {
                continue;
            }
            if key == "since"
                && value
                    .as_str()
                    .is_some_and(|s| s.starts_with("0001-01-01T00:00:00"))
            {
                continue;
            }
            input[key] = value.clone()
        }
        match op {
            "status" => Ok(self.status()),
            "exec" => sql::execute(
                &self.p,
                ro,
                string(&input["sql"]),
                number(&input["max_chars"]),
                if input["timeoutset"] == true {
                    input["timeout"].as_i64().unwrap_or(0) / 1_000_000
                } else {
                    -1
                },
            ),
            "query" => {
                if let Some(dbs) = input["databases"].as_array() {
                    input["databases"] = if dbs.is_empty() {
                        Value::Null
                    } else {
                        json!(dbs.iter().map(string).collect::<Vec<_>>().join(","))
                    };
                }
                if let Some(v) = input["overlay"].get("NoTemplates") {
                    input["no_templates"] = v.clone();
                }
                if let Some(v) = input["overlay"].get("Oversample") {
                    input["oversample"] = v.clone();
                }
                if let Some(date) = input["since"].as_str().and_then(|s| s.get(..10)) {
                    input["since"] = json!(date);
                }
                self.search(&search_request(&input), ro)
            }
            "health" => health::report(&self.p, ro, number(&input["max_rows"])),
            "store" if ro => Err("La Roca is in read-only mode: this operation writes".into()),
            "store" => memory::store_resident(&self.p, &input),
            "handoff_latest" | "handoff_all" | "pill_show" | "pill_list" => {
                memory::resident_context(&self.p, op, &input)
            }
            "vector_query" => vector::Client::once(&self.p, &input),
            _ => Err(format!("unknown resident operation {op:?}")),
        }
    }
}

static STOP: AtomicBool = AtomicBool::new(false);
#[cfg(unix)]
extern "C" fn stop_signal(_: libc::c_int) {
    STOP.store(true, Ordering::Release);
}
fn run(p: &Paths, ro: bool, path: &Path) -> Result<()> {
    let home = Home::read(p);
    let mut handles = vec![db::open(p, ro, false)?];
    if !ro {
        for file in [&p.ops, &p.corpus] {
            if file.is_file() {
                handles.push(db::connect(file, false)?);
            }
        }
    }
    // SAFETY: this process runs only the resident. The handler performs a
    // single lock-free atomic store. Return normally to flush the CLI audit.
    #[cfg(unix)]
    unsafe {
        libc::signal(
            libc::SIGTERM,
            stop_signal as *const () as libc::sighandler_t,
        );
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    private_dir(dir)?;
    if let Ok(meta) = fs::symlink_metadata(path) {
        if !roca::socket_file(&meta) || UnixStream::connect(path).is_ok() {
            return Err(format!(
                "replace resident socket: {} is in use",
                path.display()
            ));
        }
        fs::remove_file(path).map_err(|e| format!("replace resident socket: {e}"))?;
    }
    // Publish only after setting 0600. Binding in a private sibling directory
    // avoids a process-wide umask change and a window with extra permissions.
    let temp = dir.join(format!(".r{}", std::process::id()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&temp)
        .map_err(err)?;
    let staging = temp.join("s");
    let bind = (|| {
        let listener = UnixListener::bind(&staging)
            .map_err(|e| format!("listen for resident clients: {e}"))?;
        #[cfg(unix)]
        fs::set_permissions(&staging, fs::Permissions::from_mode(0o600)).map_err(err)?;
        listener.set_nonblocking(true).map_err(err)?;
        fs::rename(&staging, path).map_err(err)?;
        Ok::<_, String>(listener)
    })();
    let _ = fs::remove_file(&staging);
    let _ = fs::remove_dir(temp);
    let listener = bind?;
    let _ = crate::audit::prepare(p);
    let server = Arc::new(Resident {
        open_writers: handles.len(),
        readers: Default::default(),
        p: p.clone(),
        ro,
        home,
        retired: AtomicBool::new(false),
        clients: AtomicUsize::new(0),
        started: Utc::now(),
        socket: path.to_owned(),
        inode: fs::symlink_metadata(path).map_err(err)?.ino(),
    });
    let mut workers = Vec::new();
    let mut last_check = Instant::now();
    while !server.retired.load(Ordering::Acquire) {
        if STOP.load(Ordering::Acquire) {
            server.unlink();
            return Ok(());
        }
        // Losing the socket makes the resident unreachable. Drain existing
        // clients without ever deleting the socket of a replacement process.
        if last_check.elapsed() >= Duration::from_millis(250) {
            last_check = Instant::now();
            let gone = match fs::symlink_metadata(path) {
                Ok(meta) => meta.ino() != server.inode || !roca::socket_file(&meta),
                Err(e) => e.kind() == io::ErrorKind::NotFound,
            };
            if gone {
                server.retired.store(true, Ordering::Release);
                break;
            }
        }
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).map_err(err)?;
                let handler = server.clone();
                handler.clients.fetch_add(1, Ordering::AcqRel);
                workers.push(thread::spawn(move || {
                    let outcome = handler.handle(BufReader::new(stream));
                    handler.clients.fetch_sub(1, Ordering::AcqRel);
                    outcome
                }));
                workers.retain(|t| !t.is_finished());
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5))
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                server.unlink();
                return Err(e.to_string());
            }
        }
    }
    drop(listener);
    for t in workers {
        let _ = t.join();
    }
    Ok(())
}

fn send(stream: &Stream, v: &Value) -> Result<()> {
    write_frame(stream.get_ref(), v)
}
fn write_frame(mut writer: impl Write, v: &Value) -> Result<()> {
    // Go v1.96.4 decodes connect as JSON, then switches to a line reader
    // to consume the replayed initialize reply. A separate newline write
    // can satisfy that read early and leak the replay to the MCP client.
    let mut frame = escape(v.to_string());
    frame.push('\n');
    writer.write_all(frame.as_bytes()).map_err(err)
}
fn read(stream: &mut Stream) -> Result<Value> {
    let mut line = String::new();
    if stream.read_line(&mut line).map_err(err)? == 0 {
        return Err(DISCONNECTED.into());
    }
    serde_json::from_str(&line).map_err(err)
}
fn dial(p: &Paths, ro: bool, path: &Path) -> Result<Option<Stream>> {
    if path.as_os_str().len() >= 100 {
        return Err(format!(
            "resident socket path is too long: {}",
            path.display()
        ));
    }
    match fs::symlink_metadata(path) {
        Ok(m) if roca::socket_file(&m) && m.mode() & 0o077 == 0 => (),
        Ok(_) => return Err(format!("unsafe resident socket: {}", path.display())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    }
    let Ok(stream) = UnixStream::connect(path) else {
        return Ok(None);
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .map_err(err)?;
    let mut conn = BufReader::new(stream);
    send(
        &conn,
        &json!({"op":"connect","db_path":p.db,"read_only":ro}),
    )?;
    let response = read(&mut conn).map_err(|e| format!("identify resident: {e}"))?;
    match string(&response["error"]) {
        "" => {
            conn.get_ref().set_read_timeout(None).map_err(err)?;
            Ok(Some(conn))
        }
        RETIRED => Ok(None),
        e => Err(e.into()),
    }
}
fn start(p: &Paths, ro: bool, path: &Path) -> Result<Stream> {
    if let Some(c) = dial(p, ro, path)? {
        return Ok(c);
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    private_dir(dir)?;
    let mut lockname = path.as_os_str().to_owned();
    lockname.push(".lock");
    let lock = fs::OpenOptions::new()
        .mode(0o600)
        .append(true)
        .create(true)
        .open(lockname)
        .map_err(err)?;
    lock.lock().map_err(err)?;
    if let Some(c) = dial(p, ro, path)? {
        return Ok(c);
    }
    let logs = dir.join("../logs");
    private_dir(&logs)?;
    let log = fs::OpenOptions::new()
        .mode(0o600)
        .append(true)
        .create(true)
        .open(logs.join("resident.log"))
        .map_err(err)?;
    let mut cmd = Command::new(env::current_exe().map_err(err)?);
    cmd.arg("--db-path")
        .arg(&p.db)
        .args(["mcp", "serve", "--resident"]);
    if ro {
        cmd.arg("--read-only").env("ROCA_READ_ONLY", "1");
    }
    let mut child = cmd
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(err)?)
        .stderr(log)
        .spawn()
        .map_err(|e| format!("start resident: {e}"))?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if let Some(stream) = dial(p, ro, path)? {
            thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(stream);
        }
        if child.try_wait().map_err(err)?.is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(20))
    }
    Err("resident startup timed out; inspect resident.log: resident is not running".into())
}

fn proxy(p: &Paths, ro: bool, path: &Path) -> Result<()> {
    let mut stream = None;
    let mut initialize = None;
    let mut initialized = None;
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line.map_err(err)?;
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = serde_json::from_str(&line).map_err(err)?;
        if stream.as_ref().is_some_and(disconnected) {
            stream = None;
        }
        let mut retired = false;
        loop {
            if stream.is_none() {
                let mut conn = start(p, ro, path)?;
                if let Some(init) = &initialize {
                    send(&conn, init)?;
                    read(&mut conn)?;
                    if let Some(ready) = &initialized {
                        send(&conn, ready)?;
                    }
                }
                stream = Some(conn);
            }
            let conn = stream.as_mut().unwrap();
            send(conn, &req)?;
            let Some(id) = req.get("id") else { break };
            let response = match read(conn) {
                Ok(v) => v,
                Err(_) => {
                    stream = None;
                    protocol_error(id, -32000, DISCONNECTED)
                }
            };
            if response["error"]["message"] == RETIRED && !retired {
                retired = true;
                stream = None;
                continue;
            }
            writeln!(output, "{}", escape(response.to_string())).map_err(err)?;
            output.flush().map_err(err)?;
            break;
        }
        match string(&req["method"]) {
            "initialize" => initialize = Some(req),
            "notifications/initialized" => initialized = Some(req),
            _ => (),
        }
    }
    Ok(())
}

// Once a bundled installation is complete, future requests must reach the new
// binaries. Only signal a local peer identified by kernel credentials, never
// a PID from a file or a JSON response.
pub(crate) fn retire(p: &Paths) {
    let (vector, _) = vector::sockets(p);
    let mut current = vector.as_os_str().to_owned();
    current.push(".current");
    for path in [socket(p), vector, current.into()] {
        if !vector::private(&path, true)
            || !path.parent().is_some_and(|dir| vector::private(dir, false))
        {
            continue;
        }
        if let Ok(stream) = UnixStream::connect(path) {
            stop_peer(stream);
        }
    }
}

#[cfg(unix)]
fn stop_peer(mut stream: UnixStream) {
    use std::os::fd::AsRawFd;
    let mut pid: libc::pid_t = 0;
    #[cfg(target_os = "macos")]
    {
        let mut size = std::mem::size_of_val(&pid) as libc::socklen_t;
        // SAFETY: the stream remains open and both arguments point to writable
        // variables of the size requested by LOCAL_PEERPID.
        unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_LOCAL,
                libc::LOCAL_PEERPID,
                (&mut pid as *mut libc::pid_t).cast(),
                &mut size,
            );
        }
    }
    #[cfg(target_os = "linux")]
    {
        let mut peer = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut size = std::mem::size_of_val(&peer) as libc::socklen_t;
        // SAFETY: SO_PEERCRED writes a ucred to this live object.
        if unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut peer as *mut libc::ucred).cast(),
                &mut size,
            )
        } == 0
        {
            pid = peer.pid;
        }
    }
    if pid <= 1 || pid as u32 == std::process::id() {
        return;
    }
    // SAFETY: only one positive, kernel-supplied peer PID is addressed.
    if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = io::copy(&mut stream, &mut io::sink());
        // The listener may close a pending connection before its process
        // finishes writing the CLI audit. Give it time to complete that write.
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(500) {
            // SAFETY: signal zero checks liveness without sending a signal.
            if unsafe { libc::kill(pid, 0) } != 0 {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

#[cfg(windows)]
fn stop_peer(stream: UnixStream) {
    let _ = stream.shutdown(std::net::Shutdown::Both);
}
#[cfg(windows)]
fn disconnected(conn: &Stream) -> bool {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::*;
    let mut descriptor = WSAPOLLFD {
        fd: conn.get_ref().as_raw_socket() as usize,
        events: POLLRDNORM,
        revents: 0,
    };
    // SAFETY: poll exactly one borrowed socket and peek into one writable byte.
    unsafe { WSAPoll(&mut descriptor, 1, 0) > 0 && recv(descriptor.fd, &mut 0u8, 1, MSG_PEEK) == 0 }
}
#[cfg(unix)]
fn disconnected(conn: &Stream) -> bool {
    use std::os::fd::AsRawFd;
    let mut byte = 0u8;
    // SAFETY: MSG_PEEK only probes an idle, open socket; one writable byte
    // is provided. Never replay a request after sending it to a lost peer.
    unsafe {
        libc::recv(
            conn.get_ref().as_raw_fd(),
            (&mut byte as *mut u8).cast(),
            1,
            libc::MSG_DONTWAIT | libc::MSG_PEEK,
        ) == 0
    }
}

#[test]
fn go_reconnect_gets_the_delimiter_with_the_connect_reply() {
    #[derive(Default)]
    struct Writes(Vec<Vec<u8>>);
    impl Write for Writes {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.push(bytes.to_vec());
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut socket = Writes::default();
    write_frame(&mut socket, &json!({"result":{}})).unwrap();
    assert_eq!(socket.0, [b"{\"result\":{}}\n"]);
}

#[cfg(test)]
#[path = "../../tests/service/transport.rs"]
mod transport_tests;
