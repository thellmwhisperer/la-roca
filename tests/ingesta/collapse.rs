use super::lab::Home;
use rusqlite::params;
use serde_json::{Value, json};
fn apply(h: &Home) -> Value {
    let report = h.run(&["dedup", "sessions", "--apply"]);
    assert_eq!(report["applied"], true);
    report
}
fn seeded(sql: &str) -> (Home, Value) {
    let h = Home::new();
    h.init();
    h.corpus().execute_batch(sql).unwrap();
    let r = apply(&h);
    assert_eq!(r["groups"].as_array().unwrap().len(), 1);
    (h, r["groups"][0].clone())
}
fn assert_columns(h: &Home, sql: &str, want: &[&str]) {
    let db = h.corpus();
    let mut stmt = db.prepare(sql).unwrap();
    assert_eq!(stmt.column_count(), want.len());
    let mut rows = stmt.query([]).unwrap();
    let row = rows.next().unwrap().unwrap();
    for (i, expected) in want.iter().enumerate() {
        let field = row.get_ref(i).unwrap();
        let actual = if let Ok(n) = field.as_i64() {
            n.to_string()
        } else {
            field.as_str().unwrap().to_owned()
        };
        assert_eq!(&actual, expected, "column {i} of {sql}");
    }
}
#[test]
fn TestCollapseSessionsAnyIdLength() {
    let h = Home::new();
    h.init();
    let stem = format!("opencode:ses_{}", "a".repeat(25));
    let keep = format!("{stem}0");
    let remove = format!("{stem}1");
    let other = format!("{stem}2");
    h.corpus()
        .execute(
            r##"INSERT INTO sessions (session_id, source_agent, started_at, title, metadata) VALUES
		(?, 'opencode', '2026-01-01', 'siblings', '{"copy":0}'),
		(?, 'opencode', '2026-01-01', 'siblings', '{"copy":1}'),
		(?, 'pi', '2026-01-01', 'siblings', '{"copy":2}'),
		(?, 'opencode', '2026-01-01', 'siblings', '{"copy":3}')"##,
            params![keep, remove, other, stem],
        )
        .unwrap();
    h.corpus()
        .execute(
            r##"INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
		(?, 1, 'full question', 'full answer'), (?, 1, 'question', 'answer')"##,
            params![keep, remove],
        )
        .unwrap();
    let report = apply(&h);
    let groups = report["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1);
    let g = &groups[0];
    assert_eq!(g["keep"], keep);
    assert_eq!(g["session_ids"], json!([keep, remove]));
    assert_eq!(g["remove"], json!([remove]));
    assert_eq!(
        h.value::<String>(
            r##"SELECT group_concat(session_id, ' ' ORDER BY session_id) FROM sessions"##
        ),
        format!("{stem} {keep} {other}")
    );
}
#[test]
fn TestCollapseSessionsMergesUncontainedCopies() {
    let (h, _) = seeded(
        r##"INSERT INTO sessions (session_id, title, metadata)
		VALUES ('sibling0', 'topic', '{"copy":0}'), ('sibling1', 'topic', '{"copy":1}');
		INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text, human_timestamp, agent_timestamp) VALUES
		('sibling0', 1, 'shared question', 'shared answer', '2026-01-01T10:00:00Z', '2026-01-01T10:00:01Z'),
		('sibling0', 2, 'kept question', 'kept answer', '2026-01-01T10:01:00Z', '2026-01-01T10:01:01Z'),
		('sibling1', 1, 'shared question', 'shared answer', '2026-01-01T10:00:00Z', '2026-01-01T10:00:01Z'),
		('sibling1', 2, 'extra topic', 'extra reply', '2026-01-01T10:02:00Z', '2026-01-01T10:02:01Z')"##,
    );
    assert_columns(
        &h,
        r##"SELECT group_concat(session_id ORDER BY session_id) FROM sessions"##,
        &["sibling0"],
    );
    assert_columns(
        &h,
        r##"SELECT group_concat(human_text || '/' || agent_text, '|' ORDER BY exchange_number)
		FROM exchanges WHERE session_id = 'sibling0'"##,
        &["shared question/shared answer|kept question/kept answer|extra topic/extra reply"],
    );
    assert_columns(
        &h,
        r##"SELECT human_timestamp, agent_timestamp FROM exchanges
		WHERE session_id = 'sibling0' AND human_text = 'extra topic'"##,
        &["2026-01-01T10:02:00Z", "2026-01-01T10:02:01Z"],
    );
    assert_columns(
        &h,
        r##"SELECT canonical_id FROM session_id_remaps WHERE old_id = 'sibling1'"##,
        &["sibling0"],
    );
}
#[test]
fn TestCollapseSessionsMergesIdenticalUncontainedCopiesInOneApply() {
    let (h, _) = seeded(
        r##"INSERT INTO sessions (session_id, title, metadata)
		VALUES ('sibling0', 'topic', '{"copy":0}'), ('sibling1', 'topic', '{"copy":1}'), ('sibling2', 'topic', '{"copy":2}');
		INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
		('sibling0', 1, 'shared question', 'shared answer'),
		('sibling0', 2, 'kept question', 'kept answer'),
		('sibling0', 3, 'last question', 'last answer'),
		('sibling1', 1, 'shared question', 'shared answer'),
		('sibling1', 2, 'extra topic', 'extra reply'),
		('sibling2', 1, 'shared question', 'shared answer'),
		('sibling2', 2, 'extra topic', 'extra reply');
		INSERT INTO thinking_blocks (session_id, exchange_number, full_text) VALUES
		('sibling0', 1, 'shared thinking'), ('sibling1', 1, 'shared thinking'), ('sibling2', 1, 'shared thinking');
		INSERT INTO tool_uses (session_id, exchange_number, tool_name) VALUES
		('sibling1', 2, 'extra tool'), ('sibling2', 2, 'extra tool')"##,
    );
    assert_columns(
        &h,
        r##"SELECT
		(SELECT group_concat(session_id, ' ' ORDER BY session_id) FROM sessions),
		(SELECT group_concat(human_text, '|' ORDER BY exchange_number) FROM exchanges WHERE session_id = 'sibling0'),
		(SELECT group_concat(e.human_text || ':' || t.tool_name) FROM tool_uses t
		  JOIN exchanges e ON e.session_id = t.session_id AND e.exchange_number = t.exchange_number),
		(SELECT group_concat(session_id || ':' || full_text) FROM thinking_blocks),
		(SELECT group_concat(old_id || '>' || canonical_id, ' ' ORDER BY old_id) FROM session_id_remaps)"##,
        &[
            "sibling0",
            "shared question|kept question|last question|extra topic",
            "extra topic:extra tool",
            "sibling0:shared thinking",
            "sibling1>sibling0 sibling2>sibling0",
        ],
    );
}
#[test]
fn TestCollapseSessionsKeepsUncontainedCopyWithStrandedThinking() {
    let (h, g) = seeded(
        r##"INSERT INTO sessions (session_id, title, metadata)
		VALUES ('sibling0', 'topic', '{"copy":0}'), ('sibling1', 'topic', '{"copy":1}');
		INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
		('sibling0', 1, 'shared question', 'shared answer'),
		('sibling0', 2, 'kept question', 'kept answer'),
		('sibling1', 1, 'shared question', 'shared answer'),
		('sibling1', 2, 'extra topic', 'extra reply');
		INSERT INTO thinking_blocks (session_id, exchange_number, full_text) VALUES
		('sibling1', 1, 'thinking only the copy holds')"##,
    );
    assert_eq!(g["status"], "uncontained");
    assert_eq!(g["remove"], json!([]));
    assert_eq!(g["exchanges_to_remove"], 0);
    assert_columns(
        &h,
        r##"SELECT
		(SELECT group_concat(session_id, ' ' ORDER BY session_id) FROM sessions),
		(SELECT group_concat(human_text, '|' ORDER BY exchange_number) FROM exchanges WHERE session_id = 'sibling1'),
		(SELECT group_concat(human_text, '|' ORDER BY exchange_number) FROM exchanges WHERE session_id = 'sibling0'),
		(SELECT group_concat(session_id || ':' || exchange_number || ':' || full_text) FROM thinking_blocks),
		(SELECT COUNT(*) FROM sqlite_master WHERE name = 'session_id_remaps')"##,
        &[
            "sibling0 sibling1",
            "shared question|extra topic",
            "shared question|kept question",
            "sibling1:1:thinking only the copy holds",
            "0",
        ],
    );
}
#[test]
fn TestCollapseSessionsKeepsContainedCopyWithStrandedChildren() {
    let (h, g) = seeded(
        r##"INSERT INTO sessions (session_id, source_agent, started_at, title, metadata) VALUES
		('sibling0', 'pi', '2026-01-01', 'topic', '{"copy":0}'),
		('sibling1', 'pi', '2026-01-01', 'topic', '{"copy":1}');
		INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
		('sibling0', 1, 'shared question', 'shared answer'),
		('sibling1', 1, 'shared question', 'shared answer');
		INSERT INTO tool_uses (session_id, exchange_number, tool_name, tool_params_summary) VALUES
		('sibling0', 1, 'read', NULL), ('sibling0', 1, 'grep', NULL),
		('sibling1', 1, 'read', 'first.txt'), ('sibling1', 1, 'grep', 'second.txt');
		INSERT INTO thinking_blocks (session_id, exchange_number, full_text) VALUES
		('sibling0', 1, 'shared thinking'), ('sibling1', 1, 'shared thinking'),
		('sibling1', 1, 'thinking only the copy holds')"##,
    );
    assert_eq!(g["status"], "collapse");
    assert_eq!(g["remove"], json!([]));
    assert_columns(
        &h,
        r##"SELECT
		(SELECT COALESCE(group_concat(tool_name || ':' || tool_params_summary, '|' ORDER BY tool_params_summary), '')
		 FROM tool_uses WHERE session_id = 'sibling1'),
		(SELECT COALESCE(group_concat(full_text, '|' ORDER BY full_text), '') FROM thinking_blocks WHERE session_id = 'sibling1')"##,
        &[
            "read:first.txt|grep:second.txt",
            "shared thinking|thinking only the copy holds",
        ],
    );
}
#[test]
fn TestCollapseSessionsKeepsContainedCopyWithToolTheKeptSessionLacks() {
    let (h, g) = seeded(
        r##"INSERT INTO sessions (session_id, source_agent, started_at, title, metadata) VALUES
		('sibling0', 'pi', '2026-01-01', 'topic', '{"copy":0}'),
		('sibling1', 'pi', '2026-01-01', 'topic', '{"copy":1}');
		INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
		('sibling0', 1, 'shared question', 'shared answer'),
		('sibling1', 1, 'shared question', 'shared answer');
		INSERT INTO tool_uses (session_id, exchange_number, tool_name, tool_params_summary, error_message) VALUES
		('sibling1', 1, 'bash', NULL, 'permission denied')"##,
    );
    assert_eq!(g["remove"], json!([]));
    assert_columns(
        &h,
        r##"SELECT
		(SELECT group_concat(session_id, ' ' ORDER BY session_id) FROM sessions),
		(SELECT COALESCE(group_concat(session_id || ':' || tool_name || ':' || error_message, '|'), '') FROM tool_uses)"##,
        &["sibling0 sibling1", "sibling1:bash:permission denied"],
    );
}
#[test]
fn TestCollapseSessionsRemovesContainedCopyWithPoorerChildren() {
    let (h, g) = seeded(
        r##"INSERT INTO sessions (session_id, source_agent, started_at, title, metadata) VALUES
		('sibling0', 'pi', '2026-01-01', 'topic', '{"copy":0}'),
		('sibling1', 'pi', '2026-01-01', 'topic', '{"copy":1}');
		INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
		('sibling0', 1, 'shared question', 'shared answer'),
		('sibling1', 1, 'shared question', 'shared answer');
		INSERT INTO tool_uses (session_id, exchange_number, tool_name, tool_params_summary, had_error) VALUES
		('sibling0', 1, 'read', 'first.txt', 0), ('sibling0', 1, 'grep', 'second.txt', 0),
		('sibling1', 1, 'read', NULL, 1), ('sibling1', 1, 'grep', NULL, 0);
		INSERT INTO thinking_blocks (session_id, exchange_number, full_text, position_in_session) VALUES
		('sibling0', 1, 'shared thinking', 0.25), ('sibling1', 1, 'shared thinking', 0.75)"##,
    );
    assert_eq!(g["keep"], "sibling0");
    assert_eq!(g["remove"], json!(["sibling1"]));
    assert_columns(
        &h,
        r##"SELECT
		(SELECT group_concat(session_id, ' ' ORDER BY session_id) FROM sessions),
		(SELECT group_concat(session_id || ':' || tool_name || ':' || tool_params_summary, '|' ORDER BY tool_params_summary) FROM tool_uses),
		(SELECT group_concat(session_id || ':' || full_text, '|') FROM thinking_blocks)"##,
        &[
            "sibling0",
            "sibling0:read:first.txt|sibling0:grep:second.txt",
            "sibling0:shared thinking",
        ],
    );
}
fn copies(h: &Home, symbol: &str) -> (String, String) {
    let stem = symbol.repeat(35);
    let a = format!("{stem}0");
    let b = format!("{stem}1");
    h.corpus()
        .execute(
            r##"INSERT INTO sessions (session_id, title, metadata)
			VALUES (?, ?, '{"copy":0}'), (?, ?, '{"copy":1}')"##,
            params![a, stem, b, stem],
        )
        .unwrap();
    (a, b)
}
#[test]
fn TestCollapseSessionsApplyHandlesContainedAndUncontainedCopies() {
    let h = Home::new();
    h.init();
    let mut groups = vec![];
    for (ch, answer, n) in [
        ("a", "answer", 2),
        (
            "b",
            "answer with more text missing from the kept exchange",
            3,
        ),
    ] {
        let (a, b) = copies(&h, ch);
        h.corpus().execute(r##"INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
			(?, 1, 'question continued', 'answer continued'), (?, 2, 'next question', 'next answer'),
			(?, 1, 'question', ?)"##,params![a,a,b,answer]).unwrap();
        groups.push((a, b, n));
    }
    apply(&h);
    for (a, b, n) in groups {
        let got = h
            .corpus()
            .query_row(
                r##"SELECT (SELECT COUNT(*) FROM sessions WHERE session_id IN (?, ?)),
			(SELECT COUNT(*) FROM exchanges WHERE session_id IN (?, ?))"##,
                params![a, b, a, b],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .unwrap();
        assert_eq!(got, (1, n));
    }
}
#[test]
fn TestCollapseSessionsApplyMatchesTextAcrossNumbers() {
    let h = Home::new();
    h.init();
    let mut groups = vec![];
    for (ch, question, n) in [("a", "question", 3), ("b", "missing human line", 4)] {
        let (a, b) = copies(&h, ch);
        h.corpus().execute(r##"INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
			(?, 1, 'first question continued', 'first answer'),
			(?, NULL, '', 'preface: subagent answer continued'),
			(?, 2, 'next topic', 'next answer'),
			(?, NULL, ?, 'first answer'),
			(?, 21, '', 'subagent answer')"##,params![a,a,a,b,question,b]).unwrap();
        groups.push((a, b, n));
    }
    apply(&h);
    for (a, b, n) in groups {
        let got = h
            .corpus()
            .query_row(
                r##"SELECT (SELECT COUNT(*) FROM sessions WHERE session_id IN (?, ?)),
			(SELECT COUNT(*) FROM exchanges WHERE session_id = ?),
			(SELECT COUNT(*) FROM exchanges WHERE session_id = ?)"##,
                params![a, b, a, b],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(got, (1, n, 0));
    }
}
#[test]
fn TestCollapseSessionsContainedAcrossIds() {
    let h = Home::new();
    h.init();
    h.corpus()
        .execute_batch(
            r##"INSERT INTO sessions (session_id, source_agent, started_at, title) VALUES
		('original', 'claude-code', '2026-07-30T21:22:20.769Z', 'Old title'),
		('resumed', 'claude-code', '2026-07-30T21:22:20.769Z', 'New title'),
		('unique', 'claude-code', '2026-08-01T21:22:20.769Z', 'Fork'),
		('extended', 'claude-code', '2026-08-01T21:22:20.769Z', 'Continuation'),
		('other-agent', 'pi', '2026-09-01T21:22:20.769Z', 'Old title'),
		('claude-copy', 'claude-code', '2026-09-01T21:22:20.769Z', 'New title');
		INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
		('original', 1, 'question', 'answer'), ('original', 2, NULL, ''),
		('resumed', 1, 'first question', ''), ('resumed', 2, '', 'first answer'),
		('resumed', 3, 'later question', 'later answer'),
		('unique', 1, 'question', 'unique reply'),
		('extended', 1, 'first question', 'first answer'), ('extended', 2, 'next', 'reply'),
		('other-agent', 1, 'question', 'answer'),
		('claude-copy', 1, 'first question', 'first answer'), ('claude-copy', 2, 'next', 'reply')"##,
        )
        .unwrap();
    apply(&h);
    assert_columns(
        &h,
        r##"SELECT group_concat(session_id, ' ' ORDER BY session_id) FROM sessions"##,
        &["claude-copy extended other-agent resumed unique"],
    );
    assert_columns(
        &h,
        r##"SELECT old_id, canonical_id FROM session_id_remaps"##,
        &["original", "resumed"],
    );
}
