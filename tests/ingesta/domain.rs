//! Acceptance examples from features/ingest, except the installer journey.
//! Every example initializes a private home and invokes the Cargo-built binary.
use super::{
    account::{db, delta, load, source},
    ids::export_id,
    lab::Home,
};
use rusqlite::Connection;
use rusqlite::fallible_iterator::FallibleIterator;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
const CLAUDE: &str = "11111111-2222-3333-4444-555555555555";
const CODEX: &str = "codex-acceptance-session";
const GROK: &str = "22222222-3333-7444-5555-666666666666";
const HERMES: &str = "hermes-acceptance-session";
const ROLLOUT: &str = ".codex/sessions/2026/08/01/rollout.jsonl";
const CORPUS: &str = ".roca/plugins/roca-corpus/roca-corpus.db";
const FAMILIES: [(&str, &str); 9] = [
    ("claude", "Claude Code"),
    ("claude-desktop", "Claude Desktop"),
    ("cowork", "Cowork"),
    ("codex", "Codex CLI"),
    ("opencode", "OpenCode"),
    ("zcode", "ZCode"),
    ("pi", "Pi"),
    ("hermes", "Hermes"),
    ("grok", "Grok Build"),
];
fn support() -> &'static str {
    if cfg!(target_os = "macos") {
        "Library/Application Support/Claude"
    } else if cfg!(windows) {
        "AppData/Roaming/Claude"
    } else {
        ".config/Claude"
    }
}
fn human(h: &Home, dry: bool) -> String {
    let mut cmd = h.plain(&["ingest"]);
    if dry {
        cmd.arg("--dry-run");
    }
    let output = cmd.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}
