#![allow(non_snake_case)]
use super::*;
use crate::port_lab::Lab;
fn failed() -> Value {
    json!({"command":"query","ok":false,"timestamp":Utc::now().to_rfc3339(),"question":"one","error":"missing"})
}
#[test]
fn TestRecentQueryFailuresReadsTheCommonContractAcrossSurfaces() {
    let d = Lab::new();
    let p = Paths::resolve(d.join("db").to_str()).unwrap();
    let mut mcp = failed();
    mcp["tool"] = "roca_query".into();
    mcp["source"] = "mcp".into();
    let mut stale = failed();
    stale["timestamp"] = "2000-01-01T00:00:00Z".into();
    d.put(
        "logs/executions-2001-01-01-1.jsonl",
        format!("{}\n{mcp}\n{stale}\n", failed()),
    );
    let report = failures(&p);
    assert_eq!(report["count"], 2);
    for src in ["mcp", "cli"] {
        assert!(
            report["recent"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["source"] == src)
        )
    }
}

#[test]
fn TestRecentQueryFailuresIgnoresLeftoverRetiredAuditFiles() {
    let d = Lab::new();
    let p = Paths::resolve(d.join("db").to_str()).unwrap();
    d.put("logs/mcp-audit-2001-01-01.jsonl", failed().to_string());
    assert_eq!(failures(&p)["count"], 0);
}
