use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    process::Child,
    thread,
    time::{Duration, Instant},
};

// A socket path must stay short in any checkout. The resident writes its log
// beside this directory, so it gets one of its own and is removed with the home.
pub(super) fn socket(h: &Home) -> PathBuf {
    socket_dir::path(&h.0, "resident/r")
}
fn read(stream: &mut BufReader<UnixStream>) -> Value {
    let mut line = String::new();
    stream.read_line(&mut line).unwrap();
    parse(&line)
}

// Simulate only the peer on the private socket. Selection, validation, request
// encoding, output and audit all run inside a real CLI subprocess.
fn stub(h: &Home, args: &[&str], answer: Value) -> (Output, Vec<Value>) {
    let socket = socket(h);
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let (send, done) = std::sync::mpsc::channel::<()>();
    let worker = thread::spawn(move || {
        let mut requests = vec![];
        loop {
            let stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if done.recv_timeout(Duration::from_millis(3))
                        != Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    {
                        break;
                    }
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut conn = BufReader::new(stream);
            let first = read(&mut conn);
            assert_eq!(first["op"], "connect");
            writeln!(conn.get_mut(), "{}", json!({"result":{}})).unwrap();
            let req = read(&mut conn);
            let value = if req["op"] == "status" {
                json!({"pid":123})
            } else {
                answer.clone()
            };
            requests.push(req);
            writeln!(conn.get_mut(), "{}", json!({"result":value})).unwrap();
        }
        requests
    });
    let out = h
        .cmd(args)
        .env("ROCA_RESIDENT_SOCKET", &socket)
        .output()
        .unwrap();
    drop(send);
    (out, worker.join().unwrap())
}

