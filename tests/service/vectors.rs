use super::*;

use std::os::unix::{fs::FileTypeExt, net::UnixListener};

#[path = "../../src/vector_listener.rs"]
mod listener;

fn enabled() -> Home {
    let h = Home::new();
    h.config("[features]\nvector=true\nroca_ops=true\nplugins=true\n");
    fs::set_permissions(&h.0, fs::Permissions::from_mode(0o700)).unwrap();
    h
}
fn shared() -> Home {
    let h = enabled();
    let binary = std::env::current_exe().unwrap();
    if fs::hard_link(&binary, h.path("bin/vector-fixture")).is_err() {
        fs::copy(binary, h.path("bin/vector-fixture")).unwrap();
    }
    h.script(
        "bin/roca-vector",
        r#"[ "$3" = "_resident" ]
[ "$4" = "--listen" ]
export ROCA_TEST_VECTOR_SOCKET="$5"
exec "$HOME/bin/vector-fixture" --exact mcp::vectors::TestThreeSessionsShareOneResident"#,
    );
    h
}
fn handshake() -> V {
    json!({"kind":"result","stage":"prewarm","extra":{"query_options":["expand_templates","min_score"]}})
}
fn respond(q: &V) -> V {
    json!({"id":q["id"],"stage":"query","kind":"result","result":{"prompt":q["query"],"count":q["k"],"pid":std::process::id()}})
}
// Exercise the actual socket lifecycle with a synthetic query handler. This
// mode is only entered by a private copy of the integration test executable.
fn vector_process(socket: PathBuf) {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert!(home.starts_with(Path::new(env!("CARGO_MANIFEST_DIR")).join(".scratch")));
    assert_eq!(socket, crate::socket_dir::path(&home, "v.sock"));
    let record = |file: &str| {
        writeln!(
            fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(home.join(file))
                .unwrap(),
            "{}",
            std::process::id()
        )
        .unwrap()
    };
    listener::listen(
        &socket,
        None,
        |p| {
            fs::symlink_metadata(p)
                .is_ok_and(|m| m.file_type().is_socket() && m.permissions().mode() & 0o077 == 0)
        },
        || {
            record("launched");
            Ok(())
        },
        |_, reader, mut writer| {
            if writeln!(writer, "{}", handshake()).is_err() {
                return false;
            }
            for line in reader.lines().map_while(Result::ok) {
                let q: V = serde_json::from_str(&line).unwrap();
                if writeln!(writer, "{}", respond(&q)).is_err() {
                    break;
                }
            }
            false
        },
    )
    .unwrap();
    record("exited")
}
fn listening(h: &Home) -> Server<'_> {
    server_with(h, &[("ROCA_VECTOR_RESIDENT_IDLE", "200ms")])
}
fn check_exit(h: &Home) {
    until("resident exited", || {
        fs::read_to_string(h.path("exited")).is_ok_and(|s| !s.is_empty())
    });
    let launched = fs::read_to_string(h.path("launched")).unwrap();
    assert_eq!(launched.lines().count(), 1);
    assert_eq!(fs::read_to_string(h.path("exited")).unwrap(), launched);
    assert!(!h.socket("v.sock").exists())
}
const QUERY: &str = "roca_vector_query";
fn lookup(c: &mut Session) -> i64 {
    let r = c.call(QUERY, json!({"query":"harbor lantern","k":3}));
    let v: V = serde_json::from_str(render(&r)).unwrap();
    assert_eq!(v["prompt"], "harbor lantern");
    assert_eq!(v["count"], 3);
    v["pid"].as_i64().unwrap()
}
#[test]
fn TestThreeSessionsShareOneResident() {
    if let Some(socket) = std::env::var_os("ROCA_TEST_VECTOR_SOCKET") {
        return vector_process(socket.into());
    }
    let h = shared();
    let s = listening(&h);
    let mut clients = thread::scope(|scope| {
        (0..3)
            .map(|_| scope.spawn(|| s.client()))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Vec<_>>()
    });
    let pids: Vec<_> = clients.iter_mut().map(lookup).collect();
    assert!(pids[0] > 0);
    assert_eq!(pids, vec![pids[0]; 3]);
    drop(clients);
    check_exit(&h)
}
fn bind(path: &Path) -> UnixListener {
    let l = UnixListener::bind(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    l
}
#[test]
fn TestStaleResidentSocketDoesNotWedgeSpawn() {
    let h = shared();
    drop(bind(&h.socket("v.sock")));
    let s = listening(&h);
    assert!(lookup(&mut s.client()) > 0);
    check_exit(&h)
}
#[test]
fn TestResidentCloseDoesNotKillSharedProcess() {
    let h = shared();
    let s = listening(&h);
    let mut a = s.client();
    let mut b = s.client();
    let pid = lookup(&mut a);
    drop(a);
    thread::sleep(Duration::from_millis(260));
    assert_eq!(lookup(&mut b), pid);
    drop(b);
    check_exit(&h)
}
#[test]
fn TestSharedResidentExitsAfterIdleOnceClientsLeave() {
    let h = shared();
    let s = listening(&h);
    let mut c = s.client();
    assert!(lookup(&mut c) > 0);
    thread::sleep(Duration::from_millis(250));
    assert!(!h.path("exited").exists());
    let start = Instant::now();
    drop(c);
    check_exit(&h);
    assert!(start.elapsed() >= Duration::from_millis(140))
}
#[test]
fn TestVectorQueryIsFirstInToolDiscovery() {
    let h = shared();
    let s = listening(&h);
    let mut c = s.client();
    assert_eq!(names(&c.list())[0], QUERY);
    drop(c);
    check_exit(&h)
}
#[test]
fn TestVectorQueryPreservesNegativeLimitAlias() {
    let h = shared();
    let s = listening(&h);
    let mut c = s.client();
    assert!(
        c.error(QUERY, json!({"query":"lantern","limit":-1}))
            .contains("k must be between 1 and 100")
    );
    assert!(lookup(&mut c) > 0);
    drop(c);
    check_exit(&h)
}
#[test]
fn TestResidentChildDiesWhenStdinCloses() {
    let h = Home::empty();
    h.script("bin/roca-vector",r#"trap 'echo gone > "$HOME/dead"' EXIT
echo '{"kind":"progress","stage":"prewarm","message":"semantic search: preparing"}'
echo '{"kind":"result","stage":"prewarm","message":"semantic search: ready","extra":{"prewarm_ms":12}}'
while IFS= read -r line; do :; done"#);
    let mut cmd = Command::new(h.path("bin/roca-vector"));
    let mut child = cmd
        .env_clear()
        .env("HOME", &h.0)
        .current_dir(&h.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().unwrap();
    has(
        &passed(out),
        &["semantic search: ready", "semantic search: preparing"],
    );
    assert_eq!(fs::read_to_string(h.path("dead")).unwrap(), "gone\n")
}
fn unavailable<'a>(h: &'a Home, path: &Path) -> Server<'a> {
    let binary = h.path("missing-vector");
    server_with(
        h,
        &[
            ("ROCA_VECTOR_RESIDENT_BINARY", binary.to_str().unwrap()),
            ("ROCA_VECTOR_RESIDENT_SOCKET", path.to_str().unwrap()),
        ],
    )
}
fn not_listed(s: &Server) {
    assert!(!names(&s.client().list()).contains(&QUERY))
}
#[test]
fn TestResidentRequiresVectorConsent() {
    for on in [false, true] {
        let h = if on { enabled() } else { Home::new() };
        let s = unavailable(&h, &h.socket("v.sock"));
        not_listed(&s);
        assert_eq!(
            s.stderr()
                .contains("semantic search will load when first used"),
            on
        )
    }
}
fn no_connection(h: &Home, path: &Path, listener: UnixListener) {
    let s = unavailable(h, path);
    not_listed(&s);
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    )
}
#[test]
fn TestResidentRejectsPublicSocketDirectory() {
    let h = enabled();
    let dir = h.socket("public");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    let path = dir.join("v");
    no_connection(&h, &path, bind(&path))
}
#[test]
fn TestResidentRejectsSymlinkedSocket() {
    let h = enabled();
    let listener = bind(&h.socket("v.sock"));
    let alias = h.socket("alias");
    std::os::unix::fs::symlink(h.socket("v.sock"), &alias).unwrap();
    no_connection(&h, &alias, listener)
}
#[test]
fn TestResidentRejectsLongSocketPath() {
    let h = enabled();
    let path = h.path(&"x".repeat(101));
    let s = unavailable(&h, &path);
    not_listed(&s);
    let v = s
        .raw()
        .exchange(json!({"op":"vector_query","args":{"Query":"test"}}));
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("socket path is too long")
    )
}
fn accept(l: &UnixListener) -> Session {
    accept_within(l, Duration::from_secs(15))
}
fn accept_within(l: &UnixListener, limit: Duration) -> Session {
    l.set_nonblocking(true).unwrap();
    let mut peer = None;
    until_within("connection to the test socket", limit, || {
        match l.accept() {
            Ok((stream, _)) => peer = Some(stream),
            Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock, "{e}"),
        }
        peer.is_some()
    });
    let stream = peer.unwrap();
    // Darwin can inherit O_NONBLOCK from the listener.
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    Session(BufReader::new(stream))
}
#[test]
#[should_panic(expected = "timed out: connection to the test socket")]
fn TestAcceptFailsWhenNobodyConnects() {
    let h = Home::empty();
    accept_within(&bind(&h.socket("v.sock")), Duration::from_millis(50));
}
#[test]
fn TestSocketsLiveInAPrivateDirectoryOutsideTheCheckout() {
    let h = shared();
    let s = listening(&h);
    let mut c = s.client();
    assert!(lookup(&mut c) > 0);
    let dir = h.socket("v.sock").parent().unwrap().to_owned();
    assert!(!dir.starts_with(env!("CARGO_MANIFEST_DIR")));
    assert_eq!(
        fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    // The resident's log lands beside its directory, so it has one of its own.
    for path in [h.socket("resident/r.sock"), h.socket("v.sock")] {
        assert!(path.as_os_str().len() < 100, "{path:?}");
        assert!(fs::metadata(&path).unwrap().file_type().is_socket());
        assert!(!h.path(path.file_name().unwrap().to_str().unwrap()).exists())
    }
    drop(c);
    check_exit(&h);
    drop(s);
    drop(h);
    assert!(!dir.exists())
}
#[test]
fn TestResidentCloseReturnsWithoutWaitingForPrewarm() {
    let h = enabled();
    let l = bind(&h.socket("v.sock"));
    let s = unavailable(&h, &h.socket("v.sock"));
    let mut c = s.client();
    assert!(names(&c.list()).contains(&QUERY));
    let mut wire = accept(&l);
    let start = Instant::now();
    drop(c);
    assert_eq!(wire.0.read_line(&mut String::new()).unwrap(), 0);
    assert!(start.elapsed() < Duration::from_secs(2))
}
#[test]
fn TestResidentDropsFailedVectorClient() {
    let h = enabled();
    let l = bind(&h.socket("v.sock"));
    let s = unavailable(&h, &h.socket("v.sock"));
    let query = json!({"op":"vector_query","args":{"Query":"test"}});
    for retry in [false, true] {
        let mut c = s.raw();
        c.send(&query);
        let mut wire = accept(&l);
        wire.send(&handshake());
        let q = wire.receive();
        assert_eq!(q["query"], "test");
        if retry {
            wire.send(&respond(&q))
        }
        drop(wire);
        let answer = c.receive();
        if retry {
            assert_eq!(answer["result"]["prompt"], "test")
        } else {
            assert!(answer["error"].is_string())
        }
    }
}

// A pipe client owns a real stdio process. The synthetic companion returns
// its PID with each answer so this assertion never scans unrelated processes.
pub(crate) struct StdioSession {
    child: Child,
    replies: std::sync::mpsc::Receiver<V>,
}
impl StdioSession {
    pub(crate) fn open(h: &Home) -> Self {
        let mut child = h
            .cmd(&["mcp", "serve"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pipe = child.stdout.take().unwrap();
        let (tx, replies) = std::sync::mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                if tx.send(serde_json::from_str(&line).unwrap()).is_err() {
                    break;
                }
            }
        });
        let mut s = Self { child, replies };
        s.send(&init("codex"));
        assert_eq!(s.reply()["result"]["serverInfo"]["name"], "roca");
        s.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        s
    }
    pub(crate) fn send(&mut self, v: &V) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{v}").unwrap()
    }
    pub(crate) fn reply(&self) -> V {
        self.reply_within(Duration::from_secs(15))
    }
    pub(crate) fn reply_within(&self, duration: Duration) -> V {
        self.replies.recv_timeout(duration).unwrap()
    }
    fn query(&mut self) -> i32 {
        self.send(&rpc(2, QUERY, json!({"query":"harbor lantern","k":3})));
        let v = self.reply();
        assert_eq!(v["id"], 2);
        let info: V = serde_json::from_str(render(&v["result"])).unwrap();
        assert_eq!(info["prompt"], "harbor lantern");
        assert_eq!(info["count"], 3);
        info["pid"].as_i64().unwrap() as i32
    }
    pub(crate) fn close(mut self) {
        drop(self.child.stdin.take());
        until("stdio exit", || {
            self.child
                .try_wait()
                .unwrap()
                .is_some_and(|status| status.success())
        })
    }
}
impl Drop for StdioSession {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}
#[test]
fn TestVectorResidentProcessCountEvidence() {
    let h = shared();
    let host = server_with(&h, &[("ROCA_VECTOR_RESIDENT_IDLE", "1s")]);
    let mut clients = (0..3).map(|_| StdioSession::open(&h)).collect::<Vec<_>>();
    let ids = clients
        .iter()
        .map(|s| s.child.id())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids.len(), 3);
    assert!(!ids.contains(&host.child.id()));
    let pid = clients[0].query();
    assert!(pid > 1 && !ids.contains(&(pid as u32)));
    for client in clients.iter_mut().skip(1) {
        assert_eq!(client.query(), pid)
    }
    clients.remove(0).close();
    assert_eq!(clients[0].query(), pid);
    assert_eq!(
        fs::read_to_string(h.path("launched")).unwrap().trim(),
        pid.to_string()
    );
    for client in clients {
        client.close()
    }
    check_exit(&h);
    // SAFETY: signal zero checks only the PID returned by this test's child.
    until("vector worker reaped",||unsafe{libc::kill(pid,0)!=0}&&std::io::Error::last_os_error().raw_os_error()==Some(libc::ESRCH))
}
