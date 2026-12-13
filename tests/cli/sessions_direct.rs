#![allow(non_snake_case)]
use super::*;
#[test]
fn TestPillsRendersFullContentWithoutTheTableClip() {
    let body = "full pill body ".to_owned() + &"x".repeat(200);
    let pills = Pills {
        rows: vec![Record {
            id: 7,
            slug: "build".into(),
            project: "demo".into(),
            created_at: "2026-06-01 00:00:00".into(),
            content: body.clone(),
            ..Default::default()
        }],
        unslugged: vec![9],
    };
    let text = pills.text("demo");
    assert!(text.contains(&body));
    assert!(!text.contains("rows["));
    assert!(text.contains("unslugged[1]: 9"));
}
#[test]
fn TestPillsPreservesWhitespace() {
    let pills = Pills {
        rows: vec![Record {
            id: 7,
            content: "  a  b\n\tc\r\n  ".into(),
            ..Default::default()
        }],
        unslugged: vec![],
    };
    assert!(pills.text(" demo  project ").starts_with("project: \" demo  project \"\npills[1]{id,created_at,content}:\n  \"7\",\"\",\"  a  b\\n\\tc\\r\\n  \"\n"));
}
#[test]
fn TestHandoffsRendersFullContentWithoutTheTableClip() {
    let body = "session close ".to_owned() + &"y".repeat(200);
    let text = handoff_text(
        "demo",
        &[Record {
            id: 3,
            project: "demo".into(),
            created_at: "2026-08-01 00:00:00".into(),
            content: body.clone(),
            ..Default::default()
        }],
    );
    assert!(text.contains(&body));
    assert!(!text.contains("rows["));
}
#[test]
fn TestHandoffHeadsBoundsSerializedMetadata() {
    let scope = "界".repeat(2000);
    let rows = [Record {
        id: 3,
        slug: "\"".repeat(3000),
        project: "😀".repeat(2000),
        created_at: "\x01".repeat(2000),
        content: "head ".to_owned() + &"界".repeat(2000),
        ..Default::default()
    }];
    let full = handoff_text(&scope, &rows);
    let text = handoff_heads(&scope, &rows, 3000, true);
    assert!(text.len() < 4000);
    for s in ["handoffs[1]{", "head ", "fallback: global"] {
        assert!(text.contains(s));
    }
    assert_eq!(handoff_text(&scope, &rows), full);
}
#[test]
fn TestParseSinceAcceptsDayDurations() {
    for days in [0, 30] {
        let start = Utc::now() - Duration::days(days);
        let t = parse_since(&format!("{days}d")).unwrap().unwrap();
        assert!(start <= t && t <= Utc::now() - Duration::days(days));
    }
}
