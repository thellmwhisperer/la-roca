use super::*;
const COSTLY: &str = "WITH RECURSIVE costly(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM costly WHERE n < 100000000) SELECT sum(n) FROM costly";
const DEADLINE: &str = "the validated SQL exceeded the time limit after";
#[test]
fn TestExecCancelsARunawaySelectAtTheTimeLimit() {
    let h = Home::ready();
    let start = std::time::Instant::now();
    has(&h.err(&["exec", COSTLY, "--timeout-ms", "50"]), &[DEADLINE]);
    assert!(start.elapsed() < std::time::Duration::from_secs(1));
}
#[test]
fn TestDoctorCompletesWhileABoundedExecIsRunning() {
    let h = Home::ready();
    std::thread::scope(|s| {
        let exec = s.spawn(|| h.err(&["exec", COSTLY, "--timeout-ms", "200"]));
        std::thread::sleep(std::time::Duration::from_millis(30));
        let doctor = h.ok(&["doctor"]);
        let msg = exec.join().unwrap();
        lacks(&doctor, &["SQLITE_BUSY"]);
        lacks(&msg, &["SQLITE_BUSY"]);
        has(&msg, &[DEADLINE]);
    });
}
#[test]
fn TestExecRefusesUnqualifiedMemoriesAndKeepsQualifiedReads() {
    let h = Home::ready();
    h.ok(&[
        "store",
        "--layer",
        "discovery",
        "--content",
        "synthetic proceso alpha marker",
        "--origin",
        "agent",
    ]);
    let err = h.err(&[
        "exec",
        "SELECT content FROM memories WHERE content LIKE '%proceso alpha%'",
    ]);
    has(
        &err,
        &[
            "unqualified table \"memories\"",
            "plugin_roca_ops.memories",
            "plugin_roca_corpus.memories",
        ],
    );
    let audit = h.logs("executions");
    assert_eq!(audit.last().unwrap()["error_type"], "invalid_sql");
    has(
        &h.ok(&[
            "exec",
            "SELECT content FROM plugin_roca_ops.memories WHERE content LIKE '%proceso alpha%'",
            "--timeout-ms",
            "5000",
        ]),
        &["synthetic proceso alpha marker"],
    );
    h.ok(&["exec", "SELECT 1 AS n"]);
}
#[test]
fn TestUnexpectedCLIErrorIsDurableAndUserVisibleByCorrelationID() {
    let h = Home::ready();
    let error = h.err(&["exec", "SELECT * FROM synthetic_missing_table"]);
    let rows = h.logs("executions");
    let row = rows.iter().find(|r| r["command"] == "exec").unwrap();
    assert_eq!(row["source"], "cli");
    assert_eq!(row["ok"], false);
    assert!(!row["error_type"].as_str().unwrap().is_empty());
    let id = row["correlation_id"].as_str().unwrap();
    assert!(id.starts_with("qf_"));
    has(&error, &["correlation_id", id]);
    has(&row.to_string(), &["synthetic_missing_table"]);
}
#[test]
fn TestDefaultTextInitRecordsItsSchemaAdoptionSummary() {
    let h = Home::new();
    has(&h.init(), &["database outcome: created"]);
    let records = h.logs("migrations");
    let record = records.last().unwrap();
    assert_eq!(record["ok"], true);
    let v = &record["result"];
    assert!(!v["verdict"].as_str().unwrap().is_empty());
    assert_eq!(v["database"], "created");
    assert!(v["schema_structures"].as_u64().unwrap() > 0);
}
#[test]
fn TestAnUnwritableLogDoesNotFailTheCommand() {
    let h = Home::ready();
    fs::remove_dir_all(h.path(".roca/logs")).unwrap();
    h.file(".roca/logs", "not a directory");
    let o = h.run(&["query", "how many memories are there"]);
    let answer = success(&o);
    assert!(!answer.trim().is_empty());
    lacks(&answer, &["warning:"]);
    assert_eq!(stderr(&o).matches("warning:").count(), 1);
    has(&stderr(&o), &["log"]);
}
fn old(h: &Home, id: i64, project: &str, at: &str) {
    h.db(OPS).execute("INSERT INTO memories(id,layer,content,origin,project,created_at) VALUES(?1,'handoff',?2,'agent',?3,?4)",rusqlite::params![id,format!("branch/scope: fixture\ndone: handoff {id}\nstate: current\nnext: continue"),project,at]).unwrap();
}
fn store(h: &Home, layer: &str, project: &str, body: &str, parent: Option<&str>) -> i64 {
    let mut args = vec![
        "store",
        "--layer",
        layer,
        "--project",
        project,
        "--content",
        body,
        "--agent",
        "claude",
        "--model",
        "sonnet",
    ];
    if let Some(id) = parent {
        args.extend(["--supersedes", id]);
    }
    h.json(&args)["id"].as_i64().unwrap()
}
fn ids(h: &Home, p: &str) -> Vec<i64> {
    h.json(&["handoff", "latest", "--project", p])["handoffs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_i64().unwrap())
        .collect()
}
#[test]
fn TestStoreHandoffAutoSupersedesPreviousCurrentForTheProject() {
    let h = Home::ready();
    let p = "la-roca-e2e-handoff-auto";
    h.memory(
        "pill",
        "",
        "2026-09-21 12:00:00",
        "uso-de-la-roca: vectors first, then qualified exec",
        json!({"pill_slug":"uso-de-la-roca"}),
        None,
    );
    old(&h, 7205, p, "2026-09-21 12:17:00");
    let a = store(
        &h,
        "handoff",
        p,
        "branch/scope: fixture\ndone: handoff A\nstate: current\nnext: continue with the vector-first method",
        None,
    );
    let b = store(&h, "handoff", p, "handoff auto B", None);
    assert!(a > 0 && b > 0 && a != b);
    assert_eq!(ids(&h, p), [b]);
    assert_eq!(h.query("SELECT count(*) AS n FROM plugin_roca_ops.memories WHERE project='la-roca-e2e-handoff-auto' AND layer='handoff' AND id NOT IN (SELECT supersedes FROM plugin_roca_ops.memories WHERE supersedes IS NOT NULL)")["rows"][0]["n"],1);
}
#[test]
fn TestOnlyAHandoffOfTheSameProjectRetiresTheCurrentHandoff() {
    let h = Home::ready();
    let p = "la-roca-e2e-handoff-retire";
    old(&h, 7300, p, "2026-09-21 12:00:00");
    store(
        &h,
        "discovery",
        p,
        "a discovery that names the handoff",
        Some("7300"),
    );
    assert_eq!(ids(&h, p), [7300]);
    store(
        &h,
        "handoff",
        "la-roca-e2e-other-project",
        "branch/scope: other\ndone: other\nstate: other\nnext: other",
        Some("7300"),
    );
    assert_eq!(ids(&h, p), [7300]);
    old(&h, 7299, p, "2026-09-21 11:00:00");
    store(
        &h,
        "discovery",
        p,
        "a discovery that names the parallel handoff",
        Some("7299"),
    );
    let next = store(
        &h,
        "handoff",
        p,
        "branch/scope: fixture\ndone: next\nstate: current\nnext: continue",
        None,
    );
    assert_eq!(ids(&h, p), [next]);
}
#[test]
fn TestHealthRemedyRoundTripClearsASeededLabHome() {
    let h = Home::ready();
    h.file(CONFIG, CORE_FEATURES);
    h.ok(&[
        "store",
        "--layer",
        "discovery",
        "--content",
        "keeper memory that must survive",
        "--origin",
        "agent",
    ]);
    h.sql(CORE,r#"PRAGMA foreign_keys=OFF;
 INSERT INTO memories(layer,content,origin,supersedes) VALUES('discovery','orphan fixture','agent',99999);
 INSERT INTO memories(layer,content,origin,metadata) VALUES('discovery','test metadata fixture','agent','{"_test":true}');
 INSERT INTO memories(layer,content,origin,source_agent) VALUES('discovery','test agent fixture','agent','test-agent');
 INSERT INTO memories(layer,content,origin) VALUES('handover','alias layer fixture','agent'),('knowledge','unknown layer fixture','agent'),('experiments','second unknown layer fixture','agent');"#);
    let human = h.ok(&["health"]);
    assert!(human.starts_with("health: fail"));
    let health = h.json(&["health"]);
    assert_eq!(health["status"], "fail");
    let mut repaired = 0;
    for check in health["checks"]
        .as_object()
        .unwrap()
        .values()
        .filter(|x| x["status"] == "fail")
    {
        let remedy = check["remedy"].as_str().unwrap();
        assert!(human.contains(remedy));
        let cmd = remedy.strip_prefix("roca doctor repair ").unwrap();
        let (name, db) = cmd.split_once(" --db-path '").unwrap();
        let db = db.strip_suffix('\'').unwrap();
        assert_eq!(Path::new(db), h.path(CORE));
        has(
            &h.ok(&["doctor", "repair", name, "--db-path", db]),
            &["repaired "],
        );
        repaired += 1;
    }
    assert!(repaired > 0);
    assert_eq!(h.json(&["health"])["status"], "pass");
    assert_eq!(
        h.count(
            CORE,
            "SELECT count(*) FROM memories WHERE content='keeper memory that must survive'"
        ),
        1
    );
    assert_eq!(h.count(CORE,"SELECT count(*) FROM memories WHERE layer='handover' OR content IN ('test metadata fixture','test agent fixture') OR supersedes NOT IN (SELECT id FROM memories)"),0);
    assert_eq!(h.count(CORE,"SELECT count(*) FROM memories WHERE content IN ('unknown layer fixture','second unknown layer fixture')"),2);
}
