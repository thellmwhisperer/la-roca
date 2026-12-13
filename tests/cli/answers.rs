#![allow(non_snake_case)]
use super::{
    answer::{render, rows},
    summary,
};
use crate::{search, sql};
use serde_json::{Value, json};
fn query(v: &Value) -> String {
    render(v, false, false)
}
fn assert_has(out: &str, needles: &[&str]) {
    for s in needles {
        assert!(out.contains(s), "missing {s} in {out}");
    }
}
#[test]
fn TestQueryRendersTheRouteLineTOONRowsAndHelp() {
    let out = query(
        &json!({"question":"what do we know about axi","path":"model","sql_provider":"ollama","sql_model":"qwen","sql_inference_ms":4,"execution_ms":2,"match":"found","row_count":1,"columns":["source","id","text"],"rows":[{"source":"memory","id":1,"text":"AXI uses TOON rows, stable fields."}]}),
    );
    assert_has(
        &out,
        &[
            "route model",
            "SQL · provider ollama · model qwen · 4 ms",
            "search · 2 ms",
            "rows[1]{source,id,text}:",
            "memory,1,\"AXI uses TOON rows, stable fields.\"",
            "help[2]:",
        ],
    );
    assert!(!out.trim().starts_with('{'));
}
#[test]
fn TestQueryAndExecDeclareConsultedDatabases() {
    let v = json!({"path":"model","sql":"SELECT 1","databases":["core","plugin:receipts"],"columns":["text","database"],"match":"found","row_count":1,"rows":[{"text":"synthetic","database":"plugin:receipts"}]});
    for out in [query(&v), sql::text(&v, false)] {
        assert!(out.contains("databases: core, plugin:receipts"));
    }
}
fn scanned(statement: &str, budget: usize) -> Value {
    let c = rusqlite::Connection::open_in_memory().unwrap();
    let mut stmt = c.prepare(statement).unwrap();
    let cols = stmt
        .column_names()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut cur = stmt.query([]).unwrap();
    let row = sql::row_value(cur.next().unwrap().unwrap(), &cols, budget, None).unwrap();
    json!({"sql":statement,"columns":cols,"row_count":1,"rows":[row]})
}
#[test]
fn TestExecRowsHonorTheResultTextBudget() {
    let long = "0123456789".repeat(90);
    let s = format!("SELECT '{long}' AS content");
    let output = |budget| sql::text(&scanned(&s, budget), false);
    assert!(output(900).contains(&long));
    let short = output(100);
    let data = short.lines().nth(1).unwrap();
    assert_eq!(data.chars().count(), 100);
    assert!(data.ends_with('…'));
}
#[test]
fn TestRowBudgetPreservesNumericAndBooleanScalars() {
    for (v, want) in [
        (json!(1908i64), "1908"),
        (json!(1908u64), "1908"),
        (json!(1908.5), "1908.5"),
        (json!(true), "true"),
        (json!(false), "false"),
        (json!("1908"), "19…"),
    ] {
        assert_eq!(
            rows(&json!({"columns":["value"],"rows":[{"value":v}]}), 3),
            want
        );
    }
    assert_eq!(
        rows(&scanned("SELECT CAST('1908' AS BLOB) AS value", 3), 3),
        "19…"
    );
}
#[test]
fn TestRowBudgetPreservesMemoryIdentifiers() {
    let id = 1152921504606853875i64;
    let id_out = "\"1152921504606853875\"";
    let scalar = json!({"columns":["id"],"rows":[{"id":id}]});
    assert_eq!(rows(&scalar, 5), id_out);
    let text = rows(
        &json!({"columns":["id","content"],"rows":[{"id":id,"content":"abcdefghij"}]}),
        5,
    );
    assert_has(&text, &[id_out, "abcd…"]);
}
#[test]
fn TestScannedIdentifiersPreserveAliasesAndNullsUnderBudget() {
    for (s, expected) in [
        (
            "SELECT 1152921504606853875 AS ref",
            "\"1152921504606853875\"",
        ),
        (
            "SELECT 1152921504606853875 AS ref, 'abcdefghij' AS content",
            "rows[1]{ref,content}:\n  \"1152921504606853875\",abcd…",
        ),
        (
            "SELECT 1152921504606853875 AS id, NULL AS supersedes",
            "rows[1]{id,supersedes}:\n  \"1152921504606853875\",null",
        ),
        ("SELECT NULL AS supersedes", "rows[1]{supersedes}:\n  null"),
    ] {
        let value = scanned(s, 5);
        assert_eq!(rows(&value, 5), expected);
        assert!(sql::text(&value, false).contains(expected));
        let encoded = value["rows"].to_string();
        if s.contains("115292") {
            assert!(encoded.contains("1152921504606853875"));
            assert!(!encoded.contains("\"1152921504606853875\""));
        }
        if s.contains("supersedes") {
            assert!(value["rows"][0]["supersedes"].is_null());
        }
    }
}
#[test]
fn TestRowOutputKeepsLegacyBudgetAndExecDefaultsTo500() {
    for prefix in ["", "1 AS id, "] {
        let s = format!("SELECT {prefix}'{}' AS content", "界".repeat(600));
        let v = scanned(&s, 0);
        for (out, n) in [(rows(&v, 160), 160), (sql::text(&v, false), 500)] {
            let body = out.split_once('\n').map_or(out.as_str(), |(_, rest)| rest);
            assert!(body.contains(&("界".repeat(n - 1) + "…")));
            assert!(!body.contains(&"界".repeat(n)));
        }
    }
}
#[test]
fn TestQueryExploreAndSearchRowsHonorTheResultTextBudget() {
    let long = "abcdefghij".repeat(90);
    let v = json!({"question":"wide row","path":"model","match":"found","columns":["text"],"rows":[{"text":long}],"row_count":1,"max_chars":900});
    let q = json!({"question":"wide row","engines":["fts"],"terms":["wide"],"hits":[{"rank":1,"source":"memory:1","legs":["fts"],"snippet":long}],"max_chars":900});
    for out in [query(&v), render(&v, true, false), search::text(&q, false)] {
        assert!(out.contains(&long));
    }
}
#[test]
fn TestQueryDeclaresEveryModelSQLRepair() {
    let out = query(
        &json!({"path":"model","sql_provider":"codex","sql_model":"test","sql":"SELECT id FROM memories LIMIT 5","repaired":["code_fence","union_order_by"],"retried_sql":true,"retry_type":"gate_rejection","sql_retry_inference_ms":6}),
    );
    assert_has(
        &out,
        &[
            "repaired: code_fence, union_order_by",
            "SQL retry after gate rejection · 6 ms",
        ],
    );
}
#[test]
fn TestQueryWithProseOmitsEveryEvidenceRow() {
    let out = query(
        &json!({"question":"recent memories","path":"model","sql_provider":"ollama","sql_model":"qwen","match":"found","row_count":6,"columns":["source","id","text"],"rows":[{"source":"memory","id":1,"text":"first\nrow"},{"source":"memory","id":4,"text":"must stay hidden"}],"interpretation":"the recent memories agree"}),
    );
    assert_has(&out, &["route model", "the recent memories agree"]);
    for bad in [
        "evidence:",
        "rows[",
        "first row",
        "must stay hidden",
        "rows total",
    ] {
        assert!(!out.contains(bad));
    }
}
#[test]
fn TestExploreAlwaysPrintsItsDeclaredModeGeneratedSQLAndProse() {
    let out = render(
        &json!({"mode":"explore_deep","path":"model","sql_provider":"codex","sql_model":"gpt","match":"found","sql":"SELECT source, text FROM memories LIMIT 10","row_count":1,"columns":["source","text"],"rows":[{"source":"memory","text":"raw evidence"}],"interpretation":"The rows support one format decision."}),
        true,
        true,
    );
    assert_has(
        &out,
        &[
            "mode: explore_deep",
            "generated SQL:\nSELECT source, text FROM memories LIMIT 10",
            "The rows support one format decision.",
        ],
    );
    assert!(!out.contains("rows[") && !out.contains("raw evidence"));
}
#[test]
fn TestASqlOnlyQueryRendersTheSQLUnderTheRouteLine() {
    let sql = "SELECT COUNT(*) AS n FROM memories";
    let out = query(
        &json!({"question":"count memories","path":"model","sql_provider":"ollama","sql_model":"qwen","sql":sql}),
    );
    assert!(out.find("route ").unwrap() < out.find(sql).unwrap());
    assert!(!out.contains("rows["));
}
#[test]
fn TestQueryRefusalNamesItsRouteWithoutSuggestingASearch() {
    let message = "The question is outside the scope of the La Roca memory database.";
    let out = query(
        &json!({"question":"what is the tallest mountain?","path":"refused","sql_provider":"codex","sql_model":"synthetic-model","message":message}),
    );
    assert_has(&out, &["route refused", "SQL · provider codex", message]);
    assert!(!out.contains("help[") && !out.contains("search ·"));
}
#[test]
fn TestQueryAskReturnsOnlyTheClarifyingQuestion() {
    let message = "Which project should I use? Please name it in the question.";
    assert_eq!(
        query(
            &json!({"path":"ask","clarification_required":true,"missing_slot":"project","message":message})
        ),
        message
    );
}
#[test]
fn TestQueryNamesTheProviderThatReadTheRows() {
    let mut v = json!({"question":"count memories","path":"model","sql_provider":"codex","sql_model":"gpt-5.6-sol","match":"found","row_count":1,"columns":["n"],"rows":[{"n":2}],"interpretation_provider":"ollama","interpretation_model":"qwen3.5:4b","interpretation_ms":9,"interpretation":"there are two memories"});
    assert!(query(&v).contains("answer · provider ollama · model qwen3.5:4b · 9 ms"));
    v["interpretation_provider"] = "codex".into();
    v["interpretation_model"] = "gpt-5.6-sol".into();
    v["interpretation_provider_note"]="the interpretation provider was not available (ollama: not running): the rows were read by codex".into();
    assert_has(
        &query(&v),
        &[
            "the rows were read by codex",
            "answer · provider codex · model gpt-5.6-sol · 9 ms",
        ],
    );
}
#[test]
fn TestQueryEnvelopeUsesHonestPhaseNames() {
    let mut input = json!({"path":"model","sql_provider":"codex","sql_model":"gpt","interpretation_provider":"ollama","interpretation_model":"qwen","retried_sql":true,"first_model_sql":"SELECT missing FROM memories LIMIT 1","retry_reason":"the column missing does not exist","retry_type":"gate_rejection","first_repaired":["code_fence","trailing_semicolon"],"sql_inference_ms":13,"sql_retry_inference_ms":5,"sql_provider_latency_ms":11,"sql_retry_provider_latency_ms":4,"execution_ms":2,"interpretation_ms":8,"repaired":["code_fence","union_order_by"]});
    let expected = input.clone();
    for obsolete in ["engine", "interpret_engine", "llm_fallback"] {
        input[obsolete] = "hidden".into();
    }
    let env = summary(&input);
    for (key, value) in expected.as_object().unwrap() {
        assert_eq!(&env[key], value);
    }
    for obsolete in ["engine", "interpret_engine", "llm_fallback"] {
        assert!(env.get(obsolete).is_none());
    }
}
#[test]
fn TestRenderedRowKeepsTheSubjectWithTheMatch() {
    let line = "Alex Rivera, staff engineer on the synthetic platform team, owns the ingest lane, writes the weekly note, reviews the release checklist, and mentors the on-call rota; later that quarter Morgan Diaz joined the synthetic launch review as the second reader.";
    for (term, want) in [
        ("Morgan Diaz", "Morgan Diaz"),
        ("synthetic platform", "synthetic platform"),
        ("nothing here", ""),
    ] {
        let out = rows(
            &json!({"columns":["id","text"],"rows":[{"id":1,"text":line}],"question":term}),
            160,
        );
        assert_has(
            &out,
            &[
                "Alex Rivera, staff engineer on the synthetic platform team",
                want,
            ],
        );
        assert!(!out.contains("\"…"));
    }
}

