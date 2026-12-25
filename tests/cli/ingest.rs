use super::*;
fn sources() -> Home {
    let h = Home::new();
    h.file(CONFIG,format!("[defaults]\nclaude_projects_root = {:?}\ngrok_sessions_root = {:?}\nworkspace_roots = [{:?}]\n",h.path("sources/claude"),h.path("sources/grok"),h.path("workspace")));
    h.init();
    h
}
fn grok(h: &Home) {
    let sid = "55555555-5555-5555-5555-555555555555";
    let d = format!("sources/grok/%2Fsynthetic%2Flater/{sid}");
    h.file(&format!("{d}/summary.json"),json!({"info":{"id":sid,"cwd":"/synthetic/later"},"created_at":"2026-08-01T12:00:00Z","updated_at":"2026-08-01T12:00:02Z"}).to_string());
    let mut updates = String::new();
    for (kind, body, time) in [
        ("user_message_chunk", "later question", 1785585601),
        ("agent_message_chunk", "later answer", 1785585602),
    ] {
        updates+=&json!({"method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":kind,"content":{"type":"text","text":body}}},"timestamp":time}).to_string();
        updates.push('\n');
    }
    h.file(&format!("{d}/updates.jsonl"), updates);
}
#[test]
fn TestDirectIngestReportsAnIsolatedWriteFailureAndExitsNonZero() {
    let h = sources();
    let metadata = r#"{"type":"user","timestamp":"2026-08-01T10:00:00Z","cwd":"/synthetic/demo","message":{"content":"metadata question"}}
{"type":"assistant","timestamp":"2026-08-01T10:00:01Z","message":{"content":[{"type":"text","text":"metadata answer"}]}}
"#;
    let duplicate = r#"{"type":"user","timestamp":"2026-08-01T11:00:00Z","message":{"content":"write question"}}
{"type":"assistant","timestamp":"2026-08-01T11:00:01Z","message":{"content":[{"type":"text","text":"write answer"}]}}
"#;
    for (i, data) in [(1, metadata), (2, metadata), (3, duplicate), (4, duplicate)] {
        let id = "xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx".replace('x', &i.to_string());
        h.file(&format!("sources/claude/-synthetic-demo/{id}.jsonl"), data);
    }
    rusqlite::Connection::open(h.path(CORPUS))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_turn BEFORE INSERT ON exchanges
            WHEN new.session_id='44444444-4444-4444-4444-444444444444'
            BEGIN SELECT RAISE(ABORT,'synthetic write failure'); END",
        )
        .unwrap();
    grok(&h);
    let guard = "SELECT count(*) FROM sqlite_master WHERE type='index' AND name='idx_sessions_exact_payload'";
    assert_eq!(h.count(CORPUS, guard), 1);
    let output = h.run(&["ingest", "--db-path", h.path(CORE).to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let out = String::from_utf8(output.stdout).unwrap();
    has(&out, &["skipped: write failed · 1", "✓ grok", "1 error"]);
    assert_eq!(
        h.count(
            CORPUS,
            "SELECT COUNT(*) FROM sessions WHERE source_agent = 'claude'"
        ),
        3
    );
    assert_eq!(
        h.count(
            CORPUS,
            "SELECT COUNT(*) FROM sessions WHERE source_agent = 'grok'"
        ),
        1
    );
    assert_eq!(h.count(CORPUS, guard), 1);
    assert_eq!(h.count(CORPUS,"SELECT COUNT(*) FROM sessions WHERE session_id = '22222222-2222-2222-2222-222222222222' AND json_extract(metadata, '$.cwd') = '/synthetic/demo'"),1);
}
#[test]
fn TestDirectIngestKeepsAReadFailureNonFatal() {
    let h = sources();
    h.file("sources/claude/-synthetic-demo/66666666-6666-6666-6666-666666666666/subagents/foreign.jsonl","{\"event\":\"turn\",\"payload\":{\"role\":\"user\",\"text\":\"another shape\"}}\n");
    has(
        &h.ok(&["ingest", "--db-path", h.path(CORE).to_str().unwrap()]),
        &[
            "1 error",
            "skipped: read or parse failed · 1",
            "error: foreign.jsonl",
        ],
    );
    assert_eq!(
        h.count(
            CORPUS,
            "SELECT COUNT(*) FROM ingest_file_state WHERE last_error IS NOT NULL"
        ),
        1
    );
}
#[test]
fn TestIngestAcceptsAtMostOneExportDirectory() {
    let h = Home::ready();
    let dir = h.mkdir("export");
    h.file("export/conversations.json", "[]");
    let path = dir.to_str().unwrap();
    h.ok(&["ingest"]);
    h.ok(&["ingest", path]);
    has(
        &h.err(&["ingest", path, path]),
        &["accepts at most 1 arg(s), received 2"],
    );
}
#[test]
fn TestIngestRefusesAnUnavailableExportPathBeforeOpeningTheDatabase() {
    let h = Home::new();
    for path in [h.path("missing"), h.file("export.zip", "synthetic")] {
        let path = path.to_str().unwrap();
        has(
            &h.err(&["ingest", path]),
            &[path, "cannot read export directory"],
        );
        assert!(!h.path(CORE).exists());
    }
}
