#![allow(non_snake_case)]
use super::*;
use crate::cli_contracts::Fixture;
fn logged(cli: Invocation, outcome: Value, error: Option<&str>, stream: &str) -> (Fixture, Value) {
    let fixture = Fixture::new();
    crate::capture(&outcome);
    record(
        &fixture.0,
        &cli,
        Utc::now(),
        error.map(|e| (e, "qf_synthetic")),
    )
    .unwrap();
    let item = std::fs::read_dir(fixture.0.data.join("logs"))
        .unwrap()
        .flatten()
        .find(|f| {
            f.file_name()
                .to_string_lossy()
                .starts_with(&format!("{stream}-"))
        })
        .unwrap();
    let saved = std::fs::read_to_string(item.path()).unwrap();
    assert_eq!(saved.lines().count(), 1);
    (fixture, serde_json::from_str(&saved).unwrap())
}
#[test]
fn TestExecutionLogCarriesMetadataWithoutResultRowsAndRedactsFlags() {
    let sql = "SELECT content AS text FROM memories LIMIT 1";
    let raw = format!("<think>shape it</think>\n\x60\x60\x60sql\n{sql}\n\x60\x60\x60");
    let mut payload = json!({"question":"synthetic orbit","sql":sql,"model_sql":raw,"path":"model","row_count":1,"rows":[{"text":"private row contents"}],"interpretation":"private row contents","retried_sql":true,"first_model_sql":"SELECT missing FROM memories LIMIT 1","retry_reason":"no such column: missing","sql_provider":"codex","sql_model":"gpt-frontier","interpretation_provider":"ollama","interpretation_model":"qwen-local"});
    for key in [
        "sql_provider_latency_ms",
        "sql_inference_ms",
        "sql_retry_provider_latency_ms",
        "sql_retry_inference_ms",
        "execution_ms",
        "interpretation_ms",
    ] {
        payload[key] = 1.into();
    }
    let mut cmd = Invocation {
        name: "query".into(),
        cleaned_sql: Some(sql.into()),
        ..Default::default()
    };
    cmd.flags
        .insert("api-token".into(), "token-private-value".into());
    let (f, r) = logged(cmd, payload.clone(), None, "executions");
    for key in [
        "question",
        "sql",
        "path",
        "row_count",
        "retried_sql",
        "first_model_sql",
        "retry_reason",
        "sql_retry_inference_ms",
        "sql_retry_provider_latency_ms",
        "sql_provider",
        "sql_model",
        "sql_inference_ms",
        "execution_ms",
        "interpretation_provider",
        "interpretation_model",
        "interpretation_ms",
    ] {
        assert_eq!(r[key], payload[key], "{key}");
    }
    assert_eq!(r["source"], "cli");
    assert_eq!(r["command"], "query");
    assert_eq!(r["ok"], true);
    assert_eq!(r["database_path"], json!(f.0.db));
    assert_eq!(r["args"], json!([]));
    assert_eq!(r["raw_sql"], raw);
    assert_eq!(r["flags"]["api-token"], "[REDACTED]");
    for text in [
        "private row contents",
        "token-private-value",
        "\"rows\"",
        "\"interpretation\"",
    ] {
        assert!(!r.to_string().contains(text));
    }
    for key in ["engine", "model", "interpret_engine", "interpret_model"] {
        assert!(r["result"].get(key).is_none());
    }
}
#[test]
fn TestEverySQLDegradationWritesTheCompleteFailureContract() {
    for (kind, reason, raw) in [
        (
            "invalid_sql",
            "synthetic gate rejection",
            "SELECT missing FROM memories",
        ),
        (
            "sql_execution_error",
            "fts5: syntax error near \"OR\"",
            r#"SELECT rowid FROM memories_fts WHERE memories_fts MATCH '"synthetic" ("one" OR)'"#,
        ),
        (
            "sql_execution_timeout",
            "the validated SQL exceeded the time limit",
            "SELECT sum(value) FROM synthetic_costly_query",
        ),
        ("model_error", "synthetic provider stopped", ""),
        ("model_unavailable", "no synthetic model is available", ""),
    ] {
        let query = json!({"question":"find the synthetic lighthouse","path":"keyword","sql_provider":"fixture","sql_model":"fixture-model","degraded":kind,"provider_error":reason,"model_sql":raw,"execution_ms":0,"sql_provider_latency_ms":0,"sql_inference_ms":0});
        let cmd = Invocation {
            name: "query".into(),
            cleaned_sql: Some(String::new()),
            ..Default::default()
        };
        let (_, row) = logged(cmd, query, Some("command exited with code 1"), "executions");
        assert_eq!(row["error"], reason);
        assert_eq!(row["error_type"], kind);
        assert_eq!(row["model_sql"], raw);
        assert_eq!(row["fallback_reason"], kind);
        assert_eq!(row["correlation_id"], "qf_synthetic");
        for k in [
            "duration_ms",
            "sql_provider_latency_ms",
            "sql_inference_ms",
            "execution_ms",
        ] {
            assert!(row[k].is_number());
        }
    }
}
#[test]
fn TestIngestAndMigrationRunsPersistSummariesAndErrorsOutsideSQLite() {
    let ingest = json!({"records_discarded":1,"discard_details":[{"path":"/synthetic/session.jsonl","parser":"claude_session","record":3,"reason":"invalid JSON"},{"path":"/synthetic/runtime.jsonl","parser":"codex_session","record":4,"reason":"runtime event","by_design":true}]});
    let init = json!({"database":"adopted","verdict":"current","repairs":["add synthetic nullable provenance column"]});
    for (name, stream, payload, failure) in [
        (
            "ingest",
            "ingest",
            ingest,
            Some("synthetic ingest interrupted"),
        ),
        ("init", "migrations", init, None),
    ] {
        let (f, row) = logged(
            Invocation {
                name: name.into(),
                ..Default::default()
            },
            payload.clone(),
            failure,
            stream,
        );
        assert_eq!(row["result"], payload);
        assert_eq!(row["ok"], failure.is_none());
        assert_eq!(row["error"].as_str(), failure);
        assert!(!f.0.db.exists());
        assert!(!f.0.ops.exists());
    }
}
#[test]
fn TestLoggedDurationMSTreatsASubTwoMillisecondHookAsZero() {
    let elapsed = chrono::TimeDelta::milliseconds;
    assert_eq!(logged_duration("hooks run", elapsed(1)), 0);
    assert_eq!(logged_duration("hooks run", elapsed(2)), 2);
    assert_eq!(logged_duration("exec", elapsed(1)), 1);
}
