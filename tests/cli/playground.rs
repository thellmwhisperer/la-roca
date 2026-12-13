use super::*;

fn install(h: &Home, body: &str) {
    h.script(
        ".roca/plugins/roca-playground/roca-playground",
        &format!(
            r#"#!/bin/sh
audit='{{"stderr":""}}'
if [ "$1" = "--transport" ]; then
 shift
 trap 'printf "%s\n" "$audit" >&2' EXIT
fi
{body}
"#
        ),
    );
}
const ARGS: &str = r#"printf '%s\n' "$@""#;
#[test]
fn TestPlaygroundIsOptionalAndForwardsArguments() {
    let h = Home::ready();
    has(
        &h.err(&["playground", "a question"]),
        &["roca plugin install thellmwhisperer/roca-playground"],
    );
    assert!(h.json(&["doctor"])["providers"].is_null());
    install(&h, ARGS);
    assert_eq!(
        h.ok(&["playground", "a question", "--full"]),
        "playground\na question\n--full\n"
    );
    let selected = h.path(CORE);
    let path = selected.to_str().unwrap();
    assert_eq!(
        h.ok(&[
            "playground",
            "question",
            "--db-path",
            path,
            "--json",
            "--read-only"
        ]),
        format!("playground\nquestion\n--db-path\n{path}\n--json\n--read-only\n")
    );
    install(
        &h,
        r#"printf '%s\n' '{"titular_provider":"fixture","providers":[{"provider":"fixture","ready":true}]}'"#,
    );
    let report = h.json(&["doctor"]);
    assert_eq!(report["titular_provider"], "fixture");
    assert_eq!(report["providers"][0]["ready"], true);
}
#[test]
fn TestPlaygroundProbeReceivesEffectiveReadOnlyPolicy() {
    let h = Home::ready();
    install(
        &h,
        r#"for arg in "$@"; do
  if [ "$arg" = "--read-only" ]; then
   printf '%s\n' '{"titular_provider":"read-only-fixture"}'
   exit 0
  fi
done
exit 9"#,
    );
    for ro in [true, false] {
        let mut cmd = h.cmd(&["doctor", "--json"]);
        if ro {
            cmd.arg("--read-only");
        } else {
            cmd.env("ROCA_READ_ONLY", "1");
        }
        assert_eq!(
            parse(&success(&cmd.output().unwrap()))["titular_provider"],
            "read-only-fixture"
        );
    }
}
#[test]
fn TestOpenForPluginPreservesBundledPackageVersions() {
    // Companion builds open core through its SQL reader. A companion version
    // must never replace the version installed by core.
    let h = Home::ready();
    let versions = || {
        ["roca-ops", "roca-corpus"].map(|name| {
            parse(&h.read(&format!(".roca/plugins/{name}/plugin.json")))["version"].clone()
        })
    };
    let initial = versions();
    assert!(
        initial
            .iter()
            .all(|v| v.as_str().is_some_and(|s| !s.is_empty()))
    );
    for v in ["0.1.0", "0.2.0"] {
        install(
            &h,
            &format!("printf 'companion {v}\\n'\nroca exec --read-only 'SELECT 1 AS value' --json"),
        );
        let out = h.ok(&["playground", "fixture"]);
        let (version, query) = out.split_once('\n').unwrap();
        assert_eq!(version, format!("companion {v}"));
        assert_eq!(parse(query)["rows"][0]["value"], 1);
        assert_eq!(versions(), initial);
    }
}
#[test]
fn TestPlaygroundPreparesLegacyCorpusAndKeepsEndOfOptions() {
    let h = Home::ready();
    fs::remove_dir_all(h.path(".roca/plugins/roca-corpus")).unwrap();
    install(
        &h,
        &format!("test -f \"$HOME/.roca/plugins/roca-corpus/plugin.json\" || exit 9\n{ARGS}"),
    );
    let db = h.path(CORE);
    let path = db.to_str().unwrap();
    assert_eq!(
        h.ok(&[
            "--db-path",
            path,
            "--json",
            "playground",
            "--",
            "who wrote this?"
        ]),
        format!("playground\n--db-path\n{path}\n--json\n--\nwho wrote this?\n")
    );
}
#[test]
fn TestPlaygroundPreservesAuditWithoutDuplicateRecords() {
    let h = Home::ready();
    install(
        &h,
        r#"audit='{"stderr":"","cleaned_sql":"SELECT 7","query":{"question":"fixture","path":"model","model_sql":"SELECT original","sql_provider":"fixture-provider","sql_model":"fixture-model","retried_sql":true,"retry_type":"gate_rejection","degraded":"model_query_error","provider_error":"fixture failure"}}'
printf 'fixture output\n'
exit 1"#,
    );
    let o = h.run(&["playground", "fixture"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(o.stdout, b"fixture output\n");
    assert!(stderr(&o).starts_with("correlation_id: "));
    let records = h
        .logs("executions")
        .into_iter()
        .filter(|r| r["command"] == "playground")
        .collect::<Vec<_>>();
    assert_eq!(records.len(), 1);
    let r = &records[0];
    assert_eq!(r["sql"], "SELECT 7");
    assert_eq!(r["sql_provider"], "fixture-provider");
    assert_eq!(r["retried_sql"], true);
    assert_eq!(r["error_type"], "model_query_error");
}
#[test]
fn TestPlaygroundModelPromptArrivesBeforeInput() {
    use std::{
        io::{Read, Write},
        process::Stdio,
        sync::mpsc,
        time::Duration,
    };
    let h = Home::new();
    install(
        &h,
        r#"printf 'choose model\n' >&2
read -r reply
printf 'selected %s\n' "$reply""#,
    );
    let mut child = h
        .cmd(&["model"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut err = child.stderr.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let mut message = [0; 13];
        let _ = tx.send(err.read_exact(&mut message).map(|_| message));
    });
    let seen = rx.recv_timeout(Duration::from_secs(30));
    child.stdin.take().unwrap().write_all(b"fixture\n").unwrap();
    let out = child.wait_with_output().unwrap();
    handle.join().unwrap();
    assert_eq!(seen.unwrap().unwrap(), *b"choose model\n");
    assert_eq!(success(&out), "selected fixture\n");
}
#[test]
fn TestPlaygroundDelegatesWithoutOpeningFederation() {
    let h = Home::ready();
    h.file(CORE, "synthetic invalid SQLite");
    install(&h, ARGS);
    assert_eq!(
        h.ok(&["--read-only", "playground", "--", "question"]),
        "playground\n--read-only\n--\nquestion\n"
    );
}
#[test]
fn TestPlaygroundRequiresExplicitMigrationBeforeDelegating() {
    for verb in ["playground", "explore"] {
        let h = Home::new();
        h.file(CONFIG, "[layout]\nserving = \"cutover\"\n");
        h.sql(CORE, SCHEMA);
        h.sql(CORE,"INSERT INTO memories(id,layer,content,origin) VALUES(29,'project','Synthetic playground custody marker','agent')");
        install(&h, "printf 'delegated\\n'");
        for args in [vec![verb, "fixture"], vec!["--read-only", verb, "fixture"]] {
            let o = h.run(&args);
            has(&failure(&o), &["roca migrate"]);
            assert!(o.stdout.is_empty());
        }
        h.ok(&["migrate"]);
        assert_eq!(h.ok(&[verb, "fixture"]), "delegated\n");
        assert_eq!(h.count(OPS,"SELECT count(*) FROM memory_records WHERE content='Synthetic playground custody marker'"),1);
    }
}
#[test]
fn TestPlaygroundDelegatesWhenVectorRegistryRefreshFails() {
    for verb in ["playground", "explore"] {
        let h = Home::ready();
        let path = h.path(".roca/plugins/vector-registry.json");
        fs::remove_file(&path).unwrap();
        fs::create_dir(path).unwrap();
        install(&h, "printf 'delegated\\n'");
        let o = h.run(&[verb, "fixture"]);
        assert_eq!(success(&o), "delegated\n");
        has(
            &stderr(&o),
            &["warning: the vector declaration registry was not refreshed:"],
        );
    }
}
