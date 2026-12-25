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
fn collide(body: &str, fault: &str) -> (Home, Value, bool) {
    let h = Home::new();
    h.init();
    h.corpus().execute_batch(fault).unwrap();
    h.file(FIRST, body);
    h.file(SECOND, body);
    let dir = ".grok/sessions/%2Fw%2Fdemo/22222222-3333-4444-5555-666666666666";
    h.file(
        &format!("{dir}/summary.json"),
        include_str!("fixtures/grok-summary.data"),
    );
    h.file(
        &format!("{dir}/updates.jsonl"),
        include_str!("fixtures/grok-updates.data"),
    );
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
    let (h, r, success) = collide(
        &BODY.replacen(r#""type":"user""#, r#""type":"user","cwd":"/w/demo""#, 1),
        "",
    );
    assert!(success, "{r}");
    assert!(r["write_failed"].is_null() || r["write_failed"] == 0);
    assert!(h.count("sessions") >= 3);
}
#[test]
fn TestOneWriteFailureDoesNotAbortLaterSources() {
    let (_, r, success) = collide(
        BODY,
        "CREATE TRIGGER reject_turn BEFORE INSERT ON exchanges
        WHEN new.session_id='99999999-8888-7777-6666-555555555555'
        BEGIN SELECT RAISE(ABORT,'synthetic write failure'); END",
    );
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
fn transcript(cwd: &str, end: &str, question: &str, answer: &str) -> String {
    format!(
        r#"{{"type":"user","timestamp":"2026-08-01T10:00:00Z",{cwd}"message":{{"content":"{question}"}}}}
{{"type":"assistant","timestamp":"{end}","message":{{"content":[{{"type":"text","text":"{answer}"}}]}}}}
"#
    )
}
fn turns(h: &Home) -> Vec<String> {
    h.column("SELECT session_id||'|'||human_text||'|'||agent_text FROM exchanges ORDER BY session_id,exchange_number")
}
fn cwds(h: &Home) -> Vec<String> {
    h.column("SELECT session_id||'|'||coalesce(json_extract(metadata,'$.cwd'),'none')||'|'||coalesce(json_extract(metadata,'$.session_id'),'none') FROM sessions ORDER BY session_id")
}
#[test]
fn TestTwoSessionsWithTheSameEnvelopeBothLand() {
    for (cwd, stored) in [("", "none"), (r#""cwd":"/w/demo","#, "/w/demo")] {
        let h = Home::new();
        h.init();
        let end = "2026-08-01T10:00:01Z";
        h.file(
            FIRST,
            transcript(cwd, end, "first question", "first answer"),
        );
        h.file(
            SECOND,
            transcript(cwd, end, "second question", "second answer"),
        );
        ok(&h.ingest(), 2);
        // Files unchanged, then every file read again.
        for files in [0, 2] {
            assert_eq!(
                turns(&h),
                [
                    "99999999-8888-7777-6666-555555555555|second question|second answer",
                    "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee|first question|first answer",
                ]
            );
            assert_eq!(
                h.column("SELECT coalesce(json_extract(metadata,'$.cwd'),'none') FROM sessions"),
                [stored, stored]
            );
            // Only the session that collided carries its own id.
            assert_eq!(
                h.count("sessions WHERE json_extract(metadata,'$.session_id') IS NULL"),
                1
            );
            assert_eq!(
                h.count("sessions WHERE json_extract(metadata,'$.session_id')=session_id"),
                1
            );
            if files == 2 {
                h.corpus()
                    .execute_batch("UPDATE ingest_file_state SET fingerprint='outdated-reading'")
                    .unwrap();
            }
            let again = h.ingest();
            assert_eq!(again["files_read"].as_i64().unwrap_or(0), files);
            assert_eq!(again["errors"], 0);
            assert_eq!(h.count("sessions"), 2);
            assert_eq!(h.count("exchanges"), 2);
        }
        let copy = h.corpus().execute_batch(
            "INSERT INTO sessions(session_id,source_agent,source_surface,project,started_at,ended_at,duration_minutes,title,metadata,machine)
            SELECT 'copy',source_agent,source_surface,project,started_at,ended_at,duration_minutes,title,metadata,machine FROM sessions LIMIT 1",
        );
        assert!(
            copy.unwrap_err()
                .to_string()
                .contains("idx_sessions_exact_payload")
        );
    }
}
#[test]
fn TestASessionThatGrowsIntoAnotherEnvelopeStillLands() {
    let h = Home::new();
    h.init();
    let cwd = r#""cwd":"/w/demo","#;
    let end = "2026-08-01T10:00:05Z";
    h.file(
        FIRST,
        transcript(cwd, end, "first question", "first answer"),
    );
    let short = transcript(
        cwd,
        "2026-08-01T10:00:01Z",
        "second question",
        "second answer",
    );
    h.file(SECOND, &short);
    ok(&h.ingest(), 2);
    let tail = r#"{"type":"user","timestamp":"2026-08-01T10:00:04Z","cwd":"/w/demo","message":{"content":"third question"}}
{"type":"assistant","timestamp":"2026-08-01T10:00:05Z","message":{"content":[{"type":"text","text":"third answer"}]}}
"#;
    h.file(SECOND, short + tail);
    ok(&h.ingest(), 1);
    assert_eq!(
        turns(&h),
        [
            "99999999-8888-7777-6666-555555555555|second question|second answer",
            "99999999-8888-7777-6666-555555555555|third question|third answer",
            "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee|first question|first answer",
        ]
    );
    assert_eq!(
        cwds(&h),
        [
            "99999999-8888-7777-6666-555555555555|/w/demo|99999999-8888-7777-6666-555555555555",
            "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee|/w/demo|none",
        ]
    );
    assert_eq!(
        h.count("sessions WHERE ended_at LIKE '2026-08-01T10:00:05%'"),
        2
    );
}
#[test]
fn TestASecondEmptyTranscriptIsRegisteredOnceItHasTurns() {
    let h = Home::new();
    h.init();
    h.file(FIRST, "");
    h.file(SECOND, "");
    ok(&h.ingest(), 2);
    assert_eq!(h.count("sessions"), 1);
    let end = "2026-08-01T10:00:01Z";
    h.file(FIRST, transcript("", end, "first question", "first answer"));
    h.file(
        SECOND,
        transcript("", end, "second question", "second answer"),
    );
    ok(&h.ingest(), 2);
    assert_eq!(
        turns(&h),
        [
            "99999999-8888-7777-6666-555555555555|second question|second answer",
            "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee|first question|first answer",
        ]
    );
}
#[test]
fn TestACodexHistoryRefreshKeepsItsPartialEnvelope() {
    let h = Home::new();
    h.init();
    h.file(
        ".codex/history.jsonl",
        r#"{"session_id":"33333333-4444-5555-6666-777777777777","ts":1764064672,"text":"first prompt"}
{"session_id":"33333333-4444-5555-6666-777777777777","ts":1764087532,"text":"second prompt"}
"#,
    );
    ok(&h.ingest(), 1);
    h.corpus()
        .execute_batch(
            "CREATE TEMP TABLE twin AS SELECT * FROM sessions;
            UPDATE sessions SET started_at=NULL,ended_at=NULL,duration_minutes=NULL;
            UPDATE twin SET session_id='twin';
            INSERT INTO sessions SELECT * FROM twin;
            UPDATE ingest_file_state SET fingerprint='outdated-reading';",
        )
        .unwrap();
    ok(&h.ingest(), 1);
    assert_eq!(
        h.column("SELECT session_id FROM sessions WHERE ended_at IS NULL AND duration_minutes IS NULL AND json_extract(metadata,'$.session_id') IS NULL"),
        ["33333333-4444-5555-6666-777777777777"]
    );
    assert_eq!(h.count("sessions"), 2);
    assert_eq!(h.count("exchanges"), 2);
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
