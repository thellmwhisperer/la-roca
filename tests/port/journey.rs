#![allow(non_snake_case)]
use super::*;
use sha2::{Digest, Sha256};
use std::{
    io,
    os::unix::process::CommandExt,
    path::PathBuf,
    time::{Duration, Instant},
};
const PIN: &str = include_str!("../../testdata/e2e-federation/frozen.sha256");
const ROOT: &str = "testdata/e2e-federation/frozen";
const FEATURE: &str = include_str!("../../features/distribution/e2e-federation.feature");
fn walk(p: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for e in fs::read_dir(p).unwrap() {
        let file = e.unwrap();
        if file.file_type().unwrap().is_dir() {
            files.extend(walk(&file.path()))
        } else {
            assert!(file.file_type().unwrap().is_file());
            files.push(file.path())
        }
    }
    files.sort();
    files
}
fn catalog(p: &Path) -> Result<Vec<PathBuf>, String> {
    let mut v = vec![];
    for f in walk(p) {
        if f.extension().is_some_and(|e| e == "feature") {
            if f.strip_prefix(p).unwrap().components().count() != 2 {
                return Err("expected features/<domain>/*.feature".into());
            }
            v.push(f)
        }
    }
    Ok(v)
}
#[test]
fn TestCatalogRejectsFeatureOutsideADomain() {
    let d = Lab::new();
    d.put("numbered.feature", "Feature: misplaced\n");
    assert!(
        catalog(&d)
            .unwrap_err()
            .contains("features/<domain>/*.feature")
    );
    assert!(!catalog(Path::new("features")).unwrap().is_empty());
}

fn frozen(name: &str) -> Lab {
    let d = Lab::new();
    let root = Path::new(ROOT).join(name);
    for p in walk(&root) {
        d.put(
            p.strip_prefix(&root).unwrap().to_str().unwrap(),
            fs::read(&p).unwrap(),
        );
    }
    assert!(d.join(".roca/roca.db").is_file());
    d
}
#[test]
fn TestFrozenFederationBytesArePinned() {
    let root = Path::new(ROOT);
    let mut manifest = String::new();
    for p in walk(root) {
        if p.extension().is_some_and(|x| x == "db") {
            manifest += &format!(
                "{:x}  {}\n",
                Sha256::digest(fs::read(&p).unwrap()),
                p.strip_prefix(root).unwrap().display()
            )
        }
    }
    assert_eq!(manifest, PIN);
    for s in ["main", "pill-free", "pr321", "pr324"] {
        assert!(root.join(s).join(".roca/roca.db").is_file())
    }
}

