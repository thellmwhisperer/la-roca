use super::*;

#[path = "transcript.rs"]
mod transcript;
fn seeded(h: &Home) {
    transcript::seed(&h.0);
    h.config(&format!(
        "[features]\nroca_ops=true\n[defaults]\nworkspace_roots=[{:?}]\n",
        h.path("w").to_string_lossy()
    ));
}
fn row_counts(db: &Connection) -> [i64; 3] {
    ["sessions", "exchanges", "thinking_blocks"]
        .map(|t| count(db, &format!("SELECT count(*) FROM {t}")))
}
#[test]
fn TestCorpusCustodyCanOnlyBeWrittenByIngest() {
    let h = Home::new();
    let before = row_counts(&h.corpus());
    for (origin, content) in [
        ("human", "a core memory"),
        ("plugin:fixture", "a plugin-origin memory"),
    ] {
        h.ok(&[
            "store",
            "--layer",
            "project",
            "--content",
            content,
            "--origin",
            origin,
        ]);
    }
    for statement in [
        "INSERT INTO plugin_roca_corpus.sessions(session_id,source_agent) VALUES('forbidden','fixture')",
        "DELETE FROM sessions",
    ] {
        h.bad(&["exec", statement]);
    }
    assert_eq!(row_counts(&h.corpus()), before);
    h.write(".claude/projects/-fixture/11111111-2222-3333-4444-555555555555.jsonl",r#"{"type":"user","timestamp":"2026-08-16T10:00:00Z","cwd":"/fixture","message":{"content":"where is the exact boundary"}}
{"type":"assistant","timestamp":"2026-08-16T10:00:01Z","message":{"model":"fixture-model","content":[{"type":"thinking","thinking":"follow the custody law"},{"type":"text","text":"inside ingest"}]}}
"#);
    h.ok(&["ingest"]);
    let after = row_counts(&h.corpus());
    for i in 0..3 {
        assert!(after[i] > before[i], "{after:?}")
    }
    assert_eq!(row_counts(&h.core()), [0; 3]);
}
#[test]
fn TestTheIngestSeatBelongsToTheBundledCorpusAlone() {
    let h = Home::new();
    seeded(&h);
    h.config("[features]\nplugins=true\nroca_ops=true\n");
    let mut m: V = serde_json::from_str(include_str!("../../src/db/schema/corpus.json")).unwrap();
    m["name"] = json!("synthetic");
    m["databases"][0]["alias"] = json!("plugin_synthetic");
    m["databases"][0]["path"] = json!("synthetic.db");
    m["verbs"] = json!([{"name":"ingest","capability":"ingest","description":"Collect sessions"}]);
    m["capabilities"] = json!([{"name":"ingest","command":["ingest"]}]);
    h.write(".roca/plugins/synthetic/plugin.json", m.to_string());
    let fake = h.data("plugins/synthetic/synthetic.db");
    fs::copy(h.data("plugins/roca-corpus/roca-corpus.db"), &fake).unwrap();
    let q = "SELECT count(*) AS n FROM plugin_synthetic.sessions";
    assert_eq!(h.json(&["exec", q])["rows"][0]["n"], 0);
    h.ok(&["ingest"]);
    assert_eq!(count(&h.corpus(), "SELECT count(*) FROM sessions"), 1);
    assert_eq!(
        count(
            &Connection::open(fake).unwrap(),
            "SELECT count(*) FROM sessions"
        ),
        0
    );
}
#[test]
fn TestInitReportsRowsAfterItsBootstrapIngest() {
    let h = Home::empty();
    seeded(&h);
    let v = h.init();
    for key in ["exchanges", "memories"] {
        assert_eq!(v["rows"][key], 1, "{key}")
    }
    assert_eq!(v["rows"], v["ingest"]["counts_after"]);
}
#[test]
fn TestWhatTheIngestWritesIsSearchableAtOnce() {
    let h = Home::new();
    seeded(&h);
    let v = h.json(&["ingest"]);
    assert_eq!(v["errors"], 0);
    assert_eq!(v["delta"]["exchanges"], 1);
    assert_eq!(v["delta"]["memories"], 1);
    assert!(v["index"].is_object());
    let sql = "SELECT (SELECT count(*) FROM exchanges)+(SELECT count(*) FROM memories)";
    assert_eq!(count(&h.core(), sql), 0);
    assert_eq!(count(&h.corpus(), sql), 2);
    assert_eq!(
        count(
            &h.corpus(),
            "SELECT count(*) FROM exchanges_fts WHERE exchanges_fts MATCH 'sextant'"
        ),
        1
    );
    let doctor = h.json(&["doctor"]);
    assert_eq!(doctor["memories"], 1);
    assert_eq!(doctor["bedrock"]["timestamp"], "2026-08-01T10:00:00Z");
}
#[test]
fn TestTheReadOnlyDryRunPreviewsAgainstTheCorpusWatermarks() {
    let h = Home::new();
    seeded(&h);
    let v = h.json(&["ingest"]);
    assert_eq!(v["files_read"], 2);
    assert_eq!(
        count(&h.corpus(), "SELECT count(*) FROM ingest_file_state"),
        2
    );
    let preview = h.json(&["ingest", "--dry-run", "--read-only"]);
    assert_eq!(preview["files_read"], 0);
    assert_eq!(preview["files_skipped"], v["files_read"]);
}
#[test]
fn TestTheDryRunThroughTheServiceTouchesNothing() {
    let h = Home::new();
    seeded(&h);
    let v = h.json(&["ingest", "--dry-run"]);
    assert_eq!(v["dry_run"], true);
    assert!(v["index"].is_null());
    assert_eq!(v["files_read"], 2);
    for db in [h.core(), h.corpus()] {
        assert_eq!(row_counts(&db), [0; 3]);
        assert_eq!(count(&db, "SELECT count(*) FROM memories"), 0);
        assert_eq!(count(&db, "SELECT count(*) FROM ingest_file_state"), 0);
    }
}
#[test]
fn TestHermesMemoryDedupReadsReservedOperationalMemories() {
    let h = Home::new();
    let entries: Vec<_> = (1..=9)
        .map(|n| format!("Synthetic Hermes reserved memory {n}."))
        .collect();
    h.write(".hermes/memories/MEMORY.md", entries.join("\n§\n"));
    let db = h.ops();
    for (index, content) in entries.iter().enumerate() {
        db.execute("INSERT INTO memories(id,layer,content,metadata,origin) VALUES(?,'pattern',?,'{}','agent')",params![1152921504606847051i64+index as i64,content]).unwrap();
    }
    let v = h.json(&["ingest"]);
    assert_eq!(count(&h.corpus(), "SELECT count(*) FROM memories"), 0);
    assert_eq!(v["sources"]["hermes"]["memories_inserted"], 0);
    assert_eq!(v["sources"]["hermes"]["memories_unchanged"], 9);
}
