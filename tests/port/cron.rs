#![allow(non_snake_case)]
use super::*;
use crate::{port_home::paths, port_lab::Lab};
const DELTA: &str = include_str!("../../src/db/schema/rides.toml");
pub(super) fn register(p: &Paths, name: &str, rides: &str) {
    let dir = p.plugins.join(name);
    fs::create_dir_all(&dir).unwrap();
    let meta = json!({"schema":1,"name":name,"version":"v1"}).to_string();
    let mut sums = String::new();
    for (file, raw) in [("plugin.json", meta.as_str()), ("rides.toml", rides)] {
        use sha2::Digest;
        fs::write(dir.join(file), raw).unwrap();
        sums += &format!("{:x}  {file}\n", sha2::Sha256::digest(raw));
    }
    fs::write(dir.join("checksums.txt"), sums).unwrap();
    let (_, files, checksum) = crate::packages::read_sums(&dir).unwrap();
    fs::write(dir.join(".roca-plugin.json"),json!({"schema":1,"name":name,"version":"v1","kind":"executable","risk":"executable","files":files,"checksum":checksum}).to_string()).unwrap();
}
fn world() -> (Lab, Paths, Connection) {
    let d = Lab::new();
    let p = paths(&d);
    db::ensure_cron(&p).unwrap();
    register(&p, "roca-vector", DELTA);
    let db = db::connect(&p.cron, false).unwrap();
    (d, p, db)
}
fn train(p: &Paths, db: &Connection, dry: bool, free: bool, exit: i32) -> (Value, Vec<String>) {
    let mut calls = vec![];
    let result = Observer {
        db: Some(db),
        lock: &|| Ok(free),
        now: &mut Utc::now,
        command: &mut |cmd| {
            calls.push(cmd.to_owned());
            Ok((exit, "stream".into(), "diagnostic".into()))
        },
    }
    .report(load(p, true).unwrap(), "nightly", dry)
    .unwrap();
    (result, calls)
}
fn total(db: &Connection, condition: &str) -> i64 {
    db.query_row(
        &format!("select count(*) from journeys where {condition}"),
        [],
        |r| r.get(0),
    )
    .unwrap()
}
#[test]
fn TestEnsureInstallsTheCustodialJourneyPluginAndPreservesItsDatabase() {
    let (_d, p, db) = world();
    assert_eq!(read_receipt(&p)["custody"], true);
    train(&p, &db, false, true, 0);
    db::ensure_cron(&p).unwrap();
    assert_eq!(total(&db, "1"), 2);
    assert!(p.cron.parent().unwrap().join("semantic.yaml").is_file());
}

fn read_receipt(p: &Paths) -> Value {
    crate::packages::read_meta(p.cron.parent().unwrap(), ".roca-plugin.json").unwrap()
}
#[test]
fn TestDryRunPreviewsOrderAndGateWithoutExecutingOrRecording() {
    let (_d, p, db) = world();
    let (r, calls) = train(&p, &db, true, true, 0);
    assert!(calls.is_empty());
    assert_eq!(r["rides"][0]["ride"], "ingest");
    assert_eq!(r["rides"][1]["gate_status"], "deferred_after_ingest");
    assert_eq!(total(&db, "1"), 0);
}

#[test]
fn TestRunInvokesInOrderAndACompletedIngestOpensItsGate() {
    let (_d, p, db) = world();
    let (r, calls) = train(&p, &db, false, true, 0);
    assert!(calls[0].ends_with(" ingest") && calls[1].ends_with(" vector ingest --delta"));
    assert_eq!(r["rides"][1]["gate_status"], "after_ingest_ok");
    assert_eq!(
        total(
            &db,
            "stdout='stream' and stderr='diagnostic' and exit_code=0"
        ),
        2
    );
}

#[test]
fn TestFailedIngestIsRecordedAndDefersTheDependentRide() {
    let (_d, p, db) = world();
    let (r, calls) = train(&p, &db, false, true, 3);
    assert_eq!(calls.len(), 1);
    assert_eq!(r["failed"], 1);
    assert_eq!(r["deferred"], 1);
    assert_eq!(total(&db, "exit_code=3 AND ride='ingest'"), 1);
    assert_eq!(total(&db, "exit_code IS NULL AND ride='vector_delta'"), 1);
}

#[test]
fn TestVectorDeltaRideRecordsFailureWhenIngestExitsOne() {
    let (_d, p, db) = world();
    let (r, calls) = train(&p, &db, false, true, 1);
    assert_eq!(calls.len(), 1);
    assert_eq!(r["rides"][1]["executed"], false);
    assert_eq!(total(&db, "gate_status='deferred_after_ingest'"), 1);
    assert_eq!(total(&db, "error='exit status 1'"), 1);
}

#[test]
fn TestBusyCoreLockDefersWithoutInvokingAndRecordsTheDecision() {
    let (_d, p, db) = world();
    let (r, calls) = train(&p, &db, false, false, 0);
    assert!(calls.is_empty());
    assert_eq!(r["deferred"], 2);
    assert_eq!(total(&db, "gate_status='deferred_locked'"), 2);
}

#[test]
fn TestListAggregatesCoreAndInstalledPluginRides() {
    let d = Lab::new();
    let p = paths(&d);
    register(&p, "a", "[ride.refresh]\ncommand='a'");
    let (list, warnings) = load(&p, false).unwrap();
    assert!(warnings.is_empty());
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["plugin"], "core");
    assert_eq!(list[1]["ride"], "refresh");
    assert!(s(&list[0], "command").contains(std::env::current_exe().unwrap().to_str().unwrap()));
}

