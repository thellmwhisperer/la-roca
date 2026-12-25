#![allow(non_snake_case)]
use super::*;
use rusqlite::Connection;
fn home() -> Lab {
    let d = Lab::new();
    cli(
        &d,
        &[
            "init",
            "--db-path",
            d.join(".roca/roca.db").to_str().unwrap(),
            "--json",
        ],
    );
    d
}
fn corpus(d: &Lab) -> Connection {
    let db = Connection::open(d.join(".roca/plugins/roca-corpus/roca-corpus.db")).unwrap();
    roca::payload::sqlite_functions(&db).unwrap();
    db
}
fn counts(d: &Lab) -> [i64; 4] {
    let db = corpus(d);
    ["sessions", "exchanges", "thinking_blocks", "tool_uses"].map(|name| {
        db.query_row(&format!("SELECT count(*) FROM {name}"), [], |r| r.get(0))
            .unwrap()
    })
}
#[test]
fn TestCollapseHistoricalSiblingSessions() {
    let d = home();
    {
        let db = corpus(&d);
        for (g, rows) in [
            ('a', vec![0, 1, 0]),
            ('b', vec![2, 2, 2]),
            ('c', vec![1, 4, 0]),
            ('d', vec![1, 1, 0]),
            ('e', vec![1, 1]),
            ('f', vec![1, 1]),
            ('g', vec![1, 1]),
            ('h', vec![1, 1]),
            ('i', vec![2, 1, 1]),
            ('j', vec![1, 1]),
            ('l', vec![2, 2]),
        ] {
            for (i, n) in rows.into_iter().enumerate() {
                let id = format!("{}{i}", g.to_string().repeat(35));
                let date = format!("2026-01-{:02}", g as u8 - b'a' + 1);
                db.execute("INSERT INTO sessions(session_id,started_at,title,metadata) VALUES(?,?,?,json_object('fixture_sibling',?1))",rusqlite::params![id,(g!='b').then_some(date),(g!='b').then(||g.to_string())]).unwrap();
                for j in 1..=n {
                    db.execute("INSERT INTO exchanges(session_id,exchange_number,human_text,agent_text) VALUES(?,?,'sapphire question','sapphire answer')",rusqlite::params![id,j]).unwrap();
                }
                db.execute("INSERT INTO thinking_blocks(session_id,exchange_number,full_text) VALUES(?,1,?)",[&id,&g.to_string()]).unwrap();
                db.execute(
                    "INSERT INTO tool_uses(session_id,exchange_number,tool_name) VALUES(?,1,?)",
                    [&id, &g.to_string()],
                )
                .unwrap();
            }
        }
        db.execute_batch("UPDATE exchanges SET human_text=NULL,agent_text='' WHERE session_id LIKE 'bbbb%' AND exchange_number=2").unwrap();
        db.execute_batch(include_str!("fixtures/siblings.sql"))
            .unwrap();
    }
    let before = counts(&d);
    let plan = cli(&d, &["dedup", "sessions", "--json"]);
    assert_eq!(plan["applied"], false);
    assert_eq!(plan["groups"].as_array().unwrap().len(), 11, "{plan}");
    for (i, (g, status, n)) in [
        ("a", "collapse", 0),
        ("b", "collapse", 4),
        ("c", "different", 1),
        ("d", "uncontained", 0),
        ("e", "different", 1),
        ("f", "different", 1),
        ("i", "uncontained", 1),
        ("j", "different", 1),
        ("l", "different", 2),
        ("opencode", "different", 1),
        ("short", "collapse", 0),
    ]
    .iter()
    .enumerate()
    {
        let row = &plan["groups"][i];
        assert!(row["stem"].as_str().unwrap().starts_with(g));
        assert_eq!(row["status"], *status);
        assert_eq!(row["exchanges_to_remove"], *n)
    }
    let plain = ok(run(&d, &["dedup", "sessions"]));
    assert!(plain.contains("uncontained"));
    assert!(
        !run(&d, &["--read-only", "dedup", "sessions", "--apply"])
            .status
            .success()
    );
    assert_eq!(counts(&d), before);
    corpus(&d).execute_batch("CREATE TRIGGER refuse BEFORE DELETE ON sessions BEGIN SELECT RAISE(ABORT,'fixture refused deletion');END").unwrap();
    let o = run(&d, &["dedup", "sessions", "--apply"]);
    assert!(!o.status.success() && streams(&o).contains("fixture refused deletion"));
    assert_eq!(counts(&d), before);
    corpus(&d).execute_batch("DROP TRIGGER refuse").unwrap();
    let a = cli(&d, &["dedup", "sessions", "--apply", "--json"]);
    assert_eq!(a["applied"], true);
    assert_eq!(a["groups"], plan["groups"]);
    let after = counts(&d);
    for (i, n) in [16, 12, 12, 12].iter().enumerate() {
        assert_eq!(before[i] - after[i], *n)
    }
}
fn scalar(db: &Connection, sql: &str) -> String {
    db.query_row(sql, [], |r| {
        Ok(match r.get_ref(0)? {
            rusqlite::types::ValueRef::Integer(i) => i.to_string(),
            v => v.as_str().unwrap().to_owned(),
        })
    })
    .unwrap()
}
#[test]
fn TestCollapseSiblingMemoriesAndIdRemaps() {
    let d = home();
    let db = corpus(&d);
    db.execute_batch(include_str!("fixtures/remaps.sql"))
        .unwrap();
    let want=[("SELECT canonical_id FROM session_id_remaps WHERE old_id = 'old-session'","SELECT 'mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm0'"),("SELECT canonical_id FROM exchange_id_remaps WHERE old_id = 9001","SELECT id FROM exchanges WHERE session_id = 'mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm0' AND exchange_number = 1"),("SELECT canonical_id FROM thinking_block_id_remaps WHERE old_id = 9002","SELECT id FROM thinking_blocks WHERE session_id = 'mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm0'"),("SELECT canonical_id FROM memory_id_remaps WHERE old_id = 9003","SELECT id FROM memories WHERE source_session = 'mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm0'"),("SELECT canonical_id FROM session_id_remaps WHERE old_id = 'shorter-session'","SELECT 'mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm0'"),("SELECT canonical_id FROM exchange_id_remaps WHERE old_id = 9004","SELECT id FROM exchanges WHERE session_id = 'mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm0' AND exchange_number = 1"),("SELECT canonical_id FROM memory_id_remaps WHERE old_id = 9005","SELECT id FROM memories WHERE source_session = 'mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm0'"),("SELECT canonical_id FROM exchange_id_remaps WHERE old_id = 9006","SELECT id FROM exchanges WHERE session_id = 'mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm3' AND exchange_number = 4"),("SELECT canonical_id FROM thinking_block_id_remaps WHERE old_id = 9007","SELECT id FROM thinking_blocks WHERE session_id = 'mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm3'"),("SELECT canonical_id FROM exchange_id_remaps WHERE old_id = 9008","SELECT id FROM exchanges WHERE session_id = 'mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm0' AND exchange_number = 2"),("SELECT canonical_id FROM thinking_block_id_remaps WHERE old_id = 9009","SELECT id FROM thinking_blocks WHERE session_id = 'mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm0'"),("SELECT canonical_id FROM exchange_id_remaps WHERE old_id = 9010","SELECT id FROM exchanges WHERE session_id = 'mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm0' AND exchange_number = 4")].map(|(q,sql)|(q,scalar(&db,sql)));
    drop(db);
    ok(run(&d, &["dedup", "sessions", "--apply"]));
    let db = corpus(&d);
    for (q, id) in want {
        assert_eq!(scalar(&db, q), id, "{q}")
    }
    assert_eq!(
        scalar(&db, "SELECT count(*) FROM pragma_foreign_key_check"),
        "0"
    );
    assert_eq!(scalar(&db, "SELECT count(*) FROM memories"), "1")
}
#[test]
fn TestInterruptedMigrateOrphanKeepsTheServiceServing() {
    let d = home();
    corpus(&d).execute_batch(r#"CREATE TABLE layers ( 		name            TEXT PRIMARY KEY, 		description     TEXT NOT NULL, 		schema_file     TEXT NOT NULL, 		access_mode     TEXT DEFAULT 'read-write', 		ingest_allowed  INTEGER DEFAULT 1, 		is_coordination INTEGER DEFAULT 0, 		search_excluded INTEGER DEFAULT 0, 		alias_of        TEXT, 		added_by        TEXT DEFAULT 'kernel', 		deprecated      INTEGER DEFAULT 0, 		lifecycle       TEXT DEFAULT 'curated', 		capabilities    TEXT DEFAULT '{}', 		since_version   TEXT 	);INSERT INTO layers (name, description, schema_file) 		VALUES ('knowledge', '#461 fixture layer', '')"#).unwrap();
    let v = cli(&d, &["doctor", "--json"]);
    assert!(!v.to_string().contains("omits database table"));
    assert!(
        v["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x.to_string().contains("layers") && x.to_string().contains("roca-corpus")),
        "{v}"
    );
    assert_eq!(
        cli(
            &d,
            &[
                "exec",
                "SELECT count(*) AS n FROM plugin_roca_corpus.memories",
                "--json"
            ]
        )["rows"][0]["n"],
        0
    );
    assert_eq!(scalar(&corpus(&d), "SELECT count(*) FROM layers"), "1");
    ok(run(&d, &["ingest", "--json"]));
    ok(run(&d, &["query", "ingest matrix", "--json"]));
}
#[test]
fn TestStdlibHelpersRunUnderTheRealBinary() {
    let d = Lab::new();
    let base = Path::new("tests/fixtures/parsers/testdata/conformance");
    for (src, dest) in [
        (
            "glm-skill/skill.data",
            ".glm/skills/synthetic-compass/SKILL.md",
        ),
        (
            "grok-memory/MEMORY.golden",
            ".grok/memory-v2/workspaces/cobalt-harbor/MEMORY.md",
        ),
        (
            "hermes-memory/MEMORY.md.golden",
            ".hermes/memories/MEMORY.md",
        ),
        (
            "cursor-store/store.db",
            ".cursor/chats/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/11111111-aaaa-3bbb-3ccc-222222222222/store.db",
        ),
        (
            "cursor-database/state.vscdb",
            "Library/Application Support/Cursor/User/globalStorage/state.vscdb",
        ),
    ] {
        d.put(dest, fs::read(base.join(src)).unwrap());
    }
    d.put(".cursor/chats/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/11111111-aaaa-3bbb-3ccc-222222222222/meta.json",r#"{"schemaVersion":1,"createdAtMs":1785589400000,"hasConversation":true,"title":"Synthetic harbor session","cwd":"/synthetic/harbor"}"#);
    let store: Value =
        serde_json::from_slice(&fs::read(base.join("cursor-store/fixture.json")).unwrap()).unwrap();
    d.put(
        ".qwen/projects/-synthetic-orbit/chats/fixture-qwen.jsonl",
        format!(
            "{}\n{}",
            fs::read_to_string(base.join("qwen-code-session/session.data")).unwrap(),
            include_str!("fixtures/qwen.data")
        ),
    );
    d.put(".codex/sessions/2026/08/01/rollout-fixture-codex.jsonl",format!("{}\n{}\n",fs::read_to_string(base.join("codex-session/rollout.data")).unwrap(),json!({"session_id":"fixture-codex","text":"A legacy prompt without a type.","ts":1785585600})));
    let grok = ".grok/sessions/%2Fsynthetic%2Fgrok/33333333-4444-5555-6666-777777777777";
    d.put(
        &format!("{grok}/updates.jsonl"),
        include_str!("fixtures/grok.data"),
    );
    d.put(
        &format!("{grok}/summary.json"),
        include_str!("fixtures/grok-summary.data"),
    );
    let remote = d.join("remote-home");
    fs::create_dir(&remote).unwrap();
    d.put(
        ".roca/config.toml",
        format!(
            "[sources]\nunknown=1\n[[sources.remote]]\nmachine='far'\nroot='{}'\nextra=1\n",
            remote.display()
        ),
    );
    ok(run(
        &d,
        &[
            "init",
            "--db-path",
            d.join(".roca/roca.db").to_str().unwrap(),
            "--json",
        ],
    ));
    ok(run(&d, &["ingest", "--json"]));
    let s = ok(run(
        &d,
        &[
            "exec",
            "SELECT session_id FROM plugin_roca_corpus.sessions ORDER BY session_id",
        ],
    ));
    for want in [
        store["want"]["sessions"][0]["id"].as_str().unwrap(),
        "cursor:11111111-2222-3333-4444-555555555555",
        "fixture-qwen",
        "fixture-codex",
        "33333333-4444-5555-6666-777777777777",
    ] {
        assert!(s.contains(want), "{want} missing: {s}")
    }
    let m = ok(run(
        &d,
        &[
            "exec",
            "SELECT source_agent,count(*) AS n FROM plugin_roca_corpus.memories GROUP BY source_agent",
        ],
    ));
    for want in ["glm", "grok", "hermes"] {
        assert!(m.contains(want), "{want} missing: {m}")
    }
}
