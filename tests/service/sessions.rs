use super::*;

const JUNE: &str = "2026-06-01 00:00:00";
const APRIL: &str = "2026-04-01 00:00:00";
impl Home {
    fn pill(&self, slug: &str, body: &str, project: &str, created: &str) -> i64 {
        let db = self.ops();
        db.execute("INSERT INTO memories(layer,content,origin,metadata,project,created_at) VALUES ('pill',?,'agent',?,nullif(?,''),nullif(?,''))",params![body,json!({"pill_slug":slug}).to_string(),project,created]).unwrap();
        db.last_insert_rowid()
    }
    fn close(&self, body: &str, project: &str, created: &str, previous: i64) -> i64 {
        let db = self.ops();
        db.execute("INSERT INTO memories(layer,content,origin,project,created_at,supersedes,source_agent,source_model,source_surface) VALUES ('handoff',?,'agent',nullif(?,''),?,nullif(?,0),'claude','sonnet','cli')",params![body,project,created,previous]).unwrap();
        db.last_insert_rowid()
    }
    fn pills(&self) -> Vec<V> {
        self.json(&["pill", "--project", "demo"])["pills"]
            .as_array()
            .unwrap()
            .clone()
    }
    fn latest(&self) -> V {
        self.json(&["handoff", "latest", "--project", "demo"])
    }
}
#[test]
fn TestListPillsDedupesSlugDuplicatesKeepingTheNewest() {
    let h = Home::new();
    h.pill("build", "April build pill", "demo", APRIL);
    let id = h.pill("build", "June build pill", "demo", JUNE);
    let p = h.pills();
    assert_eq!(p.len(), 1);
    assert_eq!(p[0]["id"], id);
    assert_eq!(p[0]["content"], "June build pill");
}
#[test]
fn TestListPillsNormalizesTimestampsAndOrdersUnknownDatesDeterministically() {
    let h = Home::new();
    h.pill("mixed", "ISO midnight", "demo", "2026-06-01T00:00:00Z");
    let late = h.pill("mixed", "SQLite one o'clock", "demo", "2026-06-01 01:00:00");
    h.pill("unknown", "invalid timestamp", "demo", "not-a-time");
    let missing = h.pill("unknown", "null timestamp", "demo", "");
    let p = h.pills();
    assert_eq!(p.len(), 2);
    assert_eq!(p[0]["id"], late);
    assert_eq!(p[1]["id"], missing);
    assert_eq!(p[1]["created_at"], "");
}
#[test]
fn TestListPillsScopesToTheProjectAndIncludesGlobals() {
    let h = Home::new();
    h.pill("build", "demo build", "demo", JUNE);
    h.pill("global-rule", "applies everywhere", "", APRIL);
    h.pill(
        "other-build",
        "other project",
        "other",
        "2026-07-01 00:00:00",
    );
    let p = h.pills();
    assert_eq!(p.len(), 2);
    assert_eq!(p[0]["slug"], "build");
    assert_eq!(p[1]["slug"], "global-rule");
}
#[test]
fn TestListPillsReportsUnsluggedIdsWithoutLoadingThem() {
    let h = Home::new();
    h.pill("build", "slugged", "demo", APRIL);
    let id = h.pill("", "no slug in metadata", "demo", JUNE);
    let r = h.json(&["pill", "--project", "demo"]);
    assert_eq!(r["unslugged"], json!([id]));
    assert_eq!(r["pills"][0]["slug"], "build");
    assert!(!r.to_string().contains("no slug in metadata"));
}
#[test]
fn TestListPillsKeepsContentLongerThanTheTableRendererBudget() {
    let h = Home::new();
    let body = format!("full pill body {}", "x".repeat(200));
    h.pill("long", &body, "demo", JUNE);
    assert_eq!(h.pills()[0]["content"], body);
}
#[test]
fn TestShowPillReturnsOneCompletePill() {
    let h = Home::new();
    h.pill("build", "April", "demo", APRIL);
    h.pill("build", "June", "demo", JUNE);
    let p = h.json(&["pill", "show", "build", "--project", "demo"]);
    assert_eq!(p["slug"], "build");
    assert_eq!(p["content"], "June");
}
#[test]
fn TestDeletePillRemovesEveryVersionOfTheSlug() {
    let h = Home::new();
    h.pill("build", "April", "demo", APRIL);
    h.pill("build", "June", "other", JUNE);
    let id = h.pill("keep", "still here", "demo", JUNE);
    has(&h.ok(&["pill", "delete", "build"]), &["deleted: 2"]);
    assert_eq!(count(&h.ops(), "select count(*) from memories"), 1);
    assert_eq!(h.pills()[0]["id"], id);
}
#[test]
fn TestDeletePillUsesListedSlugIdentityForAllVersions() {
    let h = Home::new();
    for slug in ["build", " build ", "\tbuild\n", "\u{2003}build\u{a0}"] {
        h.pill(slug, "Build", "demo", JUNE);
    }
    let inactive = h.pill(" build ", "Old build", "other", APRIL);
    h.ops()
        .execute(
            "UPDATE memories SET status='resolved' WHERE id=?",
            [inactive],
        )
        .unwrap();
    let keep = h.pill("keep", "Keep", "demo", JUNE);
    let other = h.close("Keep handoff", "demo", JUNE, 0);
    h.ops()
        .execute(
            "UPDATE memories SET metadata=json_object('pill_slug',' build ') WHERE id=?",
            [other],
        )
        .unwrap();
    assert_eq!(h.pills().len(), 2);
    has(
        &h.bad(&["pill", "delete", "nope"]),
        &["help[2]", "build", "keep"],
    );
    has(
        &h.ok(&["pill", "delete", "\t build\u{2003}"]),
        &["deleted: 5"],
    );
    assert_eq!(h.pills()[0]["id"], keep);
    assert_eq!(count(&h.ops(), "select count(*) from memories"), 2);
    assert_eq!(
        count(
            &h.ops(),
            &format!("select count(*) from memories where id in ({other},{keep})")
        ),
        2
    );
}
#[test]
fn TestDeletePillRefusesUnknownSlugWithKnownSlugs() {
    let h = Home::new();
    h.pill("build", "Build", "demo", JUNE);
    h.pill("global-rule", "Global", "", JUNE);
    has(
        &h.bad(&["pill", "delete", "nope"]),
        &["no pill with slug \"nope\"", "build", "global-rule"],
    );
    assert_eq!(count(&h.ops(), "select count(*) from memories"), 2);
}
#[test]
fn TestLatestHandoffsSkipsSupersededRows() {
    let h = Home::new();
    let first = h.close("first close", "demo", APRIL, 0);
    h.close("replacement close", "demo", JUNE, first);
    let r = h.latest();
    assert_eq!(r["handoffs"].as_array().unwrap().len(), 1);
    assert_eq!(r["handoffs"][0]["content"], "replacement close");
}
#[test]
fn TestLatestHandoffsKeepsANewHandoffThatDoesNotSupersede() {
    let h = Home::new();
    h.close("session close", "demo", APRIL, 0);
    h.close("worker receipt", "demo", JUNE, 0);
    let r = h.latest();
    assert_eq!(r["handoffs"].as_array().unwrap().len(), 2);
    assert_eq!(r["handoffs"][0]["content"], "worker receipt");
}
#[test]
fn TestLatestHandoffsDoesNotReturnOtherProjects() {
    let h = Home::new();
    h.close("global close", "", JUNE, 0);
    h.close("other project close", "other", APRIL, 0);
    let r = h.ok(&["handoff", "latest", "--project", "demo"]);
    has(&r, &["no handoff for project demo", "other"]);
    assert!(!r.contains("close"));
}
#[test]
fn TestLatestHandoffsPrefersProjectRowsOverGlobals() {
    let h = Home::new();
    h.close("global close", "", JUNE, 0);
    h.close("demo close", "demo", APRIL, 0);
    let r = h.latest();
    assert_eq!(r["handoffs"].as_array().unwrap().len(), 1);
    assert_eq!(r["handoffs"][0]["content"], "demo close");
}
#[test]
fn TestLatestHandoffsDoesNotFallBackAfterProjectRowsAreSuperseded() {
    let h = Home::new();
    h.close("global close", "", JUNE, 0);
    let old = h.close("obsolete demo close", "demo", APRIL, 0);
    h.ops().execute("INSERT INTO memories(layer,content,project,origin,supersedes) VALUES('handoff-retirement','retired','demo','agent',?)",[old]).unwrap();
    let s = h.ok(&["handoff", "latest", "--project", "demo"]);
    has(&s, &["no handoff for project demo"]);
    assert!(!s.contains("close"));
}
#[test]
fn TestSessionContextRequiresRocaOps() {
    let h = Home::new();
    h.config("[features]\nroca_ops=false\n");
    for a in [
        &["pill"][..],
        &["pill", "delete", "demo"],
        &["handoff", "latest"],
    ] {
        has(&h.bad(a), &["features.roca_ops"])
    }
}
#[test]
fn TestListPillsIgnoresInactiveRows() {
    let h = Home::new();
    h.pill("retired", "old", "demo", JUNE);
    h.ops()
        .execute("UPDATE memories SET status='resolved'", [])
        .unwrap();
    assert!(h.pills().is_empty());
}
