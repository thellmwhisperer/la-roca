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
const COUNT_OPS: &str = "SELECT count(*) AS n FROM plugin_roca_ops.memories";
#[cfg(unix)]
#[test]
fn TestExecReadsCommittedRowsThroughALinkedDatabase() {
    let h = Home::ready();
    let real = h.mkdir("elsewhere").join("ops.db");
    fs::rename(h.path(OPS), &real).unwrap();
    std::os::unix::fs::symlink(&real, h.path(OPS)).unwrap();
    // The first row is in the database file and the second only in the log,
    // which SQLite keeps next to the real file while the writer stays open.
    let writer = h.db(OPS);
    let insert = "INSERT INTO memories(layer,content,origin) VALUES('project','linked','agent')";
    writer.execute_batch(insert).unwrap();
    writer
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    writer.execute_batch(insert).unwrap();
    assert!(h.path("elsewhere/ops.db-wal").metadata().unwrap().len() > 0);
    assert_eq!(h.query(COUNT_OPS)["rows"][0]["n"], 2);
    let strict = h.json(&["--read-only", "exec", COUNT_OPS]);
    assert_eq!(strict["rows"][0]["n"], 2);
}
#[test]
fn TestReadersSurviveAWriterClosingItsLog() {
    let h = Home::ready();
    let done = std::sync::atomic::AtomicBool::new(false);
    let (failed, stored) = std::thread::scope(|s| {
        let writer = s.spawn(|| {
            let mut stored = 0;
            while !done.load(Ordering::Relaxed) {
                let args = ["store", "--layer", "project", "--content", "busy writer"];
                let o = h.cmd(&args).args(["--origin", "agent"]).output().unwrap();
                if !o.status.success() {
                    return Err(stderr(&o));
                }
                stored += 1;
            }
            Ok(stored)
        });
        let readers: Vec<_> = (0..4)
            .map(|_| {
                s.spawn(|| {
                    (0..100)
                        .map(|_| h.run(&["exec", COUNT_OPS]))
                        .filter(|o| !o.status.success())
                        .map(|o| stderr(&o))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let failed: Vec<_> = readers.into_iter().map(|r| r.join()).collect();
        done.store(true, Ordering::Relaxed);
        (failed, writer.join().unwrap())
    });
    let failed: Vec<_> = failed.into_iter().flat_map(Result::unwrap).collect();
    assert_eq!(
        failed,
        Vec::<String>::new(),
        "{} of 400 reads",
        failed.len()
    );
    assert!(stored.unwrap() > 0);
}
// Leave the row that `insert` commits in a log without its shared index.
fn left_log(h: &Home, db: &str, insert: &str) -> (PathBuf, PathBuf) {
    h.ok(&["cron", "list"]);
    let [log, index] = ["-wal", "-shm"].map(|s| h.path(&format!("{db}{s}")));
    let writer = h.db(db);
    writer.execute_batch("PRAGMA journal_mode=WAL").unwrap();
    writer.execute_batch(insert).unwrap();
    let (data, frames) = (fs::read(h.path(db)).unwrap(), fs::read(&log).unwrap());
    drop(writer);
    h.file(db, data);
    fs::write(&log, frames).unwrap();
    assert!(log.metadata().unwrap().len() > 0 && !index.exists());
    (log, index)
}
const CRON_ROW: &str = "INSERT INTO legacy_runs VALUES('left in the log','{}')";
const OPS_ROW: &str =
    "INSERT INTO memories(layer,content,origin) VALUES('project','left in the log','agent')";
const COUNT_CRON: &str = "SELECT count(*) AS n FROM plugin_roca_cron.legacy_runs";
#[test]
fn TestOnlyAWritableCommandCreatesTheSharedIndexOfALeftLog() {
    let h = Home::ready();
    // Cron is attached on demand, so no other step of exec opens it first.
    let (_, index) = left_log(&h, CRON, CRON_ROW);
    let start = std::time::Instant::now();
    let error = h.err(&["--read-only", "exec", COUNT_CRON]);
    assert!(start.elapsed() < std::time::Duration::from_secs(1));
    has(&error, &["unable to open database file"]);
    assert!(!index.exists());
    assert_eq!(h.query(COUNT_CRON)["rows"][0]["n"], 1);
    left_log(&h, OPS, OPS_ROW);
    assert_eq!(h.query(COUNT_OPS)["rows"][0]["n"], 1);
}
#[test]
fn TestReadOnlyExecReadsPastAnEmptyLogWithoutItsIndex() {
    let h = Home::ready();
    let (log, index) = left_log(&h, CRON, CRON_ROW);
    fs::write(&log, "").unwrap();
    let answer = h.json(&["--read-only", "exec", COUNT_CRON]);
    assert_eq!(answer["rows"][0]["n"], 0);
    assert_eq!(log.metadata().unwrap().len(), 0);
    assert!(!index.exists());
}
#[cfg(unix)]
#[test]
fn TestADatabaseThatCannotBeOpenedStillFailsWithinASecond() {
    // SQLite does not follow a link in place of the shared index, so with
    // frames in the log no open mode works.
    for (db, row, sql) in [(CRON, CRON_ROW, COUNT_CRON), (OPS, OPS_ROW, COUNT_OPS)] {
        let h = Home::ready();
        left_log(&h, db, row);
        std::os::unix::fs::symlink("nowhere", h.path(&format!("{db}-shm"))).unwrap();
        for args in [&["exec", sql][..], &["--read-only", "exec", sql]] {
            let start = std::time::Instant::now();
            let error = h.err(args);
            let elapsed = start.elapsed();
            has(&error, &["unable to open database file"]);
            assert!(elapsed < std::time::Duration::from_secs(1), "{elapsed:?}");
        }
    }
}
#[test]
fn TestExecReadsALayerStillInTheLogWhileOpsIsOff() {
    let h = Home::ready();
    h.file(CONFIG, CORE_FEATURES);
    let writer = h.db(OPS);
    writer
        .execute_batch(
            "INSERT INTO layers(name,description,schema_file) VALUES('in-the-log','d','s')",
        )
        .unwrap();
    let sql = "SELECT count(*) AS n FROM layers WHERE name='in-the-log'";
    assert_eq!(h.query(sql)["rows"][0]["n"], 1);
}
#[test]
fn TestAReadOnlyReaderLooksAgainWhenTheLogGoesAway() {
    let h = Home::ready();
    let (log, _) = left_log(&h, CRON, CRON_ROW);
    let frames = fs::read(&log).unwrap();
    // While the log is there without its index the open fails; without the
    // log it works. One look per command fails in many of these 40 reads.
    let done = std::sync::atomic::AtomicBool::new(false);
    let failed: Vec<_> = std::thread::scope(|s| {
        s.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                let next = h.file("next-wal", &frames);
                let _ = fs::rename(next, &log).and_then(|_| fs::remove_file(&log));
            }
        });
        let reads: Vec<_> = (0..40)
            .map(|_| h.cmd(&["--read-only", "exec", COUNT_CRON]).output())
            .collect();
        done.store(true, Ordering::Relaxed);
        reads
            .into_iter()
            .map(Result::unwrap)
            .filter(|o| !o.status.success())
            .map(|o| stderr(&o))
            .collect()
    });
    assert_eq!(failed, Vec::<String>::new());
}
