use super::*;
use crate::ingest::test_home::Home;
const ZCODE: &str = include_str!("../../tests/fixtures/ingest/testdata/zcode-content.sql");
const OPENCODE: &str = include_str!("../../tests/fixtures/ingest/testdata/opencode-content.sql");
fn source(h: &Home, agent: &'static str, statements: &[&str]) -> Target {
    let path = h.file("source.db", []);
    let db = Connection::open(&path).unwrap();
    for sql in statements {
        db.execute_batch(sql).unwrap();
    }
    Target {
        agent,
        kind: match agent {
            "hermes" => "hermes_database",
            "zcode" => "zcode_database",
            _ => "opencode_database",
        },
        path,
        ..Default::default()
    }
}
fn read(agent: &'static str, statements: &[&str]) -> (Records, Value) {
    let h = Home::new();
    let t = source(&h, agent, statements);
    let mut report = json!({});
    let r = parse(&t, &mut report, false).unwrap();
    (r, report)
}
fn hermes_rows(start: &str, end: &str, messages: &str) -> Records {
    read("hermes",&[r##"CREATE TABLE sessions (id TEXT, started_at REAL, ended_at REAL)"##,"CREATE TABLE messages (session_id TEXT, role TEXT, content TEXT, timestamp REAL,tool_calls TEXT,tool_call_id TEXT,tool_name TEXT)",&format!("INSERT INTO sessions VALUES ('h', {start}, {end})"),messages]).0
}
const OPEN: &str = "CREATE TABLE session (id TEXT,time_created INTEGER); CREATE TABLE message (id TEXT,session_id TEXT,time_created INTEGER,data TEXT); CREATE TABLE part(id TEXT,session_id TEXT,time_created INTEGER,data TEXT); INSERT INTO session VALUES ('s',0)";
#[test]
fn TestAForeignDatabaseWhoseShapeChangedIsRefusedByName() {
    for (agent, source_name, absent, sql) in [
        (
            "opencode",
            "OpenCode",
            "data",
            vec![
                r##"CREATE TABLE project (id TEXT PRIMARY KEY, worktree TEXT)"##,
                r##"CREATE TABLE session (id TEXT PRIMARY KEY, project_id TEXT, parent_id TEXT,
				  directory TEXT, version TEXT, time_created INTEGER, time_updated INTEGER, agent TEXT)"##,
                r##"CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT,
				  time_created INTEGER, time_updated INTEGER, data TEXT)"##,
                r##"CREATE TABLE part (id TEXT PRIMARY KEY, message_id TEXT, session_id TEXT,
				  time_created INTEGER, time_updated INTEGER)"##,
            ],
        ),
        (
            "hermes",
            "Hermes",
            "timestamp",
            vec![
                r##"CREATE TABLE sessions (id TEXT PRIMARY KEY, started_at REAL, ended_at REAL)"##,
                r##"CREATE TABLE messages (id INTEGER PRIMARY KEY, session_id TEXT, role TEXT, content TEXT)"##,
            ],
        ),
    ] {
        let h = Home::new();
        let err = parse(&source(&h, agent, &sql), &mut json!({}), false).unwrap_err();
        assert!(err.contains(source_name) && err.contains(absent), "{err}");
    }
}
#[test]
fn TestAForeignDatabaseComplaintDoesNotInventARecordPosition() {
    let (r, _) = read(
        "opencode",
        &[
            OPEN,
            "INSERT INTO session VALUES('s2',1);INSERT INTO message VALUES('m','s',0,'['),('n','s2',1,'[]')",
        ],
    );
    assert_eq!(r.discards.len(), 2);
    for d in r.discards {
        assert_eq!(d.record, 0);
        assert!(d.reason.contains("OpenCode"));
    }
}
#[test]
fn TestHermesMissingStartDoesNotBecomeTheUnixEpoch() {
    let r = hermes_rows("NULL", "10", "");
    assert_eq!(r.sessions[0].started, "");
    assert_eq!(r.sessions[0].duration("hermes_database"), None);
}
#[test]
fn TestHermesCountsAssistantContentWithoutAHumanTurn() {
    let r = hermes_rows(
        "NULL",
        "NULL",
        "INSERT INTO messages(session_id,role,content) VALUES('h','assistant','orphan answer')",
    );
    assert!(r.sessions[0].exchanges.is_empty());
    assert_eq!(r.discards.len(), 1);
    assert!(r.discards[0].reason.contains("no open human turn"));
}
#[test]
fn TestHermesDoesNotStoreNegativeDuration() {
    let r = hermes_rows("120", "60", "");
    assert_eq!(r.sessions[0].duration("hermes_database"), None);
}
#[test]
fn TestHermesKeepsActiveFilterWhenMessagesHaveNoID() {
    let (r, _) = read(
        "hermes",
        &[
            r##"CREATE TABLE sessions (id TEXT, started_at REAL, ended_at REAL)"##,
            r##"CREATE TABLE messages (session_id TEXT, role TEXT, content TEXT,
		timestamp REAL, active INTEGER)"##,
            r##"INSERT INTO sessions VALUES ('h1', 10, 20)"##,
            r##"INSERT INTO messages VALUES ('h1', 'user', 'question', 10, 1)"##,
            r##"INSERT INTO messages VALUES ('h1', 'assistant', 'active answer', 11, 1)"##,
            r##"INSERT INTO messages VALUES ('h1', 'assistant', 'rewound answer', 12, 0)"##,
        ],
    );
    assert!(r.discards.is_empty());
    assert_eq!(r.sessions[0].exchanges[0].agent, "active answer");
}
#[test]
fn TestHermesDerivesTheEndFromItsLastMessage() {
    let r = hermes_rows(
        "10",
        "NULL",
        "INSERT INTO messages(session_id,role,content,timestamp) VALUES('h','user','question',11),('h','assistant','answer',30)",
    );
    assert_eq!(r.sessions[0].ended, "1970-01-01T00:00:30Z");
    assert_eq!(r.sessions[0].duration("hermes_database"), Some(0));
}
#[test]
fn TestHermesPairsToolResultsByTheirCallID() {
    let r = hermes_rows(
        "10",
        "30",
        &format!(
            "INSERT INTO messages VALUES('h','user','read two files',10,NULL,NULL,NULL),('h','assistant','',11,'{}',NULL,NULL),('h','tool','{}',12,NULL,'call_1','read_file'),('h','tool','{}',13,NULL,'call_2','')",
            r##"[{"id":"call_1","function":{"name":"read_file","arguments":"{\"path\":\"a.txt\"}"}},{"id":"call_2","function":{"name":"read_file","arguments":"{\"path\":\"b.txt\"}"}}]"##,
            r##"{"ok":true}"##,
            r##"{"ok":true}"##
        ),
    );
    assert_eq!(r.sessions[0].exchanges.len(), 1);
    let tools = &r.sessions[0].exchanges[0].tools;
    assert_eq!(tools.len(), 2);
    for (t, want) in tools.iter().zip(["path=a.txt", "path=b.txt"]) {
        assert_eq!(t.name, "read_file");
        assert_eq!(t.params, want);
    }
}
#[test]
fn TestHermesClosedSessionKeepsItsUnansweredTurn() {
    let r = hermes_rows(
        "10",
        "20",
        "INSERT INTO messages(session_id,role,content,timestamp) VALUES('h','user','hello?',10)",
    );
    assert_eq!(r.deferred, 0);
    assert_eq!(r.sessions[0].exchanges.len(), 1);
    assert_eq!(r.sessions[0].exchanges[0].human, "hello?");
    assert_eq!(r.sessions[0].exchanges[0].agent, "");
}
#[test]
fn TestHermesEmptyToolCallsDoNotFabricateToolUse() {
    let r = hermes_rows(
        "10",
        "20",
        "INSERT INTO messages(session_id,role,content,timestamp,tool_calls) VALUES('h','user','do a thing',10,NULL),('h','assistant','',11,'[]')",
    );
    assert_eq!(r.deferred, 0);
    assert_eq!(r.sessions[0].exchanges.len(), 1);
    let e = &r.sessions[0].exchanges[0];
    assert!(e.agent.is_empty() && e.tools.is_empty());
}
#[test]
fn TestReadHermesReportsTheSessionsAndMessagesItSaw() {
    let (_, v) = read(
        "hermes",
        &[
            r##"CREATE TABLE sessions (id TEXT, started_at REAL, ended_at REAL)"##,
            r##"CREATE TABLE messages (session_id TEXT, role TEXT, content TEXT, timestamp REAL)"##,
            r##"INSERT INTO sessions VALUES ('s1', 10, 20)"##,
            r##"INSERT INTO sessions VALUES ('s2', 10, NULL)"##,
            r##"INSERT INTO messages VALUES ('s1', 'user', 'q', 10)"##,
            r##"INSERT INTO messages VALUES ('s1', 'assistant', 'a', 11)"##,
            r##"INSERT INTO messages VALUES ('s2', 'user', 'in flight', 12)"##,
        ],
    );
    assert_eq!(v["seen"]["hermes"], json!({"sessions":2,"messages":3}));
}
#[test]
fn TestDatabaseReadersCountLiveTurnsAsDeferred() {
    for r in [read("hermes",&[r##"CREATE TABLE sessions (id TEXT, started_at REAL, ended_at REAL)"##,r##"CREATE TABLE messages (session_id TEXT, role TEXT, content TEXT, timestamp REAL)"##,r##"INSERT INTO sessions VALUES ('live', 10, NULL)"##,r##"INSERT INTO messages VALUES ('live', 'user', 'in flight', 11)"##]).0,read("opencode",&[OPEN,r#"INSERT INTO message VALUES('assistant-live','s',0,'{"role":"assistant"}')"#]).0]{
 assert_eq!(r.deferred,1);assert_eq!(r.sessions.len(),1);assert!(r.sessions[0].exchanges.is_empty());
 }
}
#[test]
fn TestOpenCodeMessageProjectionDoesNotInventLatency() {
    let (r, _) = read(
        "opencode",
        &[
            OPEN,
            r#"INSERT INTO message VALUES('u','s',0,'{"role":"user"}'),('a','s',1,'{"role":"assistant","parentID":"u","time":{"completed":2000}}')"#,
        ],
    );
    assert_eq!(r.deferred, 0);
    assert_eq!(r.sessions[0].exchanges.len(), 2);
    let a = &r.sessions[0].exchanges[1];
    assert_eq!(millis(&a.start, &a.end), None);
}
#[test]
fn TestOpenCodePartialUsageDoesNotInventInputTokens() {
    let (r, _) = read(
        "opencode",
        &[
            OPEN,
            r#"INSERT INTO message VALUES('a','s',1,'{"role":"assistant","time":{"completed":2000},"tokens":{"output":7}}')"#,
        ],
    );
    let e = &r.sessions[0].exchanges[0];
    assert_eq!(e.tokens_in, None);
    assert_eq!(e.tokens_out, Some(7));
}
#[test]
fn TestZCodeConvertsVisibleMessagesWithModelsAndContent() {
    let (r, v) = read("zcode", &[ZCODE]);
    assert_eq!(v["seen"]["zcode"], json!({"sessions":1,"messages":8}));
    assert_eq!(
        r.coverage,
        json!({"seen":8,"converted":3,"skipped_by_reason":{"synthetic or hidden message":1,"timeline telemetry":1,"message declares no model":2,"assistant message still being written":1}})
    );
    assert_eq!(r.deferred, 1);
    let x = &r.sessions[0];
    assert_eq!(x.id, "zcode:synthetic-zcode-session");
    assert_eq!(x.agent, "zcode");
    assert_eq!(x.project, "opal");
    assert_eq!(x.title, "Map the invented beacon");
    assert_eq!(x.started, "2026-08-01T00:00:00Z");
    assert_eq!(x.ended, "2026-08-01T00:01:00Z");
    assert_eq!(x.meta["version"], "0.16.5");
    assert_eq!(
        x.meta["latest_schema_migration"],
        "0018_session_input_failed_status"
    );
    let [u, a, t] = x.exchanges.as_slice() else {
        panic!("{x:?}")
    };
    assert_eq!(u.source_id, "user-visible");
    assert_eq!(u.human, "map the synthetic beacon");
    assert!(u.agent.is_empty());
    assert_eq!(u.start, x.started);
    for e in [u, a] {
        assert_eq!(e.model, "synthetic-model-a");
        assert_eq!(e.provider, "synthetic-provider");
    }
    assert_eq!(a.source_id, "assistant-rich");
    assert_eq!(a.agent, "the synthetic beacon is mapped");
    assert!(a.human.is_empty());
    assert_eq!(a.end, "2026-08-01T00:00:05Z");
    assert_eq!(
        (a.tokens_in, a.tokens_out, a.reasoning, a.cost),
        (Some(15), Some(5), Some(3), Some(0.25))
    );
    assert_eq!(a.thinking, ["follow the invented coordinates"]);
    assert_eq!(a.tools.len(), 1);
    assert_eq!(a.tools[0].name, "Bash");
    assert_eq!(
        a.tools[0].params,
        r##"{"command":"find synthetic beacon"}"##
    );
    assert!(!a.tools[0].failed);
    assert_eq!(t.source_id, "assistant-tool-only");
    assert_eq!(t.agent, "[tool Read]");
    assert_eq!(t.model, "synthetic-model-b");
    assert_eq!(t.tools.len(), 1);
    assert!(t.tools[0].failed);
    assert_eq!(t.tools[0].error, "invented missing file");
    assert!(!format!("{r:?}").contains("SENTINEL"));
}
#[test]
fn TestZCodeTelemetryDiscardsBelongOnlyToProjectedSessions() {
    let (r, _) = read(
        "zcode",
        &[
            ZCODE,
            r##"INSERT INTO session VALUES (
		'synthetic-malformed-session','synthetic-project','synthetic-workspace',NULL,
		'synthetic-malformed-session','/synthetic/workspace/opal',NULL,
		'Malformed synthetic session','0.16.5','interactive',1785542500000,1785542510000)"##,
            r##"INSERT INTO message VALUES (
		'malformed-message','synthetic-malformed-session',1785542500000,1785542500000,'{',0)"##,
            r##"INSERT INTO part VALUES (
		'malformed-session-step','malformed-message','synthetic-malformed-session',
		1785542500000,1785542500000,
		'{"type":"step-start","snapshot":"MALFORMED-SESSION-TELEMETRY"}',0)"##,
        ],
    );
    let count = |reason: &str| {
        r.discards
            .iter()
            .filter(|d| d.excluded && d.reason == reason)
            .count()
    };
    assert_eq!(
        r.discards
            .iter()
            .filter(|d| d.reason.contains("malformed_json"))
            .count(),
        1
    );
    assert_eq!(count("ZCode step telemetry"), 2);
    assert_eq!(count("ZCode timeline message"), 1);
    assert_eq!(count("ZCode timeline telemetry"), 0);
}
#[test]
fn TestZCodeSchemaChangeIsRefusedByName() {
    let h = Home::new();
    let t = source(
        &h,
        "zcode",
        &[
            r##"CREATE TABLE schema_migration (id TEXT, checksum TEXT, app_version TEXT, time_applied INTEGER)"##,
            r##"CREATE TABLE session (id TEXT, project_id TEXT, workspace_id TEXT, parent_id TEXT,
		slug TEXT, directory TEXT, path TEXT, title TEXT, version TEXT, task_type TEXT,
		time_created INTEGER, time_updated INTEGER)"##,
            r##"CREATE TABLE message (id TEXT, session_id TEXT, time_created INTEGER,
		time_updated INTEGER, data TEXT, sequence INTEGER)"##,
            r##"CREATE TABLE part (id TEXT, message_id TEXT, session_id TEXT,
		time_created INTEGER, time_updated INTEGER, sequence INTEGER)"##,
        ],
    );
    let err = parse(&t, &mut json!({}), false).unwrap_err();
    assert!(err.contains("ZCode") && err.contains("data"));
}
#[test]
fn TestZCodeFingerprintIncludesItsAppPinAndWAL() {
    let h = Home::new();
    let t = source(&h, "zcode", &[ZCODE]);
    let first = t.fingerprint("digest").unwrap();
    assert!(first.ends_with(":parser:zcode-3.10.2-v1"));
    let _wal = h.file("source.db-wal", "test WAL bytes");
    assert_ne!(t.fingerprint("digest").unwrap(), first);
}