// Dispatch the two optional tools to a tiny local transport. The script accepts
// the exact request, emits only synthetic rows and never launches a provider.
#[test]
#[cfg(unix)]
fn optional_tools_honor_transport_and_keep_rows_out_of_metadata() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let fixture = crate::cli_contracts::Fixture::new();
    let p = &fixture.0;
    assert!(!super::available(p));
    let dir = p.plugins.join("roca-playground");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("roca-playground");
    fs::write(&file,r#"#!/bin/sh
set -eu
test "$1" = --transport && test "$2" = --json && test "$4" = --db-path || exit 9
case "$3" in
 playground) test "$6" = --sql-only && test "$7" = --read-only || exit 8;;
 explore) test "$6" = --max-chars && test "$7" = 100 && test "$8" = --deep && test "$9" = --read-only || exit 7;;
 *) exit 6;;
esac
printf '%s\n' '{"query":{},"cleaned_sql":"SELECT 42"}' >&2
printf '%s\n' '{"mode":"explore_deep","path":"model","sql":"SELECT 42","model_sql":"SELECT old","rows":[{"secret":"fixture evidence"}],"row_count":1,"interpretation":"The result was 42."}'
"#).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(super::available(p));
    for (name, args, want) in [
        (
            "roca_sql",
            json!({"query":"count"}),
            "route model\nSELECT 42",
        ),
        (
            "roca_explore",
            json!({"query":"count","max_chars":100,"deep":true}),
            "generated SQL:\nSELECT 42\nThe result was 42.",
        ),
    ] {
        let v = super::call(p, true, name, &args).unwrap();
        assert!(v["content"][0]["text"].as_str().unwrap().contains(want));
        assert!(!v.to_string().contains("fixture evidence"));
        assert_eq!(v["_meta"]["sql"], "SELECT 42");
        assert_eq!(v["_meta"]["raw_sql"], "SELECT old");
    }
}
