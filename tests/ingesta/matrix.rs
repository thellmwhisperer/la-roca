use super::lab::Home;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::fs;
const CLAUDE: &str = ".claude/projects/-w-demo/11111111-2222-3333-4444-555555555555.jsonl";
const CODEX: &str = ".codex/sessions/2026/08/01/rollout-abc.jsonl";
fn matrix() -> Home {
    let h = Home::new();
    h.init();
    h.file(".roca/config.toml","[defaults]\nworkspace_roots=['/w']\nclaude_desktop_sessions_root='~/desktop'\ncowork_sessions_root='~/cowork'\n");
    for (path, data) in [
        (
            "web/conversations.json",
            include_str!("fixtures/matrix/web.data"),
        ),
        (
            "web/memories.json",
            include_str!("fixtures/matrix/memory.data"),
        ),
        (CLAUDE, include_str!("fixtures/matrix/claude.data")),
        (
            ".claude/projects/-w-demo/memory/note.md",
            "---\nname: the-matrix\ntype: project\n---\nThe ingest matrix has nine sources.\n",
        ),
        (
            ".claude/projects/-w-demo/memory/MEMORY.md",
            "- [note](note.md)\n",
        ),
        (
            ".claude/projects/-w-demo/11111111-2222-3333-4444-555555555555/subagents/child-1.jsonl",
            include_str!("fixtures/matrix/subagent.data"),
        ),
        (".claude/CLAUDE.md", "# Global\n\nAlways TDD.\n"),
        (".codex/AGENTS.md", "# Codex\n\nTest first.\n"),
        (
            "w/demo/AGENTS.md",
            "# demo\n\nRead the specification first.\n",
        ),
        (CODEX, include_str!("fixtures/matrix/codex.data")),
        (
            ".codex/memories/one.md",
            "Remember the idempotency contract.\n",
        ),
        (
            ".codex/rules/custom.rules",
            "do not rewrite normalized data\n",
        ),
        (".codex/rules/default.rules", "this one is not ingested\n"),
        (
            ".codex/skills/measure/SKILL.md",
            "Measure before judging.\n",
        ),
        (
            "desktop/session.json",
            include_str!("fixtures/matrix/desktop.data"),
        ),
        (
            "cowork/cw.json",
            include_str!("fixtures/matrix/cowork.data"),
        ),
        (
            "cowork/cw/audit.jsonl",
            include_str!("fixtures/matrix/audit.data"),
        ),
        (
            ".pi/agent/sessions/-w-demo/session.jsonl",
            include_str!("fixtures/matrix/pi.data"),
        ),
        (
            ".grok/sessions/%2Fw%2Fdemo/22222222-3333-4444-5555-666666666666/summary.json",
            include_str!("fixtures/matrix/grok.data"),
        ),
        (
            ".grok/sessions/%2Fw%2Fdemo/22222222-3333-4444-5555-666666666666/updates.jsonl",
            include_str!("fixtures/matrix/updates.data"),
        ),
    ] {
        h.file(path, data);
    }
    for (path, ddl) in [
        (
            ".local/share/opencode/opencode.db",
            include_str!("fixtures/matrix/opencode.sql"),
        ),
        (
            ".hermes/state.db",
            include_str!("fixtures/matrix/hermes.sql"),
        ),
    ] {
        Connection::open(h.file(path, []))
            .unwrap()
            .execute_batch(ddl)
            .unwrap();
    }
    h
}
fn run(h: &Home) -> Value {
    let r = h.raw(&["ingest", "web"]);
    let v: Value = serde_json::from_slice(&r.stdout).unwrap_or_else(|e| panic!("{e}: {r:?}"));
    assert!(r.status.success(), "{v}");
    v
}
fn zero(r: &Value) {
    assert_eq!(
        r["delta"],
        json!({"memories":0,"sessions":0,"exchanges":0,"tool_uses":0,"thinking_blocks":0})
    );
}
fn snapshot(h: &Home) -> Vec<Vec<rusqlite::types::Value>> {
    let db = h.corpus();
    let mut all = vec![];
    for sql in [
        r##"SELECT session_id, COALESCE(source_agent,''), COALESCE(project,''),
		        COALESCE(started_at,''), COALESCE(ended_at,''), COALESCE(duration_minutes,-1),
		        COALESCE(title,''), COALESCE(metadata,'') FROM sessions ORDER BY session_id"##,
        r##"SELECT session_id, COALESCE(exchange_number,-1), COALESCE(human_text,''),
		        COALESCE(agent_text,''), COALESCE(human_timestamp,''), COALESCE(agent_timestamp,''),
		        COALESCE(response_latency_ms,-1), is_after_compaction FROM exchanges
		 ORDER BY session_id, exchange_number"##,
        r##"SELECT session_id, COALESCE(exchange_number,-1), full_text, word_count
		 FROM thinking_blocks ORDER BY session_id, exchange_number, full_text"##,
        r##"SELECT session_id, COALESCE(exchange_number,-1), tool_name,
		        COALESCE(tool_params_summary,''), had_error FROM tool_uses
		 ORDER BY session_id, exchange_number, tool_name"##,
        r##"SELECT layer, content, COALESCE(metadata,''), origin, COALESCE(source_agent,''),
		        COALESCE(project,''), status FROM memories ORDER BY content"##,
    ] {
        let mut stmt = db.prepare(sql).unwrap();
        let n = stmt.column_count();
        let mut rows = stmt.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            all.push((0..n).map(|i| row.get(i).unwrap()).collect());
        }
    }
    all
}
#[test]
fn TestTheWholeMatrixIsIngested() {
    let h = matrix();
    let r = run(&h);
    assert_eq!(r["errors"], 0);
    for (key, want) in [
        ("claude_memory_files", 2),
        ("codex_files", 3),
        ("session_files", 1),
        ("codex_session_files", 1),
        ("claude_desktop_files", 1),
        ("cowork_files", 2),
        ("subagent_files", 1),
        ("pi_session_files", 1),
        ("grok_session_files", 2),
        ("opencode_databases", 1),
        ("opencode_telegram_bot_logs", 0),
        ("hermes_databases", 1),
        ("claude_web_export_files", 2),
    ] {
        assert_eq!(r["scanned"][key], want, "{key}: {}", r["scanned"]);
    }
    for agent in [
        "claude",
        "claude-desktop",
        "claude-web",
        "cowork",
        "codex",
        "pi",
        "opencode",
        "hermes",
        "grok",
    ] {
        let c = &r["sources"][agent];
        assert!(
            ["sessions", "sessions_updated", "memories_inserted"]
                .iter()
                .any(|k| c[*k].as_i64().unwrap_or_default() > 0),
            "{agent}: {c}"
        );
    }
    assert_eq!(r["delta"]["sessions"], 10, "{}", r["sources"]);
    assert_eq!(r["delta"]["memories"], 4);
    assert_eq!(r["files_excluded"], 4);
    assert_eq!(r["records_excluded"], 6, "{}", r["discard_summary"]);
    assert_eq!(r["records_discarded"], 0);
    for table in [
        "memories WHERE source_agent='config'",
        r##"memories WHERE content LIKE '%Always TDD%'"##,
        r##"memories WHERE content LIKE '%Measure before judging%'"##,
        r##"exchanges WHERE session_id = 'h2'"##,
    ] {
        assert_eq!(h.count(table), 0, "{table}");
    }
    for kind in ["exchanges", "thinking_blocks", "tool_uses"] {
        assert!(r["delta"][kind].as_i64().unwrap() > 0);
    }
    let projects = h.column(r##"SELECT DISTINCT COALESCE(project, '') FROM sessions ORDER BY 1"##);
    assert!(
        projects
            .iter()
            .all(|p| !p.starts_with('-') && !p.contains('/'))
    );
    assert!(projects.iter().any(|p| p == "demo"));
    assert!(
        !h.column(r##"SELECT tool_name FROM tool_uses ORDER BY tool_name"##)
            .is_empty()
    );
    assert!(
        h.column(r##"SELECT session_id FROM sessions"##)
            .iter()
            .any(|p| p == "h2")
    );
    assert_eq!(r["exchanges_deferred"], 1);
    assert_eq!(r["seen"]["hermes"], json!({"sessions":2,"messages":4}));
}
#[test]
fn TestASecondPassOverTheSameDiskChangesNothing() {
    let h = matrix();
    let r = run(&h);
    let first = snapshot(&h);
    assert!(r["files_read"].as_i64().unwrap() > 0);
    let again = run(&h);
    zero(&again);
    assert_eq!(first, snapshot(&h));
    assert_eq!(again["files_read"], 0);
    assert_eq!(again["files_skipped"], r["files_read"]);
    assert_eq!(again["errors"], 0);
    let seen = again["files_seen"].as_i64().unwrap();
    assert_eq!(
        seen,
        again["files_skipped"].as_i64().unwrap() + again["files_excluded"].as_i64().unwrap()
    );
    assert_eq!(
        seen,
        again["file_coverage"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["count"].as_i64().unwrap())
            .sum::<i64>()
    );
}
#[test]
fn TestEveryPathOfEverySourceIsFingerprinted() {
    let h = matrix();
    let r = run(&h);
    assert_eq!(r["files_read"],h.value::<i64>(r##"SELECT COUNT(*) FROM ingest_file_state WHERE fingerprint IS NOT NULL AND fingerprint <> ''"##));
    let kinds = h.column(r##"SELECT DISTINCT source_kind FROM ingest_file_state ORDER BY 1"##);
    for name in [
        "claude_memory",
        "claude_session",
        "codex_file",
        "codex_session",
        "cowork_audit",
        "grok_session",
        "grok_session_metadata",
        "hermes_database",
        "opencode_database",
        "pi_session",
        "session_metadata",
        "subagent",
    ] {
        assert!(kinds.iter().any(|k| k == name), "{name}");
    }
}
#[test]
fn TestAGrownTranscriptOnlyAddsWhatIsNew() {
    let h = matrix();
    run(&h);
    let before = h.count("exchanges");
    h.file(CLAUDE,[include_str!("fixtures/matrix/claude.data"),r##"
{"type":"user","timestamp":"2026-08-01T10:05:00Z","message":{"content":[{"type":"text","text":"and the verification"}]}}
{"type":"assistant","timestamp":"2026-08-01T10:05:01Z","message":{"content":[{"type":"text","text":"against a synthetic tree"}]}}
"##].concat());
    let r = run(&h);
    assert_eq!(r["delta"]["exchanges"], 1);
    assert_eq!(h.count("exchanges"), before + 1);
    assert_eq!(r["files_read"], 1);
}
#[test]
fn TestAGrowingSourceExchangeReplacesItsIdentityInsteadOfAppending() {
    let h = matrix();
    run(&h);
    let id = "22222222-3333-4444-5555-666666666666";
    let change = |answer: &str, thought: &str| {
        h.file(
            &format!(".claude/projects/-w-demo/{id}.jsonl"),
            [
                r##"{"type":"user","message":{"content":"run the fixture"}}
{"type":"assistant","message":{"content":[{"type":"thinking","thinking":""##,
                thought,
                r##""},{"type":"text","text":""##,
                answer,
                r##""}]}}
"##,
            ]
            .concat(),
        );
        run(&h)
    };
    change("partial", "partial thought");
    let r = change("complete answer", "complete thought");
    zero(&r);
    assert_eq!(r["files_read"], 1);
    for sql in [
        r##"SELECT COUNT(*) FROM exchanges
		WHERE session_id=? AND exchange_number=1 AND agent_text='complete answer'"##,
        r##"SELECT COUNT(*) FROM thinking_blocks
		WHERE session_id=? AND exchange_number=1 AND full_text='complete thought'"##,
    ] {
        assert_eq!(
            h.corpus()
                .query_row(sql, [id], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
    assert_eq!(
        h.count(&format!("thinking_blocks WHERE session_id='{id}'")),
        1
    );
}
#[test]
fn TestAGrowingSessionDoesNotCopyAThinkingBlockWhenPositionWouldMove() {
    let h = matrix();
    run(&h);
    let id = "33333333-4444-5555-6666-777777777777";
    let thought = "keep this thought";
    let prefix = [
        r##"{"type":"user","message":{"content":"first"}}
{"type":"assistant","message":{"content":[{"type":"thinking","thinking":""##,
        thought,
        r##""},{"type":"text","text":"first answer"}]}}
"##,
    ]
    .concat();
    let path = format!(".claude/projects/-w-demo/{id}.jsonl");
    h.file(&path, &prefix);
    run(&h);
    h.file(
        &path,
        prefix
            + r##"{"type":"user","message":{"content":"second"}}
{"type":"assistant","message":{"content":[{"type":"text","text":"second answer"}]}}
"##,
    );
    assert_eq!(run(&h)["errors"], 0);
    let db = h.corpus();
    assert_eq!(
        db.query_row(
            r##"SELECT COUNT(*) FROM thinking_blocks
		WHERE session_id=? AND exchange_number=1 AND full_text=?"##,
            params![id, thought],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            r##"SELECT position_in_session FROM thinking_blocks
		WHERE session_id=? AND exchange_number=1 AND full_text=?"##,
            params![id, thought],
            |r| r.get::<_, f64>(0)
        )
        .unwrap(),
        0.5
    );
}
#[test]
fn TestTheSameSessionReachedAgainLeavesNoDuplicateRows() {
    let h = matrix();
    run(&h);
    let old = snapshot(&h);
    let dupes = || {
        h.value::<i64>(
            r##"
		SELECT COUNT(*) FROM (
		  SELECT session_id, human_text, agent_text FROM exchanges
		  WHERE COALESCE(human_text,'') <> '' OR COALESCE(agent_text,'') <> ''
		  GROUP BY session_id, human_text, agent_text HAVING COUNT(*) > 1)"##,
        )
    };
    let n = dupes();
    assert_eq!(run(&h)["files_read"], 0);
    assert_eq!(snapshot(&h), old);
    assert_eq!(dupes(), n);
    let data = fs::read(h.0.join(CLAUDE)).unwrap();
    h.file(CLAUDE, &data);
    assert_ne!(run(&h)["files_read"], 0);
    assert_eq!(snapshot(&h), old);
    assert_eq!(dupes(), n);
    h.file(&CLAUDE.replace("-w-demo", "-w-second"), data);
    assert_ne!(run(&h)["files_read"], 0);
    assert_eq!(snapshot(&h), old);
    assert_eq!(dupes(), n);
}
#[test]
fn TestTheDryRunWritesNothingAndAnswersHonestly() {
    let h = matrix();
    let before = snapshot(&h);
    let dry = || h.run(&["ingest", "web", "--dry-run"]);
    let r = dry();
    assert_eq!(r["dry_run"], true);
    zero(&r);
    assert_eq!(snapshot(&h), before);
    assert_eq!(h.count("ingest_file_state"), 0);
    assert_ne!(r["files_read"], 0);
    assert_ne!(r["scanned"]["claude_memory_files"], 0);
    run(&h);
    assert_eq!(dry()["files_read"], 0);
}

fn report(h: &Home) -> Value {
    let out = h.raw(&["ingest", "web"]);
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{out:?} {e}"))
}
#[cfg(unix)]
fn sidecar_error(h: &Home) -> Option<Value> {
    use std::os::unix::fs::PermissionsExt;
    let path = h.0.join("cowork/cw.json");
    fs::set_permissions(&path, fs::Permissions::from_mode(0)).unwrap();
    if fs::read(path).is_ok() {
        return None;
    }
    Some(report(h))
}
#[cfg(unix)]
#[test]
fn TestUnreadableCoworkSidecarIsCountedPerFile() {
    let h = matrix();
    let Some(r) = sidecar_error(&h) else { return };
    assert!(r["errors"].as_i64().unwrap() > 0);
    assert!(
        r["error_details"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["path"] == json!(h.0.join("cowork/cw.json"))
                && e["parser"] == "session_metadata"
                && e["error"].as_str().is_some_and(|s| !s.is_empty()))
    );
}
#[cfg(unix)]
#[test]
fn TestUnreadableCoworkSidecarStillCountsTheTranscriptIngested() {
    let h = matrix();
    let Some(r) = sidecar_error(&h) else { return };
    assert_eq!(h.count("sessions WHERE session_id='cowork-1'"), 1);
    assert!(
        !r["coverage"]["details"]
            .as_array()
            .unwrap()
            .iter()
            .any(
                |detail| detail["path"] == json!(h.0.join("cowork/cw/audit.jsonl"))
                    && detail["reason"] == "read or parse failed"
            )
    );
}
#[test]
fn TestTheDryRunAnswersOverADatabaseItCannotRead() {
    let h = matrix();
    h.corpus()
        .execute_batch("DROP TABLE ingest_file_state")
        .unwrap();
    let r = h.run(&["ingest", "web", "--dry-run"]);
    assert!(r["files_read"].as_u64().unwrap() > 0);
    assert!(r["warnings"].to_string().contains("ingest state"));
}
#[test]
fn TestOneBadFileIsIsolatedAndNamed() {
    let h = matrix();
    h.file(
        ".claude/projects/-w-demo/11111111-2222-3333-4444-555555555555/subagents/foreign.jsonl",
        r##"{"event":"turn","payload":{"role":"user","text":"something else"}}"##,
    );
    let r = report(&h);
    assert_eq!(r["errors"], 1);
    assert!(
        r["error_details"][0]["path"]
            .as_str()
            .unwrap()
            .ends_with("foreign.jsonl")
    );
    assert_ne!(r["delta"]["sessions"], 0);
    assert!(!h.value::<String>(r##"SELECT COALESCE(last_error,'') FROM ingest_file_state WHERE path LIKE '%foreign.jsonl'"##).is_empty());
    assert_eq!(report(&h)["files_read"], 1);
}
#[test]
fn TestAnAmbiguousProjectDirectoryIsDiagnosedAndNotInvented() {
    let h = matrix();
    h.file(".claude/projects/-somewhere-nobody-declared/99999999-8888-7777-6666-555555555555.jsonl",r##"
{"type":"user","timestamp":"2026-08-01T10:00:00Z","message":{"content":"hello"}}
{"type":"assistant","timestamp":"2026-08-01T10:00:01Z","message":{"content":[{"type":"text","text":"bye"}]}}
"##);
    let w = run(&h)["warnings"].to_string();
    assert!(w.contains("workspace_roots") && !w.contains("-somewhere-nobody-declared"));
    assert!(h.value::<Option<String>>(r##"SELECT project FROM sessions WHERE session_id = '99999999-8888-7777-6666-555555555555'"##).unwrap_or_default().is_empty());
}
#[test]
fn TestTheDryRunSaysWhenItCouldNotCountTheRowsEither() {
    let h = matrix();
    h.corpus()
        .execute_batch("DROP TABLE ingest_file_state; DROP TABLE sessions")
        .unwrap();
    let r = h.run(&["ingest", "web", "--dry-run"]);
    zero(&r);
    assert_eq!(r["counts_before"], r["delta"]);
    assert!(r["warnings"].to_string().contains("row counts"));
}
const SESSION: &str = "11111111-2222-3333-4444-555555555555";
fn provenance(h: &Home) {
    let db = h.corpus();
    for (id, model, provider, surface, input, output, reason, cost) in [
        (
            SESSION,
            "fixture-claude-model",
            "",
            "Claude Desktop",
            Some(35),
            Some(7),
            None,
            None,
        ),
        (
            "child-1",
            "fixture-subagent-model",
            "",
            "Claude Code",
            Some(4),
            Some(2),
            None,
            None,
        ),
        (
            "cowork-1",
            "fixture-cowork-model",
            "",
            "Cowork",
            Some(6),
            Some(1),
            None,
            None,
        ),
        (
            "codex-thread-1",
            "fixture-codex-model",
            "fixture-provider",
            "Codex CLI",
            Some(31),
            Some(9),
            Some(4),
            None,
        ),
        (
            "pi:pi-1",
            "fixture-pi-model",
            "fixture-pi-provider",
            "Pi",
            Some(15),
            Some(5),
            Some(2),
            Some(0.25),
        ),
        (
            "opencode:oc1",
            "fixture-opencode-model",
            "fixture-opencode-provider",
            "OpenCode",
            Some(43),
            Some(11),
            Some(6),
            Some(0.5),
        ),
        (
            "h1",
            "test-model",
            "fixture-hermes-provider",
            "Hermes/tui",
            None,
            None,
            None,
            None,
        ),
        (
            "web-fixture-1",
            "",
            "",
            "Claude Web",
            None,
            None,
            None,
            None,
        ),
        (
            "22222222-3333-4444-5555-666666666666",
            "fixture-grok-model",
            "",
            "Grok Build",
            None,
            None,
            None,
            None,
        ),
    ] {
        let row = db
            .query_row(
                r##"
		SELECT e.model, e.provider, s.source_surface,
		       e.tokens_in, e.tokens_out, e.tokens_reasoning, e.cost_usd
		FROM exchanges e JOIN sessions s ON s.session_id = e.session_id
		WHERE e.session_id = ? ORDER BY e.model IS NULL, e.exchange_number LIMIT 1"##,
                [id],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                        r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                        r.get::<_, Option<i64>>(5)?,
                        r.get::<_, Option<f64>>(6)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            row,
            (
                model.to_owned(),
                provider.to_owned(),
                surface.to_owned(),
                input,
                output,
                reason,
                cost
            ),
            "{id}"
        );
    }
}
#[test]
fn TestEverySourceFillsTheProvenanceItRecords() {
    let h = matrix();
    run(&h);
    provenance(&h);
    assert_eq!(
        h.corpus()
            .query_row(
                r##"SELECT
		COUNT(*) FILTER (WHERE COALESCE(source_surface, '') = ''),
		COUNT(*) FILTER (WHERE source_model IS NOT NULL)
		FROM memories WHERE origin = 'cron'"##,
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            )
            .unwrap(),
        (0, 0)
    );
}
#[test]
fn TestAPlainReingestMatchesHistoricalNumbersWithoutDuplicating() {
    let h = matrix();
    let first = run(&h);
    let db = h.corpus();
    db.execute(
        r##"UPDATE exchanges SET model = NULL, provider = NULL,
			tokens_in = NULL, tokens_out = NULL, tokens_reasoning = NULL, cost_usd = NULL"##,
        [],
    )
    .unwrap();
    for table in ["exchanges", "thinking_blocks", "tool_uses"] {
        for offset in [100, -99] {
            db.execute(&format!("UPDATE {table} SET exchange_number=exchange_number+? WHERE session_id IN (?,?,?,?,?)"),params![offset,SESSION,"child-1","cowork-1","codex-thread-1","h1"]).unwrap();
        }
    }
    db.execute(
        r##"UPDATE exchanges SET exchange_number = NULL,
			human_timestamp = replace(human_timestamp, 'Z', '.000000+00:00'),
			agent_timestamp = replace(agent_timestamp, 'Z', '.000000+00:00')
			WHERE id = (SELECT id FROM exchanges WHERE session_id = ?
				ORDER BY exchange_number LIMIT 1)"##,
        [SESSION],
    )
    .unwrap();
    db.execute(
        r##"UPDATE ingest_file_state SET fingerprint =
				replace(replace(replace(replace(replace(replace(fingerprint, '-v9', '-v8'),
				        '-v8', '-v7'), '-v7', '-v6'), '-v6', '-v5'),
				        'conversations-v4', 'conversations-v3'), 'grok-session-v5', 'grok-session-v3')
			 WHERE instr(fingerprint, ':parser:') > 0"##,
        [],
    )
    .unwrap();
    let r = run(&h);
    assert_eq!(r["counts_after"], first["counts_after"]);
    provenance(&h);
    let next = run(&h);
    assert_eq!(next["files_read"], 0);
    zero(&next);
}
#[test]
fn TestTheBackfillNeverOverwritesProvenanceThatLanded() {
    let h = matrix();
    run(&h);
    let db = h.corpus();
    db.execute(r##"UPDATE exchanges SET model = 'landed-first'"##, [])
        .unwrap();
    db.execute(
        r##"UPDATE ingest_file_state SET fingerprint = 'stale'"##,
        [],
    )
    .unwrap();
    run(&h);
    assert_eq!(
        h.value::<i64>(r##"SELECT COUNT(*) FROM exchanges WHERE model <> 'landed-first'"##),
        0
    );
}
