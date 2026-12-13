use super::*;
#[path = "lab.rs"]
mod lab;
use lab::Home;

const CLAUDE: &str = r##"
{"type":"user","timestamp":"2026-08-01T10:00:00.000Z","cwd":"/w/demo","message":{"content":"how many memories are there"}}
{"type":"assistant","timestamp":"2026-08-01T10:00:02.500Z","message":{"content":[{"type":"thinking","thinking":"two words and a count"},{"type":"text","text":"there are three"},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls -la"}}]}}
{"type":"user","timestamp":"2026-08-01T10:00:03.000Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":[{"type":"text","text":"no such directory"}]}]}}
{"type":"assistant","timestamp":"2026-08-01T10:00:04.000Z","message":{"content":[{"type":"text","text":"I will fix it"}]}}
{"type":"user","timestamp":"2026-08-01T10:00:10.000Z","message":{"content":[{"type":"text","text":"and now"}]}}
{"type":"assistant","timestamp":"2026-08-01T10:00:11.000Z","message":{"content":[{"type":"text","text":"ready"}]}}
"##;
const ID: &str = "11111111-2222-3333-4444-555555555555";
fn target(kind: &'static str, agent: &'static str, path: &str) -> Target {
    Target {
        kind,
        agent,
        project: "demo".into(),
        path: path.into(),
        ..Default::default()
    }
}
fn parse_file(kind: &'static str, agent: &'static str, path: &str, data: &str) -> Records {
    parse(&target(kind, agent, path), data.as_bytes()).unwrap()
}
fn claude_records(data: &str) -> Records {
    parse_file(
        "claude_session",
        "claude-code",
        &format!("/w/.claude/projects/-w-demo/{ID}.jsonl"),
        data,
    )
}
fn one(records: &Records) -> &Session {
    assert_eq!(records.sessions.len(), 1);
    &records.sessions[0]
}
fn turn(records: &Records) -> &Exchange {
    let session = one(records);
    assert_eq!(session.exchanges.len(), 1);
    &session.exchanges[0]
}
#[test]
fn TestClaudeSessionSplitsExchangesOnTheHumanTurn() {
    let r = claude_records(CLAUDE);
    let s = one(&r);
    assert_eq!(s.id, ID);
    assert_eq!(s.project, "demo");
    assert_eq!(s.exchanges.len(), 2);
    let a = &s.exchanges[0];
    let b = &s.exchanges[1];
    assert_eq!(a.human, "how many memories are there");
    assert_eq!(a.agent, "there are three\nI will fix it");
    assert_eq!(b.human, "and now");
    assert_eq!(b.agent, "ready");
    assert_eq!(millis(&a.start, &a.end), Some(2500));
    assert_eq!(a.thinking, ["two words and a count"]);
    assert_eq!(a.tools.len(), 1);
    let t = &a.tools[0];
    assert_eq!(t.name, "Bash");
    assert!(t.failed);
    assert_eq!(t.error, "no such directory");
    assert_eq!(t.params, r#"{"command":"ls -la"}"#);
    assert_eq!(s.started, "2026-08-01T10:00:00.000Z");
    assert_eq!(s.ended, "2026-08-01T10:00:11.000Z");
    assert_eq!(millis(&s.started, &s.ended), Some(11000));
}
#[test]
fn TestClaudeSessionMarksWhatComesAfterACompaction() {
    let r = claude_records(
        r##"
{"type":"user","timestamp":"2026-08-01T10:00:00Z","message":{"content":"first"}}
{"type":"assistant","timestamp":"2026-08-01T10:00:01Z","message":{"content":[{"type":"text","text":"one"}]}}
{"type":"summary","summary":"summary of the previous conversation"}
{"type":"user","timestamp":"2026-08-01T10:05:00Z","message":{"content":"second"}}
{"type":"assistant","timestamp":"2026-08-01T10:05:01Z","message":{"content":[{"type":"thinking","thinking":"continuing"},{"type":"text","text":"two"}]}}
"##,
    );
    let s = one(&r);
    assert_eq!(s.exchanges.len(), 2);
    assert!(!s.exchanges[0].compacted);
    assert!(s.exchanges[1].compacted);
    assert_eq!(s.exchanges[1].thinking, ["continuing"]);
    assert_eq!(s.meta["compactions"], 1);
}
#[test]
fn TestClaudeUnansweredTurnIsDeferred() {
    let r = claude_records(
        r##"{"type":"user","timestamp":"2026-08-01T10:00:00Z","message":{"content":"still working"}}"##,
    );
    assert_eq!(r.deferred, 1);
    assert!(one(&r).exchanges.is_empty());
}
#[test]
fn TestClaudeJoinsEveryUserTextBlock() {
    assert_eq!(turn(&claude_records(r##"{"type":"user","message":{"content":[{"type":"text","text":"part one"},{"type":"text","text":"part two"}]}}
{"type":"assistant","message":{"content":"answer"}}"##)).human,"part one\npart two");
}
#[test]
fn TestClaudeCountsAssistantContentWithoutAHumanTurn() {
    let r = claude_records(r##"{"type":"assistant","message":{"content":"orphan answer"}}"##);
    assert_eq!(r.discards.len(), 1);
    assert!(r.discards[0].reason.contains("no open human turn"));
}
#[test]
fn TestClaudeSessionSurvivesGarbage() {
    let r=claude_records(&["{not json",r##"{"type":42,"message":{"content":"a record of another shape"}}"##,r##"{"type":"user","timestamp":"2026-08-01T10:00:00Z","message":{"content":"hello"}}"##,r##"{"type":"assistant","timestamp":"2026-08-01T10:00:01Z","message":{"content":[{"type":"text","text":"bye"}]}}"##,r##"{"type":"assistant","timestamp":"2026"##].join("\n"));
    assert_eq!(turn(&r).human, "hello");
    assert_eq!(
        r.discards
            .iter()
            .filter(|d| d.category == "invalid JSON")
            .count(),
        3
    );
}
#[test]
fn TestClaudeSessionWithoutAnyExchangeIsSkipped() {
    assert!(
        one(&claude_records(
            r##"{"type":"user","message":{"content":"no answer"}}"##
        ))
        .exchanges
        .is_empty()
    );
}
#[test]
fn TestClaudeSessionReadsTheFirstDeclaredCwd() {
    assert_eq!(one(&claude_records(CLAUDE)).meta["cwd"], "/w/demo");
}

fn memory(text: &str) -> Records {
    parse_file(
        "claude_memory",
        "claude",
        "/w/.claude/projects/-w-demo/memory/dash.md",
        text,
    )
}
#[test]
fn TestClaudeMemoryReadsItsFrontmatter() {
    let r = memory(
        "---\nname: the-dash-rule\ntype: feedback\ndescription: how to write\n---\nNever use long dashes in the generated text.\n",
    );
    assert_eq!(r.memories.len(), 1);
    let m = &r.memories[0];
    assert_eq!(m.layer, "feedback");
    assert_eq!(m.content, "Never use long dashes in the generated text.");
    assert_eq!(m.project, "demo");
    assert_eq!(m.agent, "claude-code");
    assert_eq!(m.metadata["_cron_source"], "claude-code");
    assert_eq!(m.metadata["memory_name"], "the-dash-rule");
    assert_eq!(
        m.metadata["file_path"],
        "/w/.claude/projects/-w-demo/memory/dash.md"
    );
}
#[test]
fn TestMemoryWithoutFrontmatterIsAllBody() {
    let r = memory("  a hand-written note  \n");
    let m = &r.memories[0];
    assert_eq!(m.content, "a hand-written note");
    assert!(m.layer.is_empty());
}
#[test]
fn TestMemoryFrontmatterAcceptsCRLFAndQuotedScalars() {
    let r = memory(
        "---\r\nname: 'portable'\r\ntype: \"feedback\"\r\ndescription: 'quoted value'\r\n---\r\nbody\r\n",
    );
    let m = &r.memories[0];
    assert_eq!(m.content, "body");
    assert_eq!(m.layer, "feedback");
    assert_eq!(m.metadata["memory_name"], "portable");
    assert_eq!(m.metadata["memory_description"], "quoted value");
}
#[test]
fn TestAnEmptyMemoryFileIsSkipped() {
    for content in ["", "   \n\n", "---\ntype: feedback\n---\n\n"] {
        assert!(memory(content).memories.is_empty());
    }
}
#[test]
fn TestCodexFileLayerComesFromWhatKindOfFileItIs() {
    for (path, kind) in [
        ("/w/.codex/memories/x.md", "memory"),
        ("/w/.codex/rules/x.rules", "rule"),
    ] {
        let r = parse_file("codex_file", "codex", path, "contenido");
        let m = &r.memories[0];
        assert_eq!(m.layer, "feedback");
        assert_eq!(m.agent, "codex");
        assert_eq!(m.metadata["_cron_source"], "codex");
        assert_eq!(m.metadata["source_type"], kind);
    }
}
fn codex_records(data: &str) -> Records {
    parse_file("codex_session", "codex", "from-the-path.jsonl", data)
}
#[test]
fn TestCodexSessionClosesOnTaskCompleteAndDiscardsAnAbortedTurn() {
    let r = codex_records(
        r##"
{"type":"session_meta","timestamp":"2026-08-01T09:00:00Z","payload":{"id":"c0dec0de","cwd":"/w/demo","timestamp":"2026-08-01T09:00:00Z","cli_version":"1.2.3","model_provider":"openai"}}
{"type":"turn_context","timestamp":"2026-08-01T09:00:01Z","payload":{"turn_id":"t1","model":"gpt-test"}}
{"type":"event_msg","timestamp":"2026-08-01T09:00:02Z","payload":{"type":"user_message","message":"compile the binary"}}
{"type":"response_item","timestamp":"2026-08-01T09:00:03Z","payload":{"type":"reasoning","summary":[{"text":"we have to"},{"text":"compile"}]}}
{"type":"response_item","timestamp":"2026-08-01T09:00:04Z","payload":{"type":"function_call","call_id":"c1","name":"shell","arguments":"{\"cmd\":\"make build\"}"}}
{"type":"response_item","timestamp":"2026-08-01T09:00:05Z","payload":{"type":"function_call_output","call_id":"c1","output":"{\"metadata\":{\"exit_code\":2}}"}}
{"type":"event_msg","timestamp":"2026-08-01T09:02:06Z","payload":{"type":"task_complete","turn_id":"t1","last_agent_message":"it failed"}}
{"type":"event_msg","timestamp":"2026-08-01T09:03:00Z","payload":{"type":"user_message","message":"and now"}}
{"type":"response_item","timestamp":"2026-08-01T09:03:01Z","payload":{"type":"function_call","call_id":"c2","name":"shell","arguments":"{\"cmd\":\"ls\"}"}}
{"type":"event_msg","timestamp":"2026-08-01T09:03:02Z","payload":{"type":"turn_aborted"}}
"##,
    );
    let s = one(&r);
    let e = turn(&r);
    assert_eq!(s.id, "c0dec0de");
    assert_eq!(s.meta["cwd"], "/w/demo");
    assert_eq!(s.meta["model"], "gpt-test");
    assert_eq!(e.human, "compile the binary");
    assert_eq!(e.agent, "it failed");
    assert_eq!(e.thinking, ["we have to compile"]);
    assert_eq!(e.tools.len(), 1);
    assert_eq!(e.tools[0].name, "shell");
    assert!(e.tools[0].failed);
    assert_eq!(s.started, "2026-08-01T09:00:00Z");
    assert_eq!(s.ended, "2026-08-01T09:02:06Z");
    assert_eq!(millis(&s.started, &s.ended), Some(126000));
}
#[test]
fn TestCodexToolWithoutAFailingExitCodeIsNotAnError() {
    let r = codex_records(
        r##"
{"type":"event_msg","timestamp":"2026-08-01T09:00:02Z","payload":{"type":"user_message","message":"lista"}}
{"type":"response_item","payload":{"type":"function_call","call_id":"c1","name":"shell","arguments":"{}"}}
{"type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"error: this word is not a verdict"}}
{"type":"event_msg","timestamp":"2026-08-01T09:00:09Z","payload":{"type":"task_complete","last_agent_message":"hecho"}}
"##,
    );
    let tools = &turn(&r).tools;
    assert_eq!(tools.len(), 1);
    assert!(!tools[0].failed);
}
#[test]
fn TestCodexHoldsTheTurnTheRolloutIsStillWriting() {
    let r = codex_records(
        r##"{"type":"session_meta","timestamp":"2026-08-01T10:00:00Z","payload":{"id":"roll-1","cwd":"/w/demo"}}
{"type":"event_msg","timestamp":"2026-08-01T10:00:01Z","payload":{"type":"user_message","message":"closed question"}}
{"type":"event_msg","timestamp":"2026-08-01T10:00:02Z","payload":{"type":"task_complete","last_agent_message":"the answer"}}
{"type":"event_msg","timestamp":"2026-08-01T10:00:03Z","payload":{"type":"user_message","message":"still being answered"}}
"##,
    );
    assert_eq!(turn(&r).agent, "the answer");
    assert_eq!(r.deferred, 1);
    assert!(r.discards.is_empty());
}
#[test]
fn TestCodexCountsAUserMessageThatSupersedesAnUnclosedTurn() {
    let r = codex_records(
        r##"{"type":"session_meta","timestamp":"2026-08-01T10:00:00Z","payload":{"id":"roll-2","cwd":"/w/demo"}}
{"type":"event_msg","timestamp":"2026-08-01T10:00:01Z","payload":{"type":"user_message","message":"interrupted"}}
{"type":"event_msg","timestamp":"2026-08-01T10:00:02Z","payload":{"type":"user_message","message":"asked again"}}
{"type":"event_msg","timestamp":"2026-08-01T10:00:03Z","payload":{"type":"task_complete","last_agent_message":"the answer"}}
"##,
    );
    assert_eq!(turn(&r).human, "asked again");
    assert_eq!(r.discards.len(), 1);
    assert_eq!(r.discards[0].record, 2);
    assert!(!r.discards[0].reason.is_empty());
}
fn orphan(r: &Records) -> &Tool {
    assert!(turn(r).tools.is_empty());
    assert_eq!(one(r).orphans.len(), 1);
    &one(r).orphans[0]
}
#[test]
fn TestCodexAppliesALateVerdictToTheSupersededOrphan() {
    let r = codex_records(
        r##"{"type":"event_msg","payload":{"type":"user_message","message":"first"}}
{"type":"response_item","payload":{"type":"function_call","call_id":"old","name":"shell"}}
{"type":"event_msg","payload":{"type":"user_message","message":"replacement"}}
{"type":"response_item","payload":{"type":"function_call_output","call_id":"old","output":{"metadata":{"exit_code":1}}}}
{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"done"}}"##,
    );
    assert_eq!(r.discards.len(), 1);
    assert!(orphan(&r).failed);
    assert_eq!(orphan(&r).error, r##"{"metadata":{"exit_code":1}}"##);
}
fn interrupted(data: &str) {
    let r = codex_records(data);
    assert_eq!(turn(&r).human, "interrupted");
    assert_eq!(turn(&r).agent, "partial answer");
    assert_eq!(orphan(&r).name, "shell");
}
#[test]
fn TestCodexRecoveryDoesNotAttachToolsFromAnAbortedEventTurn() {
    interrupted(
        r##"{"type":"event_msg","payload":{"type":"user_message","message":"interrupted"}}
{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"interrupted"}]}}
{"type":"response_item","payload":{"type":"function_call","call_id":"aborted","name":"shell"}}
{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"partial answer"}]}}
{"type":"event_msg","payload":{"type":"turn_aborted"}}"##,
    );
}
#[test]
fn TestCodexResponseOnlyRecoveryKeepsToolsOrphaned() {
    let data = r##"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"interrupted"}]}}
{"type":"response_item","payload":{"type":"function_call","call_id":"response-only","name":"shell"}}
{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"partial answer"}]}}"##;
    for suffix in [
        "",
        r##"
{"type":"event_msg","payload":{"type":"turn_aborted"}}"##,
    ] {
        interrupted(&format!("{data}{suffix}"));
    }
}
fn late(data: &str, human: &str, answer: &str) {
    let r = codex_records(data);
    assert_eq!(turn(&r).human, human);
    assert_eq!(turn(&r).agent, answer);
    assert!(orphan(&r).failed);
    assert_eq!(orphan(&r).error, "failure\nProcess exited with code 1");
}
#[test]
fn TestCodexAppliesALateVerdictToAResponseOnlyOrphan() {
    late(
        r##"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"interrupted"}]}}
{"type":"response_item","payload":{"type":"function_call","call_id":"response-only","name":"shell"}}
{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"partial answer"}]}}
{"type":"event_msg","payload":{"type":"user_message","message":"next"}}
{"type":"response_item","payload":{"type":"function_call_output","call_id":"response-only","output":"failure\nProcess exited with code 1"}}
{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"done"}}"##,
        "next",
        "done",
    );
}
#[test]
fn TestCodexAppliesALateVerdictAfterAResponseOnlyAbort() {
    late(
        r##"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"first"}]}}
{"type":"response_item","payload":{"type":"function_call","call_id":"first-call","name":"shell"}}
{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"first answer"}]}}
{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"second"}]}}
{"type":"event_msg","payload":{"type":"turn_aborted"}}
{"type":"response_item","payload":{"type":"function_call_output","call_id":"first-call","output":"failure\nProcess exited with code 1"}}"##,
        "first",
        "first answer",
    );
}
#[test]
fn TestCodexKeepsToolTelemetryFromInterruptedTurns() {
    let mut lines = vec![];
    for (prefix, count) in [("superseded", 550), ("aborted", 550), ("completed", 471)] {
        lines.push(json!({"type":"event_msg","payload":{"type":"user_message","message":format!("{prefix} turn")}}).to_string());
        for i in 0..count {
            lines.push(json!({"type":"response_item","payload":{"type":"function_call","call_id":format!("{prefix}-{i}"),"name":"shell","arguments":"{}"}}).to_string());
        }
        if prefix == "aborted" {
            lines.push(r#"{"type":"event_msg","payload":{"type":"turn_aborted"}}"#.into());
        }
    }
    lines.push(
        r#"{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"done"}}"#
            .into(),
    );
    let r = codex_records(&lines.join("\n"));
    assert_eq!(turn(&r).tools.len(), 471);
    assert_eq!(one(&r).orphans.len(), 1100);
}
#[test]
fn TestCodexDoesNotStoreReasoningWithNoText() {
    let r = codex_records(
        r##"{"type":"session_meta","timestamp":"2026-08-01T10:00:00Z","payload":{"id":"roll-3","cwd":"/w/demo"}}
{"type":"event_msg","timestamp":"2026-08-01T10:00:01Z","payload":{"type":"user_message","message":"why"}}
{"type":"response_item","timestamp":"2026-08-01T10:00:02Z","payload":{"type":"reasoning","summary":[]}}
{"type":"event_msg","timestamp":"2026-08-01T10:00:03Z","payload":{"type":"task_complete","last_agent_message":"because"}}
"##,
    );
    assert!(turn(&r).thinking.is_empty());
    assert_eq!(r.discards.len(), 1);
    let d = &r.discards[0];
    assert_eq!(d.record, 3);
    assert!(d.excluded);
    assert!(!d.reason.is_empty());
}
#[test]
fn TestCodexReadsTheNewerRolloutShapes() {
    for (data, answer, thought, model, tokens) in [
        (
            r##"{"type":"event_msg","payload":{"type":"user_message","message":"why"}}
{"type":"event_msg","payload":{"type":"agent_reasoning","text":"because of the index"}}
{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"the index"}}"##,
            "the index",
            Some("because of the index"),
            "",
            None,
        ),
        (
            r##"{"type":"event_msg","payload":{"type":"user_message","message":"why"}}
{"type":"event_msg","payload":{"type":"agent_reasoning","text":"because of the index"}}
{"type":"response_item","payload":{"type":"reasoning","summary":[{"text":"because of the index"}]}}
{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"the index"}}"##,
            "the index",
            Some("because of the index"),
            "",
            None,
        ),
        (
            r##"{"type":"event_msg","payload":{"type":"user_message","message":"why"}}
{"type":"response_item","payload":{"type":"reasoning","summary":["first","second"]}}
{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"done"}}"##,
            "done",
            Some("first second"),
            "",
            None,
        ),
        (
            r##"{"type":"turn_context","payload":{"model":"gpt-new","effort":"high","summary":"auto"}}
{"type":"event_msg","payload":{"type":"user_message","message":"why"}}
{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"done"}}"##,
            "done",
            None,
            "gpt-new",
            None,
        ),
        (
            r##"{"type":"event_msg","payload":{"type":"user_message","message":"why"}}
{"type":"event_msg","payload":{"type":"agent_message","message":"the index is stale"}}
{"type":"event_msg","payload":{"type":"task_complete"}}"##,
            "the index is stale",
            None,
            "",
            None,
        ),
        (
            r##"{"type":"event_msg","payload":{"type":"user_message","message":"why"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":10,"output_tokens":2,"reasoning_output_tokens":1}}}}
{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":5,"output_tokens":3,"reasoning_output_tokens":2}}}}
{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"done"}}"##,
            "done",
            None,
            "",
            Some(15),
        ),
        (
            r##"{"type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"the system prompt"}]}}
{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"why"}]}}
{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"the index"}]}}"##,
            "the index",
            None,
            "",
            None,
        ),
    ] {
        let r = codex_records(data);
        let e = turn(&r);
        assert_eq!(e.human, "why");
        assert_eq!(e.agent, answer);
        assert_eq!(e.model, model);
        assert_eq!(e.thinking, thought.into_iter().collect::<Vec<_>>());
        assert_eq!(e.tokens_in, tokens);
    }
}
#[test]
fn TestCodexDoesNotReadTheSameTurnTwice() {
    let r = codex_records(
        r##"{"type":"event_msg","payload":{"type":"user_message","message":"why"}}
{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"why"}]}}
{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"the index"}]}}
{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"the index"}}"##,
    );
    assert_eq!(one(&r).exchanges.len(), 1);
}
#[test]
fn TestCodexNamesTheRecordsItLeavesOutByDesign() {
    let r = codex_records(
        r##"{"type":"event_msg","payload":{"type":"user_message","message":"why"}}
{"type":"event_msg","payload":{"type":"task_started","turn_id":"t1"}}
{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"done"}}
{"type":"not a record shape this build reads"}"##,
    );
    assert_eq!(r.discards.len(), 2);
    assert!(r.discards.iter().all(|d| d.excluded));
}
#[test]
fn TestCodexRecoversLegacyPromptsFromAMetadataBearingRollout() {
    let r = codex_records(
        r##"{"type":"session_meta","timestamp":"2025-11-17T09:42:00Z","payload":{"id":"legacy-one","cwd":"/synthetic/archive","timestamp":"2025-11-17T09:42:00Z","cli_version":"0.58.0","model_provider":"fixture-provider"}}
{"session_id":"legacy-one","ts":1763372540,"text":"inspect the synthetic archive"}
not json
{"type":"compacted","payload":{}}
{"session_id":"legacy-one","ts":1763372660,"text":"verify the synthetic archive"}
{"ts":1763372700,"text":"   "}"##,
    );
    let s = one(&r);
    assert_eq!(s.id, "legacy-one");
    assert_eq!(s.exchanges.len(), 2);
    assert_eq!(s.meta["cwd"], "/synthetic/archive");
    assert_eq!(s.meta["cli_version"], "0.58.0");
    assert_eq!(s.meta["model_provider"], "fixture-provider");
    assert_eq!(s.started, "2025-11-17T09:42:00Z");
    assert_eq!(s.ended, "2025-11-17T09:44:20Z");
    let e = &s.exchanges[1];
    assert_eq!(e.human, "verify the synthetic archive");
    assert!(e.agent.is_empty());
    assert_eq!(e.start, "2025-11-17T09:44:20Z");
    assert!(e.end.is_empty());
    assert!(
        e.model.is_empty()
            && e.provider.is_empty()
            && e.tokens_in.is_none()
            && e.tokens_out.is_none()
    );
    assert!(e.source_id.starts_with("codex-history:"));
    assert_eq!(
        r.discards.iter().map(|d| d.excluded).collect::<Vec<_>>(),
        [false, true, true]
    );
}
#[test]
fn TestUsageTallyTracksInputAndOutputPresenceIndependently() {
    for (input, output) in [(Some(0), None), (None, Some(7)), (Some(3), Some(0))] {
        let mut e = Exchange::default();
        usage(&mut e.tokens_in, &json!(input));
        usage(&mut e.tokens_out, &json!(output));
        assert_eq!(e.tokens_in, input);
        assert_eq!(e.tokens_out, output);
    }
}
#[test]
fn TestPartialUsageAdaptersDoNotInventInputTokens() {
    for records in [
        codex_records(
            r##"{"type":"session_meta","payload":{"id":"partial-usage","cwd":"/w"}}
{"type":"event_msg","payload":{"type":"user_message","message":"count the output"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"output_tokens":7}}}}
{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"seven"}}"##,
        ),
        claude_records(
            r#"{"type":"user","message":{"content":"question"}}
{"type":"assistant","message":{"content":"seven","usage":{"output_tokens":7}}}"#,
        ),
        parse_file(
            "pi_session",
            "pi",
            "pi.jsonl",
            r#"{"type":"session","version":3,"id":"partial-usage","cwd":"/w"}
{"id":"user","type":"message","parentId":null,"message":{"role":"user","content":"question"}}
{"id":"assistant","type":"message","parentId":"user","message":{"role":"assistant","stopReason":"stop","content":"seven","usage":{"output":7}}}
"#,
        ),
    ] {
        let e = turn(&records);
        assert_eq!(e.tokens_in, None);
        assert_eq!(e.tokens_out, Some(7));
    }
}
#[test]
fn TestQualifySessionID() {
    for (machine, id, expected) in [
        ("mini", "abc", "mini/abc"),
        ("mini", "mini/abc", "mini/mini/abc"),
        ("", "abc", "abc"),
    ] {
        assert_eq!(write::qualify_id(machine, id), expected);
    }
}

