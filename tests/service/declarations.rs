#![allow(non_snake_case)]
use super::*;
use crate::memory::service_tests::Lab;

fn declaration() -> Value {
    json!({
 "schema":1,"name":"synthetic","version":"1.0.0","binary":"roca-proxy0",
 "databases":[{"name":"records","path":"index0.db","alias":"plugin_synthetic_records","attachment":"resident","retention":"Retain each synthetic record."}],
 "semantic":{"databases":[{"database":"records","description":"Synthetic records.","questions":["Which synthetic records exist?"],"tables":[{"name":"records","description":"One synthetic record.","columns":["id","value"]}]}]},
 "verbs":[{"name":"inspect","description":"Inspect synthetic records.","capability":"inspect"}],
 "capabilities":[{"name":"inspect","command":["inspect"]}]})
}
fn rejected(m: &Value, edits: &[(&str, Value, &str)]) {
    for (pointer, replacement, want) in edits {
        let mut invalid = m.clone();
        *invalid.pointer_mut(pointer).unwrap() = replacement.clone();
        let e = validate(&invalid).unwrap_err();
        assert!(e.contains(want), "edit {pointer}: {e}, expected {want}")
    }
}
#[test]
fn TestManifestValidationRejectsMalformedDeclarationsActionably() {
    let m = declaration();
    validate(&m).unwrap();
    let mut unknown = m.clone();
    unknown["mystery"] = json!(true);
    assert!(validate(&unknown).unwrap_err().contains("unknown field"));
    rejected(
        &m,
        &[
            (
                "/databases/0/alias",
                json!("plugin-synthetic-records"),
                "alias",
            ),
            (
                "/semantic/databases/0/database",
                json!("missing"),
                "missing",
            ),
            ("/verbs/0/capability", json!("absent"), "absent"),
            ("/capabilities/0/command", json!([]), "has no command"),
            ("/binary", json!("roca-\0proxy"), "invalid binary"),
            (
                "/semantic/databases/0/tables/0/name",
                json!("bad-name"),
                "plugin.json has an invalid or repeated table",
            ),
        ],
    )
}
#[test]
fn TestVectorManifestValidationKeepsEmbeddabilityExplicitAndActionable() {
    let mut m = declaration();
    m["databases"][0]["path"] = json!("records.db");
    m["semantic"]["databases"][0]["tables"][0]["columns"] =
        json!(["id", "title", "body", "telemetry", "created_at"]);
    m["vector"] = json!({"databases":[{"database":"records","tables":[{"name":"records","id_column":"id","text_columns":["title","body"],"time_columns":["created_at"],"chunking":{"max_chars":4000,"overlap_chars":400}}]}]});
    validate(&m).unwrap();
    let mut collision = m.clone();
    collision["vector"] = Value::Null;
    collision["databases"].as_array_mut().unwrap().push(json!({"name":"existing_sidecar","path":"records.vector.db","alias":"plugin_synthetic_existing_sidecar","attachment":"resident","retention":"keep history"}));
    assert!(validate(&collision).unwrap_err().contains("collides"));
    rejected(
        &m,
        &[
            (
                "/vector/databases",
                json!([]),
                "vector fragment declares no databases",
            ),
            (
                "/vector/databases/0/database",
                json!("missing"),
                "has no database declaration",
            ),
            (
                "/vector/databases/0/tables/0/name",
                json!("missing"),
                "has no semantic table declaration",
            ),
            (
                "/vector/databases/0/tables/0/id_column",
                json!("missing"),
                "missing id column",
            ),
            (
                "/vector/databases/0/tables/0/text_columns",
                json!([]),
                "declares no text columns",
            ),
            (
                "/vector/databases/0/tables/0/text_columns",
                json!(["missing"]),
                "missing, or repeated text column",
            ),
            (
                "/vector/databases/0/tables/0/text_columns",
                json!(["title", "title"]),
                "missing, or repeated text column",
            ),
            (
                "/vector/databases/0/tables/0/chunking",
                json!({}),
                "empty chunking hints",
            ),
            (
                "/vector/databases/0/tables/0/chunking/max_chars",
                json!(0),
                "max_chars must be positive",
            ),
            (
                "/vector/databases/0/tables/0/chunking/overlap_chars",
                json!(-1),
                "overlap_chars must not be negative",
            ),
            (
                "/vector/databases/0/tables/0/chunking/overlap_chars",
                json!(4000),
                "overlap_chars must be smaller",
            ),
        ],
    )
}
const PROGRAM: &str = "roca-synthetic";
#[test]
fn TestCompanionDeclarationIsOptionalAndVersionedOnSchemaOne() {
    let mut doc = declaration();
    doc["binary"] = json!(PROGRAM);
    validate(&doc).unwrap();
    doc["companion"] = json!({"executable":PROGRAM,"args":["watch","--poll"]});
    validate(&doc).unwrap();
    assert_eq!(companion_args(&doc, PROGRAM).unwrap(), ["watch", "--poll"])
}
#[test]
fn TestCompanionDeclarationRejectsUnsafeExecutablesAndEmptyArgs() {
    let mut doc = declaration();
    doc["binary"] = json!(PROGRAM);
    for (bad, want) in [
        (
            json!({"executable":PROGRAM,"mystery":true}),
            "unknown field",
        ),
        (
            json!({"executable":"../roca-synthetic"}),
            "invalid companion executable",
        ),
        (
            json!({"executable":"/bin/sh"}),
            "invalid companion executable",
        ),
        (json!({"executable":""}), "invalid companion executable"),
        (
            json!({"executable":PROGRAM,"args":["watch",""]}),
            "empty companion argument",
        ),
    ] {
        doc["companion"] = bad;
        let error = validate(&doc).unwrap_err();
        assert!(error.contains(want), "{error}")
    }
}
fn legacy(body: &str) -> Result<Value> {
    let p = Lab::empty();
    fs::write(p.home.join("semantic.yaml"),format!("version: 1\n{body}\ndescription: Stored notes.\nquestions: [Which notes exist?]\ntables:\n  - name: notes\n    description: Notes.\n    columns: [id, body]\n")).unwrap();
    legacy_semantics(&p.home)
}
#[test]
fn TestSemanticLayerDeclaresResidentOrOnDemandAttachment() {
    for (key, want) in [
        ("", "on-demand"),
        ("on-demand", "on-demand"),
        ("resident", "resident"),
    ] {
        let raw = if key.is_empty() {
            String::new()
        } else {
            format!("attachment: {key}")
        };
        let v = legacy(&raw).unwrap();
        assert_eq!(v["attachment"], want)
    }
    assert!(
        legacy("attachment: sometimes")
            .unwrap_err()
            .contains("attachment")
    )
}
#[test]
fn TestASemanticLayerMayNotClaimTheProvenanceColumn() {
    let mut doc = declaration();
    doc["semantic"]["databases"][0]["tables"][0]["columns"] = json!(["id", "database"]);
    assert!(validate(&doc).unwrap_err().contains("reserved column"))
}