#[test]
fn TestVectorRideFollowsFeatureAndOnlyItsBundledCollisionIsReplaced() {
    let d = Lab::new();
    let p = paths(&d);
    for name in ["roca-vector", "other"] {
        register(&p, name, DELTA)
    }
    assert_eq!(load(&p, false).unwrap().0.len(), 2);
    assert_eq!(load(&p, true).unwrap().0.len(), 3);
    fs::write(&p.config, "[ride.vector_delta]\ncommand='custom'").unwrap();
    let (rides, w) = load(&p, true).unwrap();
    assert_eq!(w.len(), 1);
    assert!(w[0].contains("roca-vector/vector_delta"));
    assert!(rides.iter().any(|r| r["command"] == "custom"));
    assert!(rides.iter().any(|r| r["plugin"] == "other"));
    assert!(!rides.iter().any(|r| r["plugin"] == "roca-vector"));
}

#[test]
fn TestListRejectsRidesWithoutVerifiedInstallerOwnership() {
    let d = Lab::new();
    let p = paths(&d);
    register(&p, "unowned", DELTA);
    fs::remove_file(p.plugins.join("unowned/.roca-plugin.json")).unwrap();
    let (rides, w) = load(&p, true).unwrap();
    assert_eq!(rides.len(), 1);
    assert!(w[0].contains("verified installation"));
}

#[test]
fn TestAGateWhoseDependencyCannotResolveNeverReachesTheTrain() {
    let d = Lab::new();
    let p = paths(&d);
    register(&p, "alpha", &DELTA.replace("after_ingest", "after_missing"));
    let (rides, w) = load(&p, true).unwrap();
    assert_eq!(rides.len(), 1);
    assert!(w[0].contains("after_missing"));
}

#[test]
fn TestAGateReadsItsOwnPluginsRideBeforeASharedName() {
    let (_d, p, db) = world();
    train(&p, &db, false, true, 0);
    let local = json!({"plugin":"beta","ride":"ingest"});
    let ride = json!({"plugin":"beta","ride":"delta","gate":"after_ingest"});
    assert_eq!(
        gate_status(Some(&db), &[local], &ride).unwrap(),
        "deferred_after_ingest"
    );
    assert_eq!(
        gate_status(Some(&db), &[], &ride).unwrap(),
        "after_ingest_ok"
    );
}

#[test]
fn TestARideTheTrainCannotObserveDoesNotStopTheRidesBehindIt() {
    let (_d, p, db) = world();
    register(&p, "zzz", "[ride.last]\ncommand='last'");
    let mut fail = true;
    let mut calls = vec![];
    let r = Observer {
        db: Some(&db),
        lock: &|| Ok(true),
        now: &mut Utc::now,
        command: &mut |cmd| {
            if std::mem::take(&mut fail) {
                return Err("offline".into());
            }
            calls.push(cmd.to_owned());
            Ok((0, String::new(), String::new()))
        },
    }
    .report(load(&p, true).unwrap(), "nightly", false)
    .unwrap();
    assert_eq!(r["failed"], 1);
    assert_eq!(calls, ["last"]);
    assert_eq!(total(&db, "ride='last'"), 1);
}

#[test]
fn TestRecordedStreamsAreBoundedAndRedacted() {
    let secret = format!("ghp_{}", "s3cr3t".repeat(7));
    let data = format!("{secret} {}", "x".repeat(80000));
    let record = observe(data.as_bytes(), io::sink(), true).unwrap();
    assert!(record.len() < 66000 && record.contains("more bytes were not kept"));
    assert!(!record.contains(&secret));
}

#[test]
fn TestReadOnlyDryRunDoesNotCreateJourneyState() {
    let d = Lab::new();
    let p = paths(&d);
    let c = Invocation::parse(&["cron", "run", "nightly", "--dry-run", "--json"].map(String::from));
    run(&c, &p, true).unwrap();
    assert!(!p.cron.exists() && !p.data.exists());
}

#[test]
fn TestTheRealCoreLockProbeNeitherCreatesNorKeepsTheLock() {
    let d = Lab::new();
    let path = d.join("lock");
    assert!(lock_free(&path).unwrap() && !path.exists());
    let f = fs::File::create(&path).unwrap();
    f.lock().unwrap();
    assert!(!lock_free(&path).unwrap());
    f.unlock().unwrap();
    assert!(lock_free(&path).unwrap());
    f.try_lock().unwrap();
}

#[test]
fn TestOperatorRidesMergeWithPluginManifests() {
    let d = Lab::new();
    let p = paths(&d);
    register(&p, "partner", DELTA);
    d.put(".roca/rides.d/task.toml", "[ride.task]\ncommand='local'");
    d.put(".roca/config.toml", "[ride.other]\ncommand='more'");
    let (r, w) = load(&p, true).unwrap();
    assert!(w.is_empty());
    assert_eq!(r.len(), 4);
    assert_eq!(r.iter().filter(|x| x["plugin"] == "operator").count(), 2);
}

#[test]
fn TestRunRejectsDuplicateOperatorRides() {
    let d = Lab::new();
    let p = paths(&d);
    for file in [".roca/rides.d/duplicate.toml", ".roca/config.toml"] {
        d.put(file, DELTA);
    }
    assert!(
        load(&p, true)
            .unwrap_err()
            .contains("duplicate operator ride")
    );
}
