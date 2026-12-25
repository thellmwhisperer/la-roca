use super::*;

pub(super) fn run() {
    serving();
    discovery();
    fusion();
    #[cfg(feature = "vector")]
    installer();
}

#[cfg(feature = "vector")]
#[test]
fn TestDeltaConcurrentWriteWithoutWal() {
    written_during_delta(false, true);
}

#[cfg(feature = "vector")]
#[test]
fn TestDeltaConcurrentWriteWithLiveWal() {
    written_during_delta(true, true);
}

#[cfg(feature = "vector")]
#[test]
fn TestDeltaConcurrentWriteWithoutWalSupport() {
    written_during_delta(false, false);
}
pub(super) fn harbor() -> Home {
    let h = Home::empty();
    h.write(FIXTURE,r#"{"type":"user","timestamp":"2026-08-01T10:00:00Z","message":{"content":"where did we leave the harbor lantern"}}
{"type":"assistant","timestamp":"2026-08-01T10:00:02Z","message":{"content":[{"type":"text","text":"on the pier"}]}}
"#);
    h.init();
    h
}
pub(super) fn enable(h: &Home) {
    configure(h, "vector = false", "vector = true")
}
fn declarations(h: &Home) -> Option<Vec<String>> {
    let v: V =
        serde_json::from_slice(&fs::read(h.data("plugins/vector-registry.json")).unwrap()).unwrap();
    let db = v["databases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["plugin"] == "roca-ops")?;
    let mut names: Vec<_> = db["tables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    Some(names)
}
fn serving() {
    let status = ["vector", "status"];
    let fixture = || {
        let h = harbor();
        assert_eq!(declarations(&h).unwrap(), ["memories"]);
        h.script(
            ".local/bin/roca-vector",
            r#"echo called > "$HOME/launched"
case " $* " in *" status "*) echo 'stub roca-vector status' ;; *) exit 1 ;; esac"#,
        );
        h
    };
    let h = fixture();
    enable(&h);
    cutover(&h);
    has(&h.ok(&status), &["stub roca-vector status"]);
    assert_eq!(declarations(&h).unwrap(), ["core_memories", "memories"]);
    let h = fixture();
    enable(&h);
    configure(&h, "roca_ops = true", "roca_ops = false");
    h.ok(&status);
    assert_eq!(declarations(&h), None);
    let h = fixture();
    h.config("[features\nvector = \n");
    has(&h.bad(&status), &["refresh vector declarations"]);
    assert!(!h.path("launched").exists());
    let h = fixture();
    h.write(
        ".roca/plugins/roca-ops/roca-ops.db",
        "not a SQLite database",
    );
    for args in [&status[..], &["--read-only", "query", "harbor lantern"]] {
        has(&h.bad(args), &["inspect the DATA SPLIT writer fence"])
    }
    assert!(!h.path("launched").exists());
}
pub(super) fn stub(h: &Home, managed: bool) -> String {
    let row = h.json(&[
        "exec",
        "--timeout-ms",
        "5000",
        "SELECT id FROM plugin_roca_corpus.exchanges WHERE human_text LIKE '%harbor lantern%'",
    ]);
    let id = row["rows"][0]["id"].as_i64().unwrap().to_string();
    let reply = json!({"vector_executed":true,"results":[{"rank":1,"score":0.9,"database":"corpus","table":"exchanges","id":id,"text":"the fixture exchange"}]});
    h.script(
        if managed {
            ".local/bin/roca-vector"
        } else {
            "bin/roca-vector"
        },
        &format!(
            r#"[ -x "$ROCA_VECTOR_ROCA_BINARY" ]
case " $* " in *" query "*) printf '%s\n' '{reply}' ;; *) exit 1 ;; esac"#
        ),
    );
    id
}
fn discovery() {
    let h = harbor();
    enable(&h);
    let query = || h.json(&["query", "harbor lantern"]);
    let absent = query();
    assert_eq!(absent["engines"], json!(["fts"]));
    has(
        &absent["notices"].to_string(),
        &["vector plugin is not installed; continuing with FTS-only"],
    );
    stub(&h, true);
    let present = query();
    assert_eq!(present["engines"], json!(["fts", "vector"]));
    assert!(
        !present["notices"]
            .to_string()
            .contains("vector plugin is not installed")
    );
}
fn fusion() {
    for (flag, value, before, after) in [
        ("--since", "2026-10-15", "2026-10-01", "2026-10-20"),
        ("--project", "alpha", "beta", "alpha"),
    ] {
        let h = history("harbor lantern");
        enable(&h);
        let id = stub(&h, false);
        let mut args = vec!["query", "harbor lantern", "--databases", "corpus"];
        for _ in 0..2 {
            let v = h.json(&args);
            let hits: Vec<_> = v["hits"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["table"] == "exchanges" && r["id"] == id)
                .collect();
            assert_eq!(hits.len(), 1, "{v}");
            assert_eq!(hits[0]["database"], "corpus");
            assert_eq!(hits[0]["consensus"], true, "{v}");
            let legs = hits[0]["legs"].as_array().unwrap();
            assert!(
                legs.contains(&json!("fts")) && legs.contains(&json!("vector")),
                "{v}"
            );
            args.push("--require-both")
        }
        orchard(&h, flag == "--project");
        let all = h.json(&["query", "orchard"]);
        assert_eq!(all["row_count"], 3, "{all}");
        let keep = format!("orchard {after}");
        let exclude = format!("orchard {before}");
        has(&all.to_string(), &[&keep, &exclude]);
        let selected = h.json(&["query", "orchard", flag, value]);
        assert_eq!(selected["row_count"], 1, "{selected}");
        for text in [
            selected.to_string(),
            h.ok(&["query", "orchard", flag, after]),
        ] {
            has(&text, &[&keep]);
            for absent in [&exclude, "the fixture exchange"] {
                assert!(!text.contains(absent), "{text}")
            }
        }
        let mut none = vec!["query", "orchard", "--since", "2026-10-21"];
        if flag == "--project" {
            assert_eq!(
                h.json(&["query", "orchard", flag, "missing"])["row_count"],
                0
            );
            none.extend([flag, value])
        }
        assert_eq!(h.json(&none)["row_count"], 0);
    }
}
#[cfg(feature = "vector")]
fn companion(h: Home) -> Home {
    let dst = h.path("bin/roca-vector");
    let source = env!("CARGO_BIN_EXE_roca-vector");
    if fs::hard_link(source, &dst).is_err() {
        fs::copy(source, &dst).unwrap();
    }
    enable(&h);
    h
}
#[cfg(feature = "vector")]
fn installer() {
    // The executable is real and downloads in process. Its HTTPS proxy is a
    // loopback listener that refuses the tunnel with HTTP 503, so no model is
    // obtained and the network is never reached. The request line it records
    // proves the worker itself asked for the model release.
    let fixture = || companion(harbor());
    let h = fixture();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let proxy = format!("http://{addr}");
    let record = h.path("download");
    let server = std::thread::spawn(move || {
        use std::io::{BufRead, BufReader, Write};
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut line = String::new();
            if BufReader::new(&stream).read_line(&mut line).unwrap() == 0 {
                return;
            }
            let _ = fs::write(&record, line);
            let _ = stream.write_all(
                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    let run = |args: &[&str]| h.cmd(args).env("https_proxy", &proxy).output().unwrap();
    let state = h.data("plugins/roca-vector/state");
    assert!(!state.exists());
    let q = &["vector", "query", "what did we decide", "5"][..];
    for args in [q, q, &["vector", "install"]] {
        let o = run(args);
        let all = text(&o.stderr) + &passed(o);
        assert!(!all.contains("rerun the command"), "{all}");
    }
    assert!(state.is_dir());
    mcp::until(
        "model request through the proxy and worker shutdown",
        || h.path("download").exists() && !state.join(".worker").exists(),
    );
    assert_eq!(
        fs::read_to_string(h.path("download")).unwrap().trim(),
        "CONNECT github.com:443 HTTP/1.1"
    );
    drop(std::net::TcpStream::connect(addr).unwrap());
    server.join().unwrap();
    let h = fixture();
    Connection::open(h.data("plugins/roca-corpus/roca-corpus.vector.db")).unwrap().execute_batch(
        "CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT NOT NULL);
        INSERT INTO meta(key,value) VALUES('owner','roca-corpus/corpus'),('model','m'),('dimensions','eight')").unwrap();
    has(
        &h.bad(&["vector", "ingest", "--delta"]),
        &["is not a number"],
    );
}

#[cfg(feature = "vector")]
fn seed(h: &Home, side: &Connection, session: &str) {
    // The stored chunk already matches the session title, so the real
    // companion indexes the session without an embedding model.
    use sha2::{Digest, Sha256};
    let fingerprint = |fields: &[&str]| {
        let mut digest = Sha256::new();
        for field in fields {
            digest.update((field.len() as u64).to_be_bytes());
            digest.update(field);
        }
        format!("{:x}", digest.finalize())
    };
    let registry: V =
        serde_json::from_slice(&fs::read(h.data("plugins/vector-registry.json")).unwrap()).unwrap();
    let table = registry["databases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["plugin"] == "roca-corpus")
        .and_then(|d| {
            d["tables"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["name"] == "sessions")
        })
        .unwrap();
    assert!(table["chunking"].is_null(), "{table}");
    let mut policy = vec![
        "declared-surfaces-v2",
        "chunk-policy-v2",
        "sessions",
        "session_id",
        "per-column",
    ];
    policy.extend(
        table["text_columns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_str().unwrap()),
    );
    policy.extend(["tokens", "250", "100"]);
    let text = format!("[{session} · 2026-08] {session}");
    side.execute(
        "INSERT INTO chunks(source_kind,source_id,text_column,chunk_index,fingerprint,locator) VALUES('sessions','sessions/'||?1,'title',0,?2,'{}')",
        [session, &fingerprint(&[&fingerprint(&policy), "title", &text])],
    )
    .unwrap();
}
#[cfg(feature = "vector")]
fn written_during_delta(live: bool, wal_mode: bool) {
    use sha2::{Digest, Sha256};
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let h = companion(Home::new());
    if !wal_mode {
        h.corpus().execute_batch("PRAGMA journal_mode=DELETE").unwrap();
    }
    let corpus = "plugins/roca-corpus/roca-corpus.db";
    let wal = h.data(&format!("{corpus}-wal"));
    let delta = ["vector", "ingest", "--delta"];
    let insert = |db: &Connection, session: &str| {
        db.execute(
            "INSERT INTO sessions(session_id,title,started_at) VALUES(?1,?1,'2026-08-01T10:00:00Z')",
            [session],
        )
        .unwrap();
    };
    let side = Connection::open(h.data("plugins/roca-corpus/roca-corpus.vector.db")).unwrap();
    side.execute_batch("CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT NOT NULL)")
        .unwrap();
    let sources = || -> String {
        scalar(
            &side,
            "SELECT group_concat(raw_source_id) FROM (SELECT raw_source_id FROM sources ORDER BY 1)",
        )
    };
    let state = || {
        let v = h.json(&["vector", "status"]);
        let rows = v["databases"].as_array().unwrap();
        let row = rows.iter().find(|r| r["plugin"] == "roca-corpus").unwrap();
        eprintln!("vector status: {row}");
        row["state"].as_str().unwrap().to_owned()
    };
    h.ok(&delta);
    for session in ["alpha", "beta"] {
        insert(&h.corpus(), session);
        seed(&h, &side, session);
    }
    h.ok(&delta);
    assert_eq!(
        (sources().as_str(), state().as_str()),
        ("alpha,beta", "complete")
    );

    // One changed session makes the next delta start a corpus reader. The
    // gate stops that reader before it opens the corpus.
    seed(&h, &side, "written");
    let writer = h.corpus();
    writer
        .execute_batch(
            "UPDATE sessions SET started_at='2026-08-02T10:00:00Z' WHERE session_id='alpha'",
        )
        .unwrap();
    let writer = live.then_some(writer);
    assert_eq!(wal.exists(), live);
    eprintln!(
        "concurrent delta: WAL mode={wal_mode}; live WAL at start={live}; sources={}",
        sources()
    );
    let gate = h.path("gate");
    let name = std::ffi::CString::new(gate.to_str().unwrap()).unwrap();
    // SAFETY: name is a terminated path which outlives the call.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    h.script(
        "bin/gated",
        r#"read -r query
case "$query" in *plugin_roca_corpus*) read -r go < "$HOME/gate" ;; esac
{ printf '%s\n' "$query"; exec /bin/cat; } | "$HOME/bin/roca" "$@""#,
    );
    let mut child = h
        .cmd(&delta)
        .env("ROCA_VECTOR_ROCA_BINARY", h.path("bin/gated"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (mut open, mut held) = (None, false);
    mcp::until("corpus reader at the gate", || {
        open = fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&gate)
            .ok();
        open.is_some() || child.try_wait().unwrap().is_some()
    });
    if let Some(mut open) = open {
        match &writer {
            Some(db) => insert(db, "written"),
            None => insert(&h.corpus(), "written"),
        }
        held = wal.exists();
        eprintln!("inserted written during delta; WAL retained={held}");
        writeln!(open, "go").unwrap();
    }
    let output = child.wait_with_output().unwrap();
    eprintln!("delta stderr: {}", text(&output.stderr));
    if wal_mode {
        eprintln!("delta stdout: {}", passed(output));
    } else {
        let failure = failed(output);
        has(&failure, &["vector source changed during ingest"]);
        eprintln!("delta safely rejected concurrent write: {failure}");
    }
    eprintln!("sidecar sources after concurrent delta: {}", sources());
    // The delta holds the WAL, so its reader did not open an immutable file
    // even though the only writer had closed.
    assert_eq!(held, wal_mode);
    assert_eq!(
        (sources().as_str(), state().as_str()),
        ("alpha,beta", "outdated")
    );
    let before = Sha256::digest(fs::read(h.data(corpus)).unwrap());
    eprintln!("follow-up delta: {}", h.ok(&delta));
    let after = Sha256::digest(fs::read(h.data(corpus)).unwrap());
    assert_eq!(before, after, "delta changed the corpus file");
    eprintln!("corpus SHA256 unchanged across follow-up delta: {after:x}");
    eprintln!("sidecar sources after follow-up delta: {}", sources());
    assert_eq!(
        (sources().as_str(), state().as_str()),
        ("alpha,beta,written", "complete")
    );
    // The WAL left by the delta does not stop a later read-only command.
    drop(writer);
    let read = h.json(&[
        "exec",
        "SELECT count(*) AS n FROM plugin_roca_corpus.sessions",
    ]);
    assert_eq!(read["rows"][0]["n"], 3, "{read}");
    eprintln!("read-only exec after writer closes: {read}");
    if !live && wal_mode {
        h.config(&format!(
            "{}\n[ride.vector_delta]\ncommand = '\"{}\" vector ingest --delta'\ngate = 'after_ingest'\n",
            fs::read_to_string(h.data("config.toml")).unwrap(),
            h.exe().display()
        ));
        eprintln!("local nightly train: {}", h.ok(&["cron", "run", "nightly"]));
        let journey = h.json(&[
            "exec",
            "SELECT id, started_at, exit_code, substr(stderr,1,62) AS err FROM plugin_roca_cron.journeys WHERE ride='vector_delta' ORDER BY id DESC LIMIT 4",
        ]);
        assert_eq!(journey["rows"][0]["exit_code"], 0, "{journey}");
        eprintln!("local nightly journey: {journey}");
    }
}
