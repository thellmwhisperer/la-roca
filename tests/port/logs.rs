#![allow(non_snake_case)]
use super::*;
use crate::port_lab::Lab;
use std::fs;
fn log(d: &Lab, stream: &str) -> std::path::PathBuf {
    d.join(format!("{stream}-{}.jsonl", Utc::now().date_naive()))
}
fn setup() -> Lab {
    let d = Lab::new();
    prepare_in(&d).unwrap();
    d
}
#[test]
fn TestErrorTypeAnswersDeclaredCategoriesNeverGoTypeNames() {
    for (message, category) in [
        ("permission denied", "permission_denied"),
        ("no such file or directory", "not_found"),
        (
            "the validated SQL exceeded the time limit",
            "sql_execution_timeout",
        ),
        ("timed out", "timeout"),
        ("unknown error", "unclassified_error"),
    ] {
        assert_eq!(kind(message), category)
    }
}

#[test]
fn TestCorrelateKeepsTheDeclaredCategoryAndTheUserFacingMessage() {
    let d = Lab::new();
    let paths = Paths::resolve(d.join("data.db").to_str()).unwrap();
    let cli = Invocation::default();
    let key = id();
    record(&paths, &cli, Utc::now(), Some(("permission denied", &key))).unwrap();
    let msg: Value = serde_json::from_slice(
        &fs::read(d.join(format!("logs/executions-{}.jsonl", Utc::now().date_naive()))).unwrap(),
    )
    .unwrap();
    assert_eq!(msg["error_type"], "permission_denied");
    assert_eq!(msg["error"], "permission denied");
    assert_eq!(msg["correlation_id"], key);
}

#[test]
fn TestAppendWritesOneCredentialFreeDatedLine() {
    let d = setup();
    append_in(
        &d,
        "executions",
        json!({"token":"hidden","query":"visible"}),
    )
    .unwrap();
    let data = fs::read_to_string(log(&d, "executions")).unwrap();
    assert_eq!(data.lines().count(), 1);
    assert!(data.contains("visible") && !data.contains("hidden"));
}

#[test]
fn TestAppendExistingDoesNotRecreateRemovedDirectories() {
    let d = Lab::new();
    let logs = d.join("removed");
    assert!(append_in(&logs, "executions", Value::Null).is_err());
    assert!(!logs.exists());
}

#[test]
fn TestRedactCoversTheDocumentedCredentialShapes() {
    for key in ["ghp_", "github_pat_", "xoxb-", "sk-"] {
        let fixture = format!("{}{}", key, "z".repeat(40));
        let mut data = json!({"question":format!("example {fixture}")});
        clean(&mut data);
        assert!(!data.to_string().contains(&fixture))
    }
}

#[test]
fn TestAppendPrunesFilesOutsideTheRetentionWindow() {
    let d = setup();
    let old = d.put("executions-2001-01-01.jsonl", "");
    let peer = d.put("other-2001-01-01.jsonl", "");
    append_in(&d, "executions", json!(1)).unwrap();
    assert!(!old.exists() && peer.exists());
}

#[test]
fn TestAppendRotatesAndCapsEveryStream() {
    let d = setup();
    for name in ["executions", "runs"] {
        let p = log(&d, name);
        File::create(&p).unwrap().set_len(5 << 20).unwrap();
        append_in(&d, name, json!(1)).unwrap();
        assert_eq!(fs::read_to_string(p).unwrap(), "1\n");
        assert!(append_in(&d, name, json!("a".repeat(5 << 20))).is_err())
    }
}

#[test]
fn TestTheRedactionCoversBoundedCredentialNamesAndKeyShapes() {
    for (key, redact) in [
        ("access_key", true),
        ("private_key", true),
        ("signing-key", true),
        ("session_key", true),
        ("api_key", true),
        ("authorization", true),
        ("keyword", false),
        ("monkey", false),
        ("database_path", false),
    ] {
        let mut v = json!({key:"sample"});
        clean(&mut v);
        assert_eq!(v[key] == "[REDACTED]", redact)
    }
}

#[test]
fn TestTheRedactionRecognizesKeysByTheirShape() {
    for (prefix, n) in [("AKIA", 16), ("ASIA", 16), ("AIza", 35)] {
        let mut doc = json!([format!("{prefix}{}", "B".repeat(n)), prefix]);
        clean(&mut doc);
        assert_eq!(doc, json!(["[REDACTED]", prefix]));
    }
}
