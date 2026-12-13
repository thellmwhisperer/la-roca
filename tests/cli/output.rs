use super::*;
#[test]
fn TestDoctorSurfacesRecentQueryFailuresFromBothCallSurfaces() {
    let h = Home::ready();
    let now = chrono::Utc::now();
    let stamp = |n| (now - chrono::Duration::minutes(n)).to_rfc3339();
    let rows = [
        json!({"timestamp":stamp(120),"source":"cli","command":"query","ok":false,"error":"synthetic invalid SQL","error_type":"invalid_sql","correlation_id":"qf_cli_doctor"}),
        json!({"timestamp":stamp(60),"source":"mcp","tool":"roca_query","ok":false,"error":"synthetic provider stopped","error_type":"model_error","correlation_id":"qf_mcp_doctor"}),
        json!({"timestamp":stamp(30),"source":"cli","command":"query","ok":false,"error":"roca_query exceeded the time limit after 5s","error_type":"timeout","correlation_id":"qf_timeout_doctor"}),
    ];
    let date = now.date_naive();
    h.file(
        &format!(".roca/logs/executions-{date}.jsonl"),
        rows.map(|v| v.to_string() + "\n").join(""),
    );
    h.file(&format!(".roca/logs/mcp-audit-{date}.jsonl"),json!({"timestamp":stamp(20),"source":"mcp","tool":"roca_query","ok":false,"error":"leftover retired stream","error_type":"model_error","correlation_id":"qf_retired_doctor"}).to_string());
    let out = h.ok(&["doctor"]);
    has(
        &out,
        &[
            "query failures (last 24h): 3",
            "synthetic provider stopped",
            "qf_mcp_doctor",
            "synthetic invalid SQL",
            "qf_cli_doctor",
            "Run roca vector query for the semantic leg alone",
            "query.timeout_ms",
        ],
    );
    lacks(&out, &["leftover retired stream", "qf_retired_doctor"]);
}
#[test]
fn TestUninstallPromptUsesStderrSoJSONStdoutStaysClean() {
    let h = Home::ready();
    let o = h.input(&["uninstall", "--json"], "\n");
    has(&stderr(&o), &["Keep the Roca database"]);
    let text = success(&o);
    lacks(&text, &["Keep the Roca database"]);
    assert!(parse(&text).is_object());
    assert!(h.path(CORE).exists());
}
#[test]
fn TestDoctorNarratesAndAnswersJSON() {
    let h = Home::ready();
    has(
        &h.ok(&["doctor"]),
        &[
            &format!("roca {VERSION}"),
            "database:",
            "configuration:",
            "query: oversample 10",
            "templates false",
            "rrf_k 60",
            "min_vector_score 0.35",
            "max_rare_terms 5",
            "parallel_legs true",
            "agents detected:",
            "agents not found:",
            "playground:",
        ],
    );
    let v = h.json(&["doctor"]);
    for key in ["version", "source_sha", "config_path", "memories", "query"] {
        assert!(v.get(key).is_some(), "{key}");
    }
    assert_eq!(v["version"], VERSION);
}
#[test]
fn TestInitAndDoctorNarrateBedrockAndExposeItAsJSON() {
    let h = Home::ready();
    h.sql(CORE,"INSERT INTO sessions(session_id,project,started_at) VALUES('first','bedrock-project','2026-01-31T08:15:00Z')");
    let db = h.path(CORE);
    for command in ["init", "doctor"] {
        let args = [command, "--db-path", db.to_str().unwrap()];
        has(
            &h.ok(&args),
            &["bedrock: your memory reaches back to 31 Jan 2026 (first session: bedrock-project)"],
        );
        let v = h.json(&args);
        assert_eq!(v["bedrock"]["timestamp"], "2026-01-31T08:15:00Z");
        assert_eq!(v["bedrock"]["project"], "bedrock-project");
    }
}
#[test]
fn TestInitAndDoctorTellTheTruthWhenTheCorpusIsEmpty() {
    let h = Home::new();
    let db = h.path(CORE);
    for cmd in ["init", "doctor"] {
        let args = [cmd, "--db-path", db.to_str().unwrap()];
        let out = h.ok(&args);
        has(&out, &["bedrock: your memory has no history yet"]);
        lacks(&out, &["bedrock: your memory reaches back to"]);
        assert!(h.json(&args)["bedrock"].is_null());
    }
}
#[test]
fn TestHealthReportsItsStatus() {
    let h = Home::ready();
    let out = h.ok(&["health"]);
    assert!(out.starts_with("health: "));
    has(
        &out,
        &["rows[", "{status,check,count,summary}", "ghost_sessions"],
    );
    let v = h.json(&["health"]);
    assert!(!v["status"].as_str().unwrap().is_empty());
    assert!(v["checks"].get("ghost_sessions").is_some());
}
#[test]
fn TestInitAnswersAJSONEnvelope() {
    let h = Home::ready();
    let out = h.json(&[
        "init",
        "--db-path",
        h.path("other/other.db").to_str().unwrap(),
    ]);
    assert_eq!(out["version"], VERSION);
    assert!(out["rows"].is_object());
    assert!(out.get("adopted_by_copy").is_none());
}
#[test]
fn TestQueryPaintsTOONRowsAndARouteLine() {
    let h = Home::ready();
    h.file(CONFIG, CORE_FEATURES);
    h.ok(&[
        "store",
        "--layer",
        "discovery",
        "--content",
        "ffmpeg patterns for trimming video",
        "--origin",
        "agent",
    ]);
    has(
        &h.ok(&[
            "exec",
            "SELECT 'memory' AS source, id, content AS text, created_at FROM main.memories LIMIT 1",
        ]),
        &[
            "rows[1]{source,id,created_at,text,database}",
            "databases: core, plugin:roca-corpus",
            "ffmpeg patterns for trimming video",
        ],
    );
}
#[test]
fn TestQueryRefusalIsHonestUnderJSON() {
    let h = Home::ready();
    let out = h.json(&["query", "tulipanismo"]);
    assert_eq!(out["row_count"], 0);
    assert!(!out["engines"].as_array().unwrap().is_empty());
}
#[test]
fn TestQueryRejectsAWhitespaceQuestionBeforeAnyModelWork() {
    let h = Home::ready();
    has(&h.err(&["query", " \t "]), &["question is empty"]);
}
#[test]
fn TestStoreHumanJSONAndError() {
    let h = Home::ready();
    let mut args = [
        "store",
        "--layer",
        "discovery",
        "--content",
        "a pinned note",
        "--origin",
        "agent",
    ];
    has(&h.ok(&args), &["stored: memory", "layer discovery"]);
    args[4] = "a second note";
    let v = h.json(&args);
    assert_eq!(v["layer"], "discovery");
    assert!(v["id"].is_number());
    let retry = h.json(&args);
    assert_eq!(retry["skipped_duplicate"], true);
    assert_eq!(retry["duplicate_surface"], "cli");
    has(&h.err(&["store", "--content", "no layer"]), &["layer"]);
}
#[test]
fn TestLayerRepairCommandsRestoreHealth() {
    for (cmd, want) in [
        (
            vec!["layers", "add", "knowledge"],
            "registered layer knowledge",
        ),
        (
            vec!["layers", "migrate", "knowledge", "discovery"],
            "migrated 1 memories",
        ),
    ] {
        let h = Home::ready();
        h.file(CONFIG, CORE_FEATURES);
        h.sql(CORE,"INSERT INTO memories(layer,content,origin) VALUES('knowledge','synthetic repair fixture','agent')");
        let remedy = format!(
            "roca layers add 'knowledge' --db-path '{}'",
            h.path(CORE).display()
        );
        has(
            &h.ok(&["doctor"]),
            &["runtime_layers_not_in_registry: failed", &remedy],
        );
        assert_eq!(h.json(&["doctor"])["layer_repairs"], json!([remedy]));
        has(&h.ok(&cmd), &[want]);
        let health = h.json(&["health"]);
        assert_eq!(health["status"], "pass", "{health}");
        if cmd[1] == "add" {
            h.ok(&[
                "store",
                "--layer",
                "knowledge",
                "--content",
                "registered custom layer write",
            ]);
        }
    }
}
#[test]
fn TestExecHumanJSONAndError() {
    let h = Home::ready();
    has(
        &h.ok(&["exec", "SELECT 1 AS n"]),
        &["SELECT 1 AS n", "1 row ·"],
    );
    let v = h.query("SELECT 1 AS n");
    assert_eq!(v["row_count"], 1);
    assert_eq!(v["sql"], "SELECT 1 AS n LIMIT 1000");
    has(&h.err(&["exec", "DELETE FROM memories"]), &["SELECT"]);
}
#[test]
fn TestUnknownCommandFailsByNameIncludingATypo() {
    let h = Home::new();
    has(&h.err(&["boguscmd"]), &["boguscmd"]);
    has(
        &h.err(&["quer"]),
        &["unknown command \"quer\"", "for \"roca\""],
    );
}
#[test]
fn TestDedupApplyTargetsOnlyFederatedCustodyDatabases() {
    let h = Home::new();
    for (name, allowed) in [
        (CORPUS, true),
        (OPS, true),
        (CORE, false),
        ("scratch/roca-corpus.db", false),
    ] {
        let path = h.path(name);
        let err = h.err(&["dedup", "--apply", path.to_str().unwrap()]);
        let reason = if allowed {
            "apply requires the exact dry-run manifest"
        } else {
            "restricted to the federated roca-corpus and roca-ops databases"
        };
        has(&err, &[reason]);
        assert!(!path.exists());
    }
}