fn row<'a>(output: &'a str, name: &str) -> &'a str {
    let lines = output
        .lines()
        .filter(|s| s.starts_with(&format!("  ✓ {name} ")))
        .collect::<Vec<_>>();
    assert_eq!(lines.len(), 1, "{name} in {output}");
    lines[0]
}
fn query_checks(h: &Home, checks: &[(&str, i64)]) {
    for &(query, n) in checks {
        assert_eq!(h.value::<i64>(query), n, "{query}");
    }
}
fn append(file: &Path, text: &str) {
    fs::OpenOptions::new()
        .append(true)
        .open(file)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
}
fn workspace(h: &Home, project: &str) -> String {
    h.0.join("workspace")
        .join(project)
        .to_string_lossy()
        .into_owned()
}
fn encode(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}
fn project_dir(h: &Home, project: &str) -> String {
    let part = if project.is_empty() {
        "-unknown-absolute-project".into()
    } else {
        h.file(
            ".roca/config.toml",
            format!(
                "[defaults]\nworkspace_roots=[{:?}]\n",
                h.0.join("workspace")
            ),
        );
        encode(&workspace(h, project))
    };
    format!(".claude/projects/{part}")
}
fn turn(n: usize, cwd: &str, rich: bool, model: &str) -> String {
    let ts = format!("2026-08-01T10:00:{:02}Z", 10 * n);
    let mut user =
        json!({"type":"user","timestamp":ts,"message":{"content":format!("question {n}")}});
    if !cwd.is_empty() {
        user["cwd"] = json!(cwd);
    }
    let blocks:Value=serde_json::from_str(if rich{r##"[{"type":"thinking","thinking":"inspect the contract"},{"type":"text","text":"answer"},{"type":"tool_use","id":"tool-1","name":"Read","input":{"path":"contract"}}]"##}else{r##"[{"type":"text","text":"answer"}]"##}).unwrap();
    let mut answer = json!({"type":"assistant","timestamp":ts,"message":{"content":blocks}});
    if !model.is_empty() {
        answer["message"]["model"] = json!(model);
    }
    format!("{user}\n{answer}\n")
}
fn claude(h: &Home, project: &str, rich: bool, model: &str) -> PathBuf {
    let dir = project_dir(h, project);
    let cwd = if project.is_empty() {
        String::new()
    } else {
        workspace(h, project)
    };
    h.file(&format!("{dir}/{CLAUDE}.jsonl"), turn(1, &cwd, rich, model))
}
fn codex(h: &Home, model: &str) {
    let meta = json!({"type":"session_meta","timestamp":"2026-08-01T11:00:00Z","payload":{"id":CODEX,"cwd":workspace(h,"codex-project"),"timestamp":"2026-08-01T11:00:00Z"}});
    let context = if model.is_empty() {
        String::new()
    } else {
        format!(
            "{}\n",
            json!({"type":"turn_context","timestamp":"2026-08-01T11:00:01Z","payload":{"turn_id":"turn-1","model":model}})
        )
    };
    let user = json!({"type":"event_msg","timestamp":"2026-08-01T11:00:02Z","payload":{"type":"user_message","message":"question"}});
    let task = json!({"type":"event_msg","timestamp":"2026-08-01T11:00:03Z","payload":{"type":"task_complete","last_agent_message":"answer"}});
    h.file(ROLLOUT, format!("{meta}\n{context}{user}\n{task}\n"));
}
fn machinery(h: &Home) -> PathBuf {
    h.file(ROLLOUT,r##"{"type":"session_meta","timestamp":"2026-08-01T11:00:00Z","payload":{"id":%q,"cwd":%q,"timestamp":"2026-08-01T11:00:00Z","model_provider":"acceptance-provider"}}
{"type":"turn_context","timestamp":"2026-08-01T11:00:01Z","payload":{"turn_id":"turn-1","model":"acceptance-model","effort":"high","summary":"auto"}}
{"type":"event_msg","timestamp":"2026-08-01T11:00:02Z","payload":{"type":"task_started","turn_id":"turn-1"}}
{"type":"event_msg","timestamp":"2026-08-01T11:00:03Z","payload":{"type":"user_message","message":"question"}}
{"type":"event_msg","timestamp":"2026-08-01T11:00:04Z","payload":{"type":"agent_reasoning","text":"the machinery is not the conversation"}}
{"type":"event_msg","timestamp":"2026-08-01T11:00:05Z","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":40,"output_tokens":6,"reasoning_output_tokens":3}}}}
{"type":"event_msg","timestamp":"2026-08-01T11:00:06Z","payload":{"type":"task_complete","last_agent_message":"answer"}}
"##.replacen("%q",&json!(CODEX).to_string(),1).replacen("%q",&json!(workspace(h,"codex-provenance")).to_string(),1))
}
fn cowork(h: &Home) -> PathBuf {
    let base = format!("{}/local-agent-mode-sessions", support());
    h.file(&format!("{base}/cowork.json"),json!({"cliSessionId":"cowork-acceptance-session","cwd":workspace(h,"cowork-project"),"title":"cowork"}).to_string());
    h.file(&format!("{base}/cowork/audit.jsonl"),[r##"{"type":"user","session_id":"cowork-acceptance-session","_audit_timestamp":"2026-08-01T12:00:00Z","message":{"content":"question"}}"##,r##"{"type":"assistant","_audit_timestamp":"2026-08-01T12:00:01Z","message":{"content":"answer"}}"##,""].join("\n"))
}
fn fixture_db(h: &Home, name: &str) -> Connection {
    Connection::open(h.file(name, [])).unwrap()
}
fn hermes(h: &Home, model: &str) -> PathBuf {
    let path = h.file(".hermes/state.db", []);
    let db = Connection::open(&path).unwrap();
    for sql in [
        r##"CREATE TABLE sessions (id TEXT PRIMARY KEY, source TEXT, model TEXT, cwd TEXT, title TEXT, started_at REAL, ended_at REAL, end_reason TEXT, message_count INTEGER)"##,
        r##"CREATE TABLE messages (id INTEGER PRIMARY KEY, session_id TEXT, role TEXT, content TEXT, reasoning_content TEXT, tool_calls TEXT, tool_name TEXT, timestamp REAL, active INTEGER, finish_reason TEXT)"##,
    ] {
        db.execute_batch(sql).unwrap();
    }
    db.execute(r##"INSERT INTO sessions VALUES ('hermes-acceptance-session','tui',?,?,'hermes',1785542400,1785542460,'stop',2)"##,(model,workspace(h,"hermes-project"))).unwrap();
    for sql in [
        r##"INSERT INTO messages VALUES (1,'hermes-acceptance-session','user','question',NULL,NULL,NULL,1785542400,1,NULL)"##,
        r##"INSERT INTO messages VALUES (2,'hermes-acceptance-session','assistant','answer',NULL,NULL,NULL,1785542401,1,'stop')"##,
    ] {
        db.execute_batch(sql).unwrap();
    }
    path
}
fn seed(h: &Home, family: &str, model: &str) {
    let cwd = workspace(h, &format!("{family}-project"));
    match family {
        "claude" => {
            claude(h, "claude-project", false, model);
        }
        "claude-desktop" => {
            h.file(&format!("{}/claude-code-sessions/desktop.json",support()),json!({"cliSessionId":"desktop-acceptance-session","cwd":cwd,"title":"desktop","model":model,"createdAt":1785542400000_i64,"lastActivityAt":1785542460000_i64}).to_string());
        }
        "cowork" => {
            cowork(h);
        }
        "codex" => codex(h, model),
        "opencode" | "zcode" => {
            let (path, sql) = if family == "opencode" {
                (
                    ".local/share/opencode/opencode.db",
                    include_str!("fixtures/opencode-acceptance.sql"),
                )
            } else {
                (
                    ".zcode/cli/db/db.sqlite",
                    include_str!("fixtures/zcode-acceptance.sql"),
                )
            };
            fixture_db(h, path)
                .execute_batch(&sql.replace("@cwd@", &cwd.replace('\'', "''")))
                .unwrap();
        }
        "pi" => {
            let header = json!({"type":"session","version":3,"id":"pi-acceptance-session","cwd":cwd,"timestamp":"2026-08-01T13:00:00Z"});
            h.file(&format!(".pi/agent/sessions/{}/session.jsonl",encode(&cwd)),[&header.to_string(),r##"{"id":"p1","parentId":null,"type":"message","timestamp":"2026-08-01T13:00:01Z","message":{"role":"user","content":"question"}}"##,r##"{"id":"p2","parentId":"p1","type":"message","timestamp":"2026-08-01T13:00:02Z","message":{"role":"assistant","stopReason":"stop","content":[{"type":"text","text":"answer"}]}}"##,""].join("\n"));
        }
        "hermes" => {
            hermes(h, model);
        }
        "grok" => {
            let base = format!(
                ".grok/sessions/{}/{GROK}",
                cwd.replace('/', "%2F").replace('\\', "%5C")
            );
            h.file(&format!("{base}/summary.json"),json!({"info":{"id":GROK,"cwd":cwd},"created_at":"2026-08-01T15:00:00Z","updated_at":"2026-08-01T15:00:01Z","generated_title":"grok","current_model_id":model}).to_string());
            h.file(&format!("{base}/updates.jsonl"),[r##"{"method":"_x.ai/session/update","params":{"sessionId":%[1]q,"update":{"sessionUpdate":"turn_completed"}},"timestamp":1785596400}"##,r##"{"method":"session/update","params":{"sessionId":%[1]q,"update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"question"},"_meta":{"modelId":"grok-model","promptIndex":1}}},"timestamp":1785596400}"##,r##"{"method":"session/update","params":{"sessionId":%[1]q,"_meta":{"promptId":"grok-acceptance-prompt"},"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"answer"}}},"timestamp":1785596401}"##,""].join("\n").replace("%[1]q",&json!(GROK).to_string()));
        }
        _ => panic!("unknown family {family}"),
    }
}
fn detection() {
    let h = db();
    for root in [
        ".claude/projects",
        ".codex",
        ".pi/agent/sessions",
        ".grok/sessions",
        &format!("{}/claude-code-sessions", support()),
        &format!("{}/local-agent-mode-sessions", support()),
    ] {
        fs::create_dir_all(h.0.join(root)).unwrap();
    }
    for path in [
        ".local/share/opencode/opencode.db",
        ".zcode/cli/db/db.sqlite",
        ".hermes/state.db",
    ] {
        h.file(path, "route marker");
    }
    let r = h.run(&["ingest", "--dry-run"]);
    assert_eq!(r["detected_agents"], json!(FAMILIES.map(|(f, _)| f)));
    let only = db();
    fs::create_dir_all(only.0.join(".codex")).unwrap();
    let r = only.run(&["ingest", "--dry-run"]);
    assert_eq!(r["errors"], 0);
    assert!(
        r["agents_not_found"]
            .as_array()
            .unwrap()
            .contains(&json!("pi"))
    );
}
fn attribution() {
    for (path, name) in [
        ("anchor", "anchor"),
        ("", ""),
        (".treehouse/Here comes the sun", "Here comes the sun"),
    ] {
        let h = db();
        let transcript = claude(&h, path, false, "");
        if path.starts_with('.') {
            let dir = transcript.parent().unwrap().join("memory");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("fact.md"), "Attribution fact.\n").unwrap();
        }
        let v = h.ingest();
        assert_eq!(
            h.value::<String>("SELECT coalesce(project,'') FROM sessions"),
            name
        );
        if path.is_empty() {
            assert_eq!(h.count("sessions WHERE project IS NULL"), 1);
            assert!(
                v["warnings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|w| w.as_str().unwrap().contains("stored with no project"))
            );
        }
        if path.starts_with('.') {
            assert_eq!(h.value::<String>("SELECT project FROM memories"), name);
        }
    }
    let h = db();
    for (name, _) in FAMILIES {
        seed(&h, name, "");
    }
    let v = h.ingest();
    assert_eq!(v["errors"], 0, "{}", v["error_details"]);
    assert_eq!(
        h.value::<i64>("SELECT count(DISTINCT source_agent) FROM sessions"),
        9
    );
    for (agent, surface) in FAMILIES {
        let found = h.column(&format!(
            "SELECT DISTINCT source_surface FROM sessions WHERE source_agent='{agent}'"
        ));
        assert_eq!(found.len(), 1, "{agent}");
        assert!(
            found[0] == surface || (agent == "hermes" && found[0].starts_with("Hermes/")),
            "{agent}: {found:?}"
        );
    }
    for agent in ["claude", "claude-desktop", "codex", "hermes", "grok"] {
        let h = db();
        seed(&h, agent, "contract-model");
        h.ingest();
        assert_eq!(
            h.value::<String>("SELECT json_extract(metadata,'$.model') FROM sessions"),
            "contract-model",
            "{agent}"
        );
    }
}
fn checked(h: &Home) -> Value {
    let r = h.ingest();
    assert_eq!(r["errors"], 0, "{}", r["error_details"]);
    r
}
fn malformed(h: &Home, skipped: bool) {
    let p = if skipped {
        let path = claude(h, "report-errors", false, "");
        checked(h);
        path.parent()
            .unwrap()
            .join("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee.jsonl")
    } else {
        h.file(
            ".claude/projects/malformed/99999999-8888-7777-6666-555555555555.jsonl",
            [],
        )
    };
    fs::write(p, "this is not json\n{nor is this}\n").unwrap();
    let r = h.ingest();
    assert_eq!(r["errors"], 1);
    assert_eq!(r["error_details"].as_array().unwrap().len(), 1);
    if skipped {
        assert_eq!(r["files_skipped"], 1);
    }
}
fn parsing() {
    let h = db();
    claude(&h, "parsing", true, "");
    checked(&h);
    for table in ["sessions", "exchanges", "thinking_blocks", "tool_uses"] {
        assert_eq!(h.count(table), 1, "{table}");
    }
    for name in ["claude", "codex"] {
        let h = db();
        let file = if name == "claude" {
            format!("{}/memory/durable.md", project_dir(&h, "memory-project"))
        } else {
            ".codex/memories/durable.md".into()
        };
        h.file(&file, "durable family memory\n");
        checked(&h);
        assert_eq!(
            h.count(&format!(
                "memories WHERE source_agent LIKE '{name}%' AND content='durable family memory'"
            )),
            1
        );
    }
    let h = db();
    codex(&h, "");
    checked(&h);
    query_checks(
        &h,
        &[(
            r##"SELECT COUNT(*) FROM sessions s JOIN exchanges e USING (session_id) WHERE s.source_agent = 'codex'"##,
            1,
        )],
    );
    let h = db();
    seed(&h, "opencode", "");
    let v = checked(&h);
    query_checks(
        &h,
        &[
            (
                r##"SELECT COUNT(*) FROM exchanges WHERE session_id = 'opencode:opencode-acceptance-session'"##,
                3,
            ),
            (
                r##"SELECT COUNT(*) FROM exchanges WHERE session_id = 'opencode:opencode-acceptance-session'
			  AND model IN ('synthetic-opencode-a','synthetic-opencode-b')"##,
                2,
            ),
            (
                r##"SELECT COUNT(*) FROM thinking_blocks WHERE session_id = 'opencode:opencode-acceptance-session'
			  AND full_text = 'synthetic reasoning'"##,
                1,
            ),
            (
                r##"SELECT COUNT(*) FROM tool_uses WHERE session_id = 'opencode:opencode-acceptance-session'
			  AND tool_name = 'read' AND tool_params_summary = '{"filePath":"synthetic.txt"}'"##,
                1,
            ),
            (
                r##"SELECT COUNT(*) FROM exchanges WHERE session_id = 'opencode:opencode-acceptance-session'
			  AND agent_text LIKE '%synthetic-hash%' AND agent_text LIKE '%synthetic.txt%'"##,
                1,
            ),
            (
                r##"SELECT json_array_length(json_extract(metadata, '$.todos')) FROM sessions
			  WHERE session_id = 'opencode:opencode-acceptance-session'"##,
                1,
            ),
            (
                r##"SELECT
			(SELECT COUNT(*) FROM exchanges WHERE COALESCE(human_text,'') LIKE '%OPENCODE-%-SENTINEL%'
			 OR COALESCE(agent_text,'') LIKE '%OPENCODE-%-SENTINEL%') +
			(SELECT COUNT(*) FROM thinking_blocks WHERE COALESCE(full_text,'') LIKE '%OPENCODE-%-SENTINEL%') +
			(SELECT COUNT(*) FROM tool_uses WHERE COALESCE(tool_params_summary,'') LIKE '%OPENCODE-%-SENTINEL%')"##,
                0,
            ),
        ],
    );
    for key in ["seen", "converted"] {
        assert_eq!(v["message_coverage"]["opencode"][key], 3);
    }
    let h = db();
    seed(&h, "zcode", "");
    checked(&h);
    query_checks(
        &h,
        &[
            (
                r##"SELECT COUNT(*) FROM sessions WHERE session_id = 'zcode:zcode-acceptance-session'
			  AND source_agent = 'zcode' AND source_surface = 'ZCode'"##,
                1,
            ),
            (
                r##"SELECT COUNT(*) FROM exchanges WHERE session_id = 'zcode:zcode-acceptance-session'"##,
                2,
            ),
            (
                r##"SELECT COUNT(*) FROM exchanges WHERE session_id = 'zcode:zcode-acceptance-session'
			  AND model = 'synthetic-zcode-model' AND provider = 'synthetic-zcode-provider'"##,
                2,
            ),
            (
                r##"SELECT COUNT(*) FROM exchanges WHERE session_id = 'zcode:zcode-acceptance-session'
			  AND ((human_text IS NOT NULL AND human_timestamp IS NOT NULL)
			    OR (agent_text IS NOT NULL AND agent_timestamp IS NOT NULL))"##,
                2,
            ),
            (
                r##"SELECT COUNT(*) FROM thinking_blocks WHERE session_id = 'zcode:zcode-acceptance-session'"##,
                1,
            ),
            (
                r##"SELECT COUNT(*) FROM tool_uses WHERE session_id = 'zcode:zcode-acceptance-session'
			  AND tool_name = 'Read'"##,
                1,
            ),
            (
                r##"SELECT COUNT(*) FROM ingest_file_state WHERE source_agent = 'zcode'
			  AND source_kind = 'zcode_database'"##,
                1,
            ),
            (
                r##"SELECT COUNT(*) FROM exchanges WHERE COALESCE(human_text, '')
			  LIKE '%ZCODE-HIDDEN-ACCEPTANCE-SENTINEL%'"##,
                0,
            ),
        ],
    );
    let h = db();
    machinery(&h);
    checked(&h);
    let p: (String, String, i64, i64, i64) = h
        .corpus()
        .query_row(
            r##"SELECT model, provider, tokens_in, tokens_out, tokens_reasoning
			FROM exchanges WHERE session_id = ?"##,
            [CODEX],
            |r| r.try_into(),
        )
        .unwrap();
    assert_eq!(
        p,
        (
            "acceptance-model".into(),
            "acceptance-provider".into(),
            40,
            6,
            3
        )
    );
    let h = db();
    h.file(&format!("{}/memory/declared.md",project_dir(&h,"metadata")),"---\nname: declared-name\ntype: feedback\ndescription: declared-description\n---\nDurable markdown body.\n");
    checked(&h);
    query_checks(
        &h,
        &[(
            r##"SELECT COUNT(*) FROM memories WHERE content = 'Durable markdown body.' AND layer = 'feedback' AND json_extract(metadata, '$.memory_name') = 'declared-name' AND json_extract(metadata, '$.memory_description') = 'declared-description'"##,
            1,
        )],
    );
    malformed(&db(), false);
    let h = db();
    claude(&h, "instructions", false, "");
    for f in [
        ".claude/CLAUDE.md",
        ".codex/AGENTS.md",
        "workspace/instructions/CLAUDE.md",
        "workspace/instructions/AGENTS.md",
    ] {
        h.file(
            f,
            "# Instructions\n\ninstruction sentinel must never enter memory\n",
        );
    }
    checked(&h);
    assert_eq!(
        h.count("memories WHERE content LIKE '%instruction sentinel%'"),
        0
    );
    assert_eq!(
        h.count("ingest_file_state WHERE path LIKE '%CLAUDE.md' OR path LIKE '%AGENTS.md'"),
        0
    );
}
fn antigravity() {
    for (root, title, project) in [
        ("antigravity-cli", "Chart the invented moon.", "moon-atlas"),
        ("antigravity", "Invented \"Moon\" Chart", ""),
    ] {
        let h = db();
        let dir = format!(".gemini/{root}");
        let file=h.file(&format!("{dir}/brain/synthetic-antigravity-session/.system_generated/logs/transcript_full.jsonl"),include_bytes!("../../tests/fixtures/parsers/testdata/conformance/antigravity-session/transcript_full.jsonl"));
        let data = fixture_db(&h, &format!("{dir}/conversation_summaries.db"));
        for q in [
            r##"CREATE TABLE conversation_summaries (conversation_id text PRIMARY KEY,
		   title text NOT NULL DEFAULT "", preview text NOT NULL DEFAULT "",
		   workspace_uris text NOT NULL, last_modified_time integer)"##,
            r##"INSERT INTO conversation_summaries VALUES ('another-conversation', 'Another title',
		   'Another preview', '["file:///elsewhere/another-project"]', 1)"##,
        ] {
            data.execute_batch(q).unwrap();
        }
        if project.is_empty() {
            h.file(&format!("{dir}/annotations/synthetic-antigravity-session.pbtxt"),r##"title:"Invented \"Moon\" Chart" last_user_view_time:{seconds:1795400967 nanos:337000000}"##);
        } else {
            data.execute(
                r##"INSERT INTO conversation_summaries VALUES ('synthetic-antigravity-session', '',
		   'Chart the invented moon.', ?, 2)"##,
                [json!([format!(
                    "file://{}",
                    workspace(&h, project).replace('\\', "/")
                )])
                .to_string()],
            )
            .unwrap();
        }
        drop(data);
        let dry = human(&h, true);
        assert!(row(&dry, "antigravity").contains("1 file seen · 1 parsed"));
        checked(&h);
        query_checks(
            &h,
            &[
                (r##"SELECT COUNT(*) FROM sessions"##, 1),
                (
                    r##"SELECT COUNT(*) FROM sessions WHERE session_id = 'antigravity:synthetic-antigravity-session'
			AND source_agent = 'antigravity' AND source_surface = 'Antigravity'"##,
                    1,
                ),
                (r##"SELECT COUNT(*) FROM exchanges"##, 1),
                (
                    r##"SELECT COUNT(*) FROM exchanges WHERE session_id = 'antigravity:synthetic-antigravity-session'
			AND exchange_number = 1 AND human_text = 'Chart the invented moon.'
			AND agent_text = 'I will check the chart.' || char(10) || 'The moon is cobalt.'
			AND human_timestamp = '2026-08-01T00:00:01Z' AND agent_timestamp = '2026-08-01T00:00:04Z'
			AND model = 'synthetic-gemini' AND tokens_in = 18 AND tokens_out = 8"##,
                    1,
                ),
                (r##"SELECT COUNT(*) FROM thinking_blocks"##, 2),
                (
                    r##"SELECT COUNT(*) FROM thinking_blocks WHERE session_id = 'antigravity:synthetic-antigravity-session'
			AND exchange_number = 1 AND full_text IN ('Check the chart first.', 'Summarize the chart.')"##,
                    2,
                ),
                (r##"SELECT COUNT(*) FROM tool_uses"##, 1),
                (
                    r##"SELECT COUNT(*) FROM tool_uses WHERE session_id = 'antigravity:synthetic-antigravity-session'
			AND exchange_number = 1 AND tool_name = 'read_file' AND tool_params_summary = '{"path":"chart.txt"}'"##,
                    1,
                ),
            ],
        );
        assert_eq!(
            h.corpus()
                .query_row(
                    r##"SELECT COUNT(*) FROM sessions
			WHERE session_id = 'antigravity:synthetic-antigravity-session'
			AND title = ? AND COALESCE(project, '') = ?"##,
                    (title, project),
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
        let second = checked(&h);
        assert_eq!(second["files_skipped"], 1);
        delta(&second, 0, 0, 0);
        if project.is_empty() {
            append(
                &file,
                r##"{"type":"SYSTEM_MESSAGE","content":"Synthetic system notice.","created_at":"2026-08-01T00:00:59Z"}"##,
            );
            append(&file, "\n");
        }
        append(
            &file,
            r##"{"type":"USER_INPUT","content":"<USER_REQUEST>Chart the invented moon.</USER_REQUEST>","created_at":"2026-08-01T00:01:00Z"}
{malformed transcript step}
{"type":"PLANNER_RESPONSE","content":"I will check the chart.\nThe moon is cobalt.","created_at":"2026-08-01T00:01:02Z"}
"##,
        );
        delta(&checked(&h), 0, 1, 0);
        query_checks(
            &h,
            &[(
                r##"SELECT COUNT(*) FROM exchanges
			WHERE session_id = 'antigravity:synthetic-antigravity-session' AND exchange_number = 2
			AND human_text = 'Chart the invented moon.'
			AND agent_text = 'I will check the chart.' || char(10) || 'The moon is cobalt.'
			AND human_timestamp = '2026-08-01T00:01:00Z' AND agent_timestamp = '2026-08-01T00:01:02Z'
			AND tokens_in IS NULL AND tokens_out IS NULL"##,
                1,
            )],
        );
    }
}
#[test]
fn TestIngestDomainSuite() {
    duplicates();
    report();
    agent_memory();
    exports();
    incremental();
    detection();
    attribution();
    parsing();
    antigravity();
}

const TABLES: [&str; 5] = [
    "memories",
    "sessions",
    "exchanges",
    "thinking_blocks",
    "tool_uses",
];
fn seeded_report() -> Home {
    let h = db();
    claude(&h, "report", false, "");
    codex(&h, "");
    let project = project_dir(&h, "report");
    h.file(&format!("{project}/memory/report.md"), "report memory\n");
    h.file(
        &format!("{project}/memory/MEMORY.md"),
        "- [report](report.md)\n",
    );
    h.file(".codex/memories/report.md", "codex report memory\n");
    h
}
fn three_discards() -> Home {
    let h = db();
    let file = claude(&h, "record-discards", false, "");
    for i in 1..=3 {
        append(&file, &format!("malformed record {i}\n"));
    }
    h
}
fn report() {
    let h = seeded_report();
    let before = TABLES.map(|t| h.count(t));
    let v = checked(&h);
    for a in ["claude", "codex"] {
        assert!(!v["sources"][a].as_object().unwrap().is_empty());
    }
    for (table, was) in TABLES.iter().zip(before) {
        assert_eq!(v["delta"][table], h.count(table) - was, "{table}");
    }
    malformed(&db(), true);
    let h = db();
    for id in [
        "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
        "99999999-8888-7777-6666-555555555555",
    ] {
        h.file(&format!(".claude/projects/demo/{id}.jsonl"), "");
    }
    let empty = human(&h, false);
    assert!(
        regex::Regex::new(r##"(?m)^ingest: .* · 2 files parsed · .* · 0 errors · "##)
            .unwrap()
            .is_match(&empty),
        "{empty}"
    );
    let v = checked(&three_discards());
    let details = v["discard_details"].as_array().unwrap();
    assert_eq!(v["records_discarded"], 3);
    assert_eq!(details.len(), 3);
    for item in details {
        for field in ["path", "parser", "reason"] {
            assert!(!item[field].as_str().unwrap().is_empty());
        }
    }
    let text = human(&seeded_report(), false);
    let duration = regex::Regex::new(r" · [^·]+(?:ms|s)$").unwrap();
    for agent in ["claude-code", "codex"] {
        assert!(duration.is_match(row(&text, agent)), "{text}");
    }
    for prefix in ["index:", "total:"] {
        assert_eq!(text.lines().filter(|l| l.starts_with(prefix)).count(), 1);
    }
    let text = human(&seeded_report(), false);
    let re=regex::Regex::new(r##"(?m)^coverage: ([0-9,]+) seen · ([0-9,]+) claimed · ([0-9,]+) ingested · ([0-9,]+) skipped$"##).unwrap();
    let matches = re.captures_iter(&text).collect::<Vec<_>>();
    assert_eq!(matches.len(), 1);
    let [seen, claimed, ingested, skipped] =
        [1, 2, 3, 4].map(|i| matches[0][i].replace(',', "").parse::<i64>().unwrap());
    assert_eq!(seen, ingested + skipped);
    assert!(claimed <= seen);
    assert!(
        text.contains("skipped: Claude memory completeness manifest is not corpus content · 1")
    );
    assert!(row(&human(&three_discards(), false), "claude-code").contains(" · 3 discarded · "));
    let h = db();
    let path = machinery(&h);
    let text = human(&h, false);
    assert!(text.contains("left out by design"));
    assert!(!text.contains(path.to_str().unwrap()));
    let h = db();
    claude(&h, "repeat", false, "");
    let bytes = fs::read(h.0.join(CORPUS)).unwrap();
    let dry = h.run(&["ingest", "--dry-run"]);
    assert_eq!(dry["dry_run"], true);
    assert!(dry["files_read"].as_u64().unwrap() > 0);
    assert!(
        bytes == fs::read(h.0.join(CORPUS)).unwrap(),
        "dry run modified corpus"
    );
}
fn agent_memory() {
    let h = db();
    super::memories::seed(&h);
    let dry = human(&h, true);
    assert!(row(&dry, "zcode").contains("2 files seen"), "{dry}");
    assert!(row(&dry, "grok").contains("2 memories"));
    checked(&h);
    for a in ["grok", "zcode"] {
        assert!(h.count(&format!("memories WHERE source_agent='{a}'")) > 0);
    }
    assert_eq!(
        h.column("SELECT project FROM memories WHERE source_agent='zcode' ORDER BY project"),
        ["cobalt-harbor", "synthetic-default"]
    );
    let second = human(&h, false);
    assert!(second.contains("delta: memories=0"));
    for a in ["grok", "zcode"] {
        assert!(row(&second, a).contains("0 memories"));
    }
    let h = db();
    h.file(".zcode/cli/db/db.sqlite", "route marker");
    fs::create_dir_all(h.0.join(".grok/sessions")).unwrap();
    let absent = human(&h, true);
    for expected in [
        "ZCode project memory directory is absent",
        "Grok memory-v2 directory is absent",
    ] {
        assert!(absent.contains(expected), "{absent}");
    }
}
fn doctor(h: &Home, read_only: bool) -> Value {
    let r = h.raw(if read_only {
        &["doctor", "--read-only"]
    } else {
        &["doctor"]
    });
    assert!(r.status.success(), "{r:?}");
    serde_json::from_slice(&r.stdout).unwrap_or_else(|e| panic!("{e}: {r:?}"))
}
fn exports() {
    let h = db();
    load(&h, "anthropic-export");
    delta(&load(&h, "anthropic-export"), 0, 0, 0);
    query_checks(
        &h,
        &[
            (
                r##"SELECT COUNT(*) FROM sessions WHERE source_agent = 'claude-web'"##,
                2,
            ),
            (
                r##"SELECT COUNT(*) FROM exchanges e JOIN sessions s ON s.session_id = e.session_id
			  WHERE s.source_agent = 'claude-web'"##,
                4,
            ),
            (
                r##"SELECT COUNT(*) FROM memories WHERE source_agent = 'claude-web'
			  AND layer = 'user' AND origin = 'cron'"##,
                1,
            ),
        ],
    );
    assert_eq!(
        doctor(&h, false)["bedrock"]["timestamp"],
        "2025-04-02T07:00:00.000Z"
    );
    let h = db();
    load(&h, "anthropic-export-projects");
    query_checks(
        &h,
        &[
            (
                r##"SELECT COUNT(*) FROM memories WHERE source_agent = 'claude-web' AND layer = 'project'"##,
                4,
            ),
            (
                r##"SELECT COUNT(*) FROM memories WHERE source_agent = 'claude-web' AND layer = 'user' AND origin = 'cron'"##,
                5,
            ),
        ],
    );
    let p = export_id(0xaaaaaaaa, 1);
    assert_eq!(
        h.count(&format!(
            "memories WHERE source_agent='claude-web' AND project='{p}'"
        )),
        4
    );
    assert_eq!(
        h.count(&format!(
            "sessions WHERE session_id='{}' AND source_agent='claude-web' AND project IS NULL",
            export_id(0x10000000, 99)
        )),
        1
    );
    assert_eq!(
        h.count(&format!(
            "sessions WHERE session_id='{}' AND project='{p}'",
            export_id(0xcccccccc, 1)
        )),
        1
    );
    let h = db();
    load(&h, "openai-export-v1");
    delta(&load(&h, "openai-export-v1"), 0, 0, 0);
    delta(&load(&h, "openai-export-v2"), 1, 2, 0);
    query_checks(
        &h,
        &[
            (
                r##"SELECT COUNT(*) FROM sessions WHERE source_agent = 'chatgpt-web'"##,
                2,
            ),
            (
                r##"SELECT COUNT(*) FROM exchanges e JOIN sessions s ON s.session_id = e.session_id
			  WHERE s.source_agent = 'chatgpt-web'"##,
                4,
            ),
            (
                r##"SELECT COUNT(*) FROM exchanges e
			JOIN sessions s ON s.session_id = e.session_id
			WHERE s.source_agent = 'chatgpt-web' AND e.provider = 'openai'
			  AND e.tokens_in IS NULL AND e.tokens_out IS NULL"##,
                4,
            ),
        ],
    );
    let h = db();
    load(&h, "openai-export-projects");
    query_checks(
        &h,
        &[(
            r##"SELECT COUNT(*) FROM sessions
			WHERE source_agent = 'chatgpt-web'
			  AND project = 'g-p-syntheticorchard000000000000'"##,
            2,
        )],
    );
    assert_eq!(
        h.count(&format!(
            "sessions WHERE session_id IN ('{}','{}') AND project IS NULL",
            export_id(0x50000000, 3),
            export_id(0x50000000, 4)
        )),
        2
    );
    let h = db();
    delta(&load(&h, "openai-export-sharded"), 3, 4, 0);
    query_checks(
        &h,
        &[
            (
                r##"SELECT COUNT(*) FROM exchanges e
			JOIN sessions s ON s.session_id = e.session_id
			WHERE s.source_agent = 'chatgpt-web' AND e.provider = 'openai'
			  AND e.model IS NOT NULL"##,
                3,
            ),
            (
                r##"SELECT COUNT(*) FROM sessions
			WHERE source_agent = 'codex-cloud'"##,
                1,
            ),
        ],
    );
    let h = db();
    let dir = h.0.join("empty-export");
    fs::create_dir(&dir).unwrap();
    let path = dir.to_str().unwrap();
    let r = h.raw(&["ingest", path]);
    assert!(!r.status.success());
    let output = String::from_utf8([r.stdout, r.stderr].concat()).unwrap();
    for s in [path, "memories.json", "conversations-*.json"] {
        assert!(output.contains(s), "{output}");
    }
    let h = db();
    h.file(
        ".roca/config.toml",
        format!(
            "[defaults]\nanthropic_export_paths=[{:?}]\nopenai_export_paths=[{:?}]\n",
            source("anthropic-export"),
            source("openai-export-v1")
        ),
    );
    let v = checked(&h);
    for k in ["chatgpt_web_export_files", "claude_web_export_files"] {
        assert_eq!(v["scanned"][k], 0);
    }
    query_checks(
        &h,
        &[(
            r##"SELECT COUNT(*) FROM sessions
			WHERE source_agent IN ('claude-web', 'chatgpt-web')"##,
            0,
        )],
    );
}
const PREFIX: &str = r##"{"type":"user","timestamp":"2026-08-01T10:00:00Z","message":{"content":"Are you ready?"}}
{"type":"assistant","timestamp":"2026-08-01T10:00:05Z","message":{"content":[{"type":"text","text":"Ready"}]}}
"##;
const FOLLOW: &str = r##"{"type":"user","timestamp":"2026-08-01T10:00:06Z","message":{"content":[{"type":"text","text":"Read the contract"}]}}
{"type":"assistant","timestamp":"2026-08-01T10:00:10Z","message":{"usage":{"input_tokens":3,"output_tokens":2},"content":[{"type":"text","text":"Working on it"}]}}
"##;
const CALL: &str = r##"{"type":"assistant","timestamp":"2026-08-01T10:00:11Z","message":{"usage":{"input_tokens":6,"output_tokens":4},"content":[{"type":"tool_use","id":"read-1","name":"Read","input":{"path":"contract"}}]}}
"##;
const TAIL: &str = r##"{"type":"user","timestamp":"2026-08-01T10:05:00Z","message":{"content":[{"type":"text","text":"Stop reading"},{"type":"tool_result","tool_use_id":"read-1","is_error":true,"content":"rejected"}]}}
{"type":"assistant","timestamp":"2026-08-01T10:05:30Z","message":{"usage":{"input_tokens":5,"output_tokens":3},"content":[{"type":"text","text":"Stopped"}]}}
"##;
const LATE: &str = r##"{"type":"user","timestamp":"2026-08-01T10:05:00Z","message":{"content":"Stop reading"}}
{"type":"user","timestamp":"2026-08-01T10:05:01Z","message":{"content":[{"type":"tool_result","tool_use_id":"read-1","is_error":true,"content":"rejected"}]}}
{"type":"assistant","timestamp":"2026-08-01T10:05:30Z","message":{"usage":{"input_tokens":5,"output_tokens":3},"content":[{"type":"text","text":"Stopped"}]}}
"##;
fn growing(h: &Home, work: bool, data: &str) -> PathBuf {
    if work {
        let file = cowork(h);
        fs::write(&file, data).unwrap();
        file
    } else {
        h.file(&format!(".claude/projects/-growing/{CLAUDE}.jsonl"), data)
    }
}
type Growth = (String, i64, i64, i64, i64, i64, String);
fn snapshot(h: &Home, work: bool) -> Growth {
    let id = if work {
        "cowork-acceptance-session"
    } else {
        CLAUDE
    };
    h.corpus()
        .query_row(
            r##"SELECT s.ended_at, s.duration_minutes,
		(SELECT COUNT(*) FROM tool_uses t WHERE t.session_id = s.session_id),
		COALESCE(t.had_error, -1), e.tokens_in, e.tokens_out, COALESCE(t.error_message, '')
		FROM sessions s JOIN exchanges e ON e.session_id = s.session_id
		LEFT JOIN tool_uses t ON t.session_id = s.session_id
			AND t.exchange_number = e.exchange_number AND t.tool_name = 'Read'
		WHERE s.session_id = ? AND e.exchange_number = 2"##,
            [id],
            |row| row.try_into(),
        )
        .unwrap()
}
fn progression(work: bool, late: bool, retry: bool) {
    let h = db();
    let first = [PREFIX, FOLLOW, CALL].concat();
    let file = growing(&h, work, if late { &first } else { PREFIX });
    checked(&h);
    if !late {
        for text in [FOLLOW, CALL] {
            append(&file, text);
            checked(&h);
        }
    }
    if retry {
        fs::write(&file, [PREFIX, FOLLOW].concat()).unwrap();
        let db = h.corpus();
        db.execute_batch(
            r##"ALTER TABLE tool_uses RENAME TO pragma_saved_tool_uses;
		CREATE VIEW tool_uses AS SELECT id, session_id, exchange_number, tool_name,
			tool_params_summary, had_error, error_message,
			abs(-9223372036854775808) AS initiative_type, machine FROM pragma_saved_tool_uses"##,
        )
        .unwrap();
        let rejected = h.raw(&["ingest"]);
        assert!(!rejected.status.success());
        assert!(String::from_utf8_lossy(&rejected.stdout).contains("read the attached tools"));
        db.execute_batch(
            r##"DROP VIEW tool_uses;
		ALTER TABLE pragma_saved_tool_uses RENAME TO tool_uses"##,
        )
        .unwrap();
        assert_eq!(checked(&h)["files_skipped"], 0);
        let (_, _, tools, error, tokens_in, tokens_out, _) = snapshot(&h, false);
        assert_eq!((tools, error, tokens_in, tokens_out), (1, 0, 9, 6));
    } else {
        append(&file, if late { LATE } else { TAIL });
        checked(&h);
        let fresh = db();
        growing(&fresh, work, &fs::read_to_string(file).unwrap());
        checked(&fresh);
        let expected = snapshot(&fresh, work);
        assert_eq!(
            expected,
            (
                "2026-08-01T10:05:30Z".into(),
                5,
                1,
                1,
                9,
                6,
                "rejected".into()
            )
        );
        assert_eq!(snapshot(&h, work), expected);
    }
}
fn incremental() {
    let h = db();
    let p = claude(&h, "incremental", false, "");
    checked(&h);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&p, fs::Permissions::from_mode(0o000)).unwrap();
    }
    assert_eq!(checked(&h)["files_skipped"], 1);
    let h = db();
    let p = growing(&h, false, &[PREFIX, FOLLOW, CALL, TAIL].concat());
    checked(&h);
    let store = h.corpus();
    store
        .execute(
            r##"UPDATE ingest_file_state
		SET fingerprint = substr(fingerprint, 1, instr(fingerprint, ':parser:') - 1) || ':parser:' || ?1,
		    metadata = json_set(metadata, '$.parser_version', ?1)
		WHERE path = ?2"##,
            ("claude-session-v6", p.to_str().unwrap()),
        )
        .unwrap();
    let old = "2026-08-01T10:00:05Z";
    store
        .execute(
            r##"UPDATE sessions SET ended_at = ? WHERE session_id = ?"##,
            (old, CLAUDE),
        )
        .unwrap();
    assert_eq!(h.value::<String>("SELECT ended_at FROM sessions"), old);
    checked(&h);
    assert_eq!(
        h.value::<String>("SELECT ended_at FROM sessions"),
        "2026-08-01T10:05:30Z"
    );
    let h = db();
    claude(&h, "repeat", false, "");
    checked(&h);
    let before = TABLES.map(|t| h.count(t));
    delta(&checked(&h), 0, 0, 0);
    assert_eq!(TABLES.map(|t| h.count(t)), before);
    let h = db();
    let file = claude(&h, "growing", false, "");
    checked(&h);
    append(&file, &turn(2, "", false, ""));
    delta(&checked(&h), 0, 1, 0);
    let h = db();
    let file = h.file(
        ".codex/history.jsonl",
        format!(
            "{}\n",
            r##"{"session_id":"repeated-history","ts":1785578401,"text":"sigue"}"##
        ),
    );
    checked(&h);
    query_checks(
        &h,
        &[(
            r##"SELECT COUNT(*) FROM exchanges WHERE session_id = 'repeated-history'"##,
            1,
        )],
    );
    append(
        &file,
        &format!(
            "{}\n",
            r##"{"session_id":"repeated-history","ts":1785578402,"text":"sigue"}"##
        ),
    );
    checked(&h);
    let fresh = db();
    fresh.file(".codex/history.jsonl", fs::read(file).unwrap());
    checked(&fresh);
    let q = r##"SELECT exchange_number || ' ' || human_timestamp || ' ' || human_text
		FROM exchanges WHERE session_id = 'repeated-history' ORDER BY exchange_number"##;
    assert_eq!(
        fresh.column(q),
        [
            "1 2026-08-01T10:00:01Z sigue",
            "2 2026-08-01T10:00:02Z sigue"
        ]
    );
    assert_eq!(h.column(q), fresh.column(q));
    for (work, late, retry) in [
        (false, false, false),
        (false, true, false),
        (true, true, false),
        (false, false, true),
    ] {
        progression(work, late, retry);
    }
}

// The acceptance fixtures include multiple statements sharing numbered
// parameters, including ATTACH of the synthetic Hermes store.
fn seed_batch(db: &Connection, sql: &str, values: &[&str]) {
    let mut batch = rusqlite::Batch::new(db, sql);
    while let Some(mut stmt) = batch.next().unwrap() {
        for i in 1..=stmt.parameter_count() {
            stmt.raw_bind_parameter(i, values[i - 1]).unwrap();
        }
        stmt.raw_execute().unwrap();
    }
}
fn duplicate_warnings(v: &Value) -> Vec<&str> {
    v["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| s.starts_with("duplicate sessions:"))
        .collect()
}
fn no_duplicates(h: &Home, read_only: bool) {
    let v = doctor(h, read_only);
    assert!(duplicate_warnings(&v).is_empty(), "{}", v["warnings"]);
}
fn siblings_export() -> (Home, Vec<Value>) {
    let h = db();
    let raw = fs::read_to_string(source("anthropic-export-duplicates/conversations.json"))
        .unwrap()
        .replacen("first, then", "first. Then", 1);
    let path = h.file(
        "declared-anthropic-export-duplicates/conversations.json",
        &raw,
    );
    let v = h.run(&["ingest", path.parent().unwrap().to_str().unwrap()]);
    assert_eq!(v["errors"], 0);
    (h, serde_json::from_str(&raw).unwrap())
}
fn duplicate_doctor() {
    let (h, siblings) = siblings_export();
    assert_eq!(siblings.len(), 2);
    let doc = doctor(&h, false);
    let warnings = duplicate_warnings(&doc);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("1 extra row in 1 group"));
    // Pass the suggested SELECT as a single argument, even on homes with spaces.
    let listing = warnings[0].split_once("roca exec \"").unwrap().1;
    let (sql, store) = listing.split_once("\" --db-path '").unwrap();
    let store = store.strip_suffix('\'').unwrap().replace("'\"'\"'", "'");
    assert_eq!(Path::new(&store), h.0.join(".roca/roca.db"));
    h.file(
        "other-installation/config.toml",
        "[layout]\nserving = \"legacy-serving\"\n",
    );
    let output = h
        .plain(&["exec", sql])
        .env("ROCA_DB_PATH", h.0.join("other-installation/roca.db"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    for c in siblings {
        assert!(
            String::from_utf8_lossy(&output.stdout).contains(c["uuid"].as_str().unwrap()),
            "{output:?}"
        );
    }
    let h = db();
    load(&h, "anthropic-export");
    no_duplicates(&h, false);
    let (h, _) = siblings_export();
    let before = TABLES.map(|t| h.count(t));
    assert_eq!((before[1], before[2]), (2, 2));
    doctor(&h, false);
    assert_eq!(before, TABLES.map(|t| h.count(t)));
    let h = db();
    let result = h
        .plain(&["plugin", "uninstall", "roca-corpus", "--yes"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(!h.0.join(CORPUS).exists());
    no_duplicates(&h, true);
}
const START: &str = "2026-08-01T00:00:00Z";
fn orphan(id: &str) -> String {
    format!("{}0", &id[..id.len() - 1])
}
fn sibling_remaps() {
    let opencode = "opencode:opencode-acceptance-session";
    let old = orphan(opencode);
    let main = "hermes-acceptance-session-2026080209";
    let active = "hermes-fixture-session-20260802-0009";
    let archive = orphan(active);
    for older in [false, true] {
        let h = db();
        let c = h.corpus();
        if !older {
            seed(&h, "opencode", "");
            seed_batch(
                &c,
                r##"INSERT INTO sessions (session_id, source_agent, started_at)
			VALUES (?1, 'opencode', ?2);
			INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text)
			VALUES (?1, 1, 'question', 'answer')"##,
                &[&old, START],
            );
        }
        let path = hermes(&h, "");
        c.execute(r##"ATTACH DATABASE ? AS hermes"##, [path.to_str().unwrap()])
            .unwrap();
        seed_batch(
            &c,
            r##"UPDATE hermes.sessions SET id=?1 WHERE id=?6;
			UPDATE hermes.messages SET session_id=?1 WHERE session_id=?6;
			INSERT INTO hermes.sessions (id, title, started_at, ended_at)
			SELECT ?4, 'active Hermes source', started_at + 60, ended_at + 60 FROM hermes.sessions WHERE id=?1;
			INSERT INTO hermes.messages (session_id, role, content, timestamp, active)
			SELECT ?4, role, content, timestamp, active FROM hermes.messages WHERE session_id=?1;
			INSERT INTO sessions (session_id, source_agent, started_at, title, source_surface)
			VALUES (?2, 'hermes', ?3, 'hermes', 'Hermes'),
			  (?4, 'hermes', ?7, 'active Hermes source', 'Hermes'),
			  (?5, 'hermes', ?7, 'archived Hermes note', 'Hermes');
			INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text)
			VALUES (?2, 2, 'question', 'answer'),
			  (?4, 1, 'archived question', 'archived answer'),
			  (?5, 1, 'archived question', 'archived answer')"##,
            &[
                main,
                &orphan(main),
                START,
                active,
                &archive,
                HERMES,
                "2026-08-01T00:01:00Z",
            ],
        );
        if older {
            c.execute(
                r##"UPDATE sessions SET machine = ?1
			WHERE session_id IN (substr(?2, 1, length(?2) - 1) || '0', ?3)"##,
                ("previous-fixture-host", main, &archive),
            )
            .unwrap();
        }
        drop(c);
        checked(&h);
        if older {
            no_duplicates(&h, false);
        }
        let c = h.corpus();
        assert_eq!(
            c.query_row(
                r##"SELECT count(*) FROM sessions JOIN exchanges USING (session_id)
			JOIN session_id_remaps ON session_id_remaps.canonical_id = sessions.session_id
			WHERE sessions.session_id = ?1 AND old_id = substr(?1, 1, length(?1) - 1) || '0'
			  AND human_text = 'question' AND agent_text = 'answer'"##,
                [main],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        assert_eq!(
            c.query_row(
                r##"SELECT count(*) FROM exchanges
			WHERE session_id=? AND agent_text='archived answer'"##,
                [&archive],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        if !older {
            for pass in 0..2 {
                if pass > 0 {
                    checked(&h);
                }
                query_checks(
                    &h,
                    &[(
                        r##"SELECT count(*) FROM sessions WHERE source_agent = 'opencode'"##,
                        1,
                    )],
                );
                assert_eq!(
                    c.query_row(
                        r##"SELECT count(DISTINCT CASE
			WHEN human_text = 'question' THEN 'question'
			WHEN agent_text LIKE 'answer%' THEN 'answer'
			WHEN agent_text = 'second answer' THEN 'second answer' END)
			FROM sessions JOIN exchanges USING (session_id)
			JOIN session_id_remaps ON canonical_id = session_id
			WHERE session_id = ?1 AND old_id = ?2"##,
                        (opencode, &old),
                        |r| r.get::<_, i64>(0)
                    )
                    .unwrap(),
                    3
                );
            }
            no_duplicates(&h, false);
        }
    }
    let h = db();
    let path = hermes(&h, "");
    seed_batch(
        &h.corpus(),
        r##"ATTACH DATABASE ?3 AS hermes;
			UPDATE hermes.messages SET role = 'user', content = 'second question' WHERE id = 2;
			INSERT INTO sessions (session_id, source_agent, started_at, title)
			VALUES (?1, 'hermes', ?2, 'hermes');
			INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text)
			VALUES (?1, 1, 'question', '[tool use]'), (?1, 2, 'second question', '[thinking only]');
			CREATE TABLE exchange_id_remaps (
				old_id INTEGER PRIMARY KEY, canonical_id INTEGER NOT NULL REFERENCES exchanges(id));
			INSERT INTO exchange_id_remaps
			SELECT 1000 + exchange_number, id FROM exchanges WHERE session_id = ?1"##,
        &[&orphan(HERMES), START, path.to_str().unwrap()],
    );
    checked(&h);
    no_duplicates(&h, false);
    assert_eq!(
        h.column(
            &r##"SELECT human_text FROM sessions JOIN exchanges USING (session_id)
			JOIN session_id_remaps ON session_id_remaps.canonical_id = sessions.session_id
			JOIN exchange_id_remaps ON exchange_id_remaps.canonical_id = exchanges.id
			WHERE session_id = ?1 AND session_id_remaps.old_id = substr(?1, 1, length(?1) - 1) || '0'
			  AND COALESCE(agent_text, '') = '' ORDER BY exchange_id_remaps.old_id"##
                .replace("?1", &format!("'{HERMES}'"))
        ),
        ["question", "second question"]
    );
}
fn rewind() {
    let h = db();
    let parent = "11111111-aaaa-bbbb-cccc-111111111111";
    let child = "22222222-aaaa-bbbb-cccc-222222222222";
    let transcript = |id: &str| format!(".claude/projects/demo/{id}.jsonl");
    let fixtures = source("desktop-rewind");
    for id in [parent, child] {
        h.file(
            &transcript(id),
            fs::read(fixtures.join(format!("{id}.jsonl"))).unwrap(),
        );
    }
    checked(&h);
    seed_batch(
        &h.corpus(),
        r##"CREATE TABLE exchange_id_remaps (
			old_id INTEGER PRIMARY KEY, canonical_id INTEGER NOT NULL REFERENCES exchanges(id));
			INSERT INTO exchange_id_remaps SELECT 1000, id
			FROM exchanges WHERE session_id = ? AND exchange_number = 1"##,
        &[parent],
    );
    h.file(
        &format!("{}/claude-code-sessions/local_rewind.json", support()),
        fs::read(fixtures.join("local_rewind.json")).unwrap(),
    );
    let mut turns = vec![
        "Where are we?|At the fork.|2026-12-07T01:00:00Z|2026-12-07T01:00:01Z",
        "Take the old road.|We reached the old bridge.|2026-12-07T01:01:00Z|2026-12-07T01:01:02Z",
        "Take the new road.|We reached the new bridge.|2026-12-07T01:02:00Z|2026-12-07T01:02:03Z",
    ];
    for pass in 1..=3 {
        if pass == 3 {
            append(
                &h.0.join(transcript(child)),
                r##"{"type":"user","timestamp":"2026-12-07T01:03:00Z","message":{"content":"Take the old road."}}
{"type":"assistant","timestamp":"2026-12-07T01:03:04Z","message":{"content":[{"type":"text","text":"We reached the old bridge."}]}}
"##,
            );
            turns.push("Take the old road.|We reached the old bridge.|2026-12-07T01:03:00Z|2026-12-07T01:03:04Z");
        }
        checked(&h);
        assert_eq!(h.column("SELECT session_id FROM sessions"), [child]);
        assert_eq!(h.column(&r##"SELECT human_text || '|' || agent_text || '|' ||
			human_timestamp || '|' || agent_timestamp FROM exchanges WHERE session_id = ? ORDER BY human_timestamp"##.replace('?',&format!("'{child}'"))),turns);
        assert_eq!(
            h.column(&format!(
                "SELECT canonical_id FROM session_id_remaps WHERE old_id='{parent}'"
            )),
            [child]
        );
        assert_eq!(h.column(r##"SELECT e.session_id FROM exchange_id_remaps r
			JOIN exchanges e ON e.id = r.canonical_id WHERE r.old_id = 1000 AND e.human_text = 'Where are we?'"##),[child]);
    }
    assert_eq!(
        h.corpus()
            .query_row(
                r##"SELECT COUNT(*) FROM exchanges e
			JOIN tool_uses t USING (session_id, exchange_number)
			JOIN thinking_blocks b USING (session_id, exchange_number)
			WHERE e.session_id = ? AND e.human_timestamp = '2026-12-07T01:01:00Z'
				AND t.tool_name = 'Read' AND b.full_text = 'Check the old map.'"##,
                [child],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
}
fn duplicates() {
    duplicate_doctor();
    sibling_remaps();
    rewind();
    let h = db();
    let file = claude(&h, "repeat", false, "");
    checked(&h);
    seed_batch(
        &h.corpus(),
        r##"DELETE FROM exchanges WHERE session_id = ?1;
			DELETE FROM sessions WHERE session_id = ?1"##,
        &[CLAUDE],
    );
    append(&file, &turn(2, "", false, ""));
    checked(&h);
    assert_eq!(
        h.column(
            &r##"SELECT human_text || ' / ' || agent_text
			FROM sessions JOIN exchanges USING (session_id)
			WHERE session_id = ? ORDER BY exchange_number"##
                .replace('?', &format!("'{CLAUDE}'"))
        ),
        ["question 1 / answer", "question 2 / answer"]
    );
}
