use crate::{health, sql, toon};
use serde_json::json;
#[test]
fn TestExecRendersTheSQLRowsCountAndHelp() {
    let sql = "SELECT layer, COUNT(*) AS n FROM memories GROUP BY layer";
    let text = sql::text(
        &json!({"sql":sql,"columns":["layer","n"],"rows":[{"layer":"discovery","n":12},{"layer":"project","n":107}],"latency_ms":7}),
        false,
    );
    for want in [sql, "rows[2]{layer,n}:", "2 rows · 7 ms", "help[2]:"] {
        assert!(text.contains(want), "{text}");
    }
}
#[test]
fn TestExecOmitsHelpForABareScalar() {
    let out = sql::text(
        &json!({"sql":"SELECT COUNT(*) AS n FROM memories","columns":["n"],"rows":[{"n":1908}],"latency_ms":2}),
        false,
    );
    assert!(out.contains("\n1908\n"));
    assert!(!out.contains("help["));
}
#[test]
fn TestHealthRendersTheStatusLineAndCheckTable() {
    let text = health::text(
        &json!({"status":"ok","checks":{"orphan_supersedes":{"status":"ok","count":0,"summary":"No dangling pointers."},"ghost_sessions":{"status":"warn","count":3,"summary":"Sessions left open."}}}),
    );
    assert!(text.starts_with("health: ok"));
    for s in [
        "rows[2]{status,check,count,summary}:",
        "orphan_supersedes",
        "ghost_sessions",
        "No dangling pointers.",
    ] {
        assert!(text.contains(s));
    }
    assert!(!text.contains("remedy:"));
}
#[test]
fn TestHealthPrintsARemedyOnEachFailingCheck() {
    let out = health::text(
        &json!({"status":"fail","checks":{"orphan_supersedes":{"status":"fail","count":2,"summary":"Dangling pointers.","remedy":"roca doctor repair orphan_supersedes"},"ghost_sessions":{"status":"warn","count":1,"summary":"Sessions left open."}}}),
    );
    assert!(
        out.contains("orphan_supersedes: fail\n      remedy: roca doctor repair orphan_supersedes")
    );
    assert!(!out.contains("ghost_sessions: warn"));
    assert_eq!(out.matches("remedy:").count(), 1);
}
#[test]
fn TestExecCountsRowsTheWayEveryOtherRendererDoes() {
    for (n, expected) in [(1, "1 row "), (12500, "12,500 rows")] {
        let out = sql::text(
            &json!({"sql":"SELECT id, layer FROM memories","columns":["id","layer"],"rows":[{"id":1,"layer":"pattern"}],"row_count":n}),
            false,
        );
        assert!(out.contains(expected));
        assert!(!out.contains("1 rows"));
    }
}
#[test]
fn TestDuration() {
    for (n, s) in [
        (0, "0 ms"),
        (340, "340 ms"),
        (1200, "1.2 s"),
        (25635, "26 s"),
    ] {
        assert_eq!(toon::duration(n), s);
    }
}
#[test]
fn TestNumberSeparatesThousandsForPeople() {
    for (n, s) in [
        (0, "0"),
        (999, "999"),
        (1000, "1,000"),
        (178579, "178,579"),
        (-1234567, "-1,234,567"),
    ] {
        assert_eq!(toon::number(n), s);
    }
}
#[test]
fn TestQuantityUsesTheHumanNumberAndNoun() {
    for (n, s) in [
        (1, "1 session"),
        (0, "0 sessions"),
        (1501, "1,501 sessions"),
    ] {
        assert_eq!(toon::quantity(n, "session", None), s);
    }
    assert_eq!(toon::quantity(0, "memory", Some("memories")), "0 memories");
}
