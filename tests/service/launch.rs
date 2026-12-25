use super::*;

fn prompt(h: &Home) -> String {
    fs::read_to_string(h.data("prompt.md")).unwrap()
}
#[test]
fn TestInitWritesTheAgentPresentationPrompt() {
    let h = Home::empty();
    let result = h.init();
    let path = h.data("prompt.md");
    assert_eq!(result["prompt_path"], json!(path));
    let s = prompt(&h);
    has(
        &s,
        &[
            "La Roca",
            "local semantic memory",
            "when to query",
            "roca query \"<natural question>\"",
            "roca store",
            "The optional playground plugin provides human answers with `roca playground --full` and investigations with `roca explore`.",
            "roca_query",
            "roca_store",
            "--agent",
            "--model",
            "authorship",
            "<!-- ROCA USER BEGIN -->\n<!-- ROCA USER END -->",
        ],
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600)
    }
    let v = h.json(&["doctor"]);
    assert_eq!(v["prompt_exists"], true);
    assert_eq!(v["prompt_path"], json!(path))
}
#[test]
fn TestInitReplacesAnEarlierReleasesPrompt() {
    let h = Home::empty();
    let previous = "## La Roca — local semantic memory\nwhat an older release said\n";
    h.write(".roca/prompt.md", previous);
    let v = h.init();
    let s = prompt(&h);
    assert!(!s.contains("older release"));
    has(
        &s,
        &[
            include_str!("../../src/db/schema/prompt.md"),
            "<!-- ROCA USER BEGIN -->\n<!-- ROCA USER END -->",
        ],
    );
    let backup = h.data("prompt.md.roca.bak");
    assert_eq!(fs::read_to_string(&backup).unwrap(), previous);
    has(&v["warnings"].to_string(), &[backup.to_str().unwrap()])
}
#[test]
fn TestInitAdoptsAnUnrecognizedLegacyPromptWithoutLosingIt() {
    let h = Home::empty();
    let previous = "operator legacy prompt\n";
    h.write(".roca/prompt.md", previous);
    let v = h.init();
    has(
        &prompt(&h),
        &["<!-- ROCA USER BEGIN -->\noperator legacy prompt\n<!-- ROCA USER END -->"],
    );
    let backup = h.data("prompt.md.roca.bak");
    assert_eq!(fs::read_to_string(&backup).unwrap(), previous);
    let warnings = v["warnings"].to_string();
    has(&warnings, &[backup.to_str().unwrap()]);
    assert!(!warnings.contains("replaced"))
}
#[test]
fn TestDoctorDistinguishesAMissingPrompt() {
    let h = Home::new();
    fs::remove_file(h.data("prompt.md")).unwrap();
    let v = h.json(&["doctor"]);
    assert_eq!(v["prompt_exists"], false);
    assert_eq!(v["prompt_path"], json!(h.data("prompt.md")))
}
#[test]
fn TestInitCreatesTheDatabaseAndSyncsTheLayerRegistry() {
    let h = Home::empty();
    let r = h.init();
    assert_eq!(r["database"], "created");
    assert!(h.db().is_file());
    // CLI initialization uses the bundled ops database as the durable registry.
    assert_eq!(count(&h.ops(), "SELECT count(*) FROM layers"), 13);
    assert_eq!(r["layers"], 13);
}
#[test]
fn TestInitReportsPromptWriteFailureWithoutDiscardingItsResult() {
    let h = Home::empty();
    fs::create_dir_all(h.data("prompt.md")).unwrap();
    let v = h.init();
    assert_eq!(v["database"], "created");
    assert_eq!(v["warnings"].as_array().unwrap().len(), 1);
    has(&v["warnings"].to_string(), &["write the agent prompt"]);
    assert!(v.get("prompt_path").is_none())
}
#[test]
fn TestInitIsIdempotent() {
    let h = Home::new();
    let before = prompt(&h);
    let v = h.init();
    assert_eq!(v["database"], "adopted");
    assert_eq!(count(&h.ops(), "SELECT COUNT(*) FROM layers"), 13);
    assert_eq!(prompt(&h), before);
    assert!(!h.data("prompt.md.roca.bak").exists())
}
#[test]
fn TestAgentSurfaceJSONDoesNotCarryDatabasePath() {
    let h = Home::empty();
    for v in [h.init(), h.json(&["doctor"])] {
        assert!(!v.to_string().contains(h.db().to_str().unwrap()));
        assert!(v.get("db_path").is_none());
        assert_eq!(v["config_path"], json!(h.data("config.toml")))
    }
}
#[test]
fn TestSemanticLayerCarriesTheLayersAndWhatTheyAreFor() {
    let h = Home::new();
    let v = h.json(&[
        "exec",
        "SELECT name,description FROM plugin_roca_ops.layers WHERE name='handoff'",
    ]);
    let row = &v["rows"][0];
    assert_eq!(row["name"], "handoff");
    has(row["description"].as_str().unwrap(), &["continuity"])
}
#[test]
fn TestExecAppliesTheDefaultCharacterBudget() {
    let h = Home::new();
    let v = h.json(&[
        "exec",
        &format!("SELECT '{}' AS text", "abcdefghij".repeat(80)),
    ]);
    let s = v["rows"][0]["text"].as_str().unwrap();
    assert_eq!(s.chars().count(), 500);
    assert!(s.ends_with('…'))
}
fn audit(h: &Home) -> V {
    let file = fs::read_dir(h.data("logs"))
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|f| {
            f.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("executions-")
        })
        .max()
        .unwrap();
    let text = fs::read_to_string(file).unwrap();
    serde_json::from_str(text.lines().next_back().unwrap()).unwrap()
}
#[test]
fn TestExecDeclaresWhichStageRefusedTheStatement() {
    let h = Home::new();
    for q in [
        "DELETE FROM memories",
        "SELECT * FROM synthetic_absent_table",
        "SELECT 1; SELECT 2",
    ] {
        h.bad(&["exec", q]);
        assert_eq!(audit(&h)["error_type"], "invalid_sql", "{q}")
    }
}
const EXPENSIVE: &str = "WITH RECURSIVE costly(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM costly WHERE n<100000000) SELECT sum(n) FROM costly";
const SCAN: &str = "SELECT content FROM main.memories WHERE lower(content) LIKE '%x%'";
fn big(h: &Home) {
    let db = h.core();
    db.execute("WITH RECURSIVE n(i) AS(SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<500) INSERT INTO memories(layer,content,origin) SELECT 'discovery',?||i,'agent' FROM n",["synthetic-scan-x".repeat(2500)]).unwrap();
}
#[test]
fn TestExecStopsAQueryThatExceedsTheCostBudget() {
    let h = Home::new();
    big(&h);
    for sql in [EXPENSIVE, SCAN] {
        let e = h.bad(&["exec", sql, "--timeout-ms", "1"]);
        has(&e, &["the validated SQL exceeded the time limit after"]);
        assert_eq!(audit(&h)["error_type"], "sql_execution_timeout")
    }
}
#[test]
fn TestExecZeroTimeoutStillAppliesTheDefaultBound() {
    let h = Home::new();
    let e = h.bad(&["exec", EXPENSIVE, "--timeout-ms", "0"]);
    has(&e, &["the validated SQL exceeded the time limit after 5s"]);
    assert_eq!(audit(&h)["error_type"], "sql_execution_timeout")
}
#[test]
fn TestExecTimeoutReleasesTheDatabaseForAWriter() {
    let h = Home::new();
    big(&h);
    for _ in 0..3 {
        has(
            &h.bad(&["exec", SCAN, "--timeout-ms", "1"]),
            &["exceeded the time limit"],
        )
    }
    let db = h.core();
    db.busy_timeout(std::time::Duration::from_secs(1)).unwrap();
    db.execute_batch("BEGIN IMMEDIATE;INSERT INTO memories(layer,content,origin) VALUES('discovery','post-timeout writer','agent');COMMIT").unwrap();
    assert_eq!(count(&db, "SELECT COUNT(*) FROM memories"), 501)
}
#[test]
fn TestExecNeverAppliesModelSQLRepairs() {
    let h = Home::new();
    for q in [
        "```sql\nSELECT id FROM memories LIMIT 1\n```",
        "Here is the query:\nSELECT id FROM memories LIMIT 1",
        "SELECT id FROM memories ORDER BY id LIMIT 1 UNION ALL SELECT id FROM exchanges LIMIT 1",
    ] {
        h.bad(&["exec", q]);
        assert_eq!(audit(&h)["error_type"], "invalid_sql")
    }
}
#[test]
fn TestExecRefusesAnUnqualifiedTableSharedByAttachedPlugins() {
    let h = Home::new();
    h.ops().execute_batch("INSERT INTO memories(layer,content,origin) VALUES('discovery','proceso alpha','agent')").unwrap();
    let e = h.bad(&[
        "exec",
        "SELECT content FROM memories WHERE content LIKE '%proceso alpha%'",
    ]);
    has(
        &e,
        &[
            "unqualified table \"memories\"",
            "plugin_roca_ops.memories",
            "plugin_roca_corpus.memories",
        ],
    );
    for sql in [
        "SELECT content FROM (WITH hits AS (SELECT content FROM memories) SELECT content FROM hits)",
        "SELECT content FROM plugin_roca_ops.memories o ORDER BY (SELECT MAX(created_at) FROM memories WHERE content = o.content)",
        "WITH hits AS (WITH memories AS (SELECT 'x' AS content) SELECT content FROM memories) SELECT m.content FROM hits h JOIN memories m ON m.content = h.content",
        "SELECT COUNT(*) FROM memories m CROSS JOIN plugin_roca_corpus.exchanges e",
        "SELECT session_id FROM sessions",
    ] {
        let e = h.bad(&["exec", sql, "--timeout-ms", "1"]);
        has(&e, &["unqualified table", "plugin_roca_corpus."]);
        assert_eq!(audit(&h)["error_type"], "invalid_sql")
    }
    let v = h.json(&[
        "exec",
        "SELECT content FROM plugin_roca_ops.memories WHERE content LIKE '%proceso alpha%'",
    ]);
    assert_eq!(v["row_count"], 1);
    assert_eq!(v["rows"][0]["content"], "proceso alpha");
    assert_eq!(h.json(&["exec", "SELECT 1 AS n"])["rows"][0]["n"], 1)
}
#[test]
fn TestExecRefusesADeclaredViewOverAnUndeclaredTable() {
    let h = Home::new();
    h.write(
        ".roca/plugins/synthetic/semantic.yaml",
        "version: 1\ndescription: Synthetic records.\nquestions: [Which records exist?]\ntables:\n  - name: records\n    description: One record.\n    columns: [id, value]\n  - name: open_view\n    description: Declared rows.\n    columns: [value]\n  - name: leaking_view\n    description: Undeclared rows.\n    columns: [secret]\n",
    );
    Connection::open(h.data("plugins/synthetic/records.db"))
        .unwrap()
        .execute_batch(
            "CREATE TABLE records(id INTEGER PRIMARY KEY,value TEXT);
             INSERT INTO records VALUES(1,'cobalt');
             CREATE TABLE private(secret TEXT);
             INSERT INTO private VALUES('synthetic secret');
             CREATE VIEW open_view AS SELECT value FROM records;
             CREATE VIEW leaking_view AS SELECT secret FROM private;",
        )
        .unwrap();
    for (q, table) in [
        ("SELECT secret FROM plugin_synthetic.private", "private"),
        (
            "SELECT secret FROM plugin_synthetic.leaking_view",
            "private",
        ),
        (
            "SELECT block FROM plugin_roca_corpus.exchanges_fts_data",
            "exchanges_fts_data",
        ),
    ] {
        let e = h.bad(&["exec", q]);
        has(&e, &[table, "is not a table this query can read"]);
        assert!(!e.contains("synthetic secret"), "{e}");
        assert_eq!(audit(&h)["error_type"], "invalid_sql", "{q}")
    }
    let v = h.json(&["exec", "SELECT value FROM plugin_synthetic.open_view"]);
    assert_eq!(v["row_count"], 1);
    assert_eq!(v["rows"][0]["value"], "cobalt")
}
#[test]
fn TestExecLegacyIDExpansionStaysInTheOpsQueryScope() {
    let h = Home::new();
    h.ops().execute_batch("INSERT INTO memories(id,layer,content,origin,legacy_id) VALUES(42,'discovery','synthetic scoped legacy id','agent',1152921504606853945)").unwrap();
    h.core().execute_batch("INSERT INTO memories(id,layer,content,origin) VALUES(1,'discovery','synthetic core scope','agent')").unwrap();
    for q in [
        "SELECT id FROM plugin_roca_ops.memories WHERE id = '1152921504606853945' AND EXISTS (SELECT 1 FROM main.memories WHERE id=1)",
        "SELECT m.id FROM plugin_roca_ops.memories AS m WHERE m.id='1152921504606853945'",
        "WITH ops_memories AS (SELECT * FROM plugin_roca_ops.memories) SELECT id FROM ops_memories WHERE id='1152921504606853945'",
    ] {
        let v = h.json(&["exec", q]);
        assert_eq!(v["row_count"], 1);
        assert_eq!(v["rows"][0]["id"], 42);
        assert!(!v["sql"].to_string().contains("legacy_id = 1)"))
    }
}
#[test]
fn TestExecResolvesADedupAliasThroughOpsMemories() {
    let h = Home::new();
    h.ops().execute_batch("INSERT INTO memories(id,layer,content,origin) VALUES(42,'discovery','synthetic remapped ops id','agent');CREATE TABLE IF NOT EXISTS memory_id_remaps(old_id INTEGER PRIMARY KEY,canonical_id INTEGER NOT NULL);INSERT INTO memory_id_remaps VALUES(1152921504606853999,42)").unwrap();
    let v = h.json(&[
        "exec",
        "SELECT id FROM plugin_roca_ops.memories WHERE id='1152921504606853999'",
    ]);
    assert_eq!(v["row_count"], 1);
    assert_eq!(v["rows"][0]["id"], 42)
}
#[test]
fn TestExecAddsLikeHintOnlyToImplicitTimeouts() {
    let h = Home::new();
    h.config("[features]\nplugins=true\nroca_ops=true\n[query]\ntimeout_ms=20");
    let q = "WITH RECURSIVE costly(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM costly WHERE n < 100000000) SELECT human_text FROM plugin_roca_corpus.exchanges WHERE human_text LIKE '%orchard%' UNION ALL SELECT sum(n) FROM costly";
    for explicit in [false, true] {
        let mut args = vec!["exec", q];
        if explicit {
            args.extend(["--timeout-ms", "20"])
        }
        let e = h.bad(&args);
        has(&e, &["time limit"]);
        assert_ne!(e.contains("exchanges_fts MATCH 'orchard'"), explicit, "{e}")
    }
}
