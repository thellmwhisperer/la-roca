use super::lab::Home;
use rusqlite::Connection;
use serde_json::json;
fn lab() -> Home {
    let h = Home::new();
    h.init();
    h
}
fn state(h: &Home) -> Connection {
    Connection::open(h.file(".hermes/state.db", [])).unwrap()
}
fn orphan() {
    let h = lab();
    let src = state(&h);
    let id = "synthetic-hermes-session-20260801-009";
    let old = "synthetic-hermes-session-20260801-000";
    src.execute_batch(r##"CREATE TABLE sessions (id TEXT PRIMARY KEY, source TEXT, title TEXT, started_at REAL, ended_at REAL);
			CREATE TABLE messages (session_id TEXT, role TEXT, content TEXT, timestamp REAL)"##).unwrap();
    src.execute(
        r##"INSERT INTO sessions VALUES (?, 'acp', 'Synthetic Hermes', ?, ?)"##,
        (id, 1785542400, 1785542460),
    )
    .unwrap();
    src.execute(
        r##"INSERT INTO messages VALUES (?1, 'user', 'First question', 1785542400),
			(?1, 'assistant', 'First answer', 1785542401),
			(?1, 'user', 'Second question', 1785542402),
			(?1, 'assistant', 'Second answer', 1785542403)"##,
        [id],
    )
    .unwrap();
    let c = h.corpus();
    c.execute(
        r##"INSERT INTO sessions (session_id, source_agent, started_at, title, source_surface)
			VALUES (?, 'hermes', ?, 'Synthetic Hermes', 'Hermes')"##,
        (old, "2026-08-01T00:00:00Z"),
    )
    .unwrap();
    c.execute(
        r##"INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text)
			VALUES (?, 2, 'First question', 'First answer')"##,
        [old],
    )
    .unwrap();
    for _ in 0..2 {
        let report = h.ingest();
        assert_eq!(report["errors"], 0, "{}", report["error_details"]);
        assert_eq!(h.count("sessions"), 1);
        assert_eq!(h.count(&format!("sessions WHERE session_id='{id}'")), 1);
        assert_eq!(h.count("exchanges"), 2);
        for ordinal in ["First", "Second"] {
            assert_eq!(h.count(&format!("exchanges WHERE session_id='{id}' AND human_text='{ordinal} question' AND agent_text='{ordinal} answer'")),1);
        }
        assert_eq!(
            c.query_row(
                r##"SELECT canonical_id FROM session_id_remaps WHERE old_id=?"##,
                [old],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            id
        );
    }
}
fn absent() {
    let h = lab();
    let result = h.ingest();
    assert_eq!(result["errors"], 0);
    for k in ["hermes_databases", "hermes_files"] {
        assert_eq!(result["scanned"][k], 0);
    }
    assert!(
        !result["detected_agents"]
            .as_array()
            .is_some_and(|a| a.contains(&json!("hermes")))
    );
    assert!(result["sources"]["hermes"].is_null());
    assert_eq!(h.count("sessions") + h.count("memories"), 0);
}
fn usage() {
    let h = lab();
    let src = state(&h);
    for q in [
        r##"CREATE TABLE sessions (id TEXT PRIMARY KEY, source TEXT, model TEXT, cwd TEXT,
	              title TEXT, started_at REAL, ended_at REAL, session_key TEXT,
	              system_prompt_hash TEXT, billing_provider TEXT)"##,
        r##"CREATE TABLE messages (id INTEGER PRIMARY KEY, session_id TEXT, role TEXT,
	              content TEXT, timestamp REAL, active INTEGER)"##,
        r##"CREATE TABLE session_model_usage (session_id TEXT, model TEXT,
	              billing_provider TEXT, billing_base_url TEXT, api_call_count INTEGER,
	              input_tokens INTEGER, output_tokens INTEGER, cache_read_tokens INTEGER,
	              estimated_cost_usd REAL, cost_source TEXT)"##,
        r##"CREATE TABLE gateway_routing (scope TEXT, session_key TEXT, entry_json TEXT,
	              updated_at REAL)"##,
        r##"CREATE TABLE system_prompts (hash TEXT PRIMARY KEY, prompt TEXT)"##,
        r##"INSERT INTO sessions VALUES ('h-intel', 'telegram', 'fixture-hermes-model',
	              '/synthetic/demo', 'intel', 1785542400, 1785542700,
	              'agent:main:telegram:dm:1', 'prompt-fixture', 'fixture-provider')"##,
        r##"INSERT INTO messages VALUES (1, 'h-intel', 'user', 'count the invented tokens',
	              1785542400, 1)"##,
        r##"INSERT INTO messages VALUES (2, 'h-intel', 'assistant', 'four', 1785542401, 1)"##,
        r##"INSERT INTO session_model_usage VALUES ('h-intel', 'fixture-hermes-model',
	              'fixture-provider', 'https://fixture.example/v1', 4, 80, 20, 10, 0.25,
	              'fixture_pricing')"##,
        r##"INSERT INTO system_prompts VALUES ('prompt-fixture',
	              'You are the invented persona fixture for this session.')"##,
    ] {
        src.execute_batch(q).unwrap();
    }
    let key = "agent:main:telegram:dm:1";
    src.execute(
        r##"INSERT INTO gateway_routing VALUES ('/synthetic/hermes/sessions',
	              'agent:main:telegram:dm:1', ?, 1785542700)"##,
        [json!({"session_key":key,"session_id":"h-intel"}).to_string()],
    )
    .unwrap();
    let result = h.ingest();
    assert_eq!(result["errors"], 0, "{}", result["error_details"]);
    let row: (String, String, String, i64, String, String, i64) = h
        .corpus()
        .query_row(
            r##"
			SELECT COALESCE(source_surface, ''),
			       COALESCE(json_extract(metadata, '$.channel'), ''),
			       COALESCE(json_extract(metadata, '$.model_usage[0].model'), ''),
			       COALESCE(json_extract(metadata, '$.model_usage[0].requests'), 0),
			       COALESCE(json_extract(metadata, '$.system_prompt.hash'), ''),
			       COALESCE(json_extract(metadata, '$.routing[0].session_key'), ''),
			       COALESCE(json_array_length(json_extract(metadata, '$.routing')), 0)
			FROM sessions WHERE session_id = 'h-intel'"##,
            [],
            |r| r.try_into(),
        )
        .unwrap();
    assert_eq!(
        row,
        (
            "Hermes/telegram".into(),
            "telegram".into(),
            "fixture-hermes-model".into(),
            4,
            "prompt-fixture".into(),
            key.into(),
            1
        )
    );
    assert_eq!(
        h.count(r##"memories WHERE content LIKE '%persona fixture%'"##),
        0
    );
}
fn exclusions() {
    let h = lab();
    let skipped = [
        ("kanban.db", "Hermes kanban is empty and unread"),
        ("sessions.db", "Hermes sessions.db is empty and unread"),
        (
            "projects.db",
            "Hermes projects database is not conversation content",
        ),
        (
            "cron/executions.db",
            "Hermes cron executions are not conversation content",
        ),
        (
            "verification_evidence.db",
            "Hermes verification evidence is not conversation content",
        ),
        (
            "memories/USER.md",
            "Hermes USER.md is not the curated MEMORY.md document",
        ),
        (
            "memories/MEMORY.md.lock",
            "Hermes memory lock file is not corpus content",
        ),
    ];
    for (name, _) in skipped {
        h.file(
            &format!(".hermes/{name}"),
            if name.ends_with(".md") {
                "A synthetic user profile that must stay excluded.\n"
            } else {
                ""
            },
        );
    }
    let v = h.ingest();
    assert_eq!(v["errors"], 0);
    assert!(v["files_excluded"].as_u64().unwrap() >= 7);
    for (_, reason) in skipped {
        assert!(
            v["discard_summary"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["reason"] == reason),
            "{reason}"
        );
    }
    assert_eq!(h.count("sessions") + h.count("memories"), 0);
}
const FILE: &str = ".hermes/memories/MEMORY.md";
fn mutated() {
    let h = lab();
    let mut entries = [
        "The operator identity is a fictional cartographer based in the cobalt archipelago.",
        "Prefer short synthetic replies. Never invent a review finding.",
        "Run the invented compass check before launching a second probe.",
        "Prefer worktrees for every synthetic edit and keep the primary branch clean.",
        "GitHub work uses the invented gh fixture, never a browser extract.",
        "Slop gates stay a pattern: delete the old clone before adding a twin.",
        "The local memory stays on this machine; do not propose a cloud fallback.",
        "A moved path is not a stale change; verify the synthetic main first.",
        "Background work is confirmed before the next invented launch.",
    ];
    let path = h.file(FILE, entries.join("\n§\n"));
    let db = h.corpus();
    for (i, entry) in entries.iter().enumerate() {
        db.execute(
            r##"INSERT INTO memories (id, layer, content, metadata, origin)
				VALUES (?, 'pattern', ?, '{}', 'agent')"##,
            (1152921504606847051_i64 + i as i64, entry),
        )
        .unwrap();
    }
    let ingest = |want| {
        let v = h.ingest();
        assert_eq!(v["errors"], 0);
        assert_eq!(v["sources"]["hermes"]["memories_inserted"], want);
    };
    ingest(0);
    assert_eq!(h.count("memories"), 9);
    assert!(
        h.ingest()["delta"]
            .as_object()
            .unwrap()
            .values()
            .all(|k| k == 0)
    );
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
        .unwrap();
    ingest(0);
    assert_eq!(h.count("memories"), 9);
    let original = entries[2];
    entries[2] = "Run the rewritten compass check after the first invented probe.";
    h.file(FILE, entries.join("\n§\n"));
    ingest(1);
    let resolved = |entry| {
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM memories WHERE content=? AND status='resolved'",
                [entry],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
    };
    resolved(original);
    h.file(FILE, entries[..8].join("\n§\n"));
    ingest(0);
    resolved(entries[8]);
    h.file(FILE,"The operator identity now lives in a second invented harbour.\n§\nPrefer a quieter synthetic review voice.");
    ingest(2);
    let active = r##"memories WHERE source_agent = 'hermes' AND status = 'active'"##;
    assert_eq!(h.count(active), 2);
    h.file(FILE, "\n§\n");
    ingest(0);
    assert_eq!(h.count(active), 0);
}
fn foreign() {
    let h = lab();
    let content = "Prefer the foreign synthetic source unchanged.";
    h.file(FILE, content);
    h.corpus()
        .execute(
            r##"INSERT INTO memories
			(layer, content, metadata, origin, source_agent, status)
			VALUES ('feedback', ?, '{}', 'agent', 'claude', 'active')"##,
            [content],
        )
        .unwrap();
    assert_eq!(h.ingest()["sources"]["hermes"]["memories_inserted"], 1);
    assert_eq!(h.count(&format!("memories WHERE content='{content}'")), 2);
    assert_eq!(
        h.count(&format!(
            "memories WHERE content='{content}' AND source_agent='claude'"
        )),
        1
    );
}
#[test]
fn TestHermesCompleteSource() {
    orphan();
    absent();
    usage();
    exclusions();
    mutated();
    foreign();
}
