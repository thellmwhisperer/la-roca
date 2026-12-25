use super::lab::Home;
use serde_json::json;
const ID: &str = "99999999-8888-7777-6666-555555555555";
fn session(h: &Home, id: &str, cwd: &str) -> String {
    let encoded: String = cwd
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let dir = format!(".claude/projects/{encoded}");
    h.file(&format!("{dir}/{id}.jsonl"),format!("{}\n{}\n",json!({"type":"user","timestamp":"2026-08-01T10:00:00Z","cwd":cwd,"message":{"content":"question"}}),json!({"type":"assistant","timestamp":"2026-08-01T10:00:01Z","message":{"content":[{"type":"text","text":"answer"}]}})));
    dir
}
fn attributed(h: &Home, cwd: &str) {
    let base = session(h, ID, cwd);
    h.file(
        &format!("{base}/memory/fact.md"),
        "---\nname: fact\ntype: project\n---\nA synthetic attributed fact.\n",
    );
}
#[test]
fn TestClaudeCwdAttributionNamesAPunctuationBearingProject() {
    let h = Home::new();
    h.init();
    attributed(&h, "/w/.treehouse/Here comes the sun");
    let report = h.ingest();
    assert_eq!(report["delta"]["memories"], 1);
    assert_eq!(
        h.count(
            "memories WHERE project='Here comes the sun' AND content='A synthetic attributed fact.'"
        ),
        1
    );
    assert_eq!(
        h.count(&format!(
            "sessions WHERE project='Here comes the sun' AND session_id='{ID}'"
        )),
        1
    );
}
#[test]
fn TestClaudeCwdAttributionOutranksTheConfigMapping() {
    let h = Home::new();
    h.init();
    attributed(&h, "/w/demo/project");
    h.file(".claude.json", r#"{"projects":{"/w/demo-project":{}}}"#);
    h.ingest();
    assert_eq!(
        h.count("memories WHERE project='project' AND content='A synthetic attributed fact.'"),
        1
    );
}
#[test]
fn TestRemoteSourceRootsIngestByMachine() {
    let h = Home::new();
    h.init();
    let remote = Home::new();
    h.file(
        ".roca/config.toml",
        format!(
            "[defaults]\nworkspace_roots=['/w']\n[[sources.remote]]\nmachine='mini'\nroot='{}'",
            remote.0.display()
        ),
    );
    session(&h, ID, "/w/demo");
    attributed(&remote, "/w/demo");
    remote.file(".grok/memtrace/trace.jsonl", "{}\n");
    let first = h.ingest();
    assert_eq!(first["errors"], 0);
    for k in ["claude_memory_files", "grok_memtrace_files"] {
        assert_eq!(first["scanned"][k], 0);
    }
    assert_eq!(h.count("memories"), 0);
    let verify = || {
        assert_eq!(h.count("sessions"), 2);
        for (q, prefix) in [("='mini'", "mini/"), ("<>'mini'", "")] {
            assert_eq!(
                h.count(&format!(
                    "sessions WHERE machine{q} AND session_id='{prefix}{ID}'"
                )),
                1
            );
            assert_eq!(
                h.count(&format!(
                    "exchanges WHERE machine{q} AND session_id='{prefix}{ID}'"
                )),
                1
            );
        }
    };
    verify();
    let later = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    session(&remote, later, "/w/demo");
    h.file(".roca/config.toml", "[defaults]\nworkspace_roots=['/w']");
    assert_eq!(h.ingest()["errors"], 0);
    verify();
    assert_eq!(
        h.count(&format!("sessions WHERE session_id LIKE '%{later}'")),
        0
    );
}
#[test]
fn TestQwenCodeAndGLMIngestIsReportedAndIdempotent() {
    let h = Home::new();
    h.init();
    h.file(
        ".qwen/projects/-synthetic-orbit/chats/fixture-qwen.jsonl",
        include_bytes!(
            "../../tests/fixtures/parsers/testdata/conformance/qwen-code-session/session.data"
        ),
    );
    h.file(
        ".glm/skills/synthetic-compass/SKILL.md",
        include_bytes!("../../tests/fixtures/parsers/testdata/conformance/glm-skill/skill.data"),
    );
    let first = h.ingest();
    assert_eq!(h.count("sessions WHERE source_agent='qwen-code'"), 1);
    assert_eq!(h.count("memories WHERE source_agent='glm'"), 1);
    assert_eq!(
        h.count("exchanges WHERE session_id='fixture-qwen' AND model='synthetic-lab/Quartz-7B'"),
        1
    );
    let second = h.ingest();
    assert_eq!(second["files_read"], 0);
    assert!(
        second["delta"]
            .as_object()
            .unwrap()
            .values()
            .all(|v| v == 0)
    );
    for k in ["qwen_code_files", "glm_skill_files"] {
        assert_eq!(first["scanned"][k], 1);
        assert_eq!(second["scanned"][k], 1);
    }
}

fn seeded(h: &Home, path: &str, sql: &str) -> std::path::PathBuf {
    let path = h.file(path, []);
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(sql)
        .unwrap();
    path
}
fn quiet(report: &serde_json::Value) {
    assert_eq!(report["files_read"], 0);
    assert!(
        report["delta"]
            .as_object()
            .unwrap()
            .values()
            .all(|n| n == 0),
        "{report}"
    );
}
#[test]
fn TestZCodeIngestWritesCorpusProvenanceAndFileStateIncrementally() {
    let h = Home::new();
    h.init();
    let path = seeded(
        &h,
        ".zcode/cli/db/db.sqlite",
        include_str!("../../tests/fixtures/ingest/testdata/zcode-content.sql"),
    );
    let first = h.ingest();
    assert_eq!(first["detected_agents"], json!(["zcode"]));
    assert_eq!(first["roots"]["zcode_db"], json!(path));
    for (sql, want) in [
        (
            r##"SELECT COUNT(*) FROM sessions WHERE session_id = 'zcode:synthetic-zcode-session'
		  AND source_agent = 'zcode' AND source_surface = 'ZCode'"##,
            1,
        ),
        (
            r##"SELECT COUNT(*) FROM exchanges WHERE session_id = 'zcode:synthetic-zcode-session'"##,
            3,
        ),
        (
            r##"SELECT COUNT(*) FROM exchanges WHERE session_id = 'zcode:synthetic-zcode-session'
		  AND COALESCE(model, '') = ''"##,
            0,
        ),
        (
            r##"SELECT COUNT(*) FROM thinking_blocks WHERE session_id = 'zcode:synthetic-zcode-session'"##,
            1,
        ),
        (
            r##"SELECT COUNT(*) FROM tool_uses WHERE session_id = 'zcode:synthetic-zcode-session'"##,
            2,
        ),
    ] {
        assert_eq!(h.value::<i64>(sql), want, "{sql}");
    }
    let db = h.corpus();
    let path = path.to_str().unwrap();
    assert_eq!(db.query_row(r##"SELECT COUNT(*) FROM ingest_file_state WHERE path = ? AND source_kind = 'zcode_database'
		  AND source_agent = 'zcode'"##,[path],|r|r.get::<_,i64>(0)).unwrap(),1);
    assert!(
        db.query_row(
            r##"SELECT fingerprint FROM ingest_file_state WHERE path = ?"##,
            [path],
            |r| r.get::<_, String>(0)
        )
        .unwrap()
        .ends_with(":parser:zcode-3.10.2-v1")
    );
    let second = h.ingest();
    quiet(&second);
    assert_eq!(second["files_skipped"], 1);
    for report in [first, second] {
        let c = &report["message_coverage"]["zcode"];
        assert_eq!(c["seen"], 8);
        assert_eq!(c["converted"], 3);
    }
}
#[test]
fn TestOpenCodeConvertsEachFinishedMessageAndItsContent() {
    let h = Home::new();
    h.init();
    seeded(
        &h,
        ".local/share/opencode/opencode.db",
        include_str!("../../tests/fixtures/ingest/testdata/opencode-content.sql"),
    );
    let first = h.ingest();
    let second = h.ingest();
    quiet(&second);
    assert_eq!(second["files_skipped"], 1);
    for report in [first, second] {
        let c = &report["message_coverage"]["opencode"];
        assert_eq!(
            *c,
            json!({"seen":7,"converted":5,"skipped_by_reason":{"assistant message still being written":1,"unsupported message role: system":1}})
        );
    }
    assert_eq!(
        h.column("SELECT coalesce(model,'') FROM exchanges ORDER BY exchange_number"),
        [
            "",
            "synthetic-model-a",
            "synthetic-model-b",
            "synthetic-model-c",
            "synthetic-model-d"
        ]
    );
    assert_eq!(
        h.count("exchanges WHERE human_text='map the synthetic beacon' AND agent_text IS NULL"),
        1
    );
    let first = h.value::<String>("SELECT agent_text FROM exchanges WHERE exchange_number=2");
    for phrase in [
        "the beacon is mapped",
        "synthetic/beacon.txt",
        "synthetic-patch-hash",
    ] {
        assert!(first.contains(phrase));
    }
    assert_eq!(h.column("SELECT coalesce(agent_text,'') FROM exchanges WHERE exchange_number>2 ORDER BY exchange_number"),["a second independent answer","","[tool write]"]);
    assert_eq!(
        h.column("SELECT full_text FROM thinking_blocks"),
        ["follow the invented coordinates"]
    );
    assert_eq!(
        h.count(&format!(
            "tool_uses WHERE tool_name='grep' AND tool_params_summary='{}'",
            r##"{"pattern":"synthetic beacon"}"##
        )),
        1
    );
    assert_eq!(
        h.count("tool_uses WHERE had_error=1 AND error_message='invented missing file'"),
        1
    );
    assert_eq!(h.count("tool_uses WHERE tool_name='write'"), 1);
    let meta = h.value::<String>("SELECT metadata FROM sessions");
    let doc = serde_json::from_str::<serde_json::Value>(&meta).unwrap();
    for phrase in ["verify the invented map", "archive the synthetic beacon"] {
        assert!(doc["todos"].to_string().contains(phrase), "{meta}");
    }
    assert_eq!(doc["todos"][0]["position"], 0);
    assert!(!meta.contains("MUST-NOT-LAND"));
    let raw = rusqlite::Connection::open(h.0.join(".local/share/opencode/opencode.db")).unwrap();
    raw.execute("INSERT INTO session SELECT 'structured',project_id,NULL,directory,version,time_created+6000,time_updated+6000,agent FROM session",[]).unwrap();
    raw.execute(
        "INSERT INTO message VALUES('answer','structured',10,20,?)",
        [r#"{"role":"assistant","time":{"completed":20}}"#],
    )
    .unwrap();
    raw.execute(
        "INSERT INTO part VALUES('new','answer','structured',10,20,?)",
        [format!(
            r#"{{"type":"tool","tool":"read","state":{}}}"#,
            r##"{"status":"error","error":{"message":"invented structured failure"}}"##
        )],
    )
    .unwrap();
    raw.execute_batch("ALTER TABLE session RENAME TO saved;CREATE TABLE session AS SELECT * FROM saved UNION ALL SELECT * FROM saved WHERE id='structured'").unwrap();
    let next = h.ingest();
    assert_eq!(h.count("sessions"), 2);
    assert_eq!(
        h.count(&format!(
            "tool_uses WHERE error_message='{}'",
            r##"{"message":"invented structured failure"}"##
        )),
        1
    );
    assert!(
        next["discard_details"]
            .to_string()
            .contains("duplicate session")
    );
}

fn bot(h: &Home) {
    h.init();
    h.file(
        ".roca/config.toml",
        "[defaults]\nopencode_telegram_bot_logs='~/bot-logs'\n",
    );
    seeded(
        h,
        ".local/share/opencode/opencode.db",
        &include_str!("../../tests/fixtures/ingest/testdata/opencode-content.sql")
            .replace("synthetic-opencode-session", "ses_synthetic_telegram"),
    );
}
#[test]
fn TestOpenCodeTelegramBotEnrichmentIsDurableAndIdempotent() {
    let h = Home::new();
    bot(&h);
    let initial = "[2026-08-18T00:30:00Z] [Bot] Created new session via /new command: id=ses_synthetic_telegram, title=Synthetic route\n[2026-08-18T00:31:00Z] [Bot] Unknown session: id=ses_synthetic_absent\n";
    let path = h.file("bot-logs/bot-2026-08-18.log", initial);
    let first = h.ingest();
    assert_eq!(first["errors"], 0);
    let channel = || {
        let (v, s) = h
            .corpus()
            .query_row(
                r##"
			SELECT json_extract(metadata, '$.channel'), source_surface
			FROM sessions
			WHERE session_id = 'opencode:ses_synthetic_telegram'"##,
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .unwrap();
        assert_eq!(v, "telegram");
        assert_eq!(s, "OpenCode");
        assert_eq!(
            h.value::<i64>(
                r##"SELECT COUNT(*) FROM sessions
		WHERE session_id = 'opencode:ses_synthetic_absent'"##
            ),
            0
        );
    };
    let evidence = |p: &std::path::Path, d: &str| {
        assert_eq!(
            h.corpus()
                .query_row(
                    r##"
		SELECT COUNT(*)
		FROM sessions,
		     json_each(json_extract(metadata,
		       '$.channel_provenance.opencode_telegram_bot.evidence'))
		WHERE session_id = 'opencode:ses_synthetic_telegram'
		  AND json_extract(value, '$.log_file') = ?
		  AND json_extract(value, '$.line_date') = ?"##,
                    [p.to_str().unwrap(), d],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            1
        )
    };
    let count = || {
        h.value::<i64>(
            r##"
		SELECT COUNT(*)
		FROM sessions,
		     json_each(json_extract(metadata,
		       '$.channel_provenance.opencode_telegram_bot.evidence'))
		WHERE session_id = 'opencode:ses_synthetic_telegram'"##,
        )
    };
    channel();
    evidence(&path, "2026-08-18T00:30:00Z");
    quiet(&h.ingest());
    std::fs::write(
        &path,
        format!(
            "{initial}[2026-08-18T02:15:00Z] [Bot] Reusing session: id=ses_synthetic_telegram\n"
        ),
    )
    .unwrap();
    assert_eq!(h.ingest()["files_read"], 1);
    assert_eq!(count(), 2);
    evidence(&path, "2026-08-18T02:15:00Z");
    let next = h.file(
        "bot-logs/bot-2026-08-19.log",
        "[2026-08-19T01:45:00Z] [Bot] Using existing session: id=ses_synthetic_telegram\n",
    );
    assert_eq!(h.ingest()["files_read"], 1);
    assert_eq!(count(), 3);
    evidence(&next, "2026-08-19T01:45:00Z");
    std::fs::remove_file(path).unwrap();
    assert_eq!(h.ingest()["files_read"], 1);
    assert_eq!(count(), 3);
    std::fs::remove_file(next).unwrap();
    std::fs::remove_dir(h.0.join("bot-logs")).unwrap();
    let rotated = h.ingest();
    assert_eq!(rotated["errors"], 0);
    channel();
    assert_eq!(count(), 3);
    assert!(
        rotated["coverage"]["files"]
            .to_string()
            .contains("OpenCode Telegram bot logs are absent")
    );
}
#[test]
fn TestOpenCodeTelegramBotAbsentLogsAreNamedCoverageExclusion() {
    let h = Home::new();
    bot(&h);
    for empty in [false, true] {
        if empty {
            h.file("bot-logs/service.log", "synthetic non-bot log\n");
        }
        let report = h.run(&["ingest", "--dry-run"]);
        assert_eq!(report["scanned"]["opencode_telegram_bot_logs"], 0);
        assert!(
            report["coverage"]["files"]
                .to_string()
                .contains("OpenCode Telegram bot logs are absent")
        );
    }
}

const GLOBAL: &str = "Library/Application Support/Cursor/User/globalStorage/state.vscdb";
const CHAT: &str =
    ".cursor/chats/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/11111111-aaaa-7bbb-8ccc-222222222222";
fn ingested_cursor(h: &Home, store: bool) {
    let r = h.ingest();
    assert_eq!(r["errors"], 0);
    assert_eq!(
        r["scanned"][if store {
            "cursor_store_files"
        } else {
            "cursor_database_files"
        }],
        1
    );
    let counts = &r["sources"]["cursor"];
    for (k, w) in [
        ("sessions", 1),
        ("exchanges", 2),
        ("tool_uses", 1),
        ("thinking_blocks", 1),
    ] {
        assert_eq!(counts[k], w);
    }
    assert_eq!(r["records_excluded"], if store { 2 } else { 4 });
    assert_eq!(r["records_discarded"], 0);
    let second = h.ingest();
    quiet(&second);
    assert_eq!(second["files_skipped"], 1);
}
#[test]
fn TestCursorIngestReportsCoverageAndIsIdempotent() {
    let h = Home::new();
    h.init();
    h.file(
        GLOBAL,
        include_bytes!(
            "../../tests/fixtures/parsers/testdata/conformance/cursor-database/state.vscdb"
        ),
    );
    ingested_cursor(&h, false);
    let model = h
        .corpus()
        .query_row(
            r##"SELECT e.model, s.source_surface FROM exchanges e
		JOIN sessions s ON s.session_id = e.session_id
		WHERE e.session_id = 'cursor:11111111-2222-3333-4444-555555555555'
		AND e.exchange_number = 1"##,
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .unwrap();
    assert_eq!(model, ("fixture-cursor-model".into(), "Cursor".into()));
    assert!(
        h.value::<Option<String>>(
            r##"SELECT model FROM exchanges
		WHERE session_id = 'cursor:11111111-2222-3333-4444-555555555555'
		AND exchange_number = 2"##
        )
        .is_none()
    );
}
#[test]
fn TestCursorStoreIngestReportsCoverageAndIsIdempotent() {
    let h = Home::new();
    h.init();
    h.file(
        &format!("{CHAT}/store.db"),
        include_bytes!("../../tests/fixtures/parsers/testdata/conformance/cursor-store/store.db"),
    );
    h.file(
        &format!("{CHAT}/meta.json"),
        include_bytes!("../../tests/fixtures/parsers/testdata/conformance/cursor-store/meta.json"),
    );
    ingested_cursor(&h, true);
    let data = h
        .corpus()
        .query_row(
            r##"SELECT e.model, s.source_surface, s.project, s.title
		FROM exchanges e JOIN sessions s ON s.session_id = e.session_id
		WHERE e.session_id = ?
		AND e.exchange_number = 1"##,
            [format!(
                "cursor:11111111-aaaa-4bbb-8ccc-{:012}",
                222_222_222_222u64
            )],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        data,
        (
            None,
            "Cursor".into(),
            "harbor".into(),
            "Synthetic harbor session".into()
        )
    );
}
#[test]
fn TestCursorRegistrationDeclaresTheDatabaseStoreAndCorpusDestination() {
    let h = Home::new();
    h.init();
    for path in [
        GLOBAL,
        "Library/Application Support/Cursor/User/workspaceStorage/abc/state.vscdb",
        ".cursor/ai-tracking/ai-code-tracking.db",
    ] {
        h.file(
            path,
            include_bytes!(
                "../../tests/fixtures/parsers/testdata/conformance/cursor-database/state.vscdb"
            ),
        );
    }
    let r = h.ingest();
    assert_eq!(r["scanned"]["cursor_database_files"], 3);
    assert_eq!(
        h.count("sessions WHERE source_agent='cursor' AND source_surface='Cursor'"),
        1
    );
    assert_eq!(h.count("ingest_file_state WHERE source_kind='cursor_database' AND source_agent='cursor' AND fingerprint LIKE '%:parser:cursor-database-%'"),3);
}
#[test]
fn TestCursorStoreRegistrationDeclaresTheAgentHomeAndCorpusDestination() {
    let h = Home::new();
    h.init();
    h.file(
        &format!("{CHAT}/store.db"),
        include_bytes!("../../tests/fixtures/parsers/testdata/conformance/cursor-store/store.db"),
    );
    let r = h.ingest();
    assert_eq!(r["scanned"]["cursor_store_files"], 1);
    assert_eq!(
        h.count("sessions WHERE source_agent='cursor' AND source_surface='Cursor'"),
        1
    );
    assert_eq!(h.count("ingest_file_state WHERE path LIKE '%/store.db' AND source_kind='cursor_store' AND source_agent='cursor' AND fingerprint LIKE '%:parser:cursor-store-%'"),1);
}
