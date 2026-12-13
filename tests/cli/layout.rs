use super::*;

const MEMORIES: &str = "plugin_roca_ops.memories";
#[test]
fn TestOpsMemoryIDsAreSQLiteAssignedAndLegacyIdsResolve() {
    let h = Home::ready();
    let old = 1152921504606853945_i64;
    h.db(OPS).execute("INSERT INTO memories(id,layer,content,origin,project,created_at) VALUES(?1,'handoff','pre-migration workspace handoff','agent','workspace','2026-01-01 00:00:00')",[old]).unwrap();
    // A stale index makes core re-apply the schema to the installed database.
    h.sql(OPS, "UPDATE plugin_schema SET index_version=1");
    let mut args = vec![
        "store",
        "--layer",
        "discovery",
        "--project",
        "la-roca-e2e",
        "--content",
        "id-size probe",
        "--origin",
        "agent",
    ];
    let id = h.json(&args)["id"].as_i64().unwrap();
    assert!((1..1_i64 << 53).contains(&id));
    let latest = h.query(&format!(
        "SELECT id FROM {MEMORIES} ORDER BY created_at DESC LIMIT 1"
    ));
    let read = &latest["rows"][0]["id"];
    assert_eq!(read.as_i64(), Some(id));
    assert_eq!(read.as_f64().unwrap() as i64, id);
    let historic = h.query(&format!("SELECT id FROM {MEMORIES} WHERE id='{old}'"));
    assert_eq!(historic["row_count"], 1);
    let handoff = h.json(&["handoff", "latest", "--project", "workspace"]);
    assert_eq!(handoff["handoffs"].as_array().unwrap().len(), 1);
    let target = id.to_string();
    args[6] = "id-size probe 2";
    args.extend(["--supersedes", &target]);
    let new = h.json(&args)["id"].as_i64().unwrap();
    assert!(new > id);
    assert_eq!(
        h.query(&format!(
            "SELECT supersedes FROM {MEMORIES} WHERE id = {new}"
        ))["rows"][0]["supersedes"],
        id
    );
}
#[test]
fn TestStoreAfterDeleteDoesNotReuseID() {
    let h = Home::ready();
    let first = h.json(&[
        "store",
        "--layer",
        "pill",
        "--content",
        "disposable pill",
        "--origin",
        "agent",
        "--metadata",
        r#"{"pill_slug":"tmp-x"}"#,
    ]);
    h.ok(&["pill", "delete", "tmp-x"]);
    let next = h.json(&[
        "store",
        "--layer",
        "discovery",
        "--content",
        "after delete",
        "--origin",
        "agent",
    ]);
    assert!(next["id"].as_i64().unwrap() > first["id"].as_i64().unwrap());
}
#[test]
fn TestStoreSupersedesStillAcceptsTheNumericForm() {
    let h = Home::ready();
    has(
        &h.err(&[
            "store",
            "--layer",
            "discovery",
            "--content",
            "points at a missing numeric id",
            "--supersedes",
            "42",
        ]),
        &["42"],
    );
}
#[test]
fn TestStoreMetadataKeepsAnUnsafeIdInsideTheBlob() {
    let h = Home::ready();
    let blob = json!({"supersedes":"1152921504606853875"});
    let result = h.json(&[
        "store",
        "--layer",
        "discovery",
        "--content",
        "metadata identifier fixture",
        "--origin",
        "agent",
        "--metadata",
        &blob.to_string(),
    ]);
    assert!(result["id"].is_number());
    let row = h.query(&format!(
        "SELECT metadata FROM {MEMORIES} WHERE content='metadata identifier fixture'"
    ));
    assert_eq!(
        parse(row["rows"][0]["metadata"].as_str().unwrap())["supersedes"],
        blob["supersedes"]
    );
}
#[test]
fn TestStoreMetadataRejectsTrailingInput() {
    let h = Home::ready();
    for trailing in [r#"{"tag":"b"}"#, "null", "garbage"] {
        let metadata = format!(r#"{{"tag":"a"}} {trailing}"#);
        has(
            &h.err(&[
                "store",
                "--layer",
                "discovery",
                "--content",
                "invalid metadata fixture",
                "--origin",
                "agent",
                "--metadata",
                &metadata,
            ]),
            &["--metadata is not a JSON object"],
        );
    }
    assert_eq!(
        h.query(&format!(
            "SELECT id FROM {MEMORIES} WHERE content='invalid metadata fixture'"
        ))["row_count"],
        0
    );
}
const CUTOVER: &str = "[layout]\nserving = \"cutover\"\n";
#[test]
fn TestCutoverCLIHasNoFileBackedKernelDependency() {
    let h = Home::new();
    let db = h.path("selected/roca.db");
    h.file("selected/config.toml", CUTOVER);
    assert_eq!(
        h.json(&[
            "--db-path",
            db.to_str().unwrap(),
            "exec",
            "SELECT 1 AS value"
        ])["rows"][0]["value"],
        1
    );
    assert!(!db.exists());
}
#[test]
fn TestShadowCLIRequiresAnExplicitServingChoice() {
    let h = Home::legacy("Synthetic retired layout marker");
    h.file(CONFIG, "[layout]\nserving = \"shadow-equal\"\n");
    has(
        &h.err(&["exec", "SELECT 1"]),
        &["shadow-equal validation is retired"],
    );
}
#[test]
fn TestCutoverCLIRejectsUnfinishedDestinationCustody() {
    let h = Home::legacy("cutover readiness marker");
    h.ok(&["migrate"]);
    h.file(CONFIG, CUTOVER);
    fs::rename(
        h.path(".roca/backups/data-split"),
        h.path(".roca/backups/data-split-offline"),
    )
    .unwrap();
    for (file, migration) in [
        (OPS, "data2-memory-custody"),
        (CORPUS, "corpus-archive-reconciliation-v1"),
        (OPS, "data4-legacy-records"),
        (CORPUS, "data4-legacy-flow-patterns"),
        (CRON, "data4-legacy-runs"),
        (CRON, "data4-legacy-run-logs"),
    ] {
        let set = |state: &str| {
            assert_eq!(
                h.db(file)
                    .execute(
                        "UPDATE plugin_migrations SET migration_state=? WHERE migration=?",
                        [state, migration]
                    )
                    .unwrap(),
                1
            )
        };
        set("batch-in-progress");
        for args in [
            vec!["exec", "SELECT 1"],
            vec!["--read-only", "exec", "SELECT 1"],
        ] {
            has(&h.err(&args), &["roca migrate"]);
        }
        set("verified");
    }
    assert_eq!(h.query("SELECT 1")["row_count"], 1);
}
#[test]
fn TestOnlyBundledManifestVerbsTakeACLISeat() {
    let h = Home::new();
    let help = h.ok(&["--help"]);
    let menu = help
        .split_once("Available Commands:\n")
        .unwrap()
        .1
        .split_once("\n\n")
        .unwrap()
        .0
        .lines()
        .map(|s| s.split_whitespace().next().unwrap())
        .collect::<Vec<_>>();
    for verb in ["ingest", "query", "exec", "store"] {
        assert!(menu.contains(&verb));
        h.ok(&[verb, "--help"]);
    }
    for verb in ["sql", "receipts"] {
        assert!(!menu.contains(&verb));
        has(&h.err(&[verb]), &["unknown command"]);
    }
    has(
        include_str!("../../docs/plugins.md"),
        &["bundled manifest plugins", "\x60roca-<verb>\x60 executable"],
    );
}
#[test]
fn TestMigratePrintsStagesAndHonoursJSONStreams() {
    for json in [false, true] {
        let h = Home::legacy("migrate progress marker");
        let out = if json {
            h.run(&["migrate", "--json"])
        } else {
            h.run(&["migrate"])
        };
        let text = success(&out);
        if json {
            has(&stderr(&out), &["stage=data2-"]);
            lacks(&text, &["stage="]);
            assert_eq!(parse(&text)["verified"], true);
        } else {
            has(&text, &["stage=data2-"]);
            assert!(out.stderr.is_empty());
        }
    }
}
#[test]
fn TestMigrateStatusReportsLedgerReadOnly() {
    let h = Home::legacy("migrate status marker");
    h.ok(&["migrate"]);
    let status = h.ok(&["migrate", "--status"]);
    has(
        &status,
        &["data2-memory-custody state=verified", "memberships="],
    );
    assert_eq!(h.ok(&["--read-only", "migrate", "--status"]), status);
    let v = h.json(&["migrate", "--status"]);
    let ops = v["ledgers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["plugin"] == "roca-ops")
        .unwrap();
    assert_eq!(ops["present"], true);
    assert!(
        ops["migrations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["migration"] == "data2-memory-custody" && m["state"] == "verified")
    );
}
#[test]
fn TestMigrateStatusReportsAnAbsentLedger() {
    let h = Home::legacy("absent ledger marker");
    has(&h.ok(&["migrate", "--status"]), &["roca-ops: absent"]);
    assert!(!h.path(OPS).exists());
}
#[cfg(unix)]
#[test]
fn TestMigrateStatusSkipsPostCommandWritesWhileCustodyLocked() {
    use std::{
        process::Stdio,
        time::{Duration, Instant},
    };
    for j in [false, true] {
        let h = Home::legacy("locked custody marker");
        h.ok(&["migrate"]);
        h.script(
            ".roca/plugins/roca-playground/roca-playground",
            r#"#!/bin/sh
if [ "$1" = "capabilities" ]; then printf called > "$HOME/capabilities-called"; printf '[]\n'; fi
"#,
        );
        let lock = fs::File::open(h.path(".roca/logs/.roca.lock")).unwrap();
        lock.lock().unwrap();
        let mut cmd = h.cmd(&["migrate", "--status"]);
        if j {
            cmd.arg("--json");
        }
        let start = Instant::now();
        let mut child = cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(3) {
                drop(lock);
                let _ = child.kill();
                let _ = child.wait();
                panic!("status waited on the custody lock");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let out = success(&child.wait_with_output().unwrap());
        has(&out, &["data2-memory-custody"]);
        if j {
            assert!(parse(&out)["ledgers"].is_array());
        }
        assert!(!h.path("capabilities-called").exists());
    }
}
