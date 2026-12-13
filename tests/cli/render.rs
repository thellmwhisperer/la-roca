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
fn rendered(keys: &[&str], rows: serde_json::Value) -> String {
    let columns = keys.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    sql::row_output(&columns, rows.as_array().unwrap(), 160)
}
#[test]
fn TestACountPrintsTheNumberAndNothingElse() {
    assert_eq!(rendered(&["total"], json!([{"total":1908}])), "1908");
}
#[test]
fn TestASessionShowsItsProjectAndItsDate() {
    let out = rendered(
        &[
            "session_id",
            "source_agent",
            "project",
            "started_at",
            "ended_at",
            "duration_minutes",
            "title",
            "metadata",
        ],
        json!([{"session_id":"8f21","source_agent":"claude-code","project":"nortada","started_at":"2026-08-04 21:45:10","ended_at":null,"duration_minutes":37,"title":null,"metadata":"{}"}]),
    );
    assert_eq!(
        out,
        "rows[1]{session_id,source_agent,project,started_at,ended_at,duration_minutes,title,metadata}:\n  8f21,claude-code,nortada,\"2026-08-04 21:45:10\",null,37,null,\"{}\""
    );
}
#[test]
fn TestAGroupedResultUsesExactTOON() {
    assert_eq!(
        rendered(
            &["project", "count"],
            json!([{"project":"nortada","count":107},{"project":"(none)","count":12}])
        ),
        "rows[2]{project,count}:\n  nortada,107\n  (none),12"
    );
}
#[test]
fn TestSearchUsesTheExactAXITOONShape() {
    let out = rendered(
        &["source", "id", "text", "created_at"],
        json!([{"source":"memory","id":11,"text":"the team, hates the long dashes","created_at":"2026-08-04 21:45:10"},{"source":"thinking","id":90,"text":"some reasoning","created_at":null}]),
    );
    assert_eq!(
        out,
        "rows[2]{source,id,created_at,text}:\n  memory,11,\"2026-08-04 21:45:10\",\"the team, hates the long dashes\"\n  thinking,90,null,some reasoning"
    );
}
#[test]
fn TestTOONQuotesStructuralColumnNamesAndNumericStrings() {
    assert_eq!(
        rendered(
            &["COUNT(*)", "value"],
            json!([{"COUNT(*)":1,"value":"1e999"},{"COUNT(*)":2,"value":"plain"}])
        ),
        "rows[2]{\"COUNT(*)\",value}:\n  1,\"1e999\"\n  2,plain"
    );
}
#[test]
fn TestTheColumnOrderIsTheQueryOrder() {
    for _ in 0..20 {
        let out = rendered(
            &["id", "layer", "content", "created_at"],
            json!([{"created_at":"2026-08-05","content":"a note","id":3,"layer":"feedback"}]),
        );
        assert_eq!(
            out,
            "rows[1]{id,layer,content,created_at}:\n  3,feedback,a note,2026-08-05"
        );
    }
}
#[test]
fn TestALongTextIsFlattenedAndClipped() {
    let text = format!("first line\nsecond line {}", "filler ".repeat(60));
    let out = rendered(&["content"], json!([{"content":text}]));
    assert!(!out.contains('\n'));
    assert!(out.chars().count() <= 160);
    assert!(out.starts_with("first line second line"));
}
#[test]
fn TestAnAverageIsNotPrintedWithTwentyDecimals() {
    assert_eq!(
        rendered(&["average"], json!([{"average":3.4666666666666663}])),
        "3.46667"
    );
}
#[test]
fn TestWithoutRowsThereAreNoLines() {
    assert_eq!(rendered(&["total"], json!([])), "");
}
#[test]
fn TestAnUndeclaredColumnStillShowsUp() {
    assert_eq!(
        rendered(&["id"], json!([{"id":1,"surprise":"here I am"}])),
        "rows[1]{id,surprise}:\n  1,here I am"
    );
}
#[test]
fn TestRuntimeListingsUseTOONRows() {
    let reports=["codex","claude"].map(|runtime|json!({"runtime":runtime,"state":"configured","detail":format!("{runtime}.json")}));
    assert_eq!(
        toon::rows(
            &[
                "runtime".to_owned(),
                "state".to_owned(),
                "detail".to_owned()
            ],
            &reports
        ),
        "rows[2]{runtime,state,detail}:\n  codex,configured,codex.json\n  claude,configured,claude.json"
    );
}
