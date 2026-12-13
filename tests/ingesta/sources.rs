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
        include_bytes!("../../pkg/parsers/testdata/conformance/qwen-code-session/session.data"),
    );
    h.file(
        ".glm/skills/synthetic-compass/SKILL.md",
        include_bytes!("../../pkg/parsers/testdata/conformance/glm-skill/skill.data"),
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
