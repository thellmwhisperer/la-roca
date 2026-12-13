use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixListener},
    thread,
    time::{Duration, Instant},
};
fn prepare() -> Home {
    let h = Home::new();
    h.file(CONFIG, "[features]\nvector=true\n");
    h.script("bin/roca-vector",r#"#!/bin/sh
if [ "$3" = _resident ]; then
    printf '%s\n' "$0" "$2" "$ROCA_VECTOR_PLUGIN_ROOT" "$ROCA_VECTOR_STATE_DIR" "$ROCA_VECTOR_ROCA_BINARY" > "$HOME/options"
    exit 1
fi
echo delegated
"#);
    h
}
fn query(h: &Home) -> Command {
    let mut c = h.cmd(&["vector", "query", "harbor"]);
    c.env("ROCA_VECTOR_RESIDENT_SOCKET", "socket/r.sock")
        .env("ROCA_CONFIG", h.path(CONFIG))
        .env("PATH", h.path("bin"));
    c
}
#[test]
fn TestVectorQueryResidentOptions() {
    let h = prepare();
    for (arg, file) in [
        ("./roca.db", "roca.db"),
        ("nested/roca.db", "nested/roca.db"),
        (h.path(CORE).to_str().unwrap(), CORE),
    ] {
        h.file(".roca/plugins/vector-registry.json", "{}");
        let out = query(&h).args(["--db-path", arg]).output().unwrap();
        assert_eq!(success(&out), "delegated\n");
        let options = h.read("options");
        let lines = options.lines().collect::<Vec<_>>();
        for (got, want) in lines.iter().zip([
            "bin/roca-vector",
            file,
            ".roca/plugins",
            ".roca/plugins/roca-vector/state",
            "bin/roca",
        ]) {
            assert_eq!(Path::new(got), h.path(want));
        }
        assert_eq!(lines.len(), 5);
        assert!(
            h.path(file)
                .parent()
                .unwrap()
                .join("logs/vector-resident.log")
                .exists()
        );
        fs::remove_file(h.path("options")).unwrap();
    }
    h.file("alternate-plugins/vector-registry.json", "{}");
    let out = query(&h)
        .env("ROCA_VECTOR_PLUGIN_ROOT", "alternate-plugins")
        .env("ROCA_VECTOR_STATE_DIR", "alternate-state")
        .output()
        .unwrap();
    assert_eq!(success(&out), "delegated\n");
    let options = h.read("options");
    let paths = options.lines().map(Path::new).collect::<Vec<_>>();
    assert_eq!(paths[1], h.path(CORE));
    assert_eq!(paths[2], h.path("alternate-plugins"));
    assert_eq!(paths[3], h.path("alternate-state"));
}
#[test]
fn TestVectorQueryResidentDelegatesUnavailable() {
    for registry in [false, true] {
        let h = prepare();
        if registry {
            h.file("vector-registry.json", "{}");
        }
        let result = query(&h)
            .env("ROCA_VECTOR_PLUGIN_ROOT", &h.0)
            .env("ROCA_VECTOR_STATE_DIR", &h.0)
            .output()
            .unwrap();
        assert_eq!(success(&result), "delegated\n");
        assert_eq!(h.path("socket").exists(), registry);
        assert_eq!(h.path("options").exists(), registry);
    }
}
fn response(result: Value, err: bool, json_mode: bool) -> Output {
    let h = prepare();
    h.file("vector-registry.json", "{}");
    let path = h.path("socket/r.sock");
    fs::set_permissions(h.mkdir("socket"), fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let worker = thread::spawn(move || {
        let start = Instant::now();
        let mut stream = loop {
            if let Ok((s, _)) = listener.accept() {
                break s;
            }
            assert!(start.elapsed() < Duration::from_secs(8));
            thread::sleep(Duration::from_millis(10));
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        writeln!(stream,"{}",json!({"kind":"result","stage":"prewarm","extra":{"query_options":["expand_templates","min_score"]}})).unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        let req = parse(&line);
        assert_eq!(req["query"], "harbor");
        assert_eq!(req["k"], 3);
        assert_ne!(req["expand_templates"], true);
        let mut reply = json!({"kind":"result","stage":"query","id":req["id"],"result":result});
        if err {
            reply["kind"] = json!("error");
            reply["error"] = json!("sidecar unreadable");
        }
        writeln!(stream, "{reply}").unwrap();
    });
    let mut c = query(&h);
    c.arg("3")
        .env("ROCA_VECTOR_PLUGIN_ROOT", &h.0)
        .env("ROCA_VECTOR_STATE_DIR", &h.0);
    if json_mode {
        c.args(["--json", "--expand-templates=false"]);
    }
    let out = c.output().unwrap();
    worker.join().unwrap();
    out
}
#[test]
fn TestVectorQueryResidentPreservesQueryOutcome() {
    let hit = json!({"rank":1,"score":0.9,"database":"corpus","table":"exchanges","id":"42","source":"plugin:roca-corpus","source_id":"42","text":"harbor lantern","alias":"plugin_roca_corpus","id_column":"id","text_columns":["human_text","agent_text"]});
    let empty = response(json!({"results":[],"vector_executed":true}), false, true);
    assert_eq!(parse(&success(&empty))["vector_executed"], true);
    let error = response(Value::Null, true, true);
    assert_eq!(error.status.code(), Some(1));
    has(&failure(&error), &["sidecar unreadable"]);
    let help = [
        "Run \x60roca exec \"SELECT human_text, agent_text FROM plugin_roca_corpus.exchanges WHERE id = '42'\" --max-chars 2000\x60 to read a hit in full",
        "Run the same query with \x60--databases <one>\x60 to narrow, or a larger k to widen",
    ];
    for mixed in [false, true] {
        let body = if mixed {
            json!({"mixed_models":true,"vector_executed":true,"results":[],"database_results":[{"database":"corpus","model":"fixture","results":[hit]}]})
        } else {
            json!({"results":[hit],"vector_executed":true})
        };
        let doc = parse(&success(&response(body.clone(), false, true)));
        assert_eq!(doc["help"], json!(help));
        let out = success(&response(body, false, false));
        has(
            &out,
            &[&format!(
                "help[2]:\n  - {}\n  - {}",
                json!(help[0]),
                json!(help[1])
            )],
        );
        if mixed {
            has(&out, &["database corpus"]);
        }
    }
}
