use super::*;
fn database() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    crate::db::sqlite_functions(&db).unwrap();
    db.execute_batch(include_str!("../../src/db/schema/corpus.sql"))
        .unwrap();
    db
}
fn count(db: &Connection, table: &str) -> i64 {
    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}
fn write(db: &Connection, agent: &'static str, kind: &'static str, mut session: Session) -> Value {
    let target = Target {
        agent,
        kind,
        ..Target::default()
    };
    let mut counts = source_counts();
    let tx = db.unchecked_transaction().unwrap();
    save_session(&tx, &target, &mut session, &mut counts, 0, false).unwrap();
    tx.commit().unwrap();
    counts
}
#[test]
fn TestPartialTimestampEnrichmentDerivesLatencyFromStoredFirstPair() {
    let db = database();
    for (agent, kind, start, end) in [
        ("codex-cloud", "chatgpt_codex", "", "2026-08-01T12:00:03Z"),
        (
            "codex",
            "codex_session",
            "2026-08-01T12:00:01Z",
            "2026-08-01T12:00:02Z",
        ),
    ] {
        let mut s = Session::new("fixture-codex-partial-timing", agent);
        s.exchanges.push(Exchange {
            human: "Open the imaginary hatch.".into(),
            agent: "The hatch is open.".into(),
            start: start.into(),
            end: end.into(),
            ..Exchange::default()
        });
        write(&db, agent, kind, s);
    }
    let row = db
        .query_row(
            r##"SELECT human_timestamp, agent_timestamp, response_latency_ms
		FROM exchanges WHERE session_id = ?"##,
            ["fixture-codex-partial-timing"],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        row,
        (
            "2026-08-01T12:00:01Z".into(),
            "2026-08-01T12:00:03Z".into(),
            2000
        )
    );
}
#[test]
fn TestIdenticalCodexCallsKeepTheirRecordedSourceIdentity() {
    let db = database();
    let t = Target {
        agent: "codex",
        kind: "codex_session",
        path: "identical-identity.jsonl".into(),
        ..Target::default()
    };
    let prefix = r##"{"type":"session_meta","payload":{"id":"identical-identity"}}
{"type":"event_msg","payload":{"type":"user_message","message":"first"}}
{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"one"}}
{"type":"event_msg","payload":{"type":"user_message","message":"second"}}
{"type":"response_item","payload":{"type":"function_call","call_id":"x","name":"shell","arguments":"{\"cmd\":\"inspect\"}"}}
"##;
    let tail = r##"{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"two"}}
{"type":"event_msg","payload":{"type":"user_message","message":"third"}}
{"type":"response_item","payload":{"type":"function_call","call_id":"y","name":"shell","arguments":"{\"cmd\":\"inspect\"}"}}
"##;
    for content in [prefix.to_string(), prefix.to_string() + tail] {
        let mut records = local::parse(&t, content.as_bytes()).unwrap();
        write(&db, t.agent, t.kind, records.sessions.remove(0));
    }
    let mut q = db
        .prepare(
            r##"SELECT t.exchange_number,
		COALESCE(json_extract(s.metadata, '$.source_tool_ids."' || t.id || '"'), '')
		FROM tool_uses t JOIN sessions s ON s.session_id = t.session_id
		WHERE t.session_id = ? ORDER BY t.id"##,
        )
        .unwrap();
    let rows = q
        .query_map(["identical-identity"], |r| {
            Ok((r.get::<_, String>(1)?, r.get::<_, Option<i64>>(0)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()
        .unwrap();
    assert_eq!(
        rows,
        BTreeMap::from([("x".into(), Some(2)), ("y".into(), None)])
    );
    assert_eq!(
        db.query_row(
            r##"SELECT COUNT(*) FROM sessions,
		json_each(metadata, '$.source_tool_ids') WHERE session_id = ?"##,
            ["identical-identity"],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
}
#[test]
fn TestCloudAndLocalCodexTimestampsRecordTheirOwners() {
    let id = "fixture-codex-timing-owner";
    let rollout=[r##"{"type":"session_meta","payload":{"id":""##,id,r##""}}
{"type":"event_msg","timestamp":"2026-08-01T12:00:01Z","payload":{"type":"user_message","message":"Open the imaginary hatch."}}
{"type":"event_msg","timestamp":"2026-08-01T12:00:02Z","payload":{"type":"task_complete","last_agent_message":"The hatch is open."}}
"##].concat();
    for (time, local, expected, human, assistant) in [
        ("", false, "", "unknown:", "unknown:"),
        (
            "",
            true,
            "2026-08-01T12:00:02Z",
            "observed:codex",
            "observed:codex",
        ),
        (
            "\"create_time\":1785585603,",
            true,
            "2026-08-01T12:00:03Z",
            "observed:codex",
            "observed:codex-cloud",
        ),
    ] {
        let db = database();
        let data=[r##"[{"id":""##,id,r##"","title":"Synthetic","turns":[
	  {"id":"u","role":"user","input_items":[{"type":"message","role":"user","content":[{"content_type":"text","text":"Open the imaginary hatch."}]}]},
	  {"id":"a","role":"assistant","previous_turn_id":"u","##,time,r##""output_items":[
	    {"type":"message","role":"assistant","content":[{"content_type":"text","text":"The hatch is open."}]}]}
	]}]"##].concat();
        let target = Target {
            agent: "codex-cloud",
            kind: "chatgpt_codex",
            ..Target::default()
        };
        write(
            &db,
            target.agent,
            target.kind,
            export::parse(&target, data.as_bytes())
                .unwrap()
                .sessions
                .remove(0),
        );
        if local {
            let t = Target {
                agent: "codex",
                kind: "codex_session",
                ..Target::default()
            };
            write(
                &db,
                t.agent,
                t.kind,
                local::parse(&t, rollout.as_bytes())
                    .unwrap()
                    .sessions
                    .remove(0),
            );
        }
        let (stamp,meta)=db.query_row("SELECT coalesce(agent_timestamp,''),metadata FROM sessions JOIN exchanges USING(session_id) WHERE session_id=?",[id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).unwrap();
        assert_eq!(stamp, expected);
        let m = serde_json::from_str::<Value>(&meta).unwrap();
        for (field, owner) in [("human_timestamp", human), ("agent_timestamp", assistant)] {
            let v = &m["timestamp_owners"]["1"][field];
            assert_eq!(format!("{}:{}", s(&v["status"]), s(&v["source"])), owner);
        }
    }
}
#[test]
fn TestWritePersistsTheCorpusTreeWithDedupAndFTS() {
    let db = database();
    let session = || {
        let mut session = Session::new("public-writer-one", "synthetic-agent");
        session.project = "synthetic-project".into();
        session.title = "Synthetic public writer".into();
        session.meta = json!({"cwd":"/synthetic/demo"});
        session.exchanges.push(Exchange {
            human: "find the beacon".into(),
            agent: "beacon found".into(),
            thinking: vec!["inspect the signal".into()],
            tools: vec![Tool {
                name: "inspect".into(),
                params: "beacon".into(),
                ..Tool::default()
            }],
            ..Exchange::default()
        });
        session.orphans.push(Tool {
            name: "interrupt".into(),
            params: "open turn".into(),
            ..Tool::default()
        });
        session
    };
    let first = write(&db, "synthetic-agent", "external", session());
    let second = write(&db, "synthetic-agent", "external", session());
    assert_eq!(first["sessions"], 1);
    for (table, n) in [("exchanges", 1), ("thinking_blocks", 1), ("tool_uses", 2)] {
        assert_eq!(first[table], n);
        assert_eq!(second[table], 0);
        assert_eq!(count(&db, table), n);
    }
    assert_eq!(count(&db, "sessions"), 1);
    assert_eq!(count(&db, "tool_uses WHERE exchange_number IS NULL"), 1);
    for (table, term) in [
        ("sessions_fts", "synthetic"),
        ("exchanges_fts", "beacon"),
        ("thinking_fts", "signal"),
    ] {
        assert_eq!(
            count(&db, &format!("{table} WHERE {table} MATCH '{term}'")),
            1
        );
    }
}
fn collision(agent: &'static str, first: &str, second: &str, title: &str, project: &str) {
    let db = database();
    crate::db::hash_indexes(&db).unwrap();
    for id in [first, second] {
        let mut ses = Session::new(id, agent);
        ses.project = project.into();
        ses.title = title.into();
        ses.meta = json!({"cwd":"/synthetic/demo"});
        write(&db, agent, "external", ses);
    }
    assert_eq!(count(&db, "sessions"), 2);
    for (id, expected) in [(first, Some("/synthetic/demo".to_string())), (second, None)] {
        assert_eq!(
            db.query_row(
                "SELECT json_extract(metadata,'$.cwd') FROM sessions WHERE session_id=?",
                [id],
                |r| r.get::<_, Option<String>>(0)
            )
            .unwrap(),
            expected
        );
    }
}
#[test]
fn TestWriteKeepsExactPayloadCollisionSafety() {
    collision(
        "synthetic-agent",
        "public-writer-one",
        "public-writer-two",
        "same payload",
        "synthetic-project",
    );
}
#[test]
fn TestPatchMetadataDoesNotBreakTheExactPayloadIndex() {
    collision("claude", "session-one", "session-two", "", "");
}
#[test]
fn TestMemoryCheckConstraintRemainsAWriteError() {
    let db = database();
    let mut counts = source_counts();
    let memory = Memory {
        content: "synthetic invalid memory".into(),
        layer: "pattern".into(),
        metadata: json!({"_cron_source":"fixture","file_path":"invalid-origin"}),
        ..Memory::default()
    };
    let err = save_memory_with_origin(&db, &memory, &mut counts, "invalid").unwrap_err();
    assert!(err.to_string().contains("CHECK constraint failed"));
    assert_eq!(counts["memories_unchanged"], 0);
    assert_eq!(count(&db, "memories"), 0);
}
