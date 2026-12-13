#![allow(non_snake_case)]
#![cfg(unix)]
#[path = "port/lab.rs"]
mod lab;
#[path = "../src/vector_client.rs"]
#[allow(dead_code)]
mod wire;
use lab::Lab;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};
fn tool(d: &Lab) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_roca-vector"));
    c.env_clear()
        .current_dir(&**d)
        .env("HOME", &**d)
        .env("TMPDIR", &**d)
        .env("ROCA_VECTOR_OFFLINE", "1")
        .env("ROCA_VECTOR_RESIDENT_SOCKET", d.join("s"))
        .env("ROCA_VECTOR_ROCA_BINARY", env!("CARGO_BIN_EXE_roca"));
    c
}
fn failure(out: Output, expected: &str) {
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && err.contains(expected), "{err}")
}
fn client(frames: Vec<Value>, limit: u64) -> (wire::Client, thread::JoinHandle<()>) {
    let (a, mut b) = UnixStream::pair().unwrap();
    let task = thread::spawn(move || {
        for frame in frames {
            if frame.is_null() {
                let mut line = String::new();
                BufReader::new(&b).read_line(&mut line).unwrap();
                assert_eq!(serde_json::from_str::<Value>(&line).unwrap()["op"], "query");
            } else if writeln!(b, "{frame}").is_err() {
                break;
            }
        }
    });
    (wire::Client::from_stream(a, limit).unwrap(), task)
}
fn ready() -> Value {
    json!({"stage":"prewarm","kind":"result"})
}
fn result(id: i64, body: Value) -> Value {
    json!({"stage":"query","kind":"result","id":id,"result":body})
}
fn ask(frames: Vec<Value>, limit: u64) -> Result<Value, String> {
    let (mut c, t) = client(frames, limit);
    let answer = c.raw(&json!({"query":"hello"}));
    drop(c);
    t.join().unwrap();
    answer
}
#[test]
fn TestQueryReadsAHitAndOffersToNarrow() {
    for (id, key, table, alias, cols, want) in [
        (
            "42",
            "id",
            "exchanges",
            "plugin_roca_corpus",
            ["human_text", "agent_text"],
            "SELECT human_text, agent_text FROM plugin_roca_corpus.exchanges WHERE id = '42'",
        ),
        (
            "a'b",
            "record_key",
            "records",
            "plugin_fixture_records",
            ["body", "title"],
            "SELECT body, title FROM plugin_fixture_records.records WHERE record_key = 'a''b'",
        ),
    ] {
        let help = wire::query_help(&[
            json!({"id":id,"alias":alias,"table":table,"id_column":key,"text_columns":cols}),
        ])
        .join("\n");
        assert!(
            help.contains(want)
                && help.contains("--max-chars 2000")
                && help.contains("--databases <one>")
        )
    }
}

#[test]
fn TestClientAcceptsAResponseLargerThanTheOldEightMegabyteCap() {
    let data = json!("x".repeat((8 << 20) + 1));
    assert_eq!(
        ask(
            vec![ready(), Value::Null, result(1, data.clone())],
            wire::RESPONSE_LIMIT
        )
        .unwrap(),
        data
    );
}

#[test]
fn TestClientDegradesWhenALineExceedsTheBudget() {
    assert!(
        ask(
            vec![ready(), Value::Null, result(1, json!("x".repeat(1000)))],
            200
        )
        .unwrap_err()
        .contains("too large")
    );
}

#[test]
fn TestClientRoutesByIDAndStreamsProductStatus() {
    let progress = json!({"kind":"progress","message":"starting"});
    assert_eq!(
        ask(
            vec![
                progress,
                ready(),
                Value::Null,
                result(7, json!("stale")),
                result(1, json!("current"))
            ],
            4096
        )
        .unwrap(),
        "current"
    );
}

#[test]
fn TestClientCleanEOFBeforeReadyWakesWaiters() {
    assert!(ask(vec![], 4096).unwrap_err().contains("EOF"));
}

#[test]
fn TestClientReplyBeforeEOF() {
    assert_eq!(
        ask(
            vec![ready(), Value::Null, result(1, json!([1, 2, 3]))],
            4096
        )
        .unwrap(),
        json!([1, 2, 3])
    );
}

fn endpoint(d: &Lab) -> wire::Endpoint<'_> {
    wire::Endpoint {
        db: d,
        data: d.strip_prefix(env!("CARGO_MANIFEST_DIR")).unwrap(),
        plugins: d,
        state: d.join("state"),
    }
}
#[test]
fn TestQueryOnceUnavailableWithoutBinaryOrListener() {
    let d = Lab::new();
    assert!(
        wire::connect(&endpoint(&d), None, false)
            .unwrap_err()
            .contains("not listening")
    );
}

#[test]
fn TestClientRequiresAdvertisedQueryOptions() {
    for opt in ["min_score", "expand_templates"] {
        let (mut c, t) = client(vec![ready()], 200);
        let v = if opt == "min_score" {
            json!(0.8)
        } else {
            json!(true)
        };
        assert!(
            c.raw(&json!({"query":"hello",opt:v}))
                .unwrap_err()
                .contains("does not support")
        );
        t.join().unwrap()
    }
}