#[test]
fn TestOpenCodeTelegramBotLogExtraction() {
    for (file, line, id, date, n) in [
        (
            "bot-2026-08-17.log",
            "[2026-08-18T00:12:34.567Z] [Bot] Created new session via /new command: id=ses_synthetic_created, title=Invented",
            "ses_synthetic_created",
            "2026-08-18T00:12:34.567Z",
            1,
        ),
        (
            "bot-2026-08-19.log",
            "[Bot] Using existing session: id=ses_synthetic_existing id=ses_synthetic_existing",
            "ses_synthetic_existing",
            "2026-08-19",
            2,
        ),
        (
            "bot-2026-08-20.log",
            "[Bot] Using existing session: id=thread_synthetic",
            "thread_synthetic",
            "",
            0,
        ),
    ] {
        let h = Home::new();
        let path = h.file(file, line);
        let mut out = json!({});
        let map = telegram(std::slice::from_ref(&path), &mut out);
        assert!(out["warnings"].is_null());
        let entries = map.get(id).and_then(|x| x.as_object());
        assert_eq!(entries.map_or(0, |m| m.len()), n);
        for item in entries.into_iter().flat_map(|m| m.values()) {
            assert_eq!(item["log_file"], json!(path));
            assert_eq!(item["line_date"], date);
        }
    }
}
#[test]
fn TestOpenCodeBackfillSplitsLegacyPairsWithoutDuplicates() {
    let db = Connection::open_in_memory().unwrap();
    crate::db::sqlite_functions(&db).unwrap();
    db.execute_batch(include_str!("../../src/db/schema/corpus.sql"))
        .unwrap();
    let h = Home::new();
    let t = source(&h, "opencode", &[OPENCODE]);
    let mut ses = parse(&t, &mut json!({}), false).unwrap().sessions.remove(0);
    let id = ses.id.clone();
    let a = &ses.exchanges[1];
    let f = json!({"opencode":{"source_exchange_ids":{"user-1":1,"assistant-1":2,"assistant-3":2,"deleted-message":5},"source_exchange_fingerprints":{"user-1":"legacy-pair","assistant-1":a.fingerprint,"assistant-3":ses.exchanges[3].fingerprint,"deleted-message":"deleted"}}});
    db.execute(
        r##"INSERT INTO sessions
			(session_id, source_agent, metadata) VALUES (?, 'opencode', ?)"##,
        params![id, f.to_string()],
    )
    .unwrap();
    db.execute(
        r##"INSERT INTO exchanges
			(session_id, exchange_number, human_text, agent_text, human_timestamp,
			 agent_timestamp, model) VALUES (?, 1, ?, ?, ?, ?, ?)"##,
        params![
            id,
            "map the synthetic beacon",
            "the beacon is mapped",
            "2026-08-01T00:00:00Z",
            "2026-08-01T00:00:02Z",
            "synthetic-model-a"
        ],
    )
    .unwrap();
    db.execute(
        r##"INSERT INTO exchanges
			(session_id, exchange_number, agent_text, agent_timestamp, model)
			VALUES (?, 2, ?, ?, 'synthetic-model-a')"##,
        params![id, a.agent, a.end],
    )
    .unwrap();
    db.execute(
        r##"INSERT INTO exchanges
			(session_id, exchange_number, human_timestamp) VALUES (?, 5, ?)"##,
        params![id, ses.exchanges[0].start],
    )
    .unwrap();
    for sql in [
        r##"INSERT INTO thinking_blocks
			(session_id, exchange_number, full_text) VALUES (?, 1, 'legacy thinking')"##,
        r##"INSERT INTO tool_uses
			(session_id, exchange_number, tool_name) VALUES (?, 1, 'legacy-tool')"##,
        r##"INSERT INTO thinking_blocks
			(session_id, exchange_number, full_text) VALUES (?, 2, 'follow the invented coordinates')"##,
        r##"INSERT INTO tool_uses
			(session_id, exchange_number, tool_name) VALUES (?, 2, 'grep')"##,
    ] {
        db.execute(sql, [&id]).unwrap();
    }
    ses.exchanges[2].end = ses.exchanges[1].end.clone();
    ses.exchanges.swap(0, 2);
    let write = |session: &mut Session| {
        let mut c = source_counts();
        write::save_session(&db, &t, session, &mut c, 0, false).unwrap();
        c
    };
    let first = write(&mut ses);
    assert_eq!(first["exchanges"], 3);
    assert_eq!(first["exchanges_deleted"], 1);
    assert_eq!(write(&mut ses)["exchanges"], 0);
    let e = ses
        .exchanges
        .iter_mut()
        .find(|e| e.source_id == "user-1")
        .unwrap();
    e.human = "a later edited prompt must not rewrite history".into();
    e.fingerprint = "later-edit".into();
    let changed = write(&mut ses);
    assert_eq!(changed["exchanges_changed"], 1);
    assert_eq!(changed["exchanges"], 0);
    for (sql, want) in [
        (
            r##"SELECT COUNT(*) FROM exchanges WHERE session_id = 'opencode:synthetic-opencode-session'"##,
            5,
        ),
        (
            r##"SELECT COUNT(*) FROM exchanges WHERE session_id = 'opencode:synthetic-opencode-session'
		  AND human_text = 'map the synthetic beacon' AND agent_text IS NULL AND model IS NULL"##,
            1,
        ),
        (
            r##"SELECT COUNT(*) FROM exchanges WHERE session_id = 'opencode:synthetic-opencode-session'
		  AND human_text IS NULL AND model IS NOT NULL"##,
            4,
        ),
        (
            r##"SELECT (SELECT COUNT(*) FROM thinking_blocks WHERE session_id = 'opencode:synthetic-opencode-session'
		  AND full_text = 'legacy thinking') + (SELECT COUNT(*) FROM tool_uses
		  WHERE session_id = 'opencode:synthetic-opencode-session' AND tool_name = 'legacy-tool')"##,
            0,
        ),
    ] {
        assert_eq!(
            db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap(),
            want,
            "{sql}"
        );
    }
    let models = db
        .prepare(
            r##"SELECT COALESCE(model, '') FROM exchanges
		WHERE session_id = 'opencode:synthetic-opencode-session' ORDER BY exchange_number"##,
        )
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        models,
        [
            "",
            "synthetic-model-a",
            "synthetic-model-b",
            "synthetic-model-c",
            "synthetic-model-d"
        ]
    );
    db.execute(
        r##"UPDATE sessions SET metadata = json_set(metadata,
			'$.updated_at', '2026-08-02T00:00:00Z') WHERE session_id = ?"##,
        [id],
    )
    .unwrap();
    ses.meta["updated_at"] = json!("2026-08-01T00:00:00Z");
    ses.exchanges.truncate(1);
    assert_eq!(write(&mut ses)["exchanges_deleted"], 0);
    ses.meta["updated_at"] = json!("");
    ses.exchanges.clear();
    assert_eq!(write(&mut ses)["exchanges_deleted"], 5);
    for sql in [
        r##"SELECT COUNT(*) FROM exchanges
		WHERE session_id = 'opencode:synthetic-opencode-session'"##,
        r##"SELECT COUNT(*) FROM sessions, json_each(
		json_extract(metadata, '$.opencode.source_exchange_ids'))
		WHERE session_id = 'opencode:synthetic-opencode-session'"##,
    ] {
        assert_eq!(db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }
}