#[test]
fn TestFrozenFederationMachineLabelsAreSynthetic() {
    for s in ["main", "pill-free"] {
        let d = frozen(s);
        let db =
            rusqlite::Connection::open(d.join(".roca/plugins/roca-corpus/roca-corpus.db")).unwrap();
        roca::payload::sqlite_functions(&db).unwrap();
        for table in ["sessions", "exchanges"] {
            let (total,n):(i64,i64)=db.query_row(&format!("SELECT count(*), count(case when machine='synthetic-e2e' then 1 end) FROM {table}"),[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
            assert!(total > 0);
            assert_eq!(total, n)
        }
        assert_eq!(
            db.query_row("pragma integrity_check", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
    }
}

fn tagged(s: &str) -> bool {
    s.split_whitespace().any(|w| w == "@e2e-federation")
}
#[test]
fn TestE2EFederationScenarioRecognizesFeature() {
    assert!(tagged(FEATURE.lines().next().unwrap()));
    for x in [
        "",
        "e2e-federation",
        "features/distribution/e2e-federation.feature",
    ] {
        assert!(!tagged(x))
    }
}

const HANG: &str = "60-second hang guard, not a performance budget";
fn report(c: &str, time: Duration, ms: Option<u64>) -> String {
    format!(
        "measured duration: command={c:?} wall_ms={}{}\n",
        time.as_millis(),
        ms.map_or_else(String::new, |m| format!(" duration_ms={m}"))
    )
}
fn guard(time: Duration) -> Result<(), &'static str> {
    if time > Duration::from_secs(60) {
        Err(HANG)
    } else {
        Ok(())
    }
}
#[test]
fn TestMeasuredDurationIsRecordedOnPass() {
    let t = Duration::from_secs(2);
    assert_eq!(
        report("roca exec", t, Some(2046)),
        "measured duration: command=\"roca exec\" wall_ms=2000 duration_ms=2046\n"
    );
    guard(t).unwrap()
}

#[test]
fn TestHangGuardFailsWhenElapsedExceeds60Seconds() {
    let t = Duration::from_secs(61);
    assert!(guard(t).unwrap_err().contains("60-second hang guard"));
    assert_eq!(
        report("roca exec", t, None),
        "measured duration: command=\"roca exec\" wall_ms=61000\n"
    );
}

fn guarded(d: &Lab, cmd: &mut Command, limit: Duration) -> io::Result<Output> {
    let start = Instant::now();
    let out = d.join("capture");
    let err = d.join("capture.err");
    let mut child = cmd
        .process_group(0)
        .stdout(fs::File::create(&out)?)
        .stderr(fs::File::create(&err)?)
        .spawn()?;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Output {
                status,
                stdout: fs::read(out)?,
                stderr: fs::read(err)?,
            });
        }
        if start.elapsed() > limit {
            // SAFETY: this child leads a fresh process group and has not been reaped.
            unsafe {
                libc::killpg(child.id() as i32, libc::SIGKILL);
            }
            child.wait()?;
            return Err(io::Error::new(io::ErrorKind::TimedOut, HANG));
        }
        std::thread::sleep(Duration::from_millis(10))
    }
}
#[test]
fn TestHangGuardKillsHungCommand() {
    let d = Lab::new();
    let start = Instant::now();
    let e = guarded(
        &d,
        isolated(&d, "/bin/sh").args(["-c", "sleep 30 & echo $! >child.pid; wait"]),
        Duration::from_millis(300),
    )
    .unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::TimedOut);
    assert!(e.to_string().contains("60-second hang guard"));
    assert!(d.join("child.pid").exists());
    assert!(start.elapsed() < Duration::from_secs(5));
}

fn installed(d: &Lab, args: &[&str]) -> Output {
    let bin = std::env::var_os("ROCA_TEST_FEDERATION_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_roca")))
        .canonicalize()
        .unwrap();
    let start = Instant::now();
    let out = guarded(
        d,
        isolated(d, bin)
            .env("ROCA_ALLOW_HOME_MIGRATE", "1")
            .env("ROCA_VECTOR_OFFLINE", "1")
            .args(args),
        Duration::from_secs(60),
    )
    .unwrap();
    let elapsed = start.elapsed();
    let m = serde_json::from_slice::<Value>(&out.stdout)
        .ok()
        .and_then(|v| v["duration_ms"].as_u64());
    eprint!("{}", report(&format!("roca {}", args[0]), elapsed, m));
    guard(elapsed).unwrap();
    out
}
fn check(d: &Lab, args: &[&str], want: &str) {
    let s = ok(installed(d, args));
    assert!(s.contains(want), "{args:?} missing {want} in {s}")
}
const IDENTITY: &str = r#"SELECT
 (SELECT COUNT(*) FROM plugin_roca_corpus.sessions WHERE source_agent = 'codex') AS sessions,
 SUM(CASE WHEN session_id = '019aba72-aa57-7d93-a12c-b6e65c0dca6b' THEN 1 ELSE 0 END) AS exact_source_session,
 SUM(CASE WHEN session_id IN ('019aba72-aa57-7d93-a12c-b6e65c0dca60','019aba72-aa57-7d93-a12c-b6e65c0dca61') THEN 1 ELSE 0 END) AS split_siblings,
 (SELECT COUNT(*) FROM plugin_roca_corpus.exchanges WHERE session_id = '019aba72-aa57-7d93-a12c-b6e65c0dca6b') AS exchanges,
 (SELECT COUNT(*) FROM plugin_roca_corpus.tool_uses WHERE session_id = '019aba72-aa57-7d93-a12c-b6e65c0dca6b') AS tools,
 (SELECT COUNT(*) FROM plugin_roca_corpus.tool_uses WHERE session_id = '019aba72-aa57-7d93-a12c-b6e65c0dca6b' AND exchange_number IS NULL) AS orphan_tools,
 (SELECT COUNT(*) FROM plugin_roca_corpus.tool_uses WHERE had_error = 1 AND error_message = 'synthetic failure') AS failed_tools,
 (SELECT COUNT(*) FROM plugin_roca_corpus.sessions WHERE source_agent = 'codex' AND session_id = 'synthetic-correct-thread') AS control_sessions
 FROM plugin_roca_corpus.sessions"#;