#[test]
fn TestQueryOnceSkipsLegacyResident() {
    let d = Lab::new();
    let p = endpoint(&d);
    let path = wire::sockets(&p).0;
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::set_permissions(path.parent().unwrap(), fs::Permissions::from_mode(0o700)).unwrap();
    let sock = UnixListener::bind(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let t = thread::spawn(move || {
        let (mut c, _) = sock.accept().unwrap();
        writeln!(c, "{}", ready()).unwrap();
    });
    assert!(
        wire::Client::current(&p, None)
            .err()
            .unwrap()
            .contains("not listening")
    );
    t.join().unwrap();
}

#[test]
fn TestSpawnEnvPreservesHostExecutable() {
    for existing in ["", "chosen"] {
        let mut cmd = Command::new("unused");
        cmd.env("ROCA_VECTOR_ROCA_BINARY", existing);
        wire::host_binary(&mut cmd, "fallback".as_ref(), existing);
        let (_, value) = cmd.get_envs().next().unwrap();
        assert_eq!(
            value.unwrap(),
            if existing.is_empty() {
                "fallback"
            } else {
                existing
            }
        )
    }
}

#[test]
fn TestQueryRejectsTemplatesWithoutExpansion() {
    failure(
        tool(&Lab::new())
            .args(["query", "test", "--template", "about %s"])
            .output()
            .unwrap(),
        "requires --expand-templates",
    );
}

#[test]
fn TestQueryRejectsInvalidTemplateWrappers() {
    for t in ["", "without wrapper"] {
        failure(
            tool(&Lab::new())
                .args(["query", "test", "--expand-templates", "--template", t])
                .output()
                .unwrap(),
            "containing %s",
        )
    }
}

#[test]
fn TestDeltaFlagAndReadOnlyBoundaryAreExplicit() {
    let d = Lab::new();
    failure(tool(&d).arg("ingest").output().unwrap(), "pass --delta");
    for args in [vec!["ingest", "--delta"], vec!["install"], vec!["compact"]] {
        failure(
            tool(&d)
                .env("ROCA_READ_ONLY", "1")
                .args(args)
                .output()
                .unwrap(),
            "disabled",
        )
    }
    assert!(!d.join(".roca").exists());
}

#[test]
fn TestReadOnlyEmbedderDoesNotCreateLogsOrDownloadState() {
    let d = Lab::new();
    let out = tool(&d)
        .env("ROCA_READ_ONLY", "1")
        .args(["query", "hi"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert_eq!(fs::read_dir(&*d).unwrap().count(), 0);
}

#[test]
fn TestQueryWithoutRegistryUsesStandaloneFallback() {
    let d = Lab::new();
    failure(
        tool(&d)
            .env("ROCA_READ_ONLY", "1")
            .args(["query", "hi", "--databases", "corpus"])
            .output()
            .unwrap(),
        "needs federated sidecars",
    );
    assert!(!d.join("s").exists());
}

#[test]
fn TestQueryHelpUsesSharedHints() {
    let out = tool(&Lab::new())
        .args(["query", "--help"])
        .output()
        .unwrap();
    let page = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success() && page.contains("--databases") && page.contains("--min-score"));
}

#[test]
fn TestStatusCommandReturnsInspectErrorWithoutPrintingRows() {
    let d = Lab::new();
    d.put(".roca/plugins/vector-registry.json", "{invalid");
    let out = tool(&d).arg("status").output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty());
}

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn launch(d: &Lab) -> Server {
    Server(
        tool(d)
            .args(["_resident", "--listen", "s", "--idle", "450ms"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    )
}
fn open(d: &Lab) -> BufReader<UnixStream> {
    let start = Instant::now();
    let sock = loop {
        if let Ok(c) = UnixStream::connect(d.join("s")) {
            break c;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(10))
    };
    sock.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    let mut r = BufReader::new(sock);
    for kind in ["progress", "result"] {
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap()["kind"], kind);
    }
    r
}
fn finished(s: &mut Server) {
    let now = Instant::now();
    loop {
        if let Some(exit) = s.0.try_wait().unwrap() {
            assert!(exit.success());
            break;
        }
        assert!(now.elapsed() < Duration::from_secs(6));
        thread::sleep(Duration::from_millis(20));
    }
}
#[test]
fn TestListenResidentSocketLeavesALiveResidentAlone() {
    let d = Lab::new();
    let mut first = launch(&d);
    let _client = open(&d);
    finished(&mut launch(&d));
    assert!(first.0.try_wait().unwrap().is_none());
    let _other = open(&d);
}

#[test]
fn TestListenResidentSocketReplacesAStaleSocket() {
    let d = Lab::new();
    let path = d.join("s");
    drop(UnixListener::bind(&path).unwrap());
    // Other tests may be forking between bind and close. Wait for the
    // socket to become stale before starting the replacement.
    let started = Instant::now();
    while UnixStream::connect(&path).is_ok() {
        assert!(started.elapsed() < Duration::from_secs(3));
        thread::sleep(Duration::from_millis(10));
    }
    fs::set_permissions(d.join("s"), fs::Permissions::from_mode(0o600)).unwrap();
    let _server = launch(&d);
    let _reader = open(&d);
}

#[test]
fn TestListeningResidentExitsAfterIdleWithNoClients() {
    let d = Lab::new();
    let mut server = launch(&d);
    finished(&mut server);
    assert!(!d.join("s").exists());
}

#[test]
fn TestListeningResidentKeepsALiveClientPastIdle() {
    let d = Lab::new();
    let mut server = launch(&d);
    let reader = open(&d);
    thread::sleep(Duration::from_millis(650));
    assert!(server.0.try_wait().unwrap().is_none());
    drop(reader);
    finished(&mut server);
}

#[test]
fn TestListeningResidentAnswersTwoClients() {
    let d = Lab::new();
    let _server = launch(&d);
    let mut a = open(&d);
    let mut b = open(&d);
    for r in [&mut a, &mut b] {
        writeln!(r.get_mut(), "bad").unwrap();
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&line).unwrap()["kind"],
            "error"
        );
    }
}
