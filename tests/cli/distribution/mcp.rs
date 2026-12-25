//! Test both sides of the stdio bridge with a real foreground resident.
//! The test retains each child handle so a failure cannot leave a daemon.
use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    process::Stdio,
    thread,
    time::Duration,
};

fn exchange(h: &Home, requests: &[(&str, Value)]) -> BTreeMap<usize, Value> {
    let (server, probe) = resident::start(h);
    drop(probe);
    let mut child = h
        .cmd(&["mcp", "serve"])
        .env("ROCA_RESIDENT_SOCKET", socket_dir::path(&h.0, "r"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut writer = child.stdin.take().unwrap();
    writeln!(writer,"{}",json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"distribution-acceptance","version":"1"}}})).unwrap();
    writeln!(
        writer,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    )
    .unwrap();
    for (i, (tool, args)) in requests.iter().enumerate() {
        let request = if *tool == "tools/list" {
            json!({"jsonrpc":"2.0","id":i+2,"method":tool,"params":{}})
        } else {
            json!({"jsonrpc":"2.0","id":i+2,"method":"tools/call","params":{"name":tool,"arguments":args}})
        };
        writeln!(writer, "{request}").unwrap();
    }
    drop(writer);
    let out = child.wait_with_output().unwrap();
    drop(server);
    let mut replies = BTreeMap::new();
    for line in success(&out).lines() {
        let mut reply = parse(line);
        let id = reply["id"].as_u64().unwrap() as usize;
        assert!(
            reply["error"].is_null() && reply["result"]["isError"] != true,
            "{reply}"
        );
        assert!(reply["result"]["structuredContent"].is_null());
        assert!(replies.insert(id, reply["result"].take()).is_none());
    }
    assert_eq!(replies.len(), requests.len() + 1);
    assert_eq!(replies[&1]["serverInfo"]["name"], "roca");
    replies
}
fn render(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap()
}

pub(super) fn stdio() {
    let replies = exchange(
        &prepared(),
        &[
            ("tools/list", json!({})),
            ("roca_health", json!({"max_rows":2})),
        ],
    );
    let mut tools = vec![];
    for tool in replies[&2]["tools"].as_array().unwrap() {
        tools.push(tool["name"].as_str().unwrap());
        assert!(!tool["description"].as_str().unwrap().trim().is_empty());
        assert!(tool["inputSchema"].is_object() && tool["outputSchema"].is_null());
    }
    tools.sort_unstable();
    assert_eq!(
        tools,
        [
            "roca_exec",
            "roca_handoff_latest",
            "roca_health",
            "roca_pill_show",
            "roca_query",
            "roca_store"
        ]
    );
    has(render(&replies[&3]), &["health: pass"]);

    let h = prepared();
    let content = "distribution TOON parity sentinel";
    let budget = format!("budget-marker-{}", "abcdefghij".repeat(30));
    for value in [content, &budget] {
        h.ok(&[
            "store",
            "--layer",
            "discovery",
            "--content",
            value,
            "--origin",
            "agent",
        ]);
    }
    let sql =
        format!("SELECT id, content FROM plugin_roca_ops.memories WHERE content = '{content}'");
    let clipped =
        "SELECT content FROM plugin_roca_ops.memories WHERE content LIKE 'budget-marker-%'";
    let terminal = h.ok(&["exec", &sql]);
    let short = h.ok(&["exec", clipped, "--max-chars", "48"]);
    let rows = exchange(
        &h,
        &[
            ("roca_exec", json!({"sql":sql})),
            ("roca_exec", json!({"sql":clipped,"max_chars":48})),
        ],
    );
    for answer in [terminal.as_str(), render(&rows[&2])] {
        has(
            answer,
            &["rows[1]{id,content,database}", content, "plugin:roca-ops"],
        );
    }
    for answer in [short.as_str(), render(&rows[&3])] {
        let mut count = 0;
        for value in answer
            .lines()
            .map(str::trim)
            .filter(|s| s.starts_with("budget-marker-"))
        {
            let value = value
                .trim_end_matches(",core")
                .trim_end_matches(",\"plugin:roca-ops\"");
            assert!(value.chars().count() <= 48, "{answer}");
            count += 1;
        }
        assert!(count > 0, "{answer}");
    }
    store_and_query();
}

fn store_and_query() {
    let h = prepared();
    let content = "distribution beacon acceptance memory";
    // Preserve the original fixture's optional API. Keyword search need not
    // consult it, but the configured URL can only see these synthetic answers.
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    h.file(CONFIG,format!("[models]\norder = [\"ollama\"]\n\n[models.ollama]\nbase_url = \"http://{}\"\nmodel = \"qwen3.5:4b\"\n",server.local_addr().unwrap()));
    let (tx, closed) = std::sync::mpsc::channel::<()>();
    let worker = thread::spawn(move || {
        loop {
            if let Ok((mut stream, _)) = server.accept() {
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let data=if line.contains("/api/tags"){
                    json!({"models":[{"name":"qwen3.5:4b","model":"qwen3.5:4b"}]})
                }else{
                    assert!(line.contains("/api/chat"));
                    json!({"message":{"content":format!("SELECT 'memory' AS source, id, content AS text, created_at FROM memories WHERE content = '{content}' LIMIT 1")}})
                }.to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
                    data.len()
                )
                .unwrap();
            } else if closed.recv_timeout(Duration::from_millis(5))
                != Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            {
                break;
            }
        }
    });
    let replies = exchange(
        &h,
        &[
            (
                "roca_store",
                json!({"layer":"discovery","content":content,"origin":"agent"}),
            ),
            ("roca_query", json!({"query":"distribution beacon"})),
        ],
    );
    drop(tx);
    worker.join().unwrap();
    has(render(&replies[&3]), &[content]);
}
