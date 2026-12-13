#![allow(non_snake_case)]
use super::*;
use crate::memory::service_tests::Lab;

fn audited(p: &Paths, failed: bool, text: &str, meta: Value) -> (Value, String) {
    use std::fs;
    audit::prepare(p).unwrap();
    let mut result =
        Ok(json!({"isError":failed,"content":[{"type":"text","text":text}],"_meta":meta}));
    audit_call(
        p,
        json!({"tool":"roca_query","ok":true,"source":"mcp"}),
        &mut result,
        true,
    )
    .unwrap();
    let files = fs::read_dir(p.data.join("logs"))
        .unwrap()
        .flatten()
        .filter(|f| f.file_name().to_string_lossy().starts_with("executions-"))
        .collect::<Vec<_>>();
    assert_eq!(files.len(), 1);
    let log = serde_json::from_slice(&fs::read(files[0].path()).unwrap()).unwrap();
    (log, string(&result.unwrap()["content"][0]["text"]).into())
}
#[test]
fn TestScrubPath() {
    let p = Lab::empty();
    let path = p.db.to_string_lossy();
    let msg = "something went wrong with the template";
    assert_eq!(scrub_path(msg, ""), msg);
    assert_eq!(scrub_path(msg, &path), msg);
    let message = format!("could not open {path} because it is locked");
    assert_eq!(
        scrub_path(&message, &path),
        "could not open the database because it is locked"
    );
    let (log, _) = audited(
        &p,
        true,
        "read error",
        json!({"error_type":"execution","error":message}),
    );
    assert_eq!(log["error_type"], "execution");
    assert_eq!(
        log["error"],
        "could not open the database because it is locked"
    )
}
#[test]
fn TestAuditCorrelatesADegradedAnswerOnlyWhenItReachesTheAgentAsAnError() {
    for failed in [true, false] {
        let (log, msg) = audited(
            &Lab::empty(),
            failed,
            "synthetic degraded answer",
            json!({"degraded":"invalid_sql","error":"the generated SQL was rejected","error_type":"invalid_sql","row_count":0}),
        );
        assert_eq!(log["correlation_id"].is_string(), failed);
        assert_eq!(msg.contains("correlation_id"), failed);
        assert_eq!(log["error_type"], "invalid_sql");
        assert_eq!(log["ok"], false);
    }
}
#[test]
fn TestAuditPersistsTheFullQueryFailureAndCorrelatesToolErrors() {
    let meta = json!({"question":"find the synthetic lighthouse","sql":"SELECT 1 LIMIT 1000","raw_sql":"\x60\x60\x60sql\nSELECT 1\n\x60\x60\x60","sql_provider":"codex","sql_model":"gpt-synthetic","row_count":0});
    let (log, msg) = audited(
        &Lab::empty(),
        true,
        "synthetic query engine explosion",
        meta.clone(),
    );
    let token = log["correlation_id"].as_str().unwrap();
    assert!(msg.contains(&format!("correlation_id: {token}")));
    for (key, value) in meta.as_object().unwrap() {
        assert_eq!(log[key], *value)
    }
    assert_eq!(log["source"], "mcp");
    assert_eq!(log["tool"], "roca_query");
    assert_eq!(log["ok"], false);
    assert_eq!(log["error_type"], "tool_error");
    assert_eq!(log["error"], "synthetic query engine explosion")
}
