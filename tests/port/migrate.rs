#![allow(non_snake_case)]
use super::*;
use rusqlite::Connection;
use std::time::{Duration, Instant};
const BIN: &str = env!("CARGO_BIN_EXE_roca");
const OPS: &str = ".roca/plugins/roca-ops/roca-ops.db";
const SNAP: &str = ".roca/backups/data-split";
fn open(d: &Lab, p: &str) -> Connection {
    let db = Connection::open(d.join(p)).unwrap();
    roca::payload::sqlite_functions(&db).unwrap();
    db
}
fn lab() -> Lab {
    let d = Lab::new();
    d.put(".roca/roca.db", "");
    open(&d, ".roca/roca.db")
        .execute_batch(include_str!("../../src/db/schema/schema.sql"))
        .unwrap();
    bundles(&d);
    assert!(d.join(OPS).is_file());
    d
}
fn seed(d: &Lab, n: usize, text: &str) {
    let db = open(d, ".roca/roca.db");
    db.execute_batch(
        "INSERT INTO sessions(session_id,source_agent,title) VALUES('lab','fixture','quartz');",
    )
    .unwrap();
    db.execute("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<?) INSERT INTO exchanges(session_id,exchange_number,agent_text) SELECT 'lab',i,? FROM n",rusqlite::params![n as i64,text]).unwrap();
}
fn cutover(d: &Lab) {
    assert_eq!(cli(d, &["migrate", "--json"])["verified"], true);
    d.put(".roca/config.toml", "[layout]\nserving = \"cutover\"\n");
    ok(run(d, &["exec", "SELECT 1"]));
}
fn count(db: &Connection, sql: &str) -> usize {
    db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap() as usize
}
#[test]
fn TestMigrateResumeAliasesAMemoryTheExactPayloadGuardRefuses() {
    let d = lab();
    open(&d, ".roca/roca.db")
        .execute_batch(
            "INSERT INTO memories(layer,content,origin) VALUES ('project','core marker','agent')",
        )
        .unwrap();
    let note = |date: &str| {
        open(&d,OPS).execute("INSERT INTO memories(layer,content,metadata,origin,status,created_at) VALUES ('handoff','ops handoff alpha','{}','agent','active',?)",[date]).unwrap()
    };
    note("2026-08-04 00:00:00");
    assert!(ok(run(&d, &["migrate"])).contains("migration: verified"));
    let parts="provenance layer content metadata origin source_agent source_model source_surface source_session source_sequence project status supersedes expires_at".split_whitespace().map(|c|format!("typeof({c}),CASE WHEN typeof({c})='text' THEN CAST({c} AS BLOB) ELSE {c} END")).collect::<Vec<_>>().join(",");
    open(&d,OPS).execute_batch(&format!("CREATE UNIQUE INDEX IF NOT EXISTS idx_memory_records_exact_payload ON memory_records(roca_payload_hash({parts}))")).unwrap();
    note("2026-09-01 00:00:00");
    open(&d,OPS).execute_batch("UPDATE plugin_migrations SET migration_state='prepared' WHERE migration='data2-memory-custody'").unwrap();
    let snapshots = fs::read_dir(d.join(SNAP))
        .unwrap()
        .flatten()
        .filter(|x| {
            x.file_name()
                .to_string_lossy()
                .starts_with(".plugin-roca-ops-")
                && x.file_name().to_string_lossy().ends_with(".snapshot.db")
        })
        .collect::<Vec<_>>();
    assert_eq!(snapshots.len(), 1);
    fs::remove_file(snapshots[0].path()).unwrap();
    assert!(ok(run(&d, &["migrate"])).contains("migration: verified"));
    let out = ok(run(&d, &["migrate", "--status", "--read-only"]));
    assert!(
        out.contains(
            "data2-memory-custody state=verified destination=memory_records memberships=3"
        ),
        "{out}"
    );
    let db = open(&d, OPS);
    assert_eq!(count(&db, "SELECT count(*) FROM memory_records"), 2);
    assert_eq!(
        count(
            &db,
            "SELECT count(DISTINCT destination_key) FROM custody_memberships WHERE migration='data2-memory-custody' AND source_database='plugin:roca-ops'"
        ),
        1
    );
}
#[test]
fn TestMigrate100kWSL() {
    use std::{
        io::{BufRead, BufReader},
        process::Stdio,
    };
    for interrupted in [true, false] {
        let d = lab();
        open(&d,OPS).execute_batch("WITH RECURSIVE sequence(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM sequence WHERE n<100000) INSERT INTO memories(layer,content,origin) SELECT 'project',printf('synthetic memory %06d',n),'agent' FROM sequence").unwrap();
        let committed = if interrupted {
            let mut p = isolated(&d, BIN)
                .arg("migrate")
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut seen = false;
            for line in BufReader::new(p.stdout.take().unwrap()).lines() {
                let l = line.unwrap();
                if l.contains("source=plugin:roca-ops batch=10/400") {
                    // SAFETY: interrupt only the migration launched by this test, after commit.
                    assert_eq!(unsafe { libc::kill(p.id() as i32, libc::SIGINT) }, 0);
                    seen = true;
                }
            }
            assert!(!p.wait().unwrap().success() && seen);
            let batches = count(
                &open(&d, OPS),
                "SELECT count(*) FROM migration_batches WHERE migration='data2-memory-custody' AND source_database='plugin:roca-ops' AND source_table='memories'",
            );
            assert!((10..400).contains(&batches));
            batches
        } else {
            0
        };
        let output = ok(run(&d, &["migrate"]));
        assert_eq!(
            output
                .matches("stage=data2-import source=plugin:roca-ops batch=")
                .count(),
            400 - committed
        );
        assert!(output.contains("migration: verified"));
        assert_eq!(cli(&d, &["migrate", "--json"])["verified"], true);
        let db = open(&d, OPS);
        for table in [
            "memories",
            "memory_records",
            "custody_memberships WHERE migration='data2-memory-custody'",
        ] {
            assert_eq!(count(&db, &format!("SELECT count(*) FROM {table}")), 100000)
        }
    }
}
#[test]
fn TestCostQualifiedFTSCLI() {
    let d = lab();
    seed(&d, 30000, &"synthetic quartz laboratory text ".repeat(100));
    cutover(&d);
    let start = Instant::now();
    let answer = cli(
        &d,
        &[
            "exec",
            "SELECT COUNT(*) AS hits FROM plugin_roca_corpus.exchanges_fts WHERE exchanges_fts MATCH 'quartz'",
            "--json",
        ],
    );
    let elapsed = start.elapsed();
    assert_eq!(answer["rows"][0]["hits"], 30000);
    eprintln!("qualified FTS wall time {elapsed:?}");
    if !cfg!(debug_assertions) {
        assert!(elapsed < Duration::from_millis(200))
    }
    for (query, want) in [
        (
            "SELECT COUNT(*) FROM exchanges_fts WHERE exchanges_fts MATCH 'quartz'",
            "plugin_roca_corpus.exchanges_fts",
        ),
        ("SELECT 1", "shadow-equal validation is retired"),
    ] {
        if query == "SELECT 1" {
            d.put(
                ".roca/config.toml",
                "[layout]\nserving = \"shadow-equal\"\n",
            );
        }
        let o = run(&d, &["exec", query, "--json"]);
        assert!(
            !o.status.success() && streams(&o).contains(want),
            "{}",
            streams(&o)
        );
    }
}
fn bundles(d: &Lab) {
    let p = d.join("roca");
    if !p.exists() {
        executable::copy_to(&p);
        #[cfg(feature = "vector")]
        let payload = std::path::PathBuf::from(env!("CARGO_BIN_EXE_roca-vector"));
        #[cfg(not(feature = "vector"))]
        let payload = {
            let stub = d.put("roca-vector-stub", "#!/bin/sh\nexit 0\n");
            fs::set_permissions(&stub, fs::Permissions::from_mode(0o700)).unwrap();
            stub
        };
        ok(isolated(d, crate::executable::tool("bundle-vector"))
            .arg("--binary")
            .arg(&p)
            .arg("--payload")
            .arg(&payload)
            .output()
            .unwrap());
    }
    ok(isolated(d, p)
        .args(["_install-bundled-plugins", "--json"])
        .output()
        .unwrap());
}
#[cfg(target_os = "linux")]
fn measured(d: &Lab) -> u64 {
    let o = isolated(d, "python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/testdata/migrate-cost/measure-linux.py"
        ))
        .args([BIN, "exec", "SELECT 1"])
        .output()
        .unwrap();
    let v: Value = serde_json::from_str(&ok(o)).unwrap();
    v["bytes_read"].as_u64().unwrap()
}
#[cfg(target_os = "macos")]
fn measured(d: &Lab) -> u64 {
    let lib = d.join("reads.dylib");
    let counter = d.join("reads");
    ok(isolated(d, "/usr/bin/clang")
        .args(["-dynamiclib", "-o"])
        .arg(&lib)
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/testdata/migrate-cost/reads-darwin.c"
        ))
        .output()
        .unwrap());
    ok(isolated(d, BIN)
        .env("DYLD_INSERT_LIBRARIES", lib)
        .env("ROCA_COST_COUNTER", &counter)
        .args(["exec", "SELECT 1"])
        .output()
        .unwrap());
    u64::from_le_bytes(fs::read(counter).unwrap().try_into().unwrap())
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn TestCostMigrate() {
    let [small,large]=[(10,10),(10000,128)].map(|(n,exchanges)|{
let d=lab();let db=open(&d,".roca/roca.db");
db.execute_batch("INSERT INTO memories(layer,content,origin) VALUES('project','synthetic migration marker','agent');CREATE TABLE garden_messages(id INTEGER PRIMARY KEY,content TEXT)").unwrap();
db.execute("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<?) INSERT INTO garden_messages SELECT i,? FROM n",rusqlite::params![n,"synthetic legacy cost ".repeat(50)]).unwrap();drop(db);
seed(&d,exchanges,&"synthetic migration cost ".repeat(3000));cutover(&d);
let bytes=measured(&d);assert!(bytes>0);let now=Instant::now();ok(run(&d,&["exec","SELECT 1"]));let elapsed=now.elapsed();if !cfg!(debug_assertions){assert!(elapsed<Duration::from_millis(100))}
fs::rename(d.join(SNAP),d.join("offline")).unwrap();ok(run(&d,&["exec","SELECT 1"]));ok(run(&d,&["migrate","--json"]));assert_eq!(cli(&d,&["exec","SELECT COUNT(*) AS n FROM plugin_roca_corpus.exchanges","--json"])["rows"][0]["n"],exchanges as u64);bytes as f64
});
    assert!(
        (0.95..=1.05).contains(&(large / small)),
        "reads {small} -> {large}"
    )
}
#[test]
fn TestPluginStagingAcceptance() {
    let d = Lab::new();
    let stale = std::time::SystemTime::now() - Duration::from_secs(7200);
    let old = |p: &Path| fs::File::open(p).unwrap().set_modified(stale).unwrap();
    let root = d.join(".roca/plugins");
    let folder = |suffix: &str| root.join(format!(".roca-corpus-{suffix}"));
    for name in [
        "bundle-old",
        "schema-preflight-old",
        "bundle-held",
        "bundle-fresh",
    ] {
        let p = folder(name);
        fs::create_dir_all(&p).unwrap();
        let f = p.join(".held");
        if name != "bundle-fresh" {
            fs::write(&f, "").unwrap();
            old(&f);
            old(&p)
        }
    }
    let held = folder("bundle-held").join(".held");
    let f = fs::File::open(held).unwrap();
    f.lock().unwrap();
    let keep = d.put(".roca/plugins/.unrelated-cache/data", "keep");
    bundles(&d);
    assert!(!folder("bundle-old").exists());
    assert!(!folder("schema-preflight-old").exists());
    assert!(folder("bundle-held").exists());
    assert!(folder("bundle-fresh").exists());
    drop(f);
    bundles(&d);
    assert!(!folder("bundle-held").exists());
    assert_eq!(fs::read_to_string(keep).unwrap(), "keep");
}
