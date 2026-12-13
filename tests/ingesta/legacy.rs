use super::*;
use crate::port_lab::Lab;
fn source(h: &Lab, telemetry: bool) -> PathBuf {
    let p = h.join("source.db");
    let db = Connection::open(&p).unwrap();
    db.execute_batch(include_str!("fixtures/legacy.sql"))
        .unwrap();
    if telemetry {
        for q in [
            r##"ALTER TABLE exchanges ADD COLUMN model TEXT"##,
            r##"ALTER TABLE exchanges ADD COLUMN provider TEXT"##,
            r##"ALTER TABLE exchanges ADD COLUMN tokens_in INTEGER"##,
            r##"ALTER TABLE exchanges ADD COLUMN tokens_out INTEGER"##,
            r##"ALTER TABLE exchanges ADD COLUMN tokens_reasoning INTEGER"##,
            r##"ALTER TABLE exchanges ADD COLUMN cost_usd REAL"##,
            r##"ALTER TABLE memories ADD COLUMN source_model TEXT"##,
            r##"UPDATE exchanges SET model = 'claude-opus-4', provider = 'anthropic',
			 tokens_in = 11, tokens_out = 7, tokens_reasoning = 3, cost_usd = 0.25 WHERE id = 1"##,
            r##"UPDATE memories SET source_model = 'legacy-memory-model' WHERE id = 1"##,
        ] {
            db.execute_batch(q).unwrap();
        }
    }
    p
}
#[test]
fn TestLegacyStoreConnectionIsReadOnly() {
    let h = Lab::new();
    let path = source(&h, true);
    let db = db::connect(&path, true).unwrap();
    assert!(
        db.execute(
            r##"INSERT INTO sessions (session_id) VALUES ('must-not-land')"##,
            []
        )
        .is_err()
    );
    assert!(project(&db).is_ok());
}
#[test]
fn TestLegacyStoreAcceptsMeasuredSchemaWithoutOptionalProvenance() {
    let h = Lab::new();
    let v = read(&source(&h, false)).unwrap();
    assert_eq!(v.exchanges.len(), 2);
    assert_eq!(v.memories.len(), 5);
    for key in [
        "model",
        "provider",
        "tokens_in",
        "tokens_out",
        "tokens_reasoning",
        "cost_usd",
    ] {
        assert!(v.exchanges[0][key].is_null());
    }
    for m in v.memories {
        assert!(m["source_model"].is_null());
    }
}
#[test]
fn TestLegacyStoreRootsAndDetection() {
    let h = Lab::new();
    let plan = |cfg: &str, from_env: bool| {
        Plan::build(
            &h,
            cfg.parse::<toml::Table>().unwrap().into(),
            None,
            "macos",
            |k| {
                (from_env && k == concat!("ROCA_", "MADRE", "_DB_PATH"))
                    .then(|| "/env/store.db".into())
            },
        )
        .unwrap()
    };
    let empty = plan("", false);
    let db = h.join(concat!(".roca", "-", "madre", "/roca.db"));
    assert_eq!(empty.roots["legacy_store_db"], db);
    assert!(!empty.detected.contains(&SOURCE));
    assert_eq!(
        plan(
            "[defaults]\nlegacy_store_db_path='/declared/store.db'",
            false
        )
        .roots["legacy_store_db"],
        Path::new("/declared/store.db")
    );
    assert_eq!(
        plan("", true).roots["legacy_store_db"],
        Path::new("/env/store.db")
    );
    fs::create_dir_all(db.parent().unwrap()).unwrap();
    fs::write(db, "").unwrap();
    assert!(plan("", false).detected.contains(&SOURCE));
}

