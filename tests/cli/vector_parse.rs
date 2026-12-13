#![allow(non_snake_case)]
use super::*;
fn parse(args: &[&str]) -> Option<(bool, Value)> {
    parse_query(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        .map(|v| (v.output, v.request))
}
#[test]
fn TestParseVectorQueryInvocation() {
    let (json, v) = parse(&[
        "--json",
        "query",
        "--expand-templates",
        "--min-score",
        "0.35",
        "--databases",
        "ops",
        "harbor lantern",
        "3",
    ])
    .unwrap();
    assert!(json);
    assert_eq!(
        v,
        json!({"query":"harbor lantern","k":3,"databases":"ops","expand_templates":true,"min_score":0.35})
    );
    assert!(parse(&["status"]).is_none());
}
#[test]
fn TestParseVectorQueryInvocationCompatibility() {
    for args in [
        vec![
            "query",
            "harbor",
            "--json=false",
            "--expand-templates=false",
            "--min-score=0.8",
        ],
        vec![
            "--json",
            "query",
            "harbor",
            "--json=false",
            "--expand-templates=true",
            "--expand-templates=false",
            "--min-score=0.8",
        ],
    ] {
        let (output, v) = parse(&args).unwrap();
        assert!(!output);
        assert_eq!(v["expand_templates"], false);
        assert_eq!(v["min_score"], 0.8);
    }
    let (_, v) = parse(&["query", "--", "--harbor", "3"]).unwrap();
    assert_eq!(v["query"], "--harbor");
    assert_eq!(v["k"], 3);
    for tail in [
        "--unknown",
        "--help",
        "-h",
        "--json=invalid",
        "--expand-templates=invalid",
        "--db-path",
        "--min-score=invalid",
        "--state-dir=custom",
        "--progress-fd=3",
    ] {
        assert!(parse(&["query", "harbor", tail]).is_none(), "{tail}");
    }
    assert!(parse(&["query", "harbor", "3", "extra"]).is_none());
    assert!(parse(&["--", "query", "harbor"]).is_none());
}
