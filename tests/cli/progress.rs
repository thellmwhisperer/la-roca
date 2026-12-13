#![allow(non_snake_case)]
use super::*;
#[test]
fn TestIngestRowsCarryCountersAndCollapseAway() {
    let mut rows = Rows::new(Vec::new(), true);
    rows.update(
        "claude-code",
        &Stats {
            processed: 1501,
            seen: 1501,
            discarded: 3,
            ms: 91234,
            ..Default::default()
        },
    );
    rows.draw();
    rows.finish();
    let out = std::str::from_utf8(&rows.output).unwrap();
    for text in ["✓ claude-code", "1,501/1,501 files", "3 discarded", "91 s"] {
        assert!(out.contains(text), "{out}");
    }
    assert!(out.ends_with(CLEAR));
}
#[test]
fn TestIngestRowsAreInertOffATerminal() {
    let mut rows = Rows::new(Vec::new(), false);
    rows.update(
        "claude",
        &Stats {
            processed: 1,
            seen: 1,
            ..Default::default()
        },
    );
    rows.finish();
    assert!(rows.output.is_empty());
}
#[test]
fn TestIngestRowsFinishIsSafeToCallTwice() {
    let mut rows = Rows::new(Vec::new(), true);
    rows.update(
        "claude-code",
        &Stats {
            processed: 1,
            seen: 1,
            ..Default::default()
        },
    );
    rows.finish();
    let first = rows.output.clone();
    assert!(!first.is_empty());
    rows.finish();
    assert_eq!(rows.output, first);
}
#[test]
fn TestIngestExitsNonZeroWhenAWriteFails() {
    assert!(crate::ingest::status(&serde_json::json!({"write_failed":1,"errors":1})).is_err());
}
#[test]
fn TestIngestKeepsSuccessWhenOnlyAReadFailed() {
    assert!(crate::ingest::status(&serde_json::json!({"errors":1})).is_ok());
}
