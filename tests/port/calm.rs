#![allow(non_snake_case)]
use super::*;
use crate::port_lab::Lab;
fn recent(d: &Lab, ms: i64) {
    let t = Utc::now() - chrono::TimeDelta::milliseconds(ms);
    d.put(
        "logs/ingest-2026-08-14.jsonl",
        format!("{{\"timestamp\":\"{t:?}\",\"duration_ms\":{ms}}}\n"),
    );
}
#[test]
fn TestCalmPrefersJourneyDatabaseAndFallsBackWhenItsSchemaIsUnknown() {
    for (name, log, busy) in [
        ("status", false, true),
        ("phase", true, true),
        ("phase", false, false),
    ] {
        let d = Lab::new();
        let p = d.join("journeys.db");
        Connection::open(&p).unwrap().execute_batch(&format!("CREATE TABLE journeys(command TEXT,{name} TEXT);INSERT INTO journeys VALUES('roca ingest','running')")).unwrap();
        if log {
            recent(&d, 0)
        }
        assert_eq!(blocker(&d, &[p], Utc::now()).unwrap().is_some(), busy)
    }
}

#[test]
fn TestWaitGivesUpWithABoundedTimeoutThatNamesTheBlocker() {
    let d = Lab::new();
    recent(&d, 0);
    let t = Instant::now();
    assert!(
        until(&d, &[], Duration::from_millis(20))
            .unwrap_err()
            .to_string()
            .contains("core ingest activity")
    );
    assert!(t.elapsed() < Duration::from_secs(1))
}

#[test]
fn TestCalmChecksTheCoreLockWithoutBlockingItsOwnTimeout() {
    let d = Lab::new();
    let f = fs::File::open(d.put("logs/.roca.lock", "")).unwrap();
    f.lock().unwrap();
    let t = Instant::now();
    assert!(
        blocker(&d, &[], Utc::now())
            .unwrap()
            .unwrap()
            .contains("core write lock")
    );
    assert!(t.elapsed() < Duration::from_secs(1))
}

#[test]
fn TestCalmFallsBackToLatestCoreIngestLog() {
    for ms in [0, 90000] {
        let d = Lab::new();
        recent(&d, ms);
        assert!(blocker(&d, &[], Utc::now()).unwrap().is_some());
        assert!(
            blocker(&d, &[], Utc::now() + chrono::TimeDelta::seconds(3))
                .unwrap()
                .is_none()
        )
    }
}
