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
    for (id, expected) in [
        (first, Some("/synthetic/demo".to_string())),
        (second, Some("/synthetic/demo".to_string())),
    ] {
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
    let err = save_memory_with_origin(&db, &memory, &mut counts, "invalid", false).unwrap_err();
    assert!(err.to_string().contains("CHECK constraint failed"));
    assert_eq!(counts["memories_unchanged"], 0);
    assert_eq!(count(&db, "memories"), 0);
}

fn anchor_session(rows: &Value) -> Session {
    let mut session = Session::new("synthetic-anchor-safety", "claude");
    session.exchanges = list(rows)
        .iter()
        .map(|row| Exchange {
            number: row["Number"].as_i64(),
            human: s(&row["HumanText"]).into(),
            agent: s(&row["AgentText"]).into(),
            start: s(&row["HumanTimestamp"]).into(),
            end: s(&row["AgentTimestamp"]).into(),
            model: s(&row["Provenance"]).into(),
            thinking: row["Text"]
                .as_str()
                .map(|t| vec![t.to_owned()])
                .unwrap_or_default(),
            ..Default::default()
        })
        .collect();
    session
}
#[test]
fn TestBackfillMatchesHistoricalAnchorsSafely() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/history-anchors.json")).unwrap();
    assert_eq!(cases.len(), 13);
    for case in cases {
        let db = database();
        let name = s(&case["name"]);
        let load = |rows: &Value| write(&db, "claude", "claude_session", anchor_session(rows));
        load(&case["stored"]);
        if let Some(num) = case["nullNumber"].as_i64() {
            assert_eq!(
                db.execute(
                    "UPDATE exchanges SET exchange_number=NULL WHERE exchange_number=?",
                    [num]
                )
                .unwrap(),
                1
            );
        }
        for inserted in [n(&case["wantInserted"]), 0] {
            let counts = load(&case["replay"]);
            assert_eq!(counts["exchanges"], inserted, "{name}");
            assert_eq!(
                counts["anchor_conflicts"],
                n(&case["wantConflicts"]),
                "{name}"
            );
            assert_eq!(
                counts["thinking_blocks_discarded"],
                n(&case["wantThinkingDiscards"]),
                "{name}"
            );
        }
        let saved=db.prepare("SELECT exchange_number,coalesce(human_text,''),coalesce(agent_text,''),coalesce(model,'') FROM exchanges ORDER BY exchange_number").unwrap().query_map([],|r|Ok((r.get::<_,Option<i64>>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?))).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
        let expected = list(&case["want"])
            .iter()
            .map(|r| {
                (
                    r["number"].as_i64(),
                    s(&r["humanText"]).into(),
                    s(&r["agentText"]).into(),
                    s(&r["model"]).into(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(saved, expected, "{name}");
    }
}
#[test]
fn TestAnchorConflictsUseTheIngestDiscardReport() {
    let mut out = empty_report();
    let target = Target {
        path: "synthetic-session.jsonl".into(),
        kind: "claude_session",
        agent: "claude",
        ..Default::default()
    };
    record_written(
        &mut out,
        &target,
        &json!({"anchor_conflicts":2,"thinking_blocks_discarded":1}),
        &mut Stats::default(),
    );
    assert_eq!(out["records_discarded"], 3);
    assert_eq!(list(&out["discard_details"]).len(), 3);
    assert_eq!(
        out["discard_summary"],
        json!([{"reason":"exchange anchor conflict","count":2,"by_design":false},{"reason":"thinking block has no exchange number","count":1,"by_design":false}])
    );
    assert_eq!(out["sources"]["claude"]["anchor_conflicts"], 2);
    assert_eq!(out["sources"]["claude"]["thinking_blocks_discarded"], 1);
}
#[test]
fn TestAReingestEnrichesMissingAnswerAndThinkingOnlyOnce() {
    let db = database();
    let save = |answer: &str, depth: &str| {
        let mut session = Session::new("synthetic-codex-backfill", "codex");
        session.exchanges.push(Exchange {
            human: "recover the answer".into(),
            agent: answer.into(),
            depth: depth.into(),
            thinking: if depth.is_empty() {
                vec![]
            } else {
                vec!["verify the recovered answer".into()]
            },
            ..Default::default()
        });
        write(&db, "codex", "codex_session", session)
    };
    save("", "");
    assert_eq!(save("recovered answer", "first")["thinking_blocks"], 1);
    assert_eq!(
        save("replacement answer", "replacement")["thinking_blocks"],
        0
    );
    assert_eq!(
        db.query_row(
            r##"
		SELECT e.agent_text, t.depth FROM exchanges e
		JOIN thinking_blocks t USING (session_id, exchange_number)
		WHERE e.session_id = 'synthetic-codex-backfill'"##,
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        )
        .unwrap(),
        ("recovered answer".into(), "first".into())
    );
    assert_eq!(count(&db, "thinking_blocks"), 1);
}
fn ingest_source(
    db: &mut Connection,
    target: &Target,
    content: &str,
) -> WriteResult<(Value, Records)> {
    let mut records = local::parse(target, content.as_bytes())?;
    let counts = persist(
        db,
        target,
        &mut records,
        "fingerprint",
        "",
        content.len(),
        None,
        &HashSet::new(),
        None,
    )?;
    Ok((counts, records))
}
#[test]
fn TestCommitRetryDoesNotDoubleReportCounters() {
    let mut db = database();
    let t = Target {
        path: "session.json".into(),
        kind: "session_metadata",
        agent: "claude",
        ..Default::default()
    };
    db.commit_hook(Some(|| true)).unwrap();
    let data = r##"{"cliSessionId":"retry-session"}"##;
    let mut report = empty_report();
    let mut attempt = |db: &mut Connection| {
        let (counts, _) = ingest_source(db, &t, data)?;
        record_written(&mut report, &t, &counts, &mut Stats::default());
        Ok::<(), Box<dyn std::error::Error>>(())
    };
    assert!(
        attempt(&mut db)
            .unwrap_err()
            .to_string()
            .contains("constraint")
    );
    assert_eq!(count(&db, "sessions"), 0);
    db.commit_hook(None::<fn() -> bool>).unwrap();
    attempt(&mut db).unwrap();
    assert_eq!(report["sources"]["claude"]["sessions"], 1);
    assert_eq!(count(&db, "sessions"), 1);
}
#[test]
fn TestEmptySessionIdentityIsCountedBeforeWrite() {
    let mut db = database();
    let t = Target {
        path: "audit.jsonl".into(),
        kind: "cowork_audit",
        agent: "cowork",
        ..Default::default()
    };
    let (_, records) = ingest_source(
        &mut db,
        &t,
        r##"{"type":"user","message":{"content":"question"}}
{"type":"assistant","message":{"content":"answer"}}"##,
    )
    .unwrap();
    assert_eq!(records.discards.len(), 1);
    assert!(records.discards[0].reason.contains("no identity"));
    assert_eq!(count(&db, "sessions"), 0);
}
#[test]
fn TestFingerprintErrorsOnlySilenceMissingFiles() {
    use std::io::ErrorKind;
    for (kind, errors, skipped) in [
        (ErrorKind::NotFound, 0, 1),
        (ErrorKind::PermissionDenied, 1, 0),
    ] {
        let mut report = empty_report();
        let t = Target {
            path: "source.jsonl".into(),
            kind: "claude_session",
            ..Default::default()
        };
        fingerprint_failure(
            &mut report,
            &t,
            &mut Stats::default(),
            &std::io::Error::from(kind),
        );
        assert_eq!(report["errors"], errors);
        assert_eq!(report["files_skipped"], skipped);
    }
}
#[test]
fn TestDiscardCategoriesStayStableAndShareOneDetailBudget() {
    let mut report = empty_report();
    let t = Target {
        path: "synthetic/private/rollout.jsonl".into(),
        kind: "codex_session",
        ..Default::default()
    };
    for i in 0..101 {
        discard(
            &mut report,
            &t,
            Discard::new(i + 1, format!("codex runtime event id-{i}"), true)
                .category("codex runtime event"),
        );
    }
    discard(
        &mut report,
        &t,
        Discard::new(
            200,
            "tool verdict has unknown call_id: synthetic-call",
            false,
        )
        .category("tool verdict has unknown call_id"),
    );
    assert_eq!(report["records_excluded"], 101);
    assert_eq!(report["records_discarded"], 1);
    assert_eq!(list(&report["discard_details"]).len(), 100);
    assert_eq!(list(&report["discard_summary"]).len(), 2);
    assert_eq!(report["discard_summary"][0]["count"], 101);
    assert_eq!(
        report["discard_summary"][0]["reason"],
        "codex runtime event"
    );
    assert_eq!(
        report["discard_details"][0]["reason"],
        "codex runtime event id-0"
    );
    assert_eq!(report["discard_details"][0]["by_design"], true);
}

const THREAD: &str = "019aba72-aa57-7d93-a12c-b6e65c0dca6b";
fn split() -> Connection {
    let db = database();
    db.execute_batch(include_str!(
        "../../tests/fixtures/ingest/testdata/codex-stem-split.sql"
    ))
    .unwrap();
    db
}
fn assert_rows(db: &Connection, expected: &[(&str, i64)]) {
    for &(sql, n) in expected {
        assert_eq!(count(db, sql), n, "{sql}");
    }
}
#[test]
fn TestCodexIdentityReservesChildNumbersOnLaterWrites() {
    for ids in [false, true] {
        let mut db = split();
        db.execute_batch(
            r##"INSERT INTO tool_uses(session_id,exchange_number,tool_name,had_error,error_message)
			 VALUES('019aba72-aa57-7d93-a12c-b6e65c0dca60',7,'numbered synthetic call',1,'numbered failure');
			 INSERT INTO thinking_blocks(session_id,exchange_number,full_text)
			 VALUES('019aba72-aa57-7d93-a12c-b6e65c0dca60',8,'unmatched reasoning')"##,
        )
        .unwrap();
        codex::reconcile(&mut db).unwrap();
        for _ in 0..2 {
            let mut session = Session::new(THREAD, "codex");
            for i in 7..9 {
                session.exchanges.push(Exchange {
                    number: Some(i),
                    human: format!("Later prompt {i}"),
                    source_id: if ids {
                        format!("later-prompt-{}", i - 7)
                    } else {
                        String::new()
                    },
                    ..Default::default()
                });
            }
            write(&db, "codex", "codex_history", session);
            assert_rows(
                &db,
                &[
                    ("sessions", 2),
                    ("exchanges", 8),
                    ("tool_uses", 49),
                    ("thinking_blocks", 1),
                    ("exchanges WHERE exchange_number IN (7,8)", 0),
                    (
                        "exchanges WHERE exchange_number=9 AND human_text='Later prompt 7'",
                        1,
                    ),
                    (
                        "exchanges WHERE exchange_number=10 AND human_text='Later prompt 8'",
                        1,
                    ),
                    (
                        "tool_uses WHERE exchange_number=7 AND had_error=1 AND error_message='numbered failure'",
                        1,
                    ),
                    (
                        "thinking_blocks WHERE exchange_number=8 AND full_text='unmatched reasoning'",
                        1,
                    ),
                ],
            );
        }
    }
}
#[test]
fn TestCodexIdentityReferencesAndConflict() {
    for conflict in [false, true] {
        let mut db = split();
        db.execute_batch(
            r##"INSERT INTO tool_uses(session_id,exchange_number,tool_name)
			 VALUES('019aba72-aa57-7d93-a12c-b6e65c0dca60',1,'numbered synthetic call');
			 INSERT INTO thinking_blocks(session_id,exchange_number,full_text)
			 VALUES('019aba72-aa57-7d93-a12c-b6e65c0dca61',1,'synthetic reasoning');
			 INSERT INTO memories(source_session,layer,content,origin)
			 VALUES('019aba72-aa57-7d93-a12c-b6e65c0dca60','pattern','synthetic memory','agent');"##,
        )
        .unwrap();
        db.execute_batch(r##"UPDATE sessions SET metadata=json_set(metadata,'$.timestamp_owners',
			 json('{"1":{"agent_timestamp":{"source":"codex","status":"observed"}},"2":{"agent_timestamp":{"status":"unknown"}}}'))
			 WHERE session_id='019aba72-aa57-7d93-a12c-b6e65c0dca61'"##).unwrap();
        if conflict {
            db.execute_batch(
                r##"UPDATE sessions SET metadata=json_set(metadata,
				 '$.codex_rollout_path','/synthetic/different-rollout.jsonl')
				 WHERE session_id='019aba72-aa57-7d93-a12c-b6e65c0dca60'"##,
            )
            .unwrap();
            assert!(
                codex::reconcile(&mut db)
                    .unwrap_err()
                    .contains("source identity conflicts")
            );
            assert_rows(&db, &[("sessions", 3), ("tool_uses", 49), ("exchanges", 6)]);
            continue;
        }
        codex::reconcile(&mut db).unwrap();
        assert_rows(
            &db,
            &[
                ("exchanges", 6),
                ("tool_uses", 49),
                ("thinking_blocks", 1),
                ("memories", 1),
                (
                    "exchanges WHERE exchange_number=7 AND human_text='Synthetic prompt 1'",
                    1,
                ),
                ("thinking_blocks WHERE exchange_number=7", 1),
                (
                    "memories WHERE source_session='019aba72-aa57-7d93-a12c-b6e65c0dca6b'",
                    1,
                ),
                (
                    "sessions WHERE json_extract(metadata,'$.source_exchange_ids.synthetic-history.exchange_number')=7",
                    1,
                ),
                (
                    "tool_uses WHERE exchange_number=1 AND tool_name='numbered synthetic call'",
                    1,
                ),
                (
                    r#"sessions WHERE json_extract(metadata,'$.timestamp_owners."7".agent_timestamp.status')='observed'"#,
                    1,
                ),
                (
                    r#"sessions WHERE json_extract(metadata,'$.timestamp_owners."2".agent_timestamp.status')='unknown'"#,
                    1,
                ),
                (
                    r#"sessions WHERE json_extract(metadata,'$.timestamp_owners."1"') IS NOT NULL"#,
                    0,
                ),
            ],
        );
    }
}
#[test]
fn TestCodexTurnIdentityIsRecordedPerExchange() {
    let mut db = database();
    let t = Target {
        agent: "codex",
        kind: "codex_session",
        path: "turn-identity.jsonl".into(),
        ..Default::default()
    };
    ingest_source(&mut db,&t,r##"{"type":"session_meta","payload":{"id":"turn-identity"}}
{"type":"turn_context","payload":{"turn_id":"turn-1","model":"gpt-synthetic"}}
{"type":"event_msg","payload":{"type":"user_message","message":"question"}}
{"type":"event_msg","payload":{"type":"task_complete","turn_id":"turn-1","last_agent_message":"answer"}}
"##).unwrap();
    assert_eq!(
        db.query_row(
            r##"SELECT COALESCE(json_extract(metadata, '$.source_turn_ids."1"'), '')
		FROM sessions WHERE session_id = ?"##,
            ["turn-identity"],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "turn-1"
    );
}
#[test]
fn TestCodexHistoryRefreshExactPayloadAliasDoesNotAbort() {
    let mut db = database();
    crate::db::hash_indexes(&db).unwrap();
    db.execute(
        r##"INSERT INTO sessions
		(session_id, source_agent, source_surface, started_at, ended_at,
		 duration_minutes, title, project, metadata, machine)
		VALUES
		(?, 'codex', 'Codex CLI',
		 '2025-11-25T09:57:52Z', '2025-11-25T16:18:52Z', 381, NULL, '.codex', '{}', 'hub'),
		(?, 'codex', NULL,
		 NULL, NULL, NULL, NULL, NULL, '{}', 'hub')"##,
        params![format!("{THREAD}-history-envelope-alias"), THREAD],
    )
    .unwrap();
    let t = Target {
        agent: "codex",
        kind: "codex_history",
        path: ".codex/history.jsonl".into(),
        machine: "hub".into(),
        ..Default::default()
    };
    let history = r##"
{"session_id":%q,"ts":1764064672,"text":"inspect the copied history alias"}
{"session_id":%q,"ts":1764087532,"text":"verify the copied history alias"}
"##
    .replace("%q", &json!(THREAD).to_string());
    ingest_source(&mut db, &t, &history).unwrap();
    assert_eq!(
        count(&db, &format!("exchanges WHERE session_id='{THREAD}'")),
        2
    );
    assert_eq!(
        db.query_row(
            r##"SELECT ended_at, duration_minutes
		FROM sessions WHERE session_id = ?"##,
            [THREAD],
            |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<i64>>(1)?))
        )
        .unwrap(),
        (None, None)
    );
}
#[path = "harvest.rs"]
mod harvest;
