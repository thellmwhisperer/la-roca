use super::*;

pub(super) fn run() {
    serving();
    discovery();
    fusion();
    #[cfg(feature = "vector")]
    installer();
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
fn installer() {
    // The executable is real and downloads in process. Its HTTPS proxy is a
    // loopback listener that refuses the tunnel with HTTP 503, so no model is
    // obtained and the network is never reached. The request line it records
    // proves the worker itself asked for the model release.
    let fixture = || {
        let h = harbor();
        let dst = h.path("bin/roca-vector");
        let source = env!("CARGO_BIN_EXE_roca-vector");
        if fs::hard_link(source, &dst).is_err() {
            fs::copy(source, &dst).unwrap();
        }
        enable(&h);
        h
    };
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
