use super::*;

#[path = "hub_seed.rs"]
mod hub_seed;
fn cutover(id: i64, text: &str) -> Home {
    let h = Home::empty();
    h.config("[layout]\nserving='cutover'\n");
    h.json(&["exec", "SELECT 1 AS probe"]);
    hub_seed::insert(&h.ops(), id, text);
    assert!(!h.db().exists());
    h
}
#[test]
fn TestInitUnderCutoverReportsTheServedDatabaseWithoutWritingTheHub() {
    let h = cutover(108, "Synthetic quartz init marker");
    let v = h.init();
    assert_eq!(v["database"], "adopted");
    assert_eq!(v["verdict"], "current");
    assert!(!h.db().exists());
}
#[test]
fn TestCutoverWritersRemainAuthoritativeInPlugins() {
    let h = cutover(7, "Synthetic historical marker");
    let body = "Synthetic post-cutover write\nbranch: fixture\ndone: recorded\nstate: stored\nnext: continue\n";
    let result = h.json(&[
        "store",
        "--layer",
        "handoff",
        "--content",
        body,
        "--agent",
        "claude",
        "--model",
        "sonnet",
    ]);
    let id = result["id"].as_i64().unwrap();
    let s: String = scalar(
        &h.ops(),
        &format!("SELECT content FROM memories WHERE id={id}"),
    );
    assert!(s.contains("Synthetic post-cutover write"));
    assert!(!h.db().exists());
}
#[test]
fn TestCutoverHubLoadsTheDurableCustomLayerRegistry() {
    let h = cutover(8, "Synthetic custom layer marker");
    assert_eq!(h.json(&["layers", "add", "knowledge"])["added"], true);
    assert_eq!(
        h.json(&[
            "exec",
            "SELECT count(*) AS n FROM plugin_roca_ops.layers WHERE name='knowledge'"
        ])["rows"][0]["n"],
        1
    );
    h.ok(&[
        "store",
        "--layer",
        "knowledge",
        "--content",
        "Synthetic registered cutover write",
    ]);
    assert_eq!(
        count(
            &h.ops(),
            "SELECT count(*) FROM memories WHERE layer='knowledge'"
        ),
        1
    );
    assert!(!h.db().exists());
}
#[test]
fn TestModelRowsKeepTheSQLOrderAndEveryValue() {
    let h = Home::new();
    let v=h.json(&["exec","SELECT 'thinking' AS source,1 AS id,'first' AS text UNION ALL SELECT 'memory',2,'' UNION ALL SELECT 'memory',3,'first'"]);
    assert_eq!(v["row_count"], 3);
    for (i, (source, s)) in [("thinking", "first"), ("memory", ""), ("memory", "first")]
        .into_iter()
        .enumerate()
    {
        let row = &v["rows"][i];
        assert_eq!(row["id"], i + 1);
        assert_eq!(row["source"], source);
        assert_eq!(row["text"], s);
    }
}
#[test]
fn TestOpsStoreIssuesShortIdsAndKeepsHistoricalIdsAddressable() {
    let h = Home::new();
    h.ops().execute_batch("INSERT INTO memories(id,layer,content,origin,project,status,created_at) VALUES(1152921504606853945,'handoff','pre-migration workspace handoff','agent','workspace','active','2026-01-01 00:00:00'); UPDATE plugin_schema SET schema_version=5").unwrap();
    passed(
        h.cmd(&["init", "--db-path", h.db().to_str().unwrap()])
            .env("ROCA_ALLOW_HOME_MIGRATE", "1")
            .output()
            .unwrap(),
    );
    let first = h.json(&[
        "store",
        "--layer",
        "discovery",
        "--project",
        "la-roca-e2e",
        "--content",
        "id-size probe",
    ])["id"]
        .as_i64()
        .unwrap();
    assert!((1..(1 << 53)).contains(&first));
    let compact = count(
        &h.ops(),
        "SELECT id FROM memories WHERE legacy_id=1152921504606853945",
    );
    assert_eq!(
        h.json(&["memory", "resolve", "1152921504606853945"])["canonical_id"],
        compact
    );
    let handoffs = h.json(&["handoff", "latest", "--project", "workspace"]);
    assert!(
        handoffs["handoffs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == compact)
    );
    for (i, prev) in [(2, first), (3, 1152921504606853999i64)] {
        if i == 3 {
            h.ops().execute_batch(&format!("CREATE TABLE IF NOT EXISTS memory_id_remaps(old_id INTEGER PRIMARY KEY,canonical_id INTEGER NOT NULL REFERENCES memories(id)); INSERT INTO memory_id_remaps(old_id,canonical_id) VALUES({prev},{first});")).unwrap();
        }
        let id = h.json(&[
            "store",
            "--layer",
            "discovery",
            "--project",
            "la-roca-e2e",
            "--content",
            &format!("id-size probe {i}"),
            "--supersedes",
            &prev.to_string(),
        ])["id"]
            .as_i64()
            .unwrap();
        assert_eq!(
            count(
                &h.ops(),
                &format!("SELECT supersedes FROM memories WHERE id={id}")
            ),
            first
        );
    }
}
#[test]
fn TestInitDoesNotRebuildTokenlessHistory() {
    let h = Home::new();
    h.ops()
        .execute_batch("INSERT INTO memories(layer,content,origin) VALUES('handoff','😀','agent')")
        .unwrap();
    let v = h.init();
    assert_eq!(v["word_search"]["ready"], false);
    assert_eq!(v["word_search"]["empty"], true);
    assert_eq!(v["search_index"]["lexical_built"], false);
}
#[test]
fn TestACorpusOrphanTableWarnsWithoutTakingTheServiceDown() {
    let h = Home::new();
    h.corpus().execute_batch("CREATE TABLE layers(name TEXT PRIMARY KEY,description TEXT NOT NULL,schema_file TEXT NOT NULL);
 INSERT INTO layers VALUES('knowledge','synthetic orphan','local.sql')").unwrap();
    let v = h.json(&["doctor"]);
    has(&v["warnings"].to_string(), &["roca-corpus", "layers"]);
    assert_eq!(count(&h.corpus(), "SELECT count(*) FROM layers"), 1);
}