pub(super) struct Process(pub(super) Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub(super) fn start(h: &Home) -> (Process, UnixStream) {
    start_with(h, &["mcp", "serve", "--resident"])
}
fn start_with(h: &Home, args: &[&str]) -> (Process, UnixStream) {
    let mut server = Process(
        h.cmd(args)
            .env("ROCA_RESIDENT_SOCKET", socket(h))
            .spawn()
            .unwrap(),
    );
    let start = Instant::now();
    let socket = socket(h);
    let stream = loop {
        if let Ok(s) = UnixStream::connect(&socket) {
            break s;
        }
        assert!(
            server.0.try_wait().unwrap().is_none(),
            "server exited before accepting a connection"
        );
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "no resident socket"
        );
        thread::sleep(Duration::from_millis(10));
    };
    (server, stream)
}
#[test]
fn TestResidentStartsAfterCutoverRollback() {
    let h = Home::legacy("resident rollback marker");
    h.ok(&["migrate"]);
    h.file(CONFIG, "[layout]\nserving=\"cutover\"\n");
    h.sql(OPS, "DROP VIEW memory_compatibility");
    let (mut server, stream) = start(&h);
    let socket = socket(&h);
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut conn = BufReader::new(stream);
    writeln!(
        conn.get_mut(),
        "{}",
        json!({"op":"connect","db_path":h.path(CORE),"read_only":false})
    )
    .unwrap();
    let ready = read(&mut conn);
    assert!(ready["error"].is_null(), "{ready}");
    writeln!(conn.get_mut(), "{}", json!({"op":"status"})).unwrap();
    let reply = read(&mut conn);
    assert_eq!(reply["result"]["serving"], "legacy-serving", "{reply}");
    assert_eq!(
        h.read(CONFIG).parse::<toml::Table>().unwrap()["layout"]["serving"].as_str(),
        Some("legacy-serving")
    );
    drop(conn);
    fs::remove_file(socket).unwrap();
    let stop = Instant::now();
    loop {
        if let Some(exit) = server.0.try_wait().unwrap() {
            assert!(exit.success());
            break;
        }
        assert!(
            stop.elapsed() < Duration::from_secs(5),
            "resident did not exit on socket removal"
        );
        thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn TestResidentCLIExecPreservesIntegersBudgetsAndAuditDestination() {
    let h = Home::new();
    let selected = h.path("alternative/selected.db");
    let text = "x".repeat(1500);
    let (out, requests) = stub(
        &h,
        &[
            "--db-path",
            selected.to_str().unwrap(),
            "exec",
            "SELECT 9007199254740993 AS id",
            "--max-chars",
            "2000",
        ],
        json!({"columns":["id","text"],"rows":[{"id":9007199254740993_i64,"text":text}],"row_count":1}),
    );
    has(&success(&out), &["\"9007199254740993\"", &text]);
    assert_eq!(requests[0]["args"]["MaxChars"], 2000);
    let path = fs::read_dir(h.path("alternative/logs"))
        .unwrap()
        .flatten()
        .map(|f| f.path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("executions-")
        })
        .unwrap();
    let record = parse(&fs::read_to_string(path).unwrap());
    assert_eq!(record["database_path"], json!(selected));
    assert_eq!(record["command"], "exec");
}
#[test]
fn TestResidentCLIQueryRetainsBudget() {
    let h = Home::new();
    let text = "long snippet ".repeat(100);
    let (out, requests) = stub(
        &h,
        &["query", "snippet", "--max-chars", "2000"],
        json!({"question":"snippet","hits":[{"snippet":text}],"row_count":1}),
    );
    has(&success(&out), &[text.trim()]);
    assert_eq!(requests[0]["args"]["MaxChars"], 2000);
}
#[test]
fn TestResidentCLIStoreMetadataPreservesNumbers() {
    let h = Home::new();
    let (out, requests) = stub(
        &h,
        &[
            "store",
            "--layer",
            "discovery",
            "--content",
            "number",
            "--metadata",
            r#"{"id":9007199254740993}"#,
        ],
        json!({"id":1}),
    );
    success(&out);
    assert_eq!(requests[0]["op"], "store");
    assert_eq!(requests[0]["args"]["metadata"]["id"], 9007199254740993_i64);
}
#[test]
fn TestResidentCLIHandoffUsesExistingValidationAndLimits() {
    let h = Home::new();
    for (flags, op, reply, key) in [
        (
            vec!["--project", "a"],
            "handoff_latest",
            json!({"project":"a","handoffs":[{"id":1},{"id":2}]}),
            "handoffs",
        ),
        (
            vec!["--all-projects"],
            "handoff_all",
            json!({"rows":[{"project":"a"},{"project":"b"}]}),
            "rows",
        ),
    ] {
        let mut args = vec!["handoff", "latest", "--limit", "1", "--json"];
        args.extend(flags);
        let (out, requests) = stub(&h, &args, reply.clone());
        let doc = parse(&success(&out));
        assert_eq!(requests[0]["op"], op);
        assert_eq!(doc[key], json!([reply[key][0]]));
    }
    for flags in [
        vec!["--project", "a", "--all-projects"],
        vec!["--limit", "-1"],
        vec!["--head-chars", "5"],
    ] {
        let mut args = vec!["handoff", "latest"];
        args.extend(flags);
        let (out, requests) = stub(&h, &args, json!({}));
        failure(&out);
        assert!(requests.is_empty());
    }
}
#[test]
fn TestResidentCLIDoctorReportAndEnrichment() {
    let h = Home::ready();
    let db = h.path(CORE);
    let db = db.to_str().unwrap();
    let now = chrono::Utc::now();
    let log = format!(".roca/logs/executions-{}.jsonl", now.date_naive());
    let row = json!({"timestamp":now.to_rfc3339(),"source":"cli","ok":false,"error":"synthetic query failure","command":"query"});
    let before = format!("{row}\n");
    h.file(&log, &before);
    let (out, _) = stub(
        &h,
        &["doctor", "--report=true", "--db-path", db, "--json"],
        json!({}),
    );
    let report = success(&out);
    assert!(!parse(&report)["kind"].is_null());
    lacks(&report, &[db]);
    assert_eq!(h.read(&log), before);
    let (out, _) = stub(&h, &["doctor", "--db-path", db, "--json"], json!({}));
    let result = parse(&success(&out));
    assert_eq!(result["query_failures"]["count"], 1);
    assert_eq!(result["resident"]["pid"], 123);
    assert_eq!(h.logs("executions").len(), 2);
}

// One `roca query` answered by the resident: a query answered locally would
// keep its --json flag in the audit record.
fn query_through(h: &Home, word: &str) -> Vec<String> {
    let out = h
        .cmd(&["query", word, "--json"])
        .env("ROCA_RESIDENT_SOCKET", socket(h))
        .output()
        .unwrap();
    let answer = parse(&success(&out));
    let logs = h.logs("executions");
    let record = logs.iter().rfind(|r| r["command"] == "query").unwrap();
    assert_eq!(record["flags"], json!({}), "not answered by the resident");
    let hits = answer["hits"].as_array().unwrap();
    hits.iter()
        .map(|hit| hit["snippet"].as_str().unwrap().to_owned())
        .collect()
}
fn store(h: &Home, content: &str) {
    h.ok(&["store", "--layer", "discovery", "--content", content]);
}
// Every file beside the databases, with its bytes.
fn database_files(h: &Home) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = vec![];
    for database in [CORE, OPS, CORPUS] {
        for entry in fs::read_dir(h.path(database).parent().unwrap()).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                files.push((path.clone(), fs::read(path).unwrap()));
            }
        }
    }
    files.sort();
    files
}
#[test]
fn TestAReadOnlyResidentSearchesRowsCommittedAfterItsFirstQuery() {
    let h = Home::ready();
    store(&h, "quetzal first");
    let wal = h.path(&format!("{OPS}-wal"));
    assert!(!wal.exists(), "the first search must open without a log");
    let before = database_files(&h);
    let (_server, _probe) = start_with(&h, &["mcp", "serve", "--resident", "--read-only"]);
    assert_eq!(query_through(&h, "quetzal"), ["quetzal first"]);
    assert!(before == database_files(&h), "the first search wrote");

    store(&h, "quetzal second");
    let before = database_files(&h);
    let mut found = query_through(&h, "quetzal");
    found.sort();
    assert_eq!(found, ["quetzal first", "quetzal second"]);
    assert!(before == database_files(&h), "the second search wrote");
}
#[test]
fn TestAWritableResidentReusesItsSearchConnection() {
    let h = Home::ready();
    store(&h, "quetzal first");
    let (_server, _probe) = start(&h);
    let open = || {
        let mut conn = BufReader::new(UnixStream::connect(socket(&h)).unwrap());
        writeln!(conn.get_mut(), "{}", json!({"op":"status"})).unwrap();
        read(&mut conn)["result"]["open_connections"]
            .as_u64()
            .unwrap()
    };
    let idle = open();
    // The search connection and the one kept for the database with the hit.
    for _ in 0..2 {
        assert_eq!(query_through(&h, "quetzal"), ["quetzal first"]);
        assert_eq!(open(), idle + 2);
    }
}
