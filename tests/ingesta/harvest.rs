use super::*;
#[path = "lab.rs"]
mod lab;
use lab::Home;
const SESSION: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
fn transcript(i: usize) -> String {
    let at = format!("2026-08-01T10:00:{:02}Z", i * 10);
    format!(
        "{}\n{}\n",
        json!({"type":"user","timestamp":at,"cwd":"/w/demo","message":{"content":format!("question {i}")}}),
        json!({"type":"assistant","timestamp":at,"message":{"content":[{"type":"text","text":format!("answer {i}")}]}})
    )
}
fn fixture(name: &str) -> Vec<String> {
    let mut data: HashMap<String, Vec<String>> =
        serde_json::from_str(include_str!("fixtures/tails.json")).unwrap();
    data.remove(name).unwrap()
}
fn lines(parts: &[String]) -> String {
    format!("{}\n", parts.join("\n"))
}
struct Source {
    db: Connection,
    target: Target,
    _home: Home,
}
impl Source {
    fn new(kind: &'static str, id: &str) -> Self {
        let home = Home::new();
        let (agent, path) = match kind {
            "codex_session" => ("codex", "rollout.jsonl".into()),
            "codex_history" => ("codex", "history.jsonl".into()),
            "grok_session" => ("grok", format!("{id}/updates.jsonl")),
            "pi_session" => ("pi", "session.jsonl".into()),
            "qwen_code" => ("qwen-code", "session.jsonl".into()),
            "subagent" => ("claude-code", format!("subagents/{id}.jsonl")),
            "cowork_audit" => {
                home.file("session.json", json!({"cliSessionId":id}).to_string());
                ("cowork", "session/audit.jsonl".into())
            }
            _ => ("claude", format!("{id}.jsonl")),
        };
        let db = database();
        let target = Target {
            kind,
            agent,
            path: home.file(&path, []),
            machine: "hub".into(),
            ..Default::default()
        };
        Self {
            db,
            target,
            _home: home,
        }
    }
    fn read(&mut self, data: &str) -> Records {
        fs::write(&self.target.path, data).unwrap();
        let bytes = fs::read(&self.target.path).unwrap();
        let prior = self.target.load_state(&self.db).unwrap().map(|v| v.2);
        let mut records = local::parse(&self.target, &bytes).unwrap();
        if let Some(text) = prior.as_deref() {
            local::project_tail(
                &self.db,
                &self.target,
                &bytes,
                &serde_json::from_str(text).unwrap(),
                &mut records,
            );
        }
        let digest = hash(&bytes);
        persist(
            &mut self.db,
            &self.target,
            &mut records,
            "fingerprint",
            &digest,
            bytes.len(),
            prior.as_deref(),
            &HashSet::new(),
        )
        .unwrap();
        records
    }
    fn state(&self) -> Value {
        serde_json::from_str(&self.target.load_state(&self.db).unwrap().unwrap().2).unwrap()
    }
    fn cursor(&self, number: i64, complete: bool) {
        let v = self.state();
        let data = fs::read(&self.target.path).unwrap();
        assert_eq!(v["byte_offset"], data.len());
        assert_eq!(v["prefix_digest"], hash(&data));
        assert_eq!(v["exchange_cursor"], number);
        assert_eq!(v["last_exchange_complete"], complete);
    }
    fn grow(&mut self, prefix: &str, tail: &str) -> Records {
        self.read(prefix);
        let second = self.read(&format!("{prefix}{tail}"));
        assert_eq!(second.sessions.len(), 1);
        second
    }
}
#[test]
fn TestTailReadOfDeletedSessionReadsWholeFile() {
    let mut h = Source::new("claude_session", SESSION);
    let prefix = transcript(1) + &transcript(2);
    h.read(&prefix);
    h.cursor(2, true);
    for table in ["exchanges", "sessions"] {
        h.db.execute(
            &format!("DELETE FROM {table} WHERE session_id=?"),
            [SESSION],
        )
        .unwrap();
    }
    let full = h.read(&(prefix + &transcript(3)));
    assert!(!full.append_only);
    assert_eq!(
        h.db.query_row(
            r##"SELECT count(*) FROM sessions JOIN exchanges USING (session_id)
		WHERE session_id = ? AND human_text = 'question ' || exchange_number
		AND agent_text = 'answer ' || exchange_number AND exchange_number BETWEEN 1 AND 3"##,
            [SESSION],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        3
    );
}
#[test]
fn TestGrowingSessionAppendsWithoutVersioningOldRows() {
    let mut h = Source::new("claude_session", SESSION);
    let mut data = String::new();
    let mut id = None;
    for i in 1..=3 {
        data.push_str(&transcript(i));
        let rows = h.read(&data);
        assert_eq!(rows.sessions[0].exchanges.len(), 1);
        h.cursor(i as i64, true);
        assert_eq!(count(&h.db, "exchanges"), i as i64);
        assert_eq!(count(&h.db, "exchange_versions"), 0);
        let got =
            h.db.query_row(
                "SELECT id FROM exchanges WHERE exchange_number=1",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(got, *id.get_or_insert(got));
    }
    let rewritten = data
        .replace("question 1", "rewritten question")
        .replace("answer 1", "rewritten answer");
    h.read(&rewritten);
    assert_rows(&h.db, &[("exchanges", 3), ("exchange_versions", 1)]);
    for col in ["human_text", "agent_text", "full_text"] {
        assert_eq!(
            count(
                &h.db,
                &format!("pragma_table_info('exchange_versions') WHERE name='{col}'")
            ),
            0
        );
    }
}
#[test]
fn TestAppendableSessionParsersUseStoredExchangeCursor() {
    let f = fixture("TestAppendableSessionParsersUseStoredExchangeCursor");
    let first = transcript(1);
    let second = transcript(2);
    for (kind, id, prefix, tail) in [
        ("claude_session", SESSION, first.clone(), second.clone()),
        ("cowork_audit", "cowork-1", first, second),
        ("codex_session", "codex-1", lines(&f[0..3]), lines(&f[3..5])),
        (
            "codex_history",
            "history-1",
            lines(&f[5..6]),
            lines(&f[6..7]),
        ),
        ("subagent", "child-1", lines(&f[7..9]), lines(&f[9..11])),
        (
            "pi_session",
            "pi:pi-1",
            lines(&f[11..14]),
            lines(&f[14..16]),
        ),
        ("qwen_code", "qwen-1", lines(&f[16..18]), lines(&f[18..20])),
        (
            "grok_session",
            "grok-1",
            lines(&f[20..22]),
            lines(&f[22..24]),
        ),
    ] {
        let mut h = Source::new(kind, id);
        let r = h.grow(&prefix, &tail);
        assert!(r.append_only, "{kind} {r:?}");
        let ses = &r.sessions[0];
        assert_eq!(ses.exchanges.len(), 1, "{kind}");
        let e = &ses.exchanges[0];
        assert_eq!(e.number, Some(2), "{kind}");
        assert_eq!(e.human, "question 2", "{kind}");
        if kind == "codex_session" {
            assert_eq!(ses.meta["model_provider"], "openai");
        }
        h.cursor(2, true);
        assert_eq!(h.state()["exchange_cursors"][id], 2, "{kind}");
    }
}
fn codex_growth(f: &[String]) -> Connection {
    let mut h = Source::new("codex_session", "rollout");
    assert!(!h.grow(&f[0], &f[1]).append_only);
    h.db
}
#[test]
fn TestCompletedCodexTurnKeepsRecoveredToolWithoutIdentity() {
    let f = fixture("TestCompletedCodexTurnKeepsRecoveredToolWithoutIdentity");
    let db = codex_growth(&f);
    let row = db
        .query_row(
            r##"SELECT COUNT(*), COALESCE(MAX(exchange_number), 0),
		SUM(exchange_number IS NULL), MAX(had_error), COALESCE(MAX(error_message), '')
		FROM tool_uses WHERE session_id = ?"##,
            ["completed-recovery"],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(row, (1, 0, 1, 1, f[2].clone()));
}
#[test]
fn TestCompletedRecoveredCodexExchangeKeepsNewToolAsOrphan() {
    let f = fixture("TestCompletedRecoveredCodexExchangeKeepsNewToolAsOrphan");
    let db = codex_growth(&f);
    let row = db
        .query_row(
            r##"SELECT COUNT(*), COALESCE(MAX(exchange_number), 0),
		SUM(exchange_number IS NULL), MAX(tool_name), MAX(tool_params_summary)
		FROM tool_uses WHERE session_id = ?"##,
            ["completed-new-tool"],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(row, (1, 0, 1, "shell".into(), f[2].clone()));
}
fn shell() -> Tool {
    Tool {
        name: "shell".into(),
        params: "inspect".into(),
        ..Default::default()
    }
}
#[test]
fn TestOrphanProjectionDoesNotDeleteAttachedTools() {
    let db = database();
    for attached in [true, false] {
        let mut ses = Session::new("existing-attached-tool", "claude");
        let mut x = Exchange {
            human: "question".into(),
            agent: "answer".into(),
            ..Default::default()
        };
        if attached {
            x.tools.push(shell())
        } else {
            ses.orphans.push(Tool {
                name: "interrupt".into(),
                params: "later".into(),
                ..Default::default()
            })
        }
        ses.exchanges.push(x);
        write(&db, "claude", "claude_session", ses);
    }
    assert_eq!(
        db.query_row(
            r##"SELECT
		(SELECT COUNT(*) FROM tool_uses WHERE session_id = 'existing-attached-tool'
		 AND exchange_number = 1 AND tool_name = 'shell'),
		(SELECT COUNT(*) FROM tool_uses WHERE session_id = 'existing-attached-tool'
		 AND exchange_number IS NULL AND tool_name = 'interrupt')"##,
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        )
        .unwrap(),
        (1, 1)
    );
}
fn assert_conflict(db: &Connection, sql: &str, answer: &str) {
    assert_eq!(
        db.query_row(sql, [], |r| Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?
        )))
        .unwrap(),
        (answer.into(), 1, 1, 0)
    );
}
#[test]
fn TestConflictedCodexCompletionPreservesRecoveredOrphan() {
    let db = codex_growth(&fixture(
        "TestConflictedCodexCompletionPreservesRecoveredOrphan",
    ));
    assert_conflict(
        &db,
        r##"SELECT agent_text,
		(SELECT COUNT(*) FROM tool_uses WHERE session_id = 'conflicted-recovery'),
		(SELECT COUNT(*) FROM tool_uses WHERE session_id = 'conflicted-recovery'
		 AND exchange_number IS NULL),
		(SELECT COUNT(*) FROM tool_uses WHERE session_id = 'conflicted-recovery'
		 AND exchange_number IS NOT NULL)
		FROM exchanges WHERE session_id = 'conflicted-recovery'"##,
        "draft",
    );
}
#[test]
fn TestMappedExchangeConflictPreservesToolsAsOrphans() {
    let db = database();
    for (version, answer) in [
        ("draft", "draft answer"),
        ("final", "conflicting final answer"),
    ] {
        let mut ses = Session::new("mapped-exchange-conflict", "codex");
        ses.exchanges.push(Exchange {
            number: Some(1),
            source_id: "source-turn".into(),
            fingerprint: version.into(),
            human: "question".into(),
            agent: answer.into(),
            tools: if version == "draft" {
                vec![]
            } else {
                vec![shell()]
            },
            ..Default::default()
        });
        write(&db, "codex", "codex_session", ses);
    }
    assert_conflict(
        &db,
        r##"SELECT agent_text,
		(SELECT COUNT(*) FROM tool_uses WHERE session_id = 'mapped-exchange-conflict'),
		(SELECT COUNT(*) FROM tool_uses WHERE session_id = 'mapped-exchange-conflict'
		 AND exchange_number IS NULL),
		(SELECT COUNT(*) FROM tool_uses WHERE session_id = 'mapped-exchange-conflict'
		 AND exchange_number IS NOT NULL)
		FROM exchanges WHERE session_id = 'mapped-exchange-conflict'"##,
        "draft answer",
    );
}
#[test]
fn TestConflictedCodexCompletionPreservesDistinctIdenticalCalls() {
    let f = fixture("TestConflictedCodexCompletionPreservesDistinctIdenticalCalls");
    let db = codex_growth(&f);
    let rows = db
        .prepare(
            r##"SELECT exchange_number, tool_name, tool_params_summary
		FROM tool_uses WHERE session_id = ? ORDER BY id"##,
        )
        .unwrap()
        .query_map(["conflicted-identical-calls"], |r| {
            Ok((
                r.get::<_, Option<i64>>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows, vec![(None, "shell".into(), f[2].clone()); 2]);
}
#[test]
fn TestIncrementalCodexLateVerdictFallsBackToTheFullRollout() {
    let f = fixture("TestIncrementalCodexLateVerdictFallsBackToTheFullRollout");
    let db = codex_growth(&f);
    assert_eq!(
        db.query_row(
            r##"SELECT COUNT(*), had_error, error_message FROM tool_uses
		WHERE session_id = ? AND exchange_number IS NULL"##,
            ["late-verdict"],
            |r| Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?
            ))
        )
        .unwrap(),
        (1, 1, f[2].clone())
    );
}
#[test]
fn TestIncrementalCodexInterruptedTailsFallBackToTheFullRollout() {
    let f = fixture("TestIncrementalCodexInterruptedTailsFallBackToTheFullRollout");
    let events = format!("{}{}", f[2], f[1]);
    for tail in [
        format!("{events}{}", f[3]),
        events.clone(),
        f[1].clone(),
        format!("{}{}", f[1], f[3]),
        format!("{events}{}", f[4]),
        format!("{}{}{}", f[5], f[1], f[6]),
    ] {
        let mut h = Source::new("codex_session", "interrupted-tail");
        let r = h.grow(&f[0], &tail);
        assert!(!r.append_only);
        assert_eq!(r.sessions[0].exchanges.len(), 1, "{tail}");
        assert_eq!(
            h.db.query_row(
                r##"SELECT
				(SELECT COUNT(*) FROM exchanges WHERE session_id = 'interrupted-tail'),
				(SELECT COUNT(*) FROM tool_uses WHERE session_id = 'interrupted-tail'
				 AND exchange_number IS NULL)"##,
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            )
            .unwrap(),
            (1, 1),
            "{tail}"
        );
    }
}
#[test]
fn TestIncrementalOrphanedToolsPreserveAndExtendTheFullProjection() {
    let db = database();
    let t = Target {
        agent: "codex",
        kind: "codex_session",
        ..Default::default()
    };
    for (i, (name, args)) in [
        ("aborted", "full rollout"),
        ("", ""),
        ("superseded", "tail rollout"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut session = Session::new("incremental-orphan-tools", "codex");
        if !name.is_empty() {
            session.orphans.push(Tool {
                name: name.into(),
                params: args.into(),
                ..Default::default()
            });
        }
        save_session(&db, &t, &mut session, &mut source_counts(), 0, i != 0).unwrap();
        if i == 1 {
            assert_eq!(count(&db, "tool_uses WHERE exchange_number IS NULL"), 1);
        }
    }
    let names = db
        .prepare("SELECT tool_name FROM tool_uses WHERE exchange_number IS NULL ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(names, ["aborted", "superseded"]);
}

fn history_tail(data: Vec<String>, first: u64, id: &str, number: i64) {
    let mut h = Source::new("codex_history", "history");
    let prefix = lines(&data[..data.len() - 1]);
    h.read(&prefix);
    let mut held = h.state();
    held["exchange_cursor"] = json!(first);
    held["exchange_cursors"]["history-1"] = json!(first);
    h.target
        .state(&h.db, "fingerprint", None, &held.to_string())
        .unwrap();
    let next = h.read(&lines(&data));
    assert_eq!(next.sessions.len(), 1);
    assert_eq!(next.sessions[0].id, id);
    assert_eq!(next.sessions[0].exchanges.len(), 1);
    assert_eq!(next.sessions[0].exchanges[0].number, Some(number));
    assert_eq!(
        h.state()["exchange_cursors"],
        json!({"history-1":if id=="history-1"{first+1}else{first},"history-2":1})
    );
}
#[test]
fn TestCodexHistoryCursorRemainsPerSession() {
    history_tail(
        fixture("TestCodexHistoryCursorRemainsPerSession"),
        1,
        "history-1",
        2,
    );
}
#[test]
fn TestCodexHistoryCursorStartsNewSessionAtOne() {
    history_tail(
        fixture("TestCodexHistoryCursorStartsNewSessionAtOne"),
        5,
        "history-2",
        1,
    );
}
#[test]
fn TestIncompleteGrowingSessionFallsBackToACompleteReparse() {
    let mut h = Source::new("claude_session", SESSION);
    let question=json!({"type":"user","timestamp":"2026-08-01T10:00:00Z","cwd":"/w/demo","message":{"content":"pending"}}).to_string()+"\n";
    h.read(&question);
    h.cursor(0, false);
    let r = h.read(
        &(question
            + &lines(&fixture(
                "TestIncompleteGrowingSessionFallsBackToACompleteReparse",
            ))),
    );
    assert!(!r.append_only);
    h.cursor(1, true);
    assert_eq!(count(&h.db, "exchanges"), 1);
}
#[test]
fn TestIncompleteSubagentTailForcesACompleteReparse() {
    let mut h = Source::new("subagent", "child-1");
    let f = fixture("TestIncompleteSubagentTailForcesACompleteReparse");
    h.read(&lines(&f[..1]));
    assert_eq!(h.state()["last_exchange_complete"], false);
    let r = h.read(&lines(&f));
    assert!(!r.append_only);
    assert_eq!(r.sessions.len(), 1);
    assert_eq!(r.sessions[0].exchanges.len(), 1);
    assert_eq!(r.sessions[0].exchanges[0].human, "later question");
}
#[test]
fn TestIncrementalPiSessionAdvancesItsTimeline() {
    let f = fixture("TestIncrementalPiSessionAdvancesItsTimeline");
    let mut h = Source::new("pi_session", "pi-timeline");
    assert!(h.grow(&lines(&f[..3]), &lines(&f[3..])).append_only);
    assert_eq!(
        h.db.query_row(
            r##"SELECT started_at, ended_at, duration_minutes FROM sessions
		WHERE session_id = 'pi:pi-timeline'"##,
            [],
            |r| Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?
            ))
        )
        .unwrap(),
        (
            "2026-08-01T13:00:01Z".into(),
            "2026-08-01T13:10:02Z".into(),
            10
        )
    );
}
#[test]
fn TestFullRereadOfGrownClaudeSessionKeepsWhatItGained() {
    let f = fixture("TestFullRereadOfGrownClaudeSessionKeepsWhatItGained");
    let agent = |sec: usize, block: usize| {
        f[0].replace("%02d", &format!("{sec:02}"))
            .replace("%s", &f[block])
            + "\n"
    };
    let ask = format!("{}\n", f[1]);
    let call = agent(2, 2);
    let verdict = format!("{}\n", f[3]);
    let next = lines(&f[4..6]);
    for (before, after, input) in [
        (agent(1, 6), format!("{call}{verdict}{}", agent(4, 7)), 9),
        (agent(1, 8), format!("{call}{verdict}"), 6),
        (call, verdict, 3),
    ] {
        let mut h = Source::new("claude_session", SESSION);
        h.grow(&format!("{ask}{before}"), &format!("{after}{next}"));
        assert_eq!(
            h.db.query_row(
                r##"SELECT
				(SELECT COUNT(*) FROM tool_uses WHERE session_id = ?1 AND exchange_number = 1),
				(SELECT COUNT(*) FROM tool_uses WHERE session_id = ?1 AND exchange_number = 1
				 AND had_error = 1 AND error_message = 'boom'),
				(SELECT tokens_in FROM exchanges WHERE session_id = ?1 AND exchange_number = 1),
				(SELECT ended_at FROM sessions WHERE session_id = ?1)"##,
                [SESSION],
                |r| Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?
                ))
            )
            .unwrap(),
            (1, 1, input, "2026-08-01T10:05:30Z".into()),
            "{before} {after}"
        );
    }
}
#[test]
fn TestClaudeTailAnsweringAPrefixCallFallsBackToAFullRead() {
    let mut h = Source::new("claude_session", SESSION);
    let f = fixture("TestClaudeTailAnsweringAPrefixCallFallsBackToAFullRead");
    let second = h.grow(&lines(&f[..2]), &lines(&f[2..]));
    assert!(!second.append_only);
    assert_eq!(
        h.db.query_row(
            r##"SELECT COUNT(*) FROM tool_uses WHERE session_id = ?
		AND exchange_number = 1 AND had_error = 1 AND error_message = 'rejected'"##,
            [SESSION],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}
fn extension(kind: &'static str, id: &str, f: Vec<String>, answer: &str) {
    let mut h = Source::new(kind, id);
    h.grow(&lines(&f[..2]), &lines(&f[2..]));
    assert_rows(&h.db, &[("exchanges", 1), ("exchange_versions", 1)]);
    assert_eq!(
        h.db.query_row(
            "SELECT agent_text FROM exchanges WHERE session_id=? AND exchange_number=1",
            [id],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        answer
    );
}
#[test]
fn TestSubagentAssistantExtensionRewritesOneExchangeWithLineage() {
    extension(
        "subagent",
        "child-rewrite",
        fixture("TestSubagentAssistantExtensionRewritesOneExchangeWithLineage"),
        "partial\ncomplete",
    )
}
#[test]
fn TestCoworkAssistantExtensionRewritesOneExchangeWithLineage() {
    extension(
        "cowork_audit",
        "cowork-rewrite",
        fixture("TestCoworkAssistantExtensionRewritesOneExchangeWithLineage"),
        "partial\ncomplete",
    )
}
#[test]
fn TestQwenAssistantExtensionRewritesOneExchangeWithLineage() {
    extension(
        "qwen_code",
        "qwen-rewrite",
        fixture("TestQwenAssistantExtensionRewritesOneExchangeWithLineage"),
        "partial\ncomplete",
    )
}
#[test]
fn TestGrokAssistantExtensionRewritesOneExchangeWithLineage() {
    extension(
        "grok_session",
        "grok-rewrite",
        fixture("TestGrokAssistantExtensionRewritesOneExchangeWithLineage"),
        "partialcomplete",
    )
}
#[test]
fn TestLineageDigestFramesEmbeddedNULBoundaries() {
    let h = Source::new("claude_session", SESSION);
    for (human, answer) in [("x\0y", "z"), ("x", "y\0z"), ("x\0y", "z")] {
        let mut ses = Session::new(SESSION, "claude");
        ses.exchanges.push(Exchange {
            number: Some(1),
            human: human.into(),
            agent: answer.into(),
            ..Default::default()
        });
        save_session(&h.db, &h.target, &mut ses, &mut source_counts(), 1, false).unwrap();
    }
    assert_eq!(count(&h.db, "exchange_versions"), 2);
}
