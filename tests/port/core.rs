#![allow(non_snake_case)]
use super::*;
use serde_json::json;
fn start(script: &str, timeout: Duration) -> Core {
    let mut c = Command::new("/bin/sh");
    c.arg("-c").arg(script).arg("host");
    Core::start(c, "sample", timeout).unwrap()
}
const STUCK: &str = "read q; sleep 30 & wait";
fn stuck(req: Value) {
    let now = Instant::now();
    let mut c = start(STUCK, Duration::from_millis(100));
    let pid = c.child.as_ref().unwrap().id();
    assert!(c.query(req).unwrap_err().contains("time limit"));
    drop(c);
    assert!(now.elapsed() < Duration::from_secs(3));
    // SAFETY: signal zero only checks the existence of our reaped child.
    assert_eq!(unsafe { libc::kill(pid as i32, 0) }, -1);
}
#[test]
fn TestRunCommandCancellationKillsAndReapsItsProcessGroup() {
    stuck(json!({"cursor":"1"}))
}

#[test]
fn TestQueryIngestDoesNotWaitForeverWhenTheChildNeverReturns() {
    stuck(json!({"sql":"SELECT 1"}))
}

#[test]
fn TestHistoryProgressPlacesADeadlineWhenTheCallerDidNot() {
    let c = start("cat >/dev/null", PAGE);
    assert_eq!(
        c.deadline(&json!({"timeout_ms":0})),
        Duration::from_secs(30)
    );
    assert_eq!(c.deadline(&json!({"cursor":"1"})), Duration::from_secs(120));
    c.finish().unwrap()
}

#[test]
fn TestHistoryProgressReturnsWhenTheCountIsCancelled() {
    stuck(json!({"sql":"SELECT count(*) FROM sessions","timeout_ms":0}))
}

#[test]
fn TestCoreCLIEnforcesReadOnlySubprocesses() {
    let mut c = start(
        r#"test "$ROCA_READ_ONLY" = 1 && test "$*" = "--json --db-path sample _vector-reader" || exit 3; read q; echo '{"result":{"rows":[42]}}'"#,
        Duration::from_secs(3),
    );
    assert_eq!(c.rows(json!({"sql":"SELECT 42"})).unwrap(), [json!(42)]);
    c.finish().unwrap()
}

#[test]
fn TestResolveDatabaseScopeRefreshesRepeatedAnswers() {
    let mut c = start(
        r#"for n in 1 2; do read q; echo "{\"result\":{\"revision\":$n}}"; done"#,
        Duration::from_secs(3),
    );
    for n in 1..=2 {
        assert_eq!(
            c.query(json!({"scope":true,"databases":"ops"})).unwrap()["revision"],
            n
        )
    }
    c.finish().unwrap()
}
