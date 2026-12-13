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

const THREAD: &str = "019aba72-aa57-7d93-a12c-b6e65c0dca6b";
#[test]
fn TestCodexStemSplitIdentity() {
    for canonical in [false, true] {
        let h = Home::new();
        h.init();
        h.file(
            &format!(".codex/sessions/rollout-{THREAD}.jsonl"),
            [
                r##"{"type":"session_meta","payload":{"id":""##,
                THREAD,
                r##""}}"##,
                "\n",
            ]
            .concat(),
        );
        h.file(
            ".codex/history.jsonl",
            include_str!("../../internal/ingest/testdata/codex-stem-history.jsonl"),
        );
        assert_eq!(h.ingest()["errors"], 0);
        assert_eq!(h.count("exchanges"), 6);
        assert_eq!(h.count(&format!("sessions WHERE session_id='{THREAD}'")), 1);
        let db = h.corpus();
        db.execute_batch(r##"DELETE FROM exchanges; DELETE FROM sessions"##)
            .unwrap();
        db.execute_batch(include_str!(
            "../../internal/ingest/testdata/codex-stem-split.sql"
        ))
        .unwrap();
        if canonical {
            // Rebuild the guard after loading the inherited rows, before any ingest.
            let guard: String =
                h.value("SELECT sql FROM sqlite_master WHERE name='idx_sessions_exact_payload'");
            db.execute_batch("DROP INDEX idx_sessions_exact_payload")
                .unwrap();
            db.execute_batch(r##"INSERT INTO sessions(session_id,source_agent,metadata) VALUES
				('019aba72-aa57-7d93-a12c-b6e65c0dca6b','codex','{"codex_thread_id":"019aba72-aa57-7d93-a12c-b6e65c0dca6b","codex_rollout_path":"/synthetic/rollout.jsonl"}')"##).unwrap();
            db.execute_batch(
                r##"INSERT INTO sessions(session_id,source_agent,project,metadata)
				 SELECT '019aba72-aa57-7d93-a12c-b6e65c0dca62',source_agent,project,metadata
				 FROM sessions WHERE session_id='019aba72-aa57-7d93-a12c-b6e65c0dca61';
				 UPDATE sessions SET project=NULL WHERE session_id='019aba72-aa57-7d93-a12c-b6e65c0dca61'"##,
            )
            .unwrap();
            db.execute_batch(&guard).unwrap();
        }
        let before = h.count("sessions");
        h.run(&["ingest", "--dry-run"]);
        assert_eq!(h.count("sessions"), before);
        for pass in 0..4 {
            if pass == 2 {
                db.execute_batch(
                    r##"UPDATE ingest_file_state SET fingerprint='outdated-reading'"##,
                )
                .unwrap();
            }
            let r = h.ingest();
            assert_eq!(r["errors"], 0);
            assert_eq!(r["files_read"] != 0, pass == 2);
            for (query, want) in [
                ("sessions", 2),
                ("sessions WHERE session_id='synthetic-correct-thread'", 1),
                (
                    "tool_uses WHERE had_error=1 AND error_message='synthetic failure'",
                    1,
                ),
            ] {
                assert_eq!(h.count(query), want, "{pass} {query}");
            }
            for (table, want) in [
                ("sessions", 1),
                ("exchanges", 6),
                ("tool_uses", 48),
                ("tool_uses WHERE exchange_number IS NULL AND", 48),
            ] {
                let sep = if table.ends_with("AND") { "" } else { "WHERE" };
                assert_eq!(
                    h.count(&format!("{table} {sep} session_id='{THREAD}'")),
                    want,
                    "{pass} {table}"
                );
            }
        }
    }
}
#[test]
fn TestCodexFossilRolloutBackfillsItsOwnPromptsOnce() {
    let h = matrix();
    h.file(".codex/sessions/2025/11/18/rollout-fossil.jsonl",r##"{"type":"session_meta","timestamp":"2025-11-18T09:42:00Z","payload":{"id":"fossil-codex","cwd":"/synthetic/fossil","model_provider":"fixture-provider"}}
{"session_id":"fossil-codex","ts":1763458940,"text":"inspect the synthetic fossil"}
{"session_id":"fossil-codex","ts":1763459060,"text":"verify the synthetic fossil"}
"##);
    run(&h);
    let rows = || h.count("exchanges WHERE session_id='fossil-codex'");
    assert_eq!(rows(), 2);
    let db = h.corpus();
    db.execute(
        r##"UPDATE ingest_file_state SET fingerprint = replace(fingerprint, '-v9', '-v8')"##,
        [],
    )
    .unwrap();
    zero(&run(&h));
    assert_eq!(rows(), 2);
    let (proj, cwd, start) = db
        .query_row(
            r##"SELECT COALESCE(s.project, ''),
		COALESCE(json_extract(s.metadata, '$.cwd'), ''), e.human_timestamp
		FROM sessions s JOIN exchanges e ON e.session_id = s.session_id
		WHERE s.session_id = 'fossil-codex' AND e.exchange_number = 2"##,
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .unwrap();
    assert!(!proj.is_empty());
    assert_eq!(cwd, "/synthetic/fossil");
    assert_eq!(start, "2025-11-18T09:44:20Z");
    let next = run(&h);
    zero(&next);
    assert_eq!(next["files_read"], 0);
}
#[test]
fn TestCodexHistoryBackfillsMetadataOnlySessionsOnce() {
    let h = matrix();
    let fossil = ".codex/sessions/2025/11/17/rollout-legacy.jsonl";
    let path=h.file(fossil,r##"{"type":"session_meta","timestamp":"2025-11-17T09:42:20Z","payload":{"id":"legacy-codex","cwd":"/synthetic/archive","timestamp":"2025-11-17T09:42:20Z","cli_version":"0.58.0","model_provider":"fixture-provider"}}"##);
    let state = Connection::open(h.0.join(".codex/state_5.sqlite")).unwrap();
    state
        .execute_batch(
            r##"CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT,
		model_provider TEXT, model TEXT, tokens_used INTEGER, cwd TEXT)"##,
        )
        .unwrap();
    state
        .execute(
            r##"INSERT INTO threads VALUES
		('legacy-codex', ?, 'fixture-provider', 'fixture-legacy-model', 321, '/synthetic/archive')"##,
            [path.to_str().unwrap()],
        )
        .unwrap();
    let rows = || h.count("exchanges WHERE session_id='legacy-codex'");
    assert_eq!(run(&h)["scanned"]["codex_history_files"], 0);
    assert_eq!(h.count("sessions WHERE session_id='legacy-codex'"), 1);
    assert_eq!(rows(), 0);
    h.file(
        ".codex/history.jsonl",
        r##"
{"session_id":"legacy-codex","ts":1763372540,"text":"inspect the synthetic archive"}
not json
{"type":"session_meta","session_id":"noise","ts":1763372570,"text":"not history"}
{"session_id":"codex-thread-1","ts":1785574797,"text":"start the sixth fixture"}
{"session_id":"codex-thread-1","ts":1785574680,"text":"start the sixth fixture"}
{"session_id":"codex-thread-1","ts":1785574801,"text":"this richer rollout already landed"}
{"session_id":"legacy-codex","ts":1763372660,"text":"verify the synthetic archive"}
{"session_id":"","ts":1763372700,"text":"orphaned input"}
"##,
    );
    let second = run(&h);
    assert_eq!(second["scanned"]["codex_history_files"], 1);
    assert_eq!(second["delta"]["sessions"], 0);
    assert_eq!(second["delta"]["exchanges"], 4);
    assert_eq!(h.count("exchanges WHERE session_id='codex-thread-1'"), 3);
    for category in [
        "invalid Codex history JSON",
        "invalid Codex history record",
        "codex runtime record not ingested from history",
    ] {
        assert!(
            second["discard_summary"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["reason"] == category && d["count"] == 1),
            "{category}"
        );
    }
    let db = h.corpus();
    let row = db
        .query_row(
            r##"SELECT human_text, COALESCE(agent_text, ''), human_timestamp,
		COALESCE(model, ''), COALESCE(provider, ''), tokens_in, tokens_out
		FROM exchanges WHERE session_id = 'legacy-codex' AND exchange_number = 2"##,
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, Option<i64>>(6)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        row,
        (
            "verify the synthetic archive".into(),
            "".into(),
            "2025-11-17T09:44:20Z".into(),
            "fixture-legacy-model".into(),
            "fixture-provider".into(),
            None,
            None
        )
    );
    h.file(
        ".codex/history.jsonl",
        r##"
{"session_id":"legacy-codex","ts":1763372540,"text":"inspect the synthetic archive"}
{"session_id":"legacy-codex","ts":1763372660,"text":"verify the synthetic archive"}
{"session_id":"legacy-codex","ts":1763372780,"text":"report the synthetic archive"}
"##,
    );
    assert_eq!(run(&h)["delta"]["exchanges"], 1);
    assert_eq!(rows(), 3);
    h.file(fossil,r##"
{"type":"session_meta","timestamp":"2025-11-17T09:42:20Z","payload":{"id":"legacy-codex","cwd":"/synthetic/archive","timestamp":"2025-11-17T09:42:20Z","model_provider":"fixture-provider"}}
{"type":"turn_context","timestamp":"2025-11-17T09:42:20Z","payload":{"model":"fixture-legacy-model"}}
{"type":"event_msg","timestamp":"2025-11-17T09:42:24.234Z","payload":{"type":"user_message","message":"inspect the synthetic archive"}}
{"type":"event_msg","timestamp":"2025-11-17T09:43:00Z","payload":{"type":"task_complete","last_agent_message":"archive inspected"}}
{"type":"event_msg","timestamp":"2025-11-17T09:44:24.234Z","payload":{"type":"user_message","message":"verify the synthetic archive"}}
{"type":"event_msg","timestamp":"2025-11-17T09:45:00Z","payload":{"type":"task_complete","last_agent_message":"archive verified"}}
"##);
    assert_eq!(run(&h)["delta"]["exchanges"], 0);
    assert_eq!(rows(), 3);
    assert_eq!(
        db.query_row(
            r##"SELECT agent_text, agent_timestamp FROM exchanges
		WHERE session_id = 'legacy-codex' AND exchange_number = 1"##,
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        )
        .unwrap(),
        ("archive inspected".into(), "2025-11-17T09:43:00Z".into())
    );
    let fifth = run(&h);
    assert_eq!(fifth["files_read"], 0);
    zero(&fifth);
}
#[test]
fn TestDesktopRewindMergesIntoOneSession() {
    let h = Home::new();
    h.init();
    h.file(
        ".roca/config.toml",
        "[defaults]\nclaude_desktop_sessions_root='~/desktop'\n",
    );
    let parent = "11111111-aaaa-bbbb-cccc-111111111111";
    let child = "22222222-aaaa-bbbb-cccc-222222222222";
    let path = "desktop/local_rewind.json";
    for id in [parent, child] {
        h.file(
            &format!(".claude/projects/demo/{id}.jsonl"),
            fs::read(format!(
                "internal/ingest/testdata/desktop-rewind/{id}.jsonl"
            ))
            .unwrap(),
        );
    }
    h.file(
        path,
        [
            r##"{"cliSessionId":""##,
            child,
            r##"","title":"The two roads"}"##,
        ]
        .concat(),
    );
    let before = h.ingest();
    assert_eq!(before["errors"], 0);
    assert_eq!(before["counts_after"]["sessions"], 2);
    assert_eq!(before["counts_after"]["exchanges"], 4);
    h.file(
        path,
        include_str!("../../internal/ingest/testdata/desktop-rewind/local_rewind.json"),
    );
    for _ in 0..2 {
        assert_eq!(h.ingest()["errors"], 0);
        assert_eq!(h.column("SELECT session_id FROM sessions"), [child]);
        let mut turns = h.column(
            &[
                r##"SELECT human_text || '|' || agent_text || '|' ||
			human_timestamp || '|' || agent_timestamp FROM exchanges
			WHERE session_id = '"##,
                child,
                r##"' ORDER BY human_timestamp"##,
            ]
            .concat(),
        );
        turns.sort();
        assert_eq!(
            turns,
            [
                "Take the new road.|We reached the new bridge.|2026-12-07T01:02:00Z|2026-12-07T01:02:03Z",
                "Take the old road.|We reached the old bridge.|2026-12-07T01:01:00Z|2026-12-07T01:01:02Z",
                "Where are we?|At the fork.|2026-12-07T01:00:00Z|2026-12-07T01:00:01Z"
            ]
        );
        assert_eq!(
            h.corpus()
                .query_row(
                    r##"SELECT canonical_id FROM session_id_remaps WHERE old_id = ?"##,
                    [parent],
                    |r| r.get::<_, String>(0)
                )
                .unwrap(),
            child
        );
    }
}

#[test]
fn TestCodexAggregateIngestSplitsExcludesAndReingestsIdempotently() {
    let h = matrix();
    let root = ".codex/memories/raw_memories.md";
    let data = include_str!("../../internal/ingest/testdata/codex_raw_memories.fixture");
    let path = h.file(root, data);
    h.file(
        ".codex/memories/MEMORY.md",
        "# Derived index\n\nSynthetic downstream content.\n",
    );
    h.file(
        ".codex/memories/memory_summary.md",
        "# Derived summary\n\nSynthetic downstream content.\n",
    );
    let db = h.corpus();
    db.execute(
        r##"INSERT INTO memories
		(layer, content, metadata, origin, source_agent)
		VALUES ('feedback', 'legacy synthetic whole blob', ?, 'cron', 'codex')"##,
        [json!({"_cron_source":"codex","file_path":path}).to_string()],
    )
    .unwrap();
    let r = run(&h);
    assert_eq!(r["files_excluded"], 6, "{}", r["discard_summary"]);
    assert_eq!(r["records_excluded"], 8);
    assert_eq!(r["scanned"]["codex_files"], 6);
    let expected = || {
        db.prepare(
            r##"
		SELECT json_extract(metadata, '$.thread_id'), project, created_at
		FROM memories WHERE json_extract(metadata, '$.aggregate_file_path') = ? ORDER BY id"##,
        )
        .unwrap()
        .query_map([path.to_str().unwrap()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
    };
    assert_eq!(
        expected(),
        vec![
            (
                SESSION.into(),
                "atlas".into(),
                "2026-08-01T10:20:30Z".into()
            ),
            (
                "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".into(),
                "beacon".into(),
                "2026-08-02T11:22:33.456Z".into()
            )
        ]
    );
    assert_eq!(
        h.count(r##"memories WHERE content = 'legacy synthetic whole blob'"##),
        1
    );
    assert_eq!(h.count(r##"memories WHERE content LIKE '%Derived %'"##), 0);
    h.file(root, data);
    zero(&run(&h));
    assert_eq!(expected().len(), 2);
    let stamp = "2026-08-03T12:34:56Z";
    h.file(root, data.replacen("2026-08-01T10:20:30Z", stamp, 1));
    assert_eq!(run(&h)["sources"]["codex"]["memories_updated"], 1);
    assert_eq!(expected().len(), 2);
    assert_eq!(expected()[0].2, stamp);
}
#[test]
fn TestCoworkSessionLayoutIngestsTheAuditAndExcludesTheSandbox() {
    let h = matrix();
    let org = "cowork/acct/org";
    h.file(
        &format!("{org}/local_abc.json"),
        r##"{"cliSessionId":"cli-1","sessionId":"local_abc","title":"audited"}"##,
    );
    h.file(&format!("{org}/local_abc/.claude/projects/-sessions-abc/cli-1.jsonl"),r##"{"type":"user","sessionId":"cli-1","timestamp":"2026-08-01T12:10:00Z","message":{"role":"user","content":"kept question"}}
{"type":"assistant","sessionId":"cli-1","timestamp":"2026-08-01T12:10:05Z","message":{"role":"assistant","content":[{"type":"text","text":"kept answer"}]}}
"##);
    let mut data = String::new();
    for (at, word) in [
        ("2026-08-01T12:00:00Z", "compacted"),
        ("2026-08-01T12:10:00Z", "kept"),
    ] {
        let user = json!({"type":"user","session_id":"cli-1","timestamp":at,"_audit_timestamp":at,"_audit_hmac":"h","message":{"role":"user","content":format!("{word} question")}});
        let reply = json!({"type":"assistant","session_id":"cli-1","_audit_timestamp":at,"_audit_hmac":"h","message":{"role":"assistant","content":[{"type":"text","text":format!("{word} answer")}]}});
        data.push_str(&format!("{user}\n{user}\n{reply}\n"));
    }
    h.file(&format!("{org}/local_abc/audit.jsonl"), data);
    h.file(
        &format!("{org}/local_def.json"),
        r##"{"cliSessionId":"cli-2","sessionId":"local_def","title":"unaudited"}"##,
    );
    let sandbox = [
        "local_abc/.claude.json",
        "local_abc/.claude/settings.json",
        "local_abc/.claude/plugins/known_marketplaces.json",
        "local_abc/work/package-lock.json",
        "local_def/.claude.json",
    ]
    .map(|name| h.file(&format!("{org}/{name}"), r##"{"numStartups":1}"##));
    let r = run(&h);
    assert!(
        !r["discard_summary"]
            .to_string()
            .contains("no supported identity")
    );
    for path in sandbox {
        assert!(
            r["discard_details"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["by_design"] == true && d["path"] == json!(path)),
            "{path:?}"
        );
    }
    let turns = || {
        h.column(
            r##"SELECT human_text FROM exchanges
			WHERE session_id = 'cli-1' ORDER BY exchange_number"##,
        )
    };
    let want = ["compacted question", "kept question"];
    assert_eq!(turns(), want);
    run(&h);
    assert_eq!(turns(), want);
    assert_eq!(
        h.count("sessions WHERE session_id='cli-2' AND title='unaudited'"),
        1
    );
}

const CWD_ID: &str = "99999999-8888-7777-6666-555555555555";
fn claude_file(h: &Home, cwd: &str) {
    let rel = format!(".claude/projects/{}/{CWD_ID}.jsonl", cwd.replace('/', "-"));
    h.file(&rel,format!("{}\n{}\n",json!({"type":"user","timestamp":"2026-08-01T10:00:00Z","cwd":cwd,"message":{"content":"question"}}),json!({"type":"assistant","timestamp":"2026-08-01T10:00:01Z","message":{"content":[{"type":"text","text":"answer"}]}})));
}
#[test]
fn TestOrphanSiblingFoldEveryAgent() {
    let create_opencode = |h: &Home| {
        Connection::open(h.file(".local/share/opencode/opencode.db", []))
            .unwrap()
            .execute_batch(include_str!(
                "../../internal/ingest/testdata/opencode-content.sql"
            ))
            .unwrap();
    };
    let pair_sql = "SELECT json_array(coalesce(human_text,''),coalesce(agent_text,'')) FROM exchanges ORDER BY exchange_number";
    let source = Home::new();
    source.init();
    create_opencode(&source);
    source.ingest();
    let open_pairs = source.column(pair_sql);
    assert_eq!(open_pairs.len(), 5);
    for (agent, machine, answer, keep) in [
        ("opencode", None, "the beacon is mapped", false),
        ("claude-code", None, "answer", false),
        ("pi", None, "answer", false),
        (
            "opencode",
            Some("previous-host"),
            "the beacon is mapped",
            false,
        ),
        ("hermes", None, "[tool use]", false),
        ("hermes", None, "[thinking only]", false),
        ("hermes", None, "[tool use]\nA real answer", true),
    ] {
        let h = Home::new();
        h.init();
        let (id, start, human, want) = match agent {
            "opencode" => {
                create_opencode(&h);
                (
                    "opencode:synthetic-opencode-session",
                    "2026-08-01T00:00:00Z",
                    "map the synthetic beacon",
                    open_pairs.clone(),
                )
            }
            "pi" => {
                h.file(".pi/agent/sessions/session.jsonl",r##"{"type":"session","version":3,"id":"pi-1","cwd":"/synthetic/demo","timestamp":"2026-08-01T13:00:00Z"}
{"id":"p1","parentId":null,"type":"message","timestamp":"2026-08-01T13:00:00Z","message":{"role":"user","content":"question"}}
{"id":"p2","parentId":"p1","type":"message","timestamp":"2026-08-01T13:00:02Z","message":{"role":"assistant","stopReason":"stop","content":[{"type":"text","text":"answer"}]}}
"##);
                (
                    "pi:pi-1",
                    "2026-08-01T13:00:00Z",
                    "question",
                    vec![json!(["question", "answer"]).to_string()],
                )
            }
            "hermes" => {
                let db = Connection::open(h.file(".hermes/state.db", [])).unwrap();
                let id = "hermes-fixture-session-20260801-009";
                db.execute_batch(
                    r##"CREATE TABLE sessions (id TEXT PRIMARY KEY, started_at REAL, ended_at REAL);
					CREATE TABLE messages (session_id TEXT, role TEXT, content TEXT, timestamp REAL)"##,
                )
                .unwrap();
                db.execute(
                    r##"INSERT INTO sessions VALUES (?, ?, ?)"##,
                    params![id, 1785542400, 1785542460],
                )
                .unwrap();
                db.execute(
                    r##"INSERT INTO messages VALUES (?, 'user', ?, ?)"##,
                    params![id, "question", 1785542400],
                )
                .unwrap();
                (
                    id,
                    "2026-08-01T00:00:00Z",
                    "question",
                    vec![json!(["question", ""]).to_string()],
                )
            }
            _ => {
                claude_file(&h, "/synthetic/demo");
                (
                    CWD_ID,
                    "2026-08-01T10:00:00Z",
                    "question",
                    vec![json!(["question", "answer"]).to_string()],
                )
            }
        };
        let old = format!("{}0", &id[..id.len() - 1]);
        let db = h.corpus();
        db.execute(r##"INSERT INTO sessions (session_id, source_agent, started_at, machine) VALUES (?, ?, ?, ?)"##,params![old,agent,start,machine]).unwrap();
        db.execute(
            r##"INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text)
				VALUES (?, 2, ?, ?)"##,
            params![old, human, answer],
        )
        .unwrap();
        for _ in 0..2 {
            assert_eq!(h.ingest()["errors"], 0);
            if keep {
                assert_eq!(h.count("sessions"), 2);
                assert_eq!(
                    db.query_row(
                        r##"SELECT agent_text FROM exchanges WHERE session_id = ?"##,
                        [&old],
                        |r| r.get::<_, String>(0)
                    )
                    .unwrap(),
                    answer
                );
            } else {
                assert_eq!(h.column("SELECT session_id FROM sessions"), [id], "{agent}");
                assert_eq!(h.column(pair_sql), want, "{agent}");
                assert_eq!(
                    db.query_row(
                        "SELECT canonical_id FROM session_id_remaps WHERE old_id=?",
                        [&old],
                        |r| r.get::<_, String>(0)
                    )
                    .unwrap(),
                    id
                );
            }
        }
    }
}

const MANIFEST: &str = ".claude/projects/-w-demo/memory/MEMORY.md";
const NOTE: &str = ".claude/projects/-w-demo/memory/note.md";
fn reason_count(rows: &Value, reason: &str) -> u64 {
    rows.as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["reason"] == reason)
        .map(|r| r["count"].as_u64().unwrap())
        .sum()
}
#[test]
fn TestClaudeMemoryManifestIsCoverageEvidenceNotCorpus() {
    let h = matrix();
    h.file(MANIFEST, "- [present](note.md)\n- [missing](missing.md)\n");
    let r = run(&h);
    assert_eq!(r["scanned"]["claude_memory_files"], 2);
    let c = &r["coverage"];
    assert_ne!(c["files"]["seen"], 0);
    assert_eq!(
        reason_count(
            &c["files"]["skip_reasons"],
            "Claude memory completeness manifest is not corpus content"
        ),
        1
    );
    assert_eq!(
        reason_count(
            &c["gaps"],
            "Claude memory manifest link is absent from disk"
        ),
        1
    );
    assert_eq!(
        h.count(r##"memories WHERE content LIKE '%[present](note.md)%'"##),
        0
    );
}
#[test]
fn TestManifestReportsAContentFileMarkedSeenWithoutALandedMemory() {
    let h = matrix();
    run(&h);
    let db = h.corpus();
    let path = h.0.join(NOTE);
    assert_eq!(
        db.execute(
            "DELETE FROM memories WHERE json_extract(metadata,'$.file_path')=?",
            [path.to_str().unwrap()]
        )
        .unwrap(),
        1
    );
    assert_eq!(db.query_row("SELECT count(*) FROM ingest_file_state WHERE path=? AND coalesce(last_error,'')='' AND fingerprint<>''",[path.to_str().unwrap()],|r|r.get::<_,i64>(0)).unwrap(),1);
    let r = run(&h);
    assert_eq!(r["files_read"], 0);
    assert_eq!(
        reason_count(
            &r["coverage"]["gaps"],
            "Claude memory manifest link is absent from corpus"
        ),
        1
    );
}
#[test]
fn TestDryRunReportsAbsentDiskManifestLinksWithoutCorpusTables() {
    let h = matrix();
    h.file(MANIFEST, "- [missing](missing.md)\n");
    h.corpus()
        .execute_batch("DROP TABLE memories;DROP TABLE ingest_file_state;DROP TABLE sessions;")
        .unwrap();
    let r = h.run(&["ingest", "web", "--dry-run"]);
    assert_eq!(
        reason_count(
            &r["coverage"]["gaps"],
            "Claude memory manifest link is absent from disk"
        ),
        1
    );
}
fn attributed(h: &Home) -> String {
    let cwd =
        h.0.join(".treehouse/Here comes the sun")
            .to_string_lossy()
            .into_owned();
    let encoded = cwd
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>();
    let path = h.file(
        &format!(".claude/projects/{encoded}/memory/fact.md"),
        "---\nname: fact\ntype: project\n---\nA synthetic attributed fact.\n",
    );
    h.file(".claude.json", json!({"projects":{cwd:{}}}).to_string());
    path.to_string_lossy().into_owned()
}
fn memory_project(h: &Home, path: &str) -> String {
    h.corpus()
        .query_row(
            "SELECT project FROM memories WHERE json_extract(metadata,'$.file_path')=?",
            [path],
            |r| r.get(0),
        )
        .unwrap()
}
#[test]
fn TestClaudeConfigAttributesExistingMemoriesOnANormalIngest() {
    let h = matrix();
    let path = attributed(&h);
    let r = run(&h);
    assert_ne!(r["sources"]["claude"]["memories_inserted"], 0);
    assert_eq!(memory_project(&h, &path), "Here comes the sun");
}
fn unmark(h: &Home, path: &str, project: Option<&str>) {
    let db = h.corpus();
    assert_eq!(
        db.execute(
            "UPDATE memories SET project=? WHERE json_extract(metadata,'$.file_path')=?",
            params![project, path]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.execute(
            r##"UPDATE ingest_file_state
				SET fingerprint = replace(fingerprint, ':parser:claude-memory-v2', '') WHERE path = ?"##,
            [path]
        )
        .unwrap(),
        1
    );
}
#[test]
fn TestAReReadRestoresAClaudeMemoryProjectFromSessionCwd() {
    for from in [None, Some("stale")] {
        let h = matrix();
        run(&h);
        let path = h.0.join(NOTE).to_string_lossy().into_owned();
        unmark(&h, &path, from);
        assert_eq!(run(&h)["sources"]["claude"]["memories_updated"], 1);
        assert_eq!(memory_project(&h, &path), "demo");
    }
}
#[test]
fn TestFallbackAttributionDoesNotClobberAnExistingClaudeMemoryProject() {
    let h = matrix();
    let path = attributed(&h);
    run(&h);
    assert_eq!(memory_project(&h, &path), "Here comes the sun");
    unmark(&h, &path, Some("stale"));
    run(&h);
    assert_eq!(memory_project(&h, &path), "stale");
}
const EXCLUDED: &str = "Grok process memory telemetry is not conversation content";
#[test]
fn TestCoverageAccountsForEverySeenFileAndGrokMemtraceRecord() {
    let h = matrix();
    h.file(
        ".grok/memtrace/trace.jsonl",
        "{\"kind\":\"start\"}\n{\"kind\":\"sample\"}\n{\"kind\":\"purge\"}\n",
    );
    let r = run(&h);
    let c = &r["coverage"];
    let files = &c["files"];
    let num = |key: &str| files[key].as_i64().unwrap();
    assert_eq!(num("seen"), num("ingested") + num("skipped"));
    assert_eq!(files["claimed"], r["files_read"]);
    assert_eq!(reason_count(&files["skip_reasons"], EXCLUDED), 1);
    assert_eq!(reason_count(&c["records"]["excluded"], EXCLUDED), 3);
    for row in ["store", "extracted"] {
        assert_eq!(c["opencode"][row]["sessions"], 1);
    }
}
#[test]
fn TestMemtraceRecordCountDistinguishesEmptyAndLargeFiles() {
    for (data, want) in [
        (String::new(), 0),
        (
            json!({"kind":"sample","payload":"x".repeat(70_000)}).to_string(),
            1,
        ),
    ] {
        let h = matrix();
        h.file(".grok/memtrace/trace.jsonl", data);
        let r = run(&h);
        assert_eq!(
            reason_count(&r["coverage"]["records"]["excluded"], EXCLUDED),
            want
        );
        assert_eq!(reason_count(&r["discard_summary"], EXCLUDED), want);
    }
}

fn machine_cursor(failed: bool) -> Home {
    let h = Home::new();
    h.init();
    h.file(CLAUDE, include_str!("fixtures/matrix/claude.data"));
    let db = h.corpus();
    if failed {
        db.execute_batch("CREATE TRIGGER interrupt_ingest BEFORE INSERT ON exchanges BEGIN SELECT RAISE(ABORT,'synthetic transient ingest failure'); END;").unwrap();
    }
    let result = h.raw(&["ingest"]);
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["errors"] != 0, failed);
    assert_eq!(report["files_read"], 1);
    let path = h.0.join(CLAUDE).to_string_lossy().into_owned();
    let old: String = h.value("SELECT fingerprint FROM ingest_file_state LIMIT 1");
    let (_, suffix) = old.rsplit_once(":machine:").unwrap();
    let suffix = suffix.split(":parser:").next().unwrap();
    db.execute(
        r##"UPDATE ingest_file_state
		SET fingerprint = replace(fingerprint, ?, ''), metadata = json_remove(metadata, '$.machine')
		WHERE path = ?"##,
        params![format!(":machine:{suffix}"), path],
    )
    .unwrap();
    if failed {
        db.execute_batch("DROP TRIGGER interrupt_ingest").unwrap();
    }
    h
}
#[test]
fn TestFailedMachineLessIngestRetriesBeforePromotion() {
    let h = machine_cursor(true);
    assert_ne!(
        h.value::<String>("SELECT last_error FROM ingest_file_state"),
        ""
    );
    assert_eq!(h.count("exchanges"), 0);
    let second = h.ingest();
    assert_eq!(second["errors"], 0);
    assert_eq!(second["files_read"], 1);
    assert_ne!(h.count("exchanges"), 0);
    let third = h.ingest();
    assert_eq!(third["errors"], 0);
    assert_eq!(third["files_read"], 0);
}
#[test]
fn TestMachineLessCursorIsAcceptedWithoutReparsing() {
    let h = machine_cursor(false);
    let next = h.ingest();
    assert_eq!(next["errors"], 0);
    assert_eq!(next["files_read"], 0);
    let row = h
        .corpus()
        .query_row(
            r##"SELECT fingerprint, metadata FROM ingest_file_state WHERE path = ?"##,
            [h.0.join(CLAUDE).to_str().unwrap()],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .unwrap();
    assert!(!row.0.contains(":machine:"));
    assert!(
        serde_json::from_str::<Value>(&row.1)
            .unwrap()
            .get("machine")
            .is_none()
    );
}
#[test]
fn TestChangedContentStillReparsesAfterLegacyWatermark() {
    let h = machine_cursor(false);
    let before = h.count("exchanges");
    let mut data = fs::read_to_string(h.0.join(CLAUDE)).unwrap();
    data.push_str(r##"{"type":"user","timestamp":"2026-08-01T10:00:02Z","message":{"content":"second question"}}"##);
    data.push('\n');
    data.push_str(r##"{"type":"assistant","timestamp":"2026-08-01T10:00:03Z","message":{"content":[{"type":"text","text":"second answer"}]}}"##);
    data.push('\n');
    h.file(CLAUDE, data);
    let next = h.ingest();
    assert_eq!(next["errors"], 0);
    assert_eq!(next["files_read"], 1);
    assert!(h.count("exchanges") > before);
}