const PI: &str = r##"{"type":"session","version":3,"id":"pi-77","cwd":"/w/demo","timestamp":"2026-08-01T13:00:00Z"}
{"id":"e1","parentId":null,"type":"message","timestamp":"2026-08-01T13:00:01Z","message":{"role":"user","content":"count the adapters","timestamp":"2026-08-01T13:00:01Z"}}
{"id":"e2","parentId":"e1","type":"message","timestamp":"2026-08-01T13:00:02Z","message":{"role":"assistant","stopReason":"tool","content":[{"type":"thinking","thinking":"we have to count"},{"type":"toolCall","id":"tc1","name":"grep"}]}}
{"id":"e3","parentId":"e2","type":"message","timestamp":"2026-08-01T13:00:03Z","message":{"role":"toolResult","toolCallId":"tc1","isError":false}}
{"id":"e4","parentId":"e3","type":"message","timestamp":"2026-08-01T13:00:04Z","message":{"role":"assistant","stopReason":"stop","content":[{"type":"text","text":"nine"}],"timestamp":"2026-08-01T13:00:04Z"}}
"##;
fn pi_records(data: &str) -> Records {
    parse_file("pi_session", "pi", "session.jsonl", data)
}
#[test]
fn TestPiSessionProjectsTheActiveBranch() {
    let r = pi_records(PI);
    let s = one(&r);
    let e = turn(&r);
    assert_eq!(s.id, "pi:pi-77");
    assert_eq!(s.project, "demo");
    assert_eq!(e.human, "count the adapters");
    assert_eq!(e.agent, "nine");
    assert_eq!(e.source_id, "e1");
    assert!(!e.fingerprint.is_empty());
    assert_eq!(e.thinking.len(), 1);
    assert_eq!(e.tools.len(), 1);
    assert_eq!(e.tools[0].name, "grep");
    assert!(!e.tools[0].failed);
    assert_eq!(millis(&e.start, &e.end), Some(3000));
}
#[test]
fn TestPiFingerprintIsStableAndChangesWithTheTurn() {
    let digest = |data: &str| turn(&pi_records(data)).fingerprint.clone();
    let first = digest(PI);
    assert_eq!(first, digest(PI));
    assert_ne!(first, digest(&PI.replacen("nine", "diez", 1)));
}
#[test]
fn TestPiPlacesThinkingAcrossTheWholeSession() {
    let r=pi_records(&[PI,r##"{"id":"e5","parentId":"e4","type":"message","timestamp":"2026-08-01T13:00:05Z","message":{"role":"user","content":"check again"}}
{"id":"e6","parentId":"e5","type":"message","timestamp":"2026-08-01T13:00:06Z","message":{"role":"assistant","stopReason":"stop","content":[{"type":"thinking","thinking":"verify the count"},{"type":"text","text":"still nine"}]}}
"##].concat());
    let turns = &one(&r).exchanges;
    let positions: Vec<_> = turns
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.thinking.is_empty())
        .map(|(i, _)| write::thinking_position(i as i64 + 1, turns.len()))
        .collect();
    assert_eq!(positions, [0.5, 1.]);
}
#[test]
fn TestPiTurnWithAnUnansweredToolIsDeferredAndNotIngested() {
    let r = pi_records(
        r##"{"type":"session","version":3,"id":"pi-78","cwd":"/w/demo","timestamp":"2026-08-01T13:00:00Z"}
{"id":"e1","parentId":null,"type":"message","message":{"role":"user","content":"start"}}
{"id":"e2","parentId":"e1","type":"message","message":{"role":"assistant","stopReason":"stop","content":[{"type":"toolCall","id":"tc1","name":"grep"}]}}
"##,
    );
    assert!(one(&r).exchanges.is_empty());
    assert_eq!(r.deferred, 1);
}
#[test]
fn TestPiHoldsBackTheLineItIsStillWriting() {
    let r = pi_records(
        &[
            PI,
            r##"{"id":"e5","parentId":"e4","type":"message","message":{"role":"user","cont"##,
        ]
        .concat(),
    );
    assert_eq!(r.deferred, 1);
    assert_eq!(one(&r).exchanges.len(), 1);
}
#[test]
fn TestPiRefusesWhatItCannotReadWithoutGuessing() {
    for rows in [
        vec![r##"{"type":"session","version":2,"id":"p","cwd":"/w"}"##],
        vec![r##"{"id":"e1","parentId":null,"type":"message"}"##],
        vec![r##"{"type":"session","version":3,"id":"p","cwd":"demo"}"##],
        vec![
            r##"{"type":"session","version":3,"id":"p","cwd":"/w"}"##,
            r##"{"id":"a","parentId":null,"type":"message"}"##,
            r##"{"id":"b","parentId":null,"type":"message"}"##,
        ],
        vec![
            r##"{"type":"session","version":3,"id":"p","cwd":"/w"}"##,
            r##"{"id":"a","parentId":null,"type":"message"}"##,
            r##"{"id":"b","parentId":"ghost","type":"message"}"##,
        ],
        vec![
            r##"{"type":"session","version":3,"id":"p","cwd":"/w"}"##,
            r##"{"id":"a","parentId":null,"type":"message"}"##,
            r##"{"id":"b","parentId":"a","type":"message"}"##,
            r##"{"id":"a2","parentId":"a","type":"message"}"##,
            r##"{"id":"a","parentId":null,"type":"message"}"##,
        ],
    ] {
        let data = rows.join("\n") + "\n";
        assert!(
            parse(
                &target("pi_session", "pi", "session.jsonl"),
                data.as_bytes()
            )
            .is_err(),
            "{data}"
        );
    }
}
#[test]
fn TestPiHeaderAloneIsASessionWithNothingInItYet() {
    let r=pi_records(&[r##"{"type":"session","version":3,"id":"pi-79","cwd":"/w/demo","timestamp":"2026-08-01T13:00:00Z"}"##,"\n"].concat());
    assert!(one(&r).exchanges.is_empty());
}
#[test]
fn TestPiDoesNotStoreAThinkingBlockWithNoText() {
    let r = pi_records(
        r##"{"type":"session","version":3,"id":"s1","cwd":"/w/demo","timestamp":"2026-08-01T10:00:00Z"}
{"id":"e1","type":"message","parentId":null,"timestamp":"2026-08-01T10:00:01Z","message":{"role":"user","content":"why"}}
{"id":"e2","type":"message","parentId":"e1","timestamp":"2026-08-01T10:00:02Z","message":{"role":"assistant","stopReason":"stop","content":[{"type":"thinking","thinking":"   "},{"type":"text","text":"because"}]}}
"##,
    );
    assert!(turn(&r).thinking.is_empty());
    assert_eq!(r.discards.len(), 1);
    assert_eq!(r.discards[0].record, 3);
    assert!(!r.discards[0].reason.is_empty());
}
#[test]
fn TestPiProjectsEveryConversationalEntryOnTheActivePath() {
    let r = pi_records(
        r##"{"type":"session","version":3,"id":"complete-pi","cwd":"/synthetic/beacon","timestamp":"2026-08-15T10:00:00Z"}
{"id":"u1","parentId":null,"type":"message","timestamp":"2026-08-15T10:00:01Z","message":{"role":"user","content":[{"type":"text","text":"Inspect the invented beacon."},{"type":"image","data":"synthetic","mimeType":"image/png"}]}}
{"id":"a1","parentId":"u1","type":"message","timestamp":"2026-08-15T10:00:02Z","message":{"role":"assistant","model":"model-alpha/v2","provider":"provider-alpha","stopReason":"toolUse","usage":{"input":4,"output":2,"reasoning":1,"cacheRead":3,"cost":{"total":0.10}},"content":[{"type":"thinking","thinking":"Check the synthetic lens."},{"type":"toolCall","id":"call-1","name":"inspect","arguments":{"target":"beacon"}}]}}
{"id":"r1","parentId":"a1","type":"message","timestamp":"2026-08-15T10:00:03Z","message":{"role":"toolResult","toolCallId":"call-1","toolName":"inspect","isError":false,"content":[{"type":"text","text":"synthetic result"}]}}
{"id":"a2","parentId":"r1","type":"message","timestamp":"2026-08-15T10:00:04Z","message":{"role":"assistant","model":"model-alpha/v2","provider":"provider-alpha","stopReason":"stop","usage":{"input":1,"output":3,"reasoning":0,"cost":{"total":0.05}},"content":[{"type":"text","text":"The invented lens is clear."}]}}
{"id":"cx","parentId":"a2","type":"custom_message","timestamp":"2026-08-15T10:00:05Z","customType":"synthetic-context","content":"Remember the fictional north marker.","display":false}
{"id":"co","parentId":"cx","type":"compaction","timestamp":"2026-08-15T10:00:06Z","summary":"The synthetic beacon was inspected.","tokensBefore":100}
{"id":"bs","parentId":"co","type":"branch_summary","timestamp":"2026-08-15T10:00:07Z","summary":"An invented alternate lens was rejected.","fromId":"a1"}
{"id":"si","parentId":"bs","type":"session_info","timestamp":"2026-08-15T10:00:08Z","name":"Synthetic beacon audit"}
{"id":"u2","parentId":"si","type":"message","timestamp":"2026-08-15T10:00:09Z","message":{"role":"user","content":"Verify the marker."}}
{"id":"b1","parentId":"u2","type":"message","timestamp":"2026-08-15T10:00:10Z","message":{"role":"bashExecution","command":"printf synthetic","output":"synthetic","exitCode":0,"cancelled":false}}
{"id":"a3","parentId":"b1","type":"message","timestamp":"2026-08-15T10:00:11Z","message":{"role":"assistant","model":"model-beta@2026-08","provider":"provider-beta","stopReason":"stop","content":[{"type":"text","text":"The fictional marker is verified."}]}}
{"id":"st","parentId":"a3","type":"custom","timestamp":"2026-08-15T10:00:12Z","customType":"synthetic-state","data":{"cursor":1}}
{"id":"mc","parentId":"st","type":"model_change","timestamp":"2026-08-15T10:00:13Z","provider":"provider-beta","modelId":"model-beta@2026-08"}
{"id":"tc","parentId":"mc","type":"thinking_level_change","timestamp":"2026-08-15T10:00:14Z","thinkingLevel":"high"}
"##,
    );
    let s = one(&r);
    assert_eq!(s.title, "Synthetic beacon audit");
    assert_eq!(s.exchanges.len(), 2);
    let a = &s.exchanges[0];
    let b = &s.exchanges[1];
    assert_eq!(a.model, "model-alpha/v2");
    assert_eq!(a.provider, "provider-alpha");
    assert_eq!(
        (a.tokens_in, a.tokens_out, a.reasoning),
        (Some(8), Some(5), Some(1))
    );
    assert!((a.cost.unwrap() - 0.15).abs() < 1e-9);
    assert_eq!(a.tools.len(), 1);
    assert_eq!(a.tools[0].name, "inspect");
    assert_eq!(a.tools[0].params, r##"{"target":"beacon"}"##);
    assert_eq!(b.model, "model-beta@2026-08");
    assert_eq!(b.provider, "provider-beta");
    assert_eq!(b.tools.len(), 1);
    assert_eq!(b.tools[0].name, "bash");
    assert!(!b.tools[0].failed);
    assert_eq!(b.tools[0].params, "printf synthetic");
    assert_eq!(
        s.context,
        [
            ("context", "Remember the fictional north marker.".into()),
            ("compact", "The synthetic beacon was inspected.".into()),
            ("branch", "An invented alternate lens was rejected.".into())
        ]
    );
    assert!(r.discards.iter().all(|d| d.excluded));
}

const DESKTOP: &str = r##"{
  "cliSessionId": "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
  "sessionId": "local-77",
  "cwd": "/w/demo",
  "title": "  fix the ingest  ",
  "createdAt": 1785542400000,
  "lastActivityAt": 1785542520000,
  "model": "test-model",
  "permissionMode": "acceptEdits",
  "initialMessage": "start with the matrix",
  "userSelectedFolders": ["/w/demo"],
  "enabledMcpTools": []
}"##;
const AUDIT: &str = r##"
{"type":"user","session_id":"cw-1","_audit_timestamp":"2026-08-01T11:00:00Z","message":{"content":[{"type":"text","text":"review the report"}]}}
{"type":"assistant","_audit_timestamp":"2026-08-01T11:00:03Z","message":{"content":"reviewed"}}
{"type":"user","_audit_timestamp":"2026-08-01T11:00:04Z","message":{"content":[{"type":"tool_result","tool_use_id":"x","is_error":false}]}}
{"type":"user","_audit_timestamp":"2026-08-01T11:00:10Z","message":{"content":[{"type":"text","text":"and the second one"}]}}
{"type":"assistant","_audit_timestamp":"2026-08-01T11:00:11Z","message":{"content":[{"type":"text","text":"also"}]}}
"##;
const LOCAL_ID: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
fn desktop(data: &str) -> Records {
    parse_file("session_metadata", "claude-desktop", "local.json", data)
}
#[test]
fn TestSessionMetadataIsASnapshotWithNoExchange() {
    let r = desktop(DESKTOP);
    let s = one(&r);
    assert_eq!(s.id, LOCAL_ID);
    assert!(s.exchanges.is_empty());
    assert_eq!(s.title, "fix the ingest");
    assert_eq!(s.started, "2026-08-01T00:00:00Z");
    assert_eq!(s.ended, "2026-08-01T00:02:00Z");
    assert_eq!(s.meta["entrypoint"], "claude-desktop");
    assert_eq!(s.meta["local_session_id"], "local-77");
    assert!(s.meta.get("enabled_mcp_tools").is_some());
}
#[test]
fn TestCoworkMetadataDeclaresItsOwnEntrypoint() {
    for agent in ["cowork", "claude-cowork"] {
        let r = parse_file("session_metadata", agent, "local.json", DESKTOP);
        assert_eq!(one(&r).agent, "cowork");
        assert_eq!(one(&r).meta["entrypoint"], "claude-cowork");
    }
}
#[test]
fn TestSessionMetadataWithoutAnIdIsSkipped() {
    for input in [r##"{"cwd":"/w/demo"}"##, r##"not json at all"##, r##"[]"##] {
        let r = desktop(input);
        assert!(r.sessions.is_empty());
        assert_eq!(r.discards.len(), 1);
    }
    assert!(
        desktop(r##"{"cwd":"/w/demo"}"##).discards[0]
            .reason
            .contains("cliSessionId or sessionId")
    );
}
#[test]
fn TestZeroEpochIsReportedAsMissing() {
    let r = desktop(r##"{"cliSessionId":"session-1","createdAt":0,"lastActivityAt":0}"##);
    assert!(one(&r).started.is_empty() && one(&r).ended.is_empty());
    assert!(from_epoch(&json!(0)).is_empty());
    assert!(timestamp(&json!("2026-08-01T10:00:00")).is_empty());
    assert_eq!(
        timestamp(&json!("2026-08-01T10:00:00Z")),
        "2026-08-01T10:00:00Z"
    );
}
#[test]
fn TestParserBoundariesRejectZoneLessTimestamps() {
    for r in [
        claude_records(
            r##"{"type":"user","timestamp":"2026-08-01T10:00:00","message":{"content":"question"}}
{"type":"assistant","timestamp":"2026-08-01T10:00:01","message":{"content":"answer"}}"##,
        ),
        codex_records(
            r##"{"type":"session_meta","timestamp":"2026-08-01T10:00:00","payload":{"id":"codex-zone-less","timestamp":"2026-08-01T10:00:00"}}
{"type":"event_msg","timestamp":"2026-08-01T10:00:01","payload":{"type":"user_message","message":"question"}}
{"type":"event_msg","timestamp":"2026-08-01T10:00:02","payload":{"type":"task_complete","last_agent_message":"answer"}}"##,
        ),
        parse_file(
            "subagent",
            "claude",
            "subagent-zone-less.jsonl",
            r##"{"type":"user","sessionId":"parent","agentId":"subagent-zone-less","timestamp":"2026-08-01T10:00:00","message":{"content":"question"}}
{"type":"assistant","sessionId":"parent","agentId":"subagent-zone-less","timestamp":"2026-08-01T10:00:01","message":{"content":"answer"}}"##,
        ),
    ] {
        let s = one(&r);
        let e = turn(&r);
        assert!(
            s.started.is_empty() && s.ended.is_empty() && e.start.is_empty() && e.end.is_empty()
        );
    }
}
fn audit(sidecar: Option<&str>) -> Records {
    let h = Home::new();
    if let Some(data) = sidecar {
        h.file("local.json", data);
    }
    let p = h.file("local/audit.jsonl", AUDIT);
    parse_file("cowork_audit", "cowork", p.to_str().unwrap(), AUDIT)
}
#[test]
fn TestCoworkAuditPairsTurnsAndTakesItsIdentityFromTheSidecar() {
    let r = audit(Some(DESKTOP));
    let s = one(&r);
    assert_eq!(s.id, LOCAL_ID);
    assert_eq!(s.title, "fix the ingest");
    assert_eq!(s.exchanges.len(), 2);
    assert_eq!(s.exchanges[0].agent, "reviewed");
    assert_eq!(s.exchanges[1].human, "and the second one");
}
#[test]
fn TestCoworkAuditWithoutASidecarFallsBackToItsOwnSessionID() {
    assert_eq!(one(&audit(None)).id, "cw-1");
}
#[test]
fn TestCodexAggregateSplitsThreadBlocksWithStableIdentity() {
    let path = "/home/test/.codex/memories/raw_memories.md";
    let r = parse_file(
        "codex_memory_aggregate",
        "codex",
        path,
        include_str!("../../internal/ingest/testdata/codex_raw_memories.fixture"),
    );
    assert_eq!(r.memories.len(), 2);
    for (m, (id, stamp, cwd)) in r.memories.iter().zip([
        (ID, "2026-08-01T10:20:30Z", "/workspace/atlas"),
        (LOCAL_ID, "2026-08-02T11:22:33.456Z", r"C:\workspace\beacon"),
    ]) {
        assert_eq!(m.layer, "feedback");
        assert_eq!(m.created, stamp);
        assert_eq!(m.metadata["thread_id"], id);
        assert_eq!(m.metadata["cwd"], cwd);
        assert_eq!(m.metadata["aggregate_file_path"], path);
        assert_ne!(m.metadata["file_path"], path);
        assert!(s(&m.metadata["file_path"]).contains(id));
    }
    assert!(r.memories[0].content.starts_with("## Thread"));
}
#[test]
fn TestHermesMemorySplitsBlocksAndClassifiesByNature() {
    let path = "/synthetic/home/.hermes/memories/MEMORY.md";
    let data = [
        "The operator identity is a fictional cartographer based in the cobalt archipelago.",
        "Prefer short synthetic replies. Never invent a review finding.",
        "Run the invented compass check before launching a second probe.",
        "  ",
    ]
    .join("\n§\n");
    let r = parse_file("hermes_memory", "hermes", path, &data);
    assert_eq!(r.memories.len(), 3);
    for (m, (layer, snippet)) in r.memories.iter().zip([
        ("user", "operator identity"),
        ("feedback", "Prefer short synthetic replies"),
        ("pattern", "invented compass check"),
    ]) {
        assert_eq!(m.agent, "hermes");
        assert_eq!(m.layer, layer);
        assert!(m.content.contains(snippet));
        let digest = s(&m.metadata["block_hash"]);
        assert!(!digest.is_empty());
        assert_eq!(m.metadata["aggregate_file_path"], path);
        assert_eq!(m.metadata["file_path"], format!("{path}#block={digest}"));
    }
}
#[test]
fn TestGLMSkillKeepsItsCompleteSyntheticDocument() {
    let data = include_str!("../../pkg/parsers/testdata/conformance/glm-skill/skill.data");
    let r = parse_file("glm_skill", "glm", "SKILL.md", data);
    assert_eq!(r.memories.len(), 1);
    assert_eq!(r.memories[0].content, data.trim());
}
fn qwen(data: &str) -> Records {
    parse_file("qwen_code", "qwen-code", "session.jsonl", data)
}
#[test]
fn TestQwenCodePreservesRecordedModelAndUsage() {
    let r = qwen(include_str!(
        "../../pkg/parsers/testdata/conformance/qwen-code-session/session.data"
    ));
    let e = turn(&r);
    assert_eq!(e.model, "synthetic-lab/Quartz-7B");
    assert_eq!(
        (e.tokens_in, e.tokens_out, e.reasoning),
        (Some(11), Some(4), Some(2))
    );
    assert_eq!(r.discards.len(), 1);
    assert!(r.discards[0].excluded);
}
#[test]
fn TestQwenCodeLeavesAnUnrecordedModelEmpty() {
    let r=qwen(&[r##"{"type":"user","sessionId":"model-empty","timestamp":"2026-08-01T09:00:00Z","cwd":"/synthetic/harbour","version":"9.9.9","message":{"role":"user","parts":[{"text":"Name the buoy."}]}}"##,r##"{"type":"assistant","sessionId":"model-empty","timestamp":"2026-08-01T09:00:01Z","cwd":"/synthetic/harbour","version":"9.9.9","message":{"role":"model","parts":[{"text":"Azure."}]}}"##,""].join("\n"));
    assert!(turn(&r).model.is_empty());
}
#[test]
fn TestQwenCodeDefersATruncatedToolLoop() {
    let r=qwen(&[r##"{"type":"user","sessionId":"truncated-loop","timestamp":"2026-08-01T09:00:00Z","cwd":"/synthetic/harbour","version":"9.9.9","message":{"role":"user","parts":[{"text":"Chart the invented buoy."}]}}"##,r##"{"type":"assistant","sessionId":"truncated-loop","timestamp":"2026-08-01T09:00:01Z","cwd":"/synthetic/harbour","version":"9.9.9","model":"synthetic-lab/Quartz-7B","message":{"role":"model","parts":[{"functionCall":{"id":"synthetic-call","name":"chart_buoy","args":{"sector":"blue"}}}]}}"##,r##"{"type":"tool_result","sessionId":"truncated-loop","timestamp":"2026-08-01T09:00:02Z","cwd":"/synthetic/harbour","version":"9.9.9","toolCallResult":{"status":"success"},"message":{"role":"user","parts":[{"functionResponse":{"id":"synthetic-call","name":"chart_buoy","response":{"output":"charted"}}}]}}"##,""].join("\n"));
    assert!(one(&r).exchanges.is_empty());
    assert_eq!(r.deferred, 1);
}

fn sub(data: &str) -> Records {
    parse_file("subagent", "claude-code", "agent.jsonl", data)
}
#[test]
fn TestSubagentIsItsOwnSessionUnderItsParent() {
    let r = sub(r##"
{"type":"user","sessionId":"parent-1","agentId":"child-9","timestamp":"2026-08-01T12:00:00Z","message":{"content":[{"type":"text","text":"find the adapters"}]}}
{"type":"assistant","sessionId":"parent-1","agentId":"child-9","timestamp":"2026-08-01T12:00:02Z","message":{"content":[{"type":"text","text":"there are nine"}]}}
{"type":"assistant","sessionId":"parent-1","agentId":"child-9","timestamp":"2026-08-01T12:00:03Z","message":{"content":[{"type":"text","text":"and none is lost"}]}}
{"type":"user","sessionId":"parent-1","agentId":"child-9","timestamp":"2026-08-01T12:00:10Z","message":{"content":[{"type":"text","text":"thanks"}]}}
{"type":"assistant","sessionId":"parent-1","agentId":"child-9","timestamp":"2026-08-01T12:00:11Z","message":{"content":[{"type":"text","text":"you are welcome"}]}}
"##);
    let s = one(&r);
    assert_eq!(s.id, "child-9");
    assert_eq!(s.meta["parent_session_id"], "parent-1");
    assert_eq!(s.exchanges.len(), 2);
    assert_eq!(s.exchanges[0].agent, "there are nine\nand none is lost");
    assert_eq!(s.exchanges[1].agent, "you are welcome");
}
#[test]
fn TestSubagentDoesNotMergeAcrossDiscardedRecords() {
    let r = sub(&[
        r##"{"type":"user","sessionId":"p","agentId":"c","message":{"content":"question"}}"##,
        r##"{"type":"assistant","sessionId":"p","agentId":"c","message":{"content":"first"}}"##,
        r##"{"type":"progress","sessionId":"p","agentId":"c","message":{"content":"gap"}}"##,
        r##"{"type":"assistant","sessionId":"p","agentId":"c","message":{"content":"second"}}"##,
    ]
    .join("\n"));
    assert_eq!(turn(&r).agent, "first");
}
#[test]
fn TestSubagentWithoutAnAgentIDKeepsTheSessionAndDeclaresNoParent() {
    let r = sub(
        r##"{"type":"user","sessionId":"solo-1","timestamp":"2026-08-01T12:00:00Z","message":{"content":"hello"}}
{"type":"assistant","sessionId":"solo-1","timestamp":"2026-08-01T12:00:01Z","message":{"content":[{"type":"text","text":"bye"}]}}"##,
    );
    let session = one(&r);
    assert_eq!(session.id, "solo-1");
    assert!(s(&session.meta["parent_session_id"]).is_empty());
}
#[test]
fn TestSubagentCompactLandsAsAThinkingBlock() {
    let r = parse_file(
        "subagent",
        "claude-code",
        "compact-3.jsonl",
        r##"{"type":"system","sessionId":"parent-1","agentId":"compact-3","message":{"content":[{"type":"text","text":"summary: three decisions and a red"}]}}"##,
    );
    let s = one(&r);
    assert!(s.exchanges.is_empty());
    assert_eq!(s.context.len(), 1);
    assert_eq!(s.context[0].0, "compact");
    assert_eq!(s.context[0].1.split_whitespace().count(), 6);
}
#[test]
fn TestClassifySubagentReadsTheKindOffTheName() {
    for (name, kind) in [
        ("aside_question-1", "aside_question"),
        ("acompact-2", "compact"),
        ("compact-3", "compact"),
        ("agent-4", "subagent"),
    ] {
        assert_eq!(subagent::classify(&format!("{name}.jsonl")), kind);
    }
}
#[test]
fn TestLooksLikeSubagentRejectsAForeignTranscriptUnderASharedRoot() {
    assert_eq!(
        subagent::probe(r##"{"type":"user","sessionId":"s","message":{"content":"hello"}}"##),
        Some(true)
    );
    assert_eq!(
        subagent::probe(r##"{"event":"turn","payload":{"role":"user"}}"##),
        Some(false)
    );
    assert_eq!(subagent::probe("no json here\n"), None);
}
#[test]
fn TestSubagentCountsUnpairedTurns() {
    for (data,expected,numbers) in [([r##"{"type":"user","sessionId":"p","agentId":"c","message":{"content":"first"}}"##,r##"{"type":"assistant","sessionId":"p","agentId":"c","message":{"content":"only answer"}}"##,r##"{"type":"user","sessionId":"p","agentId":"c","message":{"content":"second"}}"##,r##"{"type":"user","sessionId":"p","agentId":"c","message":{"content":"third"}}"##].join("\n"),1,vec![3,4]),(r##"{"type":"assistant","sessionId":"p","agentId":"c","message":{"content":"unprompted"}}"##.into(),0,vec![1])]{
        let r=sub(&data);assert_eq!(r.sessions.iter().map(|s|s.exchanges.len()).sum::<usize>(),expected);assert_eq!(r.deferred,1);
        assert_eq!(r.discards.iter().map(|d|d.record).collect::<Vec<_>>(),numbers);assert!(r.discards.iter().all(|d|!d.reason.is_empty()));
    }
}
#[test]
fn TestSubagentDoesNotAttachAnAnswerToAnAbandonedPrompt() {
    let r = sub(
        r##"{"type":"user","sessionId":"p","agentId":"c","message":{"content":"abandoned"}}
{"type":"user","sessionId":"p","agentId":"c","message":{"content":"current"}}
{"type":"assistant","sessionId":"p","agentId":"c","message":{"content":"answer"}}
"##,
    );
    let e = turn(&r);
    assert_eq!(e.human, "current");
    assert_eq!(e.agent, "answer");
    assert_eq!(r.discards.len(), 1);
    assert_eq!(r.discards[0].record, 1);
}
#[test]
fn TestUnknownSubagentProbeIsCounted() {
    let r = sub(&format!(
        "{}{}\n",
        "garbage\n".repeat(50),
        r##"{"type":"user","sessionId":"late","message":{"content":"valid tail"}}"##
    ));
    assert_eq!(r.discards.len(), 1);
    assert!(r.discards[0].reason.contains("probe window"));
}

const GROK: &str = r##"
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
"##;
fn updates(data: &str, summary: Option<&str>, id: &str) -> Records {
    let h = Home::new();
    let base = format!(".grok/sessions/%2Fsynthetic%2Flighthouse/{id}");
    if let Some(body) = summary {
        h.file(&format!("{base}/summary.json"), body);
    }
    let p = h.file(&format!("{base}/updates.jsonl"), data);
    parse_file("grok_session", "grok", p.to_str().unwrap(), data)
}
#[test]
fn TestGrokSessionReassemblesTheMeasuredUpdateStream() {
    let r = updates(GROK, None, "fixture-session");
    let s = one(&r);
    assert_eq!(s.id, "fixture-session");
    assert_eq!(s.agent, "grok");
    assert_eq!(s.project, "lighthouse");
    assert_eq!(s.meta["cwd"], "/synthetic/lighthouse");
    assert_eq!(s.exchanges.len(), 2);
    let a = &s.exchanges[0];
    assert_eq!(a.source_id, "grok-prompt:1");
    assert_eq!(a.human, "compile the fixture");
    assert_eq!(a.agent, "I will repair it.");
    assert_eq!(a.start, from_epoch(&json!(1785585601)));
    assert_eq!(a.end, from_epoch(&json!(1785585608)));
    assert_eq!(millis(&a.start, &a.end), Some(7000));
    assert_eq!(a.model, "grok-fixture-model");
    assert!(a.provider.is_empty());
    assert_eq!(
        a.thinking,
        [
            "inspect the target",
            "Inspect the fixture\nRepair the fixture"
        ]
    );
    assert_eq!(a.tools.len(), 1);
    let t = &a.tools[0];
    assert_eq!(t.name, "run_terminal_command");
    assert!(t.failed && t.error.contains("synthetic failure"));
    assert_eq!(s.started, a.start);
    assert_eq!(s.ended, s.exchanges[1].end);
    assert_eq!(r.discards.len(), 2);
    assert!(r.discards.iter().all(|d| d.excluded));
}
#[test]
fn TestGrokUpdateShapes() {
    for (lines, count, deferred, why, design) in [
        (
            vec![
                r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"wait"},"_meta":{"promptIndex":1}}},"timestamp":1785585600}"##,
            ],
            0,
            1,
            "",
            false,
        ),
        (
            vec![
                r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"split "}}},"timestamp":1785585600}"##,
                r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"question"}}},"timestamp":1785585600}"##,
                r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"one answer"}}},"timestamp":1785585601}"##,
            ],
            1,
            0,
            "",
            false,
        ),
        (
            vec![
                r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"first question"}}},"timestamp":1785585600}"##,
                r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"first answer"}}},"timestamp":1785585601}"##,
                r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"second question"}}},"timestamp":1785585602}"##,
                r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"second answer"}}},"timestamp":1785585603}"##,
            ],
            2,
            0,
            "",
            false,
        ),
        (
            vec![
                r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"orphan answer"}}},"timestamp":1785585600}"##,
            ],
            0,
            0,
            "before any user prompt",
            false,
        ),
        (
            vec![
                "{not-json}",
                r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"question"},"_meta":{"promptIndex":1}}},"timestamp":1785585600}"##,
                r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"answer"}}},"timestamp":1785585601}"##,
            ],
            1,
            0,
            "invalid JSON",
            false,
        ),
        (
            vec![
                r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"question"},"_meta":{"promptIndex":1}}},"timestamp":1785585600}"##,
                r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"resource_link","uri":"fixture://invented"}}},"timestamp":1785585601}"##,
            ],
            0,
            1,
            "grok agent attachment not ingested: resource_link",
            true,
        ),
        (
            vec![
                r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"question"},"_meta":{"promptIndex":1}}},"timestamp":1785585600}"##,
                r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_thought_chunk","content":"not an object"}},"timestamp":1785585601}"##,
            ],
            0,
            1,
            "invalid Grok agent thought content",
            false,
        ),
        (
            vec![
                r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"future_semantic_surface"}},"timestamp":1785585600}"##,
            ],
            0,
            0,
            "unknown Grok content update",
            false,
        ),
        (
            vec![
                r##"{"method":"_x.ai/session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"turn_completed"}},"timestamp":1785585600}"##,
            ],
            0,
            0,
            "runtime update",
            true,
        ),
    ] {
        let r = updates(&lines.join("\n"), None, "fixture");
        assert_eq!(one(&r).exchanges.len(), count, "{why}");
        assert_eq!(r.deferred, deferred, "{why}");
        if !why.is_empty() {
            assert!(
                r.discards
                    .iter()
                    .any(|d| d.reason.contains(why) && d.excluded == design),
                "{why}"
            );
        }
    }
}
#[test]
fn TestGrokSessionMetadataSnapshotsTheSessionsIdentityAndSpan() {
    let r = parse_file(
        "grok_session_metadata",
        "grok",
        "summary.json",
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
    let s = one(&r);
    assert_eq!(s.id, "22222222-3333-4444-5555-666666666666");
    assert_eq!(s.agent, "grok");
    assert!(s.exchanges.is_empty());
    assert_eq!(s.started, "2026-08-01T14:00:00.123456Z");
    assert_eq!(s.ended, "2026-08-01T14:00:30Z");
    assert_eq!(millis(&s.started, &s.ended).unwrap() / 60000, 0);
    assert_eq!(s.title, "the ninth fixture");
    assert_eq!(s.meta["model"], "grok-fixture-model");
    assert_eq!(s.meta["cwd"], "/w/demo");
}
#[test]
fn TestGrokUpdateStreamTakesOnlyItsTitleFromTheSidecar() {
    let r = updates(
        GROK,
        Some(
            r##"{
  "info": {"id": "another-id", "cwd": "/w/demo"},
  "created_at": "2026-08-01T14:00:00Z",
  "updated_at": "2026-08-01T14:00:30Z",
  "generated_title": "the ninth fixture"
}"##,
        ),
        "path-session",
    );
    let s = one(&r);
    assert_eq!(s.id, "path-session");
    assert_eq!(s.title, "the ninth fixture");
    assert_ne!(s.started, "2026-08-01T14:00:00Z");
    assert_ne!(s.ended, "2026-08-01T14:00:30Z");
}
#[test]
fn TestGrokToolCallCarriesItsOwnFailure() {
    let r=updates(&[r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"patch it"},"_meta":{"promptIndex":1}}},"timestamp":1785585600}"##,r##"{"method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"tool_call","toolCallId":"tool-1","status":"failed","kind":"edit","content":[{"type":"diff","path":"/synthetic/fixture.go"}]}},"timestamp":1785585601}"##].join("\n"),None,"fixture");
    let tools = &turn(&r).tools;
    assert_eq!(tools.len(), 1);
    assert!(tools[0].failed);
    assert!(tools[0].error.contains("/synthetic/fixture.go"));
}
#[test]
fn TestGrokSessionMetadataIdentity() {
    for (data, path, want) in [
        (
            r##"{"info":{"id":"payload-id","cwd":"/w/demo"}}"##,
            "summary.json",
            "payload-id",
        ),
        (
            r##"{"info":{"id":"payload-id","cwd":"/w/demo"}}"##,
            "directory-session/summary.json",
            "directory-session",
        ),
        (r##"{"info":{"cwd":"/w/demo"}}"##, "summary.json", ""),
    ] {
        let r = parse_file("grok_session_metadata", "grok", path, data);
        if want.is_empty() {
            assert!(r.sessions.is_empty());
            assert_eq!(r.discards.len(), 1);
        } else {
            assert_eq!(one(&r).id, want);
        }
    }
}
