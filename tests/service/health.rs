use super::*;

fn health(h: &Home) -> V {
    h.json(&["health"])
}
fn repair(h: &Home, check: &str) -> V {
    h.json(&["doctor", "repair", check])
}
const ORPHAN: &str = "orphan_supersedes";
const REGISTRY: &str = "runtime_layers_not_in_registry";
const ALIAS: &str = "physical_alias_layer_rows";
const META: &str = "test_metadata_rows";
const TEST: &str = "test_source_agent_rows";
fn faults(h: &Home) {
    h.ops().execute_batch(r#"PRAGMA foreign_keys=OFF;INSERT INTO memories(layer,content,origin,supersedes) VALUES('discovery','orphan','agent',99999);
INSERT INTO memories(layer,content,origin,metadata) VALUES('discovery','metadata','agent','{"_test":true}');
INSERT INTO memories(layer,content,origin,source_agent) VALUES('discovery','source','agent','test-agent');
INSERT INTO memories(layer,content,origin) VALUES('handover','alias','agent'),('a-layer-nobody-declared','drift','agent');"#).unwrap()
}
#[test]
fn TestFailingHealthChecksNameTheirRemedy() {
    let h = Home::new();
    faults(&h);
    let v = health(&h);
    assert_eq!(v["status"], "fail");
    for key in [ORPHAN, META, TEST, ALIAS, REGISTRY] {
        let check = &v["checks"][key];
        assert_eq!(check["status"], "fail");
        assert_eq!(
            check["remedy"],
            format!("roca doctor repair {key} --db-path '{}'", h.db().display())
        )
    }
    for check in v["checks"].as_object().unwrap().values() {
        assert_eq!(check["status"] == "fail", check["remedy"].is_string())
    }
}
#[test]
fn TestHealthRepairClearsOnlyTheNamedRows() {
    let h = Home::new();
    faults(&h);
    h.ops().execute_batch("INSERT INTO memories(layer,content,origin,source_agent) VALUES('discovery','keeper memory that must survive','agent','owner'),('discovery','source 2','agent','test')").unwrap();
    assert_eq!(health(&h)["status"], "fail");
    let first = repair(&h, META);
    assert_eq!(first["count"], 1);
    assert_eq!(first["action"], "deleted");
    let mid = &health(&h)["checks"];
    assert_eq!(mid[META]["status"], "pass");
    assert_eq!(mid[TEST]["count"], 2);
    assert_eq!(mid[ORPHAN]["count"], 1);
    for key in [ORPHAN, TEST, ALIAS] {
        repair(&h, key);
    }
    h.ok(&["layers", "add", "a-layer-nobody-declared"]);
    assert_eq!(health(&h)["status"], "pass");
    let db = h.ops();
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM memories WHERE content='keeper memory that must survive'"
        ),
        1
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM memories WHERE layer='a-layer-nobody-declared'"
        ),
        1
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM memories WHERE layer='handover' OR source_agent IN ('test-agent','test') OR supersedes IS NOT NULL"
        ),
        0
    );
    assert_eq!(repair(&h, META)["count"], 0)
}
#[test]
fn TestRuntimeLayerRemedyRegistersEveryUnknownLayer() {
    let h = Home::new();
    h.ops().execute_batch("INSERT INTO memories(layer,content,origin) VALUES('unknown-one','unknown layer one','agent'),('unknown-two','unknown layer two','agent'),(' knowledge ','legacy whitespace layer','agent')").unwrap();
    let before = h.json(&["health", "--max-rows", "1"]);
    assert_eq!(
        before["checks"][REGISTRY]["rows"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        before["checks"][REGISTRY]["remedy"],
        format!(
            "roca doctor repair {REGISTRY} --db-path '{}'",
            h.db().display()
        )
    );
    let result = repair(&h, REGISTRY);
    assert_eq!(result["count"], 3);
    assert_eq!(result["rows"].as_array().unwrap().len(), 3);
    assert_eq!(health(&h)["checks"][REGISTRY]["status"], "pass");
    assert_eq!(
        count(
            &h.ops(),
            "SELECT COUNT(*) FROM layers WHERE name=' knowledge '"
        ),
        1
    )
}
#[test]
fn TestHealthRepairRefusesAnUnknownCheck() {
    let h = Home::new();
    has(
        &h.bad(&["doctor", "repair", "not-a-check"]),
        &[
            "unknown health repair",
            "not-a-check",
            ORPHAN,
            META,
            TEST,
            ALIAS,
            REGISTRY,
        ],
    )
}
#[test]
fn TestHealthOnACleanInstallationPasses() {
    let h = Home::new();
    let v = health(&h);
    assert_eq!(v["status"], "pass");
    let checks = v["checks"].as_object().unwrap();
    assert!(checks.len() >= 7);
    for check in checks.values() {
        assert_eq!(check["status"], "pass")
    }
}
#[test]
fn TestHealthFailsOnAMemoryThatSupersedesNothing() {
    let h = Home::new();
    h.ops().execute_batch("PRAGMA foreign_keys=OFF;INSERT INTO memories(layer,content,origin,supersedes) VALUES('discovery','orphan','agent',99999)").unwrap();
    let v = health(&h);
    assert_eq!(v["status"], "fail");
    assert_eq!(v["checks"][ORPHAN]["count"], 1);
    assert_eq!(v["checks"][ORPHAN]["rows"][0]["supersedes"], 99999)
}
#[test]
fn TestHealthWarnsAboutALayerThatIsInNoRegistry() {
    let h = Home::new();
    h.ops().execute_batch("INSERT INTO memories(layer,content,origin) VALUES('a-layer-nobody-declared','synthetic drift','agent')").unwrap();
    let v = health(&h);
    assert_eq!(v["checks"][REGISTRY]["count"], 1);
    assert_eq!(
        v["checks"][REGISTRY]["rows"][0]["layer"],
        "a-layer-nobody-declared"
    )
}
#[test]
fn TestLayerRepairsDriveRegistryHealthBackToGreen() {
    for action in ["add", "migrate"] {
        let h = Home::new();
        let unknown = "a-layer-nobody-declared";
        h.ops().execute_batch("INSERT INTO memories(layer,content,origin) VALUES('a-layer-nobody-declared','synthetic drift','agent')").unwrap();
        assert_eq!(health(&h)["checks"][REGISTRY]["status"], "fail");
        if action == "add" {
            assert_eq!(h.json(&["layers", "add", unknown])["added"], true);
            h.ok(&["store", "--layer", unknown, "--content", "registered write"]);
        } else {
            let v = h.json(&["layers", "migrate", unknown, "discovery"]);
            assert_eq!(v["migrated"], 1);
            assert_eq!(v["to"], "discovery")
        }
        assert_eq!(health(&h)["checks"][REGISTRY]["status"], "pass")
    }
}
#[test]
fn TestHealthCapsTheSampleItReturns() {
    let h = Home::new();
    h.ops().execute_batch("PRAGMA foreign_keys=OFF;WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<12) INSERT INTO memories(layer,content,origin,supersedes) SELECT 'discovery','orphan '||i,'agent',99999 FROM n").unwrap();
    let v = h.json(&["health", "--max-rows", "5"]);
    assert_eq!(v["checks"][ORPHAN]["count"], 12);
    assert_eq!(v["checks"][ORPHAN]["rows"].as_array().unwrap().len(), 5)
}
#[test]
fn TestHealthAnswersInReadOnlyMode() {
    let h = Home::new();
    let before = fs::read(h.db()).unwrap();
    let v = h.json(&["health", "--read-only"]);
    assert_eq!(v["status"], "pass");
    assert_eq!(fs::read(h.db()).unwrap(), before)
}
#[test]
fn TestHealthAnswersInReadOnlyModeWithMissingMachineColumns() {
    let h = Home::new();
    for table in ["sessions", "exchanges", "thinking_blocks", "tool_uses"] {
        h.core()
            .execute_batch(&format!("ALTER TABLE {table} DROP COLUMN machine"))
            .unwrap()
    }
    let current = || {
        count(
            &h.core(),
            "SELECT COUNT(*) FROM pragma_table_info('sessions') WHERE name='machine'",
        )
    };
    assert_eq!(h.json(&["health", "--read-only"])["status"], "pass");
    assert_eq!(current(), 0);
    h.init();
    assert_eq!(current(), 1)
}
#[test]
fn TestHealthNamesNoComponentThisVersionDoesNotHave() {
    let v = health(&Home::new());
    let checks = v["checks"].as_object().unwrap();
    assert!(checks.contains_key(ORPHAN));
    for (k, c) in checks {
        let s = c["summary"].as_str().unwrap().to_lowercase();
        for bad in ["runs", "inbox", "proposals"] {
            assert!(!k.contains(bad) && !s.contains(bad), "{k}: {s}")
        }
    }
}
#[test]
fn TestDeletingTestRowsBypassesDeletedPointers() {
    let h = Home::new();
    h.ops().execute_batch("INSERT INTO memories(id,layer,content,origin,source_agent,supersedes) VALUES(1,'discovery','real predecessor','agent',NULL,NULL),(2,'discovery','first test row','agent','test-agent',1),(3,'discovery','second test row','agent','test-agent',2),(4,'discovery','real memory superseding them','agent',NULL,3)").unwrap();
    assert_eq!(repair(&h, TEST)["count"], 2);
    assert_eq!(health(&h)["status"], "pass");
    assert_eq!(
        count(&h.ops(), "SELECT supersedes FROM memories WHERE id=4"),
        1
    )
}
#[test]
fn TestDeletingTestRowsClearsMemoryIDRemaps() {
    let h = Home::new();
    h.ops().execute_batch(r#"INSERT INTO memories(id,layer,content,origin,metadata,source_agent) VALUES(1,'discovery','test metadata canonical','agent','{"_test":true}',NULL),(2,'discovery','test source canonical','agent','{}','test-agent');CREATE TABLE IF NOT EXISTS memory_id_remaps(old_id INTEGER PRIMARY KEY,canonical_id INTEGER);INSERT INTO memory_id_remaps(old_id,canonical_id) VALUES(1001,1),(1002,2)"#).unwrap();
    for k in [META, TEST] {
        assert_eq!(repair(&h, k)["count"], 1)
    }
    assert_eq!(count(&h.ops(), "SELECT count(*) FROM memory_id_remaps"), 0)
}

#[test]
fn TestRocaOpsLayerRepairUsesTheOperationalOwner() {
    let h = Home::new();
    h.ops().execute_batch("INSERT INTO memories(layer,content,origin) VALUES('knowledge','Synthetic operational drift','agent')").unwrap();
    let command = format!(
        "roca layers add 'knowledge' --db-path '{}'",
        h.db().display()
    );
    let report: V = serde_json::from_slice(&h.output(&["doctor", "--json"]).stdout).unwrap();
    assert_eq!(report["layer_repairs"], json!([command]));
    assert_eq!(health(&h)["checks"][REGISTRY]["status"], "fail");
    assert_eq!(
        h.json(&["layers", "migrate", "knowledge", "discovery"])["migrated"],
        1
    );
    assert_eq!(health(&h)["checks"][REGISTRY]["status"], "pass");
    assert_eq!(count(&h.core(), "SELECT COUNT(*) FROM memories"), 0);
    assert_eq!(
        count(
            &h.ops(),
            "SELECT COUNT(*) FROM memories WHERE layer='discovery'"
        ),
        1
    )
}
#[test]
fn TestLayerRegistryOwnerSurvivesRocaOpsActivation() {
    let h = Home::new();
    h.config("[features]\nroca_ops=false\n");
    h.ok(&["layers", "add", "knowledge"]);
    h.ok(&[
        "store",
        "--layer",
        "knowledge",
        "--content",
        "Synthetic pre-activation write",
    ]);
    let query = "SELECT count(*) FROM layers WHERE name='knowledge'";
    assert_eq!(count(&h.core(), query), 0);
    assert_eq!(health(&h)["checks"][REGISTRY]["status"], "pass");
    for _ in 0..2 {
        let r = h.json(&["exec", "SELECT name FROM layers WHERE name='knowledge'"]);
        assert_eq!(r["row_count"], 1, "{r}");
        assert_eq!(r["rows"][0]["name"], "knowledge")
    }
    h.config("[features]\nroca_ops=true\n");
    h.ok(&[
        "store",
        "--layer",
        "knowledge",
        "--content",
        "Synthetic post-activation write",
    ]);
    assert_eq!(count(&h.ops(), query), 1);
    assert_eq!(health(&h)["checks"][REGISTRY]["status"], "pass")
}
