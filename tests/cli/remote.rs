//! PATH consists solely of the disposable bin directory while remote commands
//! run. Even a missing test fixture cannot fall through to a system SSH client.
use super::*;
use std::os::unix::fs::PermissionsExt;
const STUDIO: &[&str] = &["remote", "add", "studio", "--ssh", "dev@example.test"];
const EXEC: &[&str] = &["remote", "exec", "studio", "SELECT 1"];
const VEC: &[&str] = &["remote", "vector", "query", "studio", "remembered decision"];
fn setup() -> Home {
    let h = Home::new();
    h.ok(STUDIO);
    h
}
fn execute(h: &Home, args: &[&str]) -> Output {
    h.cmd(args).env("PATH", h.path("bin")).output().unwrap()
}
fn bridge(h: &Home, script: &str) {
    h.script(
        "bin/ssh",
        &format!("#!/bin/sh\nprintf '%s %s\\n' \"$1\" \"$2\" >> \"$HOME/calls\"\n{script}\n"),
    );
}
fn replies(h: &Home, body: &str) {
    let version = json!({"version":VERSION,"source_sha":"remote-sha"});
    bridge(
        h,
        &format!("case \"$2\" in *\"'version'\"*) echo '{version}'; exit 0;; esac\n{body}"),
    );
}
fn data(h: &Home, body: Value) {
    replies(h, &format!("echo '{body}'"));
}
fn answer(sql: &str, columns: Value, row: Value) -> Value {
    json!({"sql":sql,"columns":columns,"rows":[row],"row_count":1,"latency_ms":2,"version":VERSION,"source_sha":"remote-sha"})
}
fn refused(h: &Home, args: &[&str], code: i32, want: &str) {
    let output = execute(h, args);
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    has(&failure(&output), &[want]);
}
#[test]
fn TestRemoteAddGetOrCreatesARegistryAndListPrintsIt() {
    let h = Home::new();
    has(&h.ok(STUDIO), &["remote studio added", "help["]);
    assert_eq!(
        h.path(".roca/remotes.json")
            .metadata()
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    has(
        &h.ok(&["remote", "list"]),
        &["remotes[1]{name,ssh}:", "studio,dev@example.test", "help["],
    );
    let doc = h.json(&["remote", "list"]);
    assert_eq!(doc["version"], VERSION);
    assert_eq!(doc["source_sha"], env!("ROCA_BUILD_COMMIT"));
    assert_eq!(
        doc["remotes"],
        json!([{"name":"studio","ssh":"dev@example.test"}])
    );
}
#[test]
fn TestRemoteNamesCannotCollideInSQLite() {
    let h = Home::new();
    h.err(&["remote", "add", "LOCAL", "--ssh", "dev@example.test"]);
    h.ok(&["remote", "add", "Studio", "--ssh", "dev@example.test"]);
    has(
        &h.err(&["remote", "add", "studio", "--ssh", "other@example.test"]),
        &["collides case-insensitively"],
    );
    refused(
        &h,
        &["remote", "cross", "SELECT 1", "--on", "Studio,studio"],
        1,
        "case-colliding",
    );
}
#[test]
fn TestRemoteExecBridgesTheStandardEnvelopeAndInjectsTheSSHRunner() {
    let h = setup();
    let sql = "SELECT 7 AS answer";
    data(&h, answer(sql, json!(["answer"]), json!({"answer":7})));
    let mut args = vec!["remote", "exec", "studio", sql];
    has(&success(&execute(&h, &args)), &[sql, "7", "help["]);
    assert_eq!(
        h.read("calls"),
        "dev@example.test 'roca' 'version' '--json'\ndev@example.test 'roca' 'exec' 'SELECT 7 AS answer' '--json'\n"
    );
    args.push("--json");
    let doc = parse(&success(&execute(&h, &args)));
    assert_eq!(doc["row_count"], 1);
    assert_eq!(doc["version"], VERSION);
    assert_eq!(doc["rows"][0]["answer"], 7);
}
#[test]
fn TestRemoteExecLeavesReadOnlyRefusalToTheRemoteGate() {
    let h = setup();
    replies(
        &h,
        "echo 'error: only SELECT statements are allowed' >&2; exit 1",
    );
    refused(
        &h,
        &["remote", "exec", "studio", "DELETE FROM memories"],
        1,
        "only SELECT statements are allowed",
    );
    has(&h.read("calls"), &["'DELETE FROM memories'"]);
}
#[test]
fn TestRemoteExecRejectsMalformedEnvelopesAsSkew() {
    let h = setup();
    let valid = answer("SELECT 1", json!(["n"]), json!({"n":1}));
    let mut missing = valid.clone();
    missing.as_object_mut().unwrap().remove("version");
    let mut mismatched = valid.clone();
    mismatched["row_count"] = json!(2);
    let mut shape = valid;
    shape["rows"][0] = json!({"other":1});
    for reply in [Value::Null, json!({}), missing, mismatched, shape] {
        data(&h, reply);
        refused(&h, EXEC, 12, "incompatible exec envelope");
    }
}
#[test]
fn TestRemoteVectorQueryBridgesResultsAndPropagatesAnAbsentIndexHonestly() {
    let h = setup();
    data(
        &h,
        json!({"query":"remembered decision","k":3,"model":"embed-test","results":[{"rank":1,"score":0.9,"database":"corpus","table":"memories","id":"4","source":"memories","source_id":"memories/4","text":"A remembered decision"}],"elapsed_ms":4}),
    );
    let mut args = VEC.to_vec();
    args.push("3");
    has(
        &success(&execute(&h, &args)),
        &["rows[1]", "A remembered decision", "help["],
    );
    let msg = "vector index is not ready; run \x60roca vector install\x60";
    replies(&h, &format!("echo 'error: {msg}' >&2; exit 1"));
    refused(&h, VEC, 1, msg);
}
#[test]
fn TestRemoteVectorRejectsMalformedEnvelopesAsSkew() {
    let h = setup();
    for v in [
        Value::Null,
        json!({}),
        json!({"query":"remembered decision","k":10,"results":[null],"elapsed_ms":1}),
        json!({"query":"remembered decision","k":10,"results":[{"rank":1,"score":0.5,"source":"memories","source_id":"memories/1"}],"elapsed_ms":1}),
    ] {
        data(&h, v);
        refused(&h, VEC, 12, "incompatible vector envelope");
    }
}
const DOWN: &str = "echo 'ssh: connect to host example.test: Connection refused' >&2; exit 255";
const MISSING: &str = "echo 'sh: roca: command not found' >&2; exit 127";
#[test]
fn TestRemoteTransportFailuresHaveDistinctExitCodesAndMessages() {
    let h = setup();
    bridge(&h, DOWN);
    refused(&h, EXEC, 10, "remote studio is unreachable");
    bridge(&h, MISSING);
    refused(&h, EXEC, 11, "remote studio does not have roca on PATH");
}
#[test]
fn TestRemoteCommandMissingAfterVersionProbeKeepsItsDistinctExitCode() {
    let h = setup();
    replies(&h, MISSING);
    refused(&h, EXEC, 11, "remote studio does not have roca on PATH");
    assert_eq!(h.read("calls").lines().count(), 2);
}
#[test]
fn TestRemoteTransportExitCodesSurviveTheProductionExecutor() {
    let h = setup();
    bridge(&h, DOWN);
    let o = execute(&h, EXEC);
    assert_eq!(o.status.code(), Some(10));
    assert!(o.stdout.is_empty());
    has(
        &stderr(&o),
        &["ssh: connect to host example.test: Connection refused"],
    );
}
#[test]
fn TestRemoteVersionSkewHasItsOwnExitCode() {
    let h = setup();
    bridge(
        &h,
        "echo '{\"version\":\"v-other\",\"source_sha\":\"remote-sha\"}'",
    );
    refused(
        &h,
        EXEC,
        12,
        &format!("remote studio runs roca v-other; local roca is {VERSION}"),
    );
}
fn snapshot(h: &Home) -> std::collections::BTreeMap<PathBuf, (u32, String)> {
    let mut content = std::collections::BTreeMap::new();
    let mut folders = vec![h.0.clone()];
    while let Some(dir) = folders.pop() {
        for file in fs::read_dir(dir).unwrap() {
            let p = file.unwrap().path();
            if p == h.path("calls")
                || ["-shm", "-wal", "-journal"]
                    .iter()
                    .any(|s| p.to_string_lossy().ends_with(s))
            {
                continue;
            }
            let meta = fs::symlink_metadata(&p).unwrap();
            let mut sum = String::new();
            if meta.is_dir() {
                folders.push(p.clone());
            } else if meta.is_file() {
                sum = digest(fs::read(&p).unwrap());
            }
            content.insert(p, (meta.permissions().mode(), sum));
        }
    }
    content
}
#[test]
fn TestRemoteCrossScatterGathersOnlyInMemory() {
    let h = Home::ready();
    h.ok(STUDIO);
    let c = h.db(OPS);
    c.execute_batch("PRAGMA journal_mode=WAL;PRAGMA wal_autocheckpoint=0; INSERT INTO layers(name, description, schema_file) VALUES ('remote-cross-marker','marker','marker'); INSERT INTO memories(id,layer,content,origin) VALUES (909,'project','Local WAL marker','agent');").unwrap();
    let q = "SELECT id, content FROM plugin_roca_ops.memories WHERE id = 909";
    data(
        &h,
        answer(
            q,
            json!(["id", "content"]),
            json!({"id":909,"content":"Remote marker"}),
        ),
    );
    let before = snapshot(&h);
    let out = success(&execute(&h, &["remote", "cross", q, "--on", "studio"]));
    has(
        &out,
        &[
            "rows[2]{origin,id,content",
            "local,909,Local WAL marker",
            "studio,909,Remote marker",
            "help[",
        ],
    );
    assert_eq!(
        h.read("calls"),
        format!(
            "dev@example.test 'roca' 'version' '--json' '--read-only'\ndev@example.test 'roca' 'exec' '{q}' '--json' '--read-only'\n"
        )
    );
    assert_eq!(before, snapshot(&h));
}
#[test]
fn TestRemoteCrossPreservesExactJSONIDs() {
    let h = Home::ready();
    h.ok(STUDIO);
    let id = 1152921504606853875_i64;
    let q = "SELECT 1152921504606853875 AS id";
    data(&h, answer(q, json!(["id"]), json!({"id":id})));
    let out = parse(&success(&execute(
        &h,
        &["remote", "cross", q, "--on", "studio", "--json"],
    )));
    assert_eq!(out["rows"].as_array().unwrap().len(), 2);
    for (index, name) in ["local", "studio"].iter().enumerate() {
        assert_eq!(out["rows"][index]["origin"], *name);
        assert_eq!(out["rows"][index]["id"], id);
    }
}
#[test]
fn TestRemoteCrossStartsAllRemoteLegsBeforeGatheringInInputOrder() {
    let h = Home::ready();
    for name in ["alpha", "beta"] {
        h.ok(&[
            "remote",
            "add",
            name,
            "--ssh",
            &format!("{name}@example.test"),
        ]);
    }
    let q = "SELECT 7 AS answer";
    let response = |i| answer(q, json!(["answer"]), json!({"answer":i}));
    replies(
        &h,
        &format!(
            r#"case "$1" in
 alpha@example.test)
    i=0
    while [ ! -f beta-started ]; do
        i=$((i+1))
        [ "$i" -lt 100 ] || exit 1
        /bin/sleep 0.02
    done
    echo '{}';;
 beta@example.test) : > beta-started; echo '{}';;
 *) exit 1;;
 esac"#,
            response(11),
            response(12)
        ),
    );
    let out = success(&execute(&h, &["remote", "cross", q, "--on", "alpha,beta"]));
    let at = |s: &str| out.find(s).unwrap();
    assert!(at("local,7") < at("alpha,11") && at("alpha,11") < at("beta,12"));
}
