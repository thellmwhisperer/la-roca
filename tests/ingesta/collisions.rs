use super::lab::Home;
use serde_json::Value;
const FIRST: &str = ".claude/projects/demo/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee.jsonl";
const SECOND: &str = ".claude/projects/demo/99999999-8888-7777-6666-555555555555.jsonl";
const BODY: &str = r##"{"type":"user","timestamp":"2026-08-01T10:00:00Z","message":{"content":"question"}}
{"type":"assistant","timestamp":"2026-08-01T10:00:01Z","message":{"content":[{"type":"text","text":"answer"}]}}
"##;
fn ok(report: &Value, count: i64) {
    assert_eq!(report["files_read"], count);
    assert_eq!(report["errors"], 0);
    assert!(report["write_failed"].is_null() || report["write_failed"] == 0);
}
#[test]
fn TestIngestEmptyTranscriptsSameProject() {
    let h = Home::new();
    h.init();
    h.file(FIRST, "");
    h.file(SECOND, "");
    ok(&h.ingest(), 2);
}
#[test]
fn TestIngestHookOnlyTranscriptAfterEmptyTranscriptSameProject() {
    let h = Home::new();
    h.init();
    h.file(FIRST, "");
    ok(&h.ingest(), 1);
    h.file(SECOND,r#"{"type":"attachment","timestamp":"2026-08-01T10:00:00Z","cwd":"/w/demo","attachment":{"type":"hook_success","hookName":"SessionStart:startup"}}
{"type":"queue-operation","operation":"enqueue","timestamp":"2026-08-01T10:00:01Z"}
{"type":"user","timestamp":"2026-08-01T10:00:02Z","cwd":"/w/demo","message":{"role":"user","content":"<task-notification>first</task-notification>"}}
{"type":"user","timestamp":"2026-08-01T10:00:03Z","cwd":"/w/demo","message":{"role":"user","content":"<task-notification>second</task-notification>"}}
"#);
    ok(&h.ingest(), 1);
}
fn collide(body: &str) -> (Home, Value, bool) {
    let h = Home::new();
    h.init();
    h.file(FIRST, body);
    h.file(SECOND, body);
    let dir = ".grok/sessions/%2Fw%2Fdemo/22222222-3333-4444-5555-666666666666";
    h.file(
        &format!("{dir}/summary.json"),
        r##"{
  "info": {"id": "22222222-3333-4444-5555-666666666666", "cwd": "/w/demo"},
  "session_summary": "Synthetic Grok fixture.",
  "created_at": "2026-08-01T14:00:00.123456Z",
  "updated_at": "2026-08-01T14:00:30Z",
  "last_active_at": "2026-08-01T14:00:30Z",
  "num_messages": 6,
  "num_chat_messages": 6,
  "current_model_id": "grok-fixture-model",
  "git_root_dir": "/w/demo",
  "git_remotes": ["https://synthetic.example/la-roca"],
  "head_commit": "0123456789abcdef",
  "head_branch": "main",
  "agent_name": "grok-build",
  "sandbox_profile": "off",
  "reasoning_effort": "high",
  "request_id": "req-fixture",
  "chat_format_version": 1,
  "generated_title": "the ninth fixture"
}"##,
    );
    h.file(&format!("{dir}/updates.jsonl"),r##"
{"method":"_x.ai/session/update","params":{"sessionId":"fixture-session","update":{"sessionUpdate":"hook_execution","event_name":"synthetic_hook"}},"timestamp":1785585600}
{"method":"session/update","params":{"sessionId":"fixture-session","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"compile the fixture"},"_meta":{"modelId":"grok-fixture-model-build","promptIndex":1}}},"timestamp":1785585601}
{"method":"session/update","params":{"sessionId":"fixture-session","update":{"sessionUpdate":"user_message_chunk","content":{"type":"image","mimeType":"image/png","uri":"fixture://invented-image"},"_meta":{"modelId":"grok-fixture-model-build","promptIndex":1}}},"timestamp":1785585601}
{"method":"session/update","params":{"sessionId":"fixture-session","_meta":{"promptId":"prompt-1"},"update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"inspect "}}},"timestamp":1785585602}
{"method":"session/update","params":{"sessionId":"fixture-session","_meta":{"promptId":"prompt-1"},"update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"the target"}}},"timestamp":1785585603}
{"method":"session/update","params":{"sessionId":"fixture-session","_meta":{"promptId":"prompt-1"},"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"I will "}}},"timestamp":1785585604}
{"method":"session/update","params":{"sessionId":"fixture-session","_meta":{"promptId":"prompt-1"},"update":{"sessionUpdate":"tool_call","toolCallId":"tool-1","title":"Run synthetic command","rawInput":{"command":"make fixture"},"_meta":{"x.ai/tool":{"name":"run_terminal_command"}}}},"timestamp":1785585605}
{"method":"session/update","params":{"sessionId":"fixture-session","_meta":{"promptId":"prompt-1"},"update":{"sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"failed","rawOutput":{"message":"synthetic failure"}}},"timestamp":1785585606}
{"method":"session/update","params":{"sessionId":"fixture-session","_meta":{"promptId":"prompt-1"},"update":{"sessionUpdate":"plan","entries":[{"content":"Inspect the fixture","status":"completed"},{"content":"Repair the fixture","status":"pending"}]}},"timestamp":1785585607}
{"method":"session/update","params":{"sessionId":"fixture-session","_meta":{"promptId":"prompt-1"},"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"repair it."}}},"timestamp":1785585608}
{"method":"session/update","params":{"sessionId":"fixture-session","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"verify the fixture"},"_meta":{"modelId":"grok-fixture-model-build","promptIndex":2}}},"timestamp":1785585610}
{"method":"session/update","params":{"sessionId":"fixture-session","_meta":{"promptId":"prompt-2"},"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"verified."}}},"timestamp":1785585611}
"##);
    let result = h.raw(&["ingest"]);
    let r: Value =
        serde_json::from_slice(&result.stdout).unwrap_or_else(|e| panic!("{result:?} {e}"));
    assert!(
        r["sources"]["grok"]["sessions"].as_i64().unwrap()
            + r["sources"]["grok"]["sessions_updated"].as_i64().unwrap()
            > 0
    );
    (h, r, result.status.success())
}
#[test]
fn TestAMetadataPayloadCollisionDoesNotAbortLaterSources() {
    let (h, r, success) =
        collide(&BODY.replacen(r#""type":"user""#, r#""type":"user","cwd":"/w/demo""#, 1));
    assert!(success, "{r}");
    assert!(r["write_failed"].is_null() || r["write_failed"] == 0);
    assert!(h.count("sessions") >= 3);
}
#[test]
fn TestOneWriteFailureDoesNotAbortLaterSources() {
    let (_, r, success) = collide(BODY);
    assert!(!success, "{r}");
    assert_eq!(r["write_failed"], 1);
    assert_eq!(r["errors"], 1);
    assert_eq!(r["error_details"][0]["parser"], "claude_session");
    assert!(
        r["coverage"]["files"]["skip_reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["reason"] == "write failed")
    );
}
#[test]
fn TestExactCleanupRemapsSessionsAndPreservesAmbiguousPayloads() {
    let h = Home::new();
    h.init();
    let db = h.corpus();
    for table in ["sessions", "memories", "exchanges", "thinking_blocks"] {
        db.execute_batch(&format!("DROP INDEX IF EXISTS idx_{table}_exact_payload"))
            .unwrap();
    }
    db.execute_batch(r##"
		INSERT INTO sessions(session_id,source_agent,title,started_at,metadata) VALUES
		 ('session-a','fixture','Exact fixture','2026-08-16T10:00:00Z','{}'),
		 ('session-b','fixture','Exact fixture','2026-08-16T10:00:00Z','{}'),
		 ('session-near','fixture','Exact fixture','2026-08-16T10:00:00Z','{"different":true}');
		INSERT INTO exchanges(id,session_id,exchange_number,human_text,agent_text) VALUES
		 (1,'session-a',1,'prompt','answer'), (2,'session-b',1,'prompt','answer'),
		 (3,'session-near',NULL,'one','first'), (4,'session-near',NULL,'two','second');
		INSERT INTO thinking_blocks(id,session_id,exchange_number,position_in_session,depth,word_count,full_text) VALUES
		 (1,'session-a',1,1,'deep',2,'exact thought'),
		 (2,'session-b',1,1,'deep',2,'exact thought');
		INSERT INTO memories(id,layer,content,metadata,origin,status,created_at) VALUES
		 (10,'project','exact memory','{}','agent','active','2026-08-16 10:00:00'),
		 (11,'project','exact memory','{}','agent','active','2026-08-16 10:00:01'),
		 (12,'project','near memory','{"different":true}','agent','active','2026-08-16 10:00:02');
		INSERT INTO memories(id,layer,content,metadata,origin,status,supersedes,created_at)
		 VALUES (13,'handoff','lineage','{}','agent','active',11,'2026-08-16 10:00:03');"##).unwrap();
    drop(db);
    let path = ".roca/plugins/roca-corpus/roca-corpus.db";
    let inspect = h.run(&["dedup", path, "--backup-out", "pre-apply.db"]);
    let r = &inspect["databases"][0];
    for (name, ambiguous, rows) in [
        ("sessions", 1, 3),
        ("exchanges", 1, 2),
        ("thinking_blocks", 0, 0),
        ("memories", 0, 0),
    ] {
        let t = r["tables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["table"] == name)
            .unwrap();
        assert_eq!(t["apply_exact_groups"], 1, "{t}");
        assert_eq!(t["apply_losers"], 1);
        assert_eq!(t["post_remap_ambiguous_groups"], ambiguous);
        assert_eq!(t["post_remap_ambiguous_rows"], rows);
    }
    let copy = &inspect["backup"];
    assert_eq!(copy["manifest_sha256"], r["manifest_sha256"]);
    assert_eq!(
        copy["file_sha256"],
        roca::incrementality::file_hash(&h.0.join("pre-apply.db")).unwrap()
    );
    assert!(copy["bytes"].as_u64().unwrap() > 0 && copy["schema_version"].as_u64().unwrap() > 0);
    let applied = h.run(&[
        "dedup",
        path,
        "--apply",
        "--expected-manifest",
        r["manifest_sha256"].as_str().unwrap(),
        "--backup",
        "pre-apply.db",
        "--run-id",
        "fixture-run",
    ]);
    for t in applied["databases"][0]["tables"].as_array().unwrap() {
        assert_eq!(t["apply_losers"], 0)
    }
    for (key, n) in [
        ("sessions", 2),
        ("exchanges", 3),
        ("thinking_blocks", 1),
        ("memories", 3),
        (
            "session_id_remaps WHERE old_id='session-b' AND canonical_id='session-a'",
            1,
        ),
        ("exchange_id_remaps WHERE old_id=2 AND canonical_id=1", 1),
        ("memory_id_remaps WHERE old_id=11 AND canonical_id=10", 1),
        ("memories WHERE id=13 AND supersedes=10", 1),
        (
            "exchanges WHERE session_id='session-near' AND exchange_number IS NULL",
            2,
        ),
    ] {
        assert_eq!(h.count(key), n, "{key}");
    }
    let db = h.corpus();
    db.execute_batch(
        r##"UPDATE sessions SET source_agent = COALESCE(source_agent, 'fixture')
		WHERE session_id = 'session-a'"##,
    )
    .unwrap();
    for sql in [
        r##"INSERT INTO memories(layer,content,metadata,origin,status)
		VALUES('project','exact memory','{}','agent','active')"##,
        r##"INSERT INTO sessions(session_id,source_agent,title,started_at,metadata)
			VALUES('session-copy','fixture','Exact fixture','2026-08-16T10:00:00Z','{}')"##,
        r##"INSERT INTO exchanges(session_id,exchange_number,human_text,agent_text)
			VALUES('session-a',1,'prompt','answer')"##,
        r##"INSERT INTO thinking_blocks(session_id,exchange_number,position_in_session,depth,word_count,full_text)
			VALUES('session-a',1,1,'deep',2,'exact thought')"##,
    ] {
        assert!(db.execute_batch(sql).is_err(), "{sql}");
    }
    db.execute_batch(
        r##"INSERT INTO memories(layer,content,metadata,origin,status)
		VALUES('project','exact memory','{"near":true}','agent','active')"##,
    )
    .unwrap();
    drop(db);
    let resolved = h.run(&["memory", "resolve", "11"]);
    assert_eq!(resolved["alias"], true);
    assert_eq!(resolved["requested_id"], 11);
    assert_eq!(resolved["canonical_id"], 10);
}