const ID: &str = "legacy-fixture-session";
const OVERLAP: &str = "legacy-overlap-session";
const HANDOFF: &str = "synthetic legacy handoff for the next agent";
const WHEN: &str = "2026-08-01 12:00:00";
fn fixture(h: &Lab) -> Paths {
    let p = crate::port_home::paths(h);
    for db in [&p.corpus, &p.ops] {
        fs::create_dir_all(db.parent().unwrap()).unwrap();
    }
    let c = db::connect(&p.corpus, false).unwrap();
    c.execute_batch(include_str!("../../src/db/schema/corpus.sql"))
        .unwrap();
    db::hash_indexes(&c).unwrap();
    db::connect(&p.ops, false)
        .unwrap()
        .execute_batch(include_str!("../../src/db/schema/ops.sql"))
        .unwrap();
    fs::write(
        &p.config,
        format!(
            "[defaults]\nlegacy_store_db_path={:?}\n[features]\nroca_ops=true\n",
            source(h, true)
        ),
    )
    .unwrap();
    p
}
fn execute(p: &Paths) -> Value {
    let (v, progress) = initialize(p, false).unwrap();
    assert_eq!(v["errors"], 0, "{}", v["error_details"]);
    if v["sources"][SOURCE]["sessions_skipped"] == 1 {
        assert!(
            progress
                .iter()
                .any(|s| s.contains("1 session skipped as already present (session_id overlap)")),
            "{progress:?}"
        );
    }
    v
}
fn total(db: &Connection, t: &str) -> i64 {
    db.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0))
        .unwrap()
}
fn unchanged(v: &Value) {
    assert!(v["delta"].as_object().unwrap().values().all(|x| x == 0));
}
#[test]
fn TestLegacyStoreIngest() {
    let h = Lab::new();
    let p = fixture(&h);
    let v = read(&h.join("source.db")).unwrap();
    assert_eq!(v.sessions.len(), 4);
    let session = &v.sessions[0];
    assert_eq!(session["session_id"], ID);
    assert_eq!(session["source_agent"], "claude-code");
    assert_eq!(session["source_surface"], SURFACE);
    assert_eq!(session["metadata"]["source_note"], "session kept");
    for rid in [101, 102] {
        assert!(
            v.sessions
                .iter()
                .any(|r| r["session_id"] == format!("legacy-store:empty-session:{rid}"))
        );
    }
    assert_eq!(
        v.exchanges.iter().filter(|t| t["session_id"] == ID).count(),
        1
    );
    let turn = &v.exchanges[0];
    assert_eq!(turn["human_text"], "count the legacy rows");
    assert_eq!(turn["agent_text"], "two sessions");
    for (k, x) in [
        ("model", json!("claude-opus-4")),
        ("provider", json!("anthropic")),
        ("tokens_in", json!(11)),
        ("tokens_out", json!(7)),
        ("tokens_reasoning", json!(3)),
        ("cost_usd", json!(0.25)),
    ] {
        assert_eq!(turn[k], x);
    }
    assert_eq!(v.tools[0]["tool_name"], "exec");
    assert_eq!(v.thinking[0]["full_text"], "measure first");
    let orphaned = v
        .thinking
        .iter()
        .filter(|b| b["exchange_number"].is_null())
        .collect::<Vec<_>>();
    assert_eq!(
        orphaned
            .iter()
            .map(|b| s(&b["full_text"]))
            .collect::<Vec<_>>(),
        [
            "unmatched duplicate",
            "unmatched duplicate",
            "unmatched third"
        ]
    );
    assert_ne!(
        orphaned[0]["position_in_session"],
        orphaned[1]["position_in_session"]
    );
    assert_eq!(v.memories.len(), 5);
    for (m, layer) in
        v.memories
            .iter()
            .zip(["handoff", "feedback", "discovery", "handover", "protocol"])
    {
        assert_eq!(m["layer"], layer);
        assert_eq!(m["source_surface"], SURFACE);
        assert_eq!(m["metadata"]["_cron_source"], SOURCE);
        assert!(!s(&m["metadata"]["file_path"]).is_empty());
        if !matches!(layer, "protocol" | "handover") {
            assert_eq!(m["created_at"], WHEN);
        }
    }
    let m = &v.memories[0];
    assert_eq!(m["status"], "pending");
    assert_eq!(m["content"], HANDOFF);
    assert_eq!(m["source_model"], "legacy-memory-model");
    assert_eq!(m["metadata"]["source_note"], "memory kept");
    assert_eq!(m["metadata"]["file_path"], "legacy-store:memory:1");
    for (reason, excluded) in [
        (BAD_TOOL, false),
        ("exchange references a missing session", false),
        ("tool references a missing session", false),
        ("thinking block references a missing session", false),
        ("legacy store memory has empty content", true),
        ("legacy store layer statistics", true),
        ("legacy store garden records", true),
        ("legacy store proposals", true),
    ] {
        assert_eq!(
            v.discards
                .iter()
                .filter(|d| d.reason == reason && d.excluded == excluded)
                .count(),
            1,
            "{reason}"
        );
    }
    let first = execute(&p);
    for (t, n) in [
        ("sessions", 4),
        ("exchanges", 2),
        ("thinking_blocks", 4),
        ("tool_uses", 2),
        ("memories", 5),
    ] {
        assert_eq!(first["delta"][t], n, "{t}");
        let field = if t == "memories" {
            "memories_inserted"
        } else {
            t
        };
        assert_eq!(first["sources"][SOURCE][field], n);
    }
    assert_eq!(first["records_discarded"], 4);
    let db = db::connect(&p.corpus, true).unwrap();
    let original: (String, String, String, String, i64) = db
        .query_row(
            r##"
		SELECT source_surface, source_agent, json_extract(metadata, '$.source_note'),
		       json_extract(metadata, '$."legacy-store".source_note'),
		       json_extract(metadata, '$."legacy-store".source_exchange_ids."1"')
		FROM sessions WHERE session_id = ?"##,
            [ID],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        original,
        (
            SURFACE.into(),
            "claude-code".into(),
            "session kept".into(),
            "nested kept".into(),
            1
        )
    );
    let provenance: (String, String, i64, i64, i64, f64) = db
        .query_row(
            r##"
		SELECT model, provider, tokens_in, tokens_out, tokens_reasoning, cost_usd
		FROM exchanges WHERE session_id = ? AND exchange_number = 1"##,
            [ID],
            |r| r.try_into(),
        )
        .unwrap();
    assert_eq!(
        provenance,
        ("claude-opus-4".into(), "anthropic".into(), 11, 7, 3, 0.25)
    );
    let unmatched: (i64, i64, i64) = db
        .query_row(
            r##"
		SELECT COUNT(*), COUNT(DISTINCT position_in_session), COUNT(exchange_number)
		FROM thinking_blocks WHERE session_id = ? AND full_text = 'unmatched duplicate'"##,
            [ID],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(unmatched, (1, 1, 0));
    let ops = db::connect(&p.ops, true).unwrap();
    let state: (String, String, String, Option<String>, String, String) = ops
        .query_row(
            r##"
		SELECT layer, status, created_at, expires_at, source_model,
		       json_extract(metadata, '$.source_note')
		FROM memories WHERE content = ?"##,
            [HANDOFF],
            |r| r.try_into(),
        )
        .unwrap();
    assert_eq!(
        state,
        (
            "handoff".into(),
            "pending".into(),
            WHEN.into(),
            None,
            "legacy-memory-model".into(),
            "memory kept".into()
        )
    );
    for layer in ["handover", "protocol"] {
        let landed: (String, Option<String>, Option<String>) = ops
            .query_row(
                r##"SELECT layer, status, created_at FROM memories WHERE content = ?"##,
                [format!("synthetic legacy {layer}")],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(landed, (layer.into(), None, None));
    }
    let links: (i64, i64, i64) = ops
        .query_row(
            r##"
		SELECT json_extract(metadata, '$.legacy_memory_id'),
		       json_extract(metadata, '$.legacy_supersedes'), supersedes
		FROM memories WHERE content = 'synthetic legacy discovery'"##,
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(links, (3, 1, 1));
    assert_eq!(total(&db, "memories"), 0);
    assert_eq!(total(&ops, "memories"), 5);
    let second = execute(&p);
    unchanged(&second);
    assert_eq!(second["sources"][SOURCE]["memories_inserted"], 0);
    assert_eq!(total(&ops, "memories"), 5);
}
#[test]
fn TestLegacyStoreDistinguishesNullAndMalformedToolCoordinates() {
    let h = Lab::new();
    let path = source(&h, false);
    let db = Connection::open(&path).unwrap();
    db.execute_batch("DELETE FROM tool_uses;DELETE FROM exchanges;DELETE FROM thinking_blocks;DELETE FROM sessions;DELETE FROM memories;DELETE FROM garden_channels;DELETE FROM proposals;DELETE FROM layer_stats;
 INSERT INTO sessions(session_id) VALUES('legacy-orphan');
 INSERT INTO tool_uses VALUES(1,'legacy-orphan',NULL,'shell','inspect',1,'failed','reactive'),(2,'legacy-orphan','bogus','malformed',NULL,0,NULL,NULL)").unwrap();
    let v = read(&path).unwrap();
    assert_eq!(v.discards.len(), 1);
    assert_eq!(v.discards[0].reason, BAD_TOOL);
    assert_eq!(v.tools.len(), 1);
    let t = &v.tools[0];
    assert!(t["exchange_number"].is_null());
    assert_eq!(t["tool_name"], "shell");
    assert_eq!(t["tool_params_summary"], "inspect");
    assert_eq!(t["had_error"], 1);
    assert_eq!(t["error_message"], "failed");
    assert_eq!(t["initiative_type"], "reactive");
}
fn skipped(p: &Paths, db: &Connection) -> Value {
    let first = execute(p);
    assert_eq!(first["delta"]["sessions"], 3);
    assert_eq!(first["sources"][SOURCE]["sessions"], 3);
    assert_eq!(first["sources"][SOURCE]["sessions_skipped"], 1);
    assert_eq!(total(db, "sessions"), 4);
    unchanged(&execute(p));
    first
}
fn title_surface(db: &Connection, q: &str, id: &str) -> (String, String) {
    db.query_row(q, [id], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
}
#[test]
fn TestLegacyStoreSkipsFederatedOverlap() {
    let h = Lab::new();
    let p = fixture(&h);
    let db = db::connect(&p.corpus, false).unwrap();
    for q in [
        r##"INSERT INTO sessions (session_id, source_agent, source_surface, title)
			VALUES (?, 'claude', 'Claude Code', 'already federated')"##,
        r##"INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text)
			VALUES (?, 1, 'already here', 'keep this')"##,
    ] {
        db.execute(q, [OVERLAP]).unwrap();
    }
    skipped(&p, &db);
    assert_eq!(
        title_surface(
            &db,
            r##"SELECT COALESCE(title, ''), COALESCE(source_surface, '')
		FROM sessions WHERE session_id = ?"##,
            OVERLAP
        ),
        ("already federated".into(), "Claude Code".into())
    );
    assert_eq!(total(&db, "exchanges"), 2);
    for t in ["thinking_blocks", "tool_uses"] {
        assert_eq!(total(&db, &format!("{t} WHERE session_id='{OVERLAP}'")), 0);
    }
}
#[test]
fn TestLegacyStoreSkipsExactPayloadOverlapAndContinues() {
    let h = Lab::new();
    let p = fixture(&h);
    let db = db::connect(&p.corpus, false).unwrap();
    let id = "federated-exact-payload";
    db.execute(
        &r##"INSERT INTO sessions
			(session_id, source_agent, source_surface, project, started_at, ended_at,
			 duration_minutes, title, metadata, machine)
			VALUES (?, 'codex', ?, 'demo', '2026-08-01 13:00:00', '2026-08-01 13:01:00',
			        1, 'overlap fixture', '{}', 'hub')"##
            .replace("'hub'", "?"),
        [id, SURFACE, &hostname()],
    )
    .unwrap();
    let v = skipped(&p, &db);
    assert_eq!(n(&v["write_failed"]), 0);
    assert_eq!(
        title_surface(
            &db,
            r##"SELECT COALESCE(title, ''), COALESCE(source_surface, '')
		FROM sessions WHERE session_id = ?"##,
            id
        ),
        ("overlap fixture".into(), SURFACE.into())
    );
    assert_eq!(
        db.query_row(
            r##"SELECT COUNT(*) FROM sessions WHERE session_id = ?"##,
            [OVERLAP],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(total(&db, "exchanges"), 1);
}
#[test]
fn TestLegacyStoreUniqueChildOverlapsDoNotAbortTheBatch() {
    let h = Lab::new();
    let p = fixture(&h);
    let db = db::connect(&p.corpus, false).unwrap();
    for q in [
        r##"CREATE UNIQUE INDEX fixture_exchange_guard ON exchanges(human_text)"##,
        r##"CREATE UNIQUE INDEX fixture_thinking_guard ON thinking_blocks(full_text)"##,
        r##"CREATE UNIQUE INDEX fixture_tool_guard ON tool_uses(tool_name)"##,
        r##"CREATE UNIQUE INDEX fixture_memory_guard ON memories(content)"##,
    ] {
        db.execute_batch(q).unwrap();
    }
    let one = "constraint-session-one";
    let two = "constraint-session-two";
    let items=Material{
 sessions:[one,two].map(|id|json!({"session_id":id,"metadata":{"tag":id}})).into(),
 exchanges:[(one,1,"colliding exchange","first","10:00"),(one,2,"colliding exchange","second","10:01"),(one,3,"surviving exchange","third","10:02"),(two,1,"later session","still written","11:00")].map(|(id,k,q,a,t)|json!({"session_id":id,"exchange_number":k,"human_text":q,"agent_text":a,"human_timestamp":format!("2026-08-01T{t}:00Z")})).into(),
 thinking:[(1,"colliding thought"),(2,"colliding thought"),(3,"surviving thought")].map(|(n,q)|json!({"session_id":one,"exchange_number":1,"position_in_session":n,"full_text":q})).into(),
 tools:[("colliding-tool","first"),("colliding-tool","second"),("surviving-tool","")].map(|(name,q)|json!({"session_id":one,"exchange_number":1,"tool_name":name,"tool_params_summary":q})).into(),
 memories:[("colliding memory","one"),("colliding memory","two"),("surviving memory","three")].map(|(q,id)|json!({"layer":"pattern","origin":"agent","content":q,"metadata":{"_cron_source":SOURCE,"file_path":format!("memory-{id}")}})).into(),
 ..Default::default()};
    let mut counts = source_counts();
    save_sessions(&db, &items, "hub", &mut counts).unwrap();
    save_memories(&db, &items.memories, &mut counts).unwrap();
    for (t, n) in [
        ("sessions", 2),
        ("exchanges", 3),
        ("thinking_blocks", 2),
        ("tool_uses", 2),
        ("memories", 2),
    ] {
        assert_eq!(total(&db, t), n, "{t}");
        if t != "memories" {
            assert_eq!(counts[t], n);
        }
    }
    assert_eq!(counts["memories_inserted"], 2);
    assert_eq!(counts["memories_unchanged"], 1);
}
#[test]
fn TestLegacyStoreRetriesMemoriesAfterOpsBecomesAvailable() {
    let h = Lab::new();
    let p = fixture(&h);
    let mut no_ops = p.clone();
    no_ops.ops = h.join("absent.db");
    assert_eq!(execute(&no_ops)["sources"][SOURCE]["sessions"], 4);
    let store = db::connect(&p.ops, false).unwrap();
    assert_eq!(total(&store, "memories"), 0);
    let v = execute(&p);
    assert_eq!(v["sources"][SOURCE]["sessions_skipped"], 4);
    assert_eq!(v["sources"][SOURCE]["memories_inserted"], 5);
    assert_eq!(total(&store, "memories"), 5);
    assert_eq!(total(&db::connect(&p.corpus, true).unwrap(), "sessions"), 4);
    assert_eq!(v["delta"]["memories"], 5);
}
#[test]
fn TestLegacyStoreReportsCommittedOpsWhenCorpusFails() {
    let h = Lab::new();
    let p = fixture(&h);
    let db = db::connect(&p.corpus, false).unwrap();
    db.execute_batch("CREATE TRIGGER reject_insert BEFORE INSERT ON sessions BEGIN SELECT RAISE(ABORT,'injected corpus failure');END;").unwrap();
    let first = initialize(&p, false).unwrap().0;
    assert_eq!(first["write_failed"], 1);
    assert_eq!(first["sources"][SOURCE]["memories_inserted"], 5);
    assert_eq!(first["delta"]["memories"], 5);
    assert_eq!(first["counts_after"]["memories"], 5);
    assert_eq!(total(&db, "sessions"), 0);
    db.execute_batch("DROP TRIGGER reject_insert").unwrap();
    let retry = execute(&p);
    assert_eq!(retry["sources"][SOURCE]["memories_inserted"], 0);
    assert_eq!(retry["sources"][SOURCE]["memories_unchanged"], 5);
    assert_eq!(retry["delta"]["memories"], 0);
    assert_eq!(retry["delta"]["sessions"], 4);
}