fn identities() {
    for snapshot in ["pr321", "pr324"] {
        let d = frozen(snapshot);
        for _ in 0..2 {
            let result = installed(&d, &["ingest", "--json"]);
            assert!(result.status.success(), "{}", streams(&result));
            let v: Value = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(v["errors"], 0);
            check(
                &d,
                &[
                    "exec",
                    "SELECT session_id,exchange_number FROM plugin_roca_corpus.exchanges WHERE session_id='019aba72-aa57-7d93-a12c-b6e65c0dca6b' ORDER BY exchange_number",
                    "--json",
                ],
                "019aba72-aa57-7d93-a12c-b6e65c0dca6b",
            );
            if snapshot == "pr324" {
                let o = installed(&d, &["exec", IDENTITY, "--json"]);
                let row = &serde_json::from_slice::<Value>(&o.stdout).unwrap()["rows"][0];
                for (k, n) in [
                    ("sessions", 2),
                    ("exact_source_session", 1),
                    ("split_siblings", 0),
                    ("exchanges", 8),
                    ("tools", 48),
                    ("orphan_tools", 48),
                    ("failed_tools", 1),
                    ("control_sessions", 1),
                ] {
                    assert_eq!(row[k], n, "{k} {row}")
                }
            }
        }
    }
}
fn pills() {
    let d = frozen("pill-free");
    check(
        &d,
        &[
            "store",
            "--layer",
            "pill",
            "--metadata",
            r#"{"pill_slug":"tmp-x"}"#,
            "--content",
            "Temporary pill for issue 320 acceptance",
        ],
        "",
    );
    check(&d, &["pill"], "tmp-x");
    check(&d, &["pill", "delete", "tmp-x"], "deleted: 1");
    check(
        &d,
        &[
            "exec",
            "SELECT count(*) AS n FROM plugin_roca_ops.memories WHERE json_extract(metadata,'$.pill_slug')='tmp-x'",
            "--json",
        ],
        "\"n\": 0",
    );
    check(&d, &["pill"], "no active pills")
}
#[test]
fn TestE2EFederationJourney() {
    assert!(tagged(FEATURE.lines().next().unwrap()));
    let d = frozen("main");
    for (args, want) in [
        (&["version"][..], "roca"),
        (&["doctor"], ""),
        (&["pill", "show", "uso-de-la-roca"], "vectors first"),
        (
            &["handoff", "latest", "--project", "harbor", "--limit", "1"],
            "harbor",
        ),
        (&["handoff", "latest", "--all-projects"], "dock"),
        (&["query", "harbor", "lantern", "--json"], "engines"),
        (
            &[
                "exec",
                "SELECT content FROM plugin_roca_ops.memories WHERE content LIKE '%harbor lantern%'",
                "--timeout-ms",
                "5000",
            ],
            "harbor lantern",
        ),
        (
            &[
                "exec",
                "SELECT layer,COUNT(*) AS n FROM plugin_roca_ops.memories GROUP BY layer",
            ],
            "discovery",
        ),
        (
            &[
                "exec",
                "SELECT id, legacy_id FROM plugin_roca_ops.memories WHERE id='1152921504606846980'",
                "--json",
            ],
            "1152921504606846980",
        ),
    ] {
        check(&d, args, want)
    }
    let o = installed(&d, &["exec", "SELECT content FROM memories"]);
    assert!(!o.status.success());
    for x in [
        "unqualified table",
        "plugin_roca_ops.memories",
        "plugin_roca_corpus.memories",
    ] {
        assert!(streams(&o).contains(x))
    }
    let o = installed(
        &d,
        &[
            "exec",
            "SELECT content FROM plugin_roca_ops.memories WHERE project='budgets'",
            "--max-chars",
            "900",
            "--json",
        ],
    );
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    let text = v["rows"][0]["content"].as_str().unwrap();
    assert!((800..=900).contains(&text.chars().count()));
    assert!(regex::Regex::new("[0-9]{200}").unwrap().is_match(text));
    pills();
    identities();
}
fn adopt(aged: bool) -> Lab {
    let d = Lab::new();
    let db = rusqlite::Connection::open(d.put(".roca/roca.db", "")).unwrap();
    roca::payload::sqlite_functions(&db).unwrap();
    let schema = include_str!("../../src/db/schema/schema.sql")
        .replace(
            "session_id    TEXT PRIMARY KEY",
            "session_id /* existing */ TEXT\n PRIMARY KEY",
        )
        .replace("CREATE TABLE IF NOT EXISTS", "CREATE   TABLE IF NOT EXISTS");
    db.execute_batch(&schema).unwrap();
    if aged {
        db.execute_batch(
            "CREATE TABLE withdrawn_feature(id INT); INSERT INTO withdrawn_feature VALUES(42);",
        )
        .unwrap();
    }
    drop(db);
    let result = cli(
        &d,
        &[
            "init",
            "--json",
            "--db-path",
            d.join(".roca/roca.db").to_str().unwrap(),
        ],
    );
    assert_eq!(result["database"], "adopted", "{result}");
    if aged {
        assert!(result.to_string().contains("withdrawn_feature"), "{result}");
    }
    d
}
fn surface_count(d: &Lab) -> u64 {
    cli(d,&["exec","SELECT (SELECT COUNT(*) FROM main.memories WHERE supersedes IS NULL) + (SELECT COUNT(*) FROM plugin_roca_ops.memories WHERE supersedes IS NULL) AS n","--json"])["rows"][0]["n"].as_u64().unwrap()
}
fn operator_flow(d: &Lab) {
    let before = surface_count(d);
    let mut requests = vec![
        (
            "roca_store",
            json!({"layer":"discovery","origin":"agent","content":"synthetic release marker"}),
        ),
        ("roca_query", json!({})),
    ];
    for q in [
        "how many memories are there",
        "count memories by project",
        "synthetic release marker",
        "what feedback do we have",
    ] {
        requests.push(("roca_query", json!({"query":q})))
    }
    let results = oracle::mcp(d, false, &requests);
    assert_ne!(results[0]["isError"], true, "{results:?}");
    assert_eq!(results[1]["isError"], true);
    for r in &results[2..] {
        assert_ne!(r["isError"], true, "{r}");
        assert!(r.get("structuredContent").is_none());
        assert_eq!(r["content"][0]["type"], "text");
        assert!(!r["content"][0]["text"].as_str().unwrap().is_empty());
    }
    assert_eq!(surface_count(d), before + 1);
    let refused = run(
        d,
        &[
            "--read-only",
            "store",
            "--layer",
            "discovery",
            "--content",
            "this must be refused",
        ],
    );
    assert!(!refused.status.success() && streams(&refused).contains("read-only"));
    let replies = oracle::mcp(
        d,
        true,
        &[
            (
                "roca_store",
                json!({"layer":"discovery","content":"this must be refused","origin":"agent"}),
            ),
            (
                "roca_exec",
                json!({"sql":"WITH RECURSIVE costly(n) AS (SELECT 1 FROM plugin_roca_ops.memories UNION ALL SELECT n+1 FROM costly WHERE n<1000000000) SELECT sum(n) FROM costly"}),
            ),
            ("roca_exec", json!({"sql":"SELECT 99 AS recovered"})),
        ],
    );
    for (i, why) in ["read-only", "time limit"].into_iter().enumerate() {
        assert_eq!(replies[i]["isError"], true, "{replies:?}");
        assert!(replies[i].to_string().contains(why), "{replies:?}");
    }
    assert!(replies[2].to_string().contains("99"));
    assert_eq!(surface_count(d), before + 1);
}
#[test]
fn TestJourneyAcceptanceSuite() {
    drop(adopt(false));
    let d = adopt(true);
    operator_flow(&d);
}

#[test]
#[ignore = "CI supplies the previous signed-off binary in the two live upgrade jobs"]
fn TestPublishedReleaseUpdateInitSmoke() {
    let old = std::env::var_os("ROCA_PUBLISHED_BIN").expect("published release");
    let new = std::env::var_os("ROCA_BIN").expect("packaged candidate");
    let output = Command::new("python3")
        .args(["-B", "tests/upgrade.py"])
        .arg(old)
        .arg(new)
        .output()
        .unwrap();
    let text = ok(output);
    for evidence in [
        "clean update and initialization verified",
        "install ",
        "update ",
        "MCP continuity",
    ] {
        assert!(text.contains(evidence), "{text}");
    }
    println!("{text}");
}
