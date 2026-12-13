#![allow(non_snake_case)]
use super::*;
use crate::memory::service_tests::Lab;

use std::process::Command;
use std::time::Instant;
const SCHEMA: &str = include_str!("../../src/db/schema/schema.sql");
const INSERT: &str =
    "INSERT INTO memories(layer,content,origin) VALUES('project','xxxxxxxxxxxxxxxx','agent')";
fn tables(db: &Connection) -> Vec<String> {
    db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name").unwrap().query_map([],|r|r.get(0)).unwrap().collect::<Result<_,_>>().unwrap()
}
fn rows(db: &Connection) -> i64 {
    db.query_row("SELECT COUNT(*) FROM memories", [], |r| r.get(0))
        .unwrap()
}
#[test]
fn TestApplySchemaCreatesTheSevenV1Tables() {
    let p = Lab::new();
    assert_eq!(
        tables(&p.core()),
        [
            "exchanges",
            "ingest_file_state",
            "layers",
            "memories",
            "sessions",
            "thinking_blocks",
            "tool_uses"
        ]
    )
}
#[test]
fn TestApplySchemaCreatesNoTableOutsideV1() {
    let p = Lab::empty();
    let db = p.core();
    db.execute_batch(SCHEMA).unwrap();
    for name in [
        "proposals",
        "proposal_annotations",
        "runs",
        "run_logs",
        "messages",
        "layer_stats",
    ] {
        assert!(!tables(&db).iter().any(|s| s == name))
    }
    assert_eq!(tables(&db).len(), 7)
}
#[test]
fn TestApplySchemaIsIdempotent() {
    let p = Lab::new();
    let v = p.num("PRAGMA schema_version");
    let db = p.core();
    db.execute_batch(INSERT).unwrap();
    db.execute_batch(SCHEMA).unwrap();
    assert_eq!(v, p.num("PRAGMA schema_version"));
    assert_eq!(rows(&db), 1)
}
#[cfg(unix)]
#[test]
fn TestOpenTightensTheDatabaseFileToOperatorOnly() {
    let p = Lab::new();
    fs::set_permissions(&p.db, fs::Permissions::from_mode(0o644)).unwrap();
    drop(p.core());
    assert_eq!(
        fs::metadata(&p.db).unwrap().permissions().mode() & 0o777,
        0o600
    )
}
#[cfg(unix)]
#[test]
fn TestOpenTightensExistingWALSidecarsToOperatorOnly() {
    let p = Lab::empty();
    let first = p.core();
    first
        .execute_batch("CREATE TABLE permission_fixture(id INTEGER)")
        .unwrap();
    let paths = ["-wal", "-shm"].map(|s| format!("{}{s}", p.db.display()));
    for path in &paths {
        fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap()
    }
    drop(p.core());
    for path in paths {
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        )
    }
}
#[test]
fn TestOpenAppliesWALAndBusyTimeout() {
    let p = Lab::empty();
    assert_eq!(p.string("PRAGMA journal_mode"), "wal");
    assert_eq!(p.num("PRAGMA busy_timeout"), 15000)
}
#[test]
fn TestWriteOpensTheTransactionInImmediateMode() {
    let p = Lab::new();
    let db = p.core();
    let other = p.core();
    other.busy_timeout(Duration::ZERO).unwrap();
    let tx = db.unchecked_transaction().unwrap();
    assert_eq!(rows(&tx), 0);
    let conflict = other.execute_batch("BEGIN IMMEDIATE").unwrap_err();
    assert_eq!(
        conflict.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy)
    );
    tx.execute_batch(INSERT).unwrap();
    tx.commit().unwrap();
    assert_eq!(rows(&other), 1)
}
#[test]
fn TestWriteRollsBackTheTransactionIfTheBodyFails() {
    let p = Lab::new();
    let db = p.core();
    let write = || -> rusqlite::Result<()> {
        let tx = db.unchecked_transaction()?;
        tx.execute_batch(INSERT)?;
        assert_eq!(rows(&tx), 1);
        tx.execute_batch(
            "INSERT INTO memories(layer,content,origin) VALUES ('project','a medias','invalid')",
        )?;
        tx.commit()
    };
    assert_eq!(
        write().unwrap_err().sqlite_error_code(),
        Some(rusqlite::ErrorCode::ConstraintViolation)
    );
    assert_eq!(rows(&db), 0)
}
#[cfg(unix)]
#[test]
fn TestADatabaseUnderADirectoryYouCannotWriteToSaysThat() {
    let p = Lab::empty();
    let d = p.data.join("locked");
    fs::create_dir(&d).unwrap();
    fs::set_permissions(&d, fs::Permissions::from_mode(0o500)).unwrap();
    let result = connect(&d.join("roca.db"), false);
    fs::set_permissions(&d, fs::Permissions::from_mode(0o700)).unwrap();
    match result {
        Ok(db) => db
            .execute_batch("CREATE TABLE writable(id INTEGER)")
            .unwrap(),
        Err(s) => {
            assert!(!s.contains("out of memory"));
            assert!(
                s.contains(d.to_str().unwrap()) && s.contains("--db-path"),
                "{s}"
            )
        }
    }
}
#[cfg(unix)]
#[test]
fn TestADatabaseFileYouCannotWriteToNamesTheFile() {
    let p = Lab::new();
    fs::set_permissions(&p.db, fs::Permissions::from_mode(0o400)).unwrap();
    let can_write = fs::OpenOptions::new().write(true).open(&p.db).is_ok();
    let result = connect(&p.db, false);
    if can_write {
        result.unwrap().execute_batch(INSERT).unwrap()
    } else {
        let e = result.unwrap_err();
        assert!(!e.contains("out of memory"));
        assert!(e.contains(p.db.to_str().unwrap()));
        assert_eq!(
            fs::metadata(&p.db).unwrap().permissions().mode() & 0o777,
            0o400
        )
    }
}
#[test]
fn TestAMissingDirectoryIsNotReportedAsAPermissionProblem() {
    let p = Lab::empty();
    let error = connect(&p.home.join("not/there/roca.db"), false).unwrap_err();
    assert!(
        error.contains("does not exist") && !error.contains("permission"),
        "{error}"
    )
}
#[test]
fn TestOpenReadOnlyUsesTheLiveFileWithoutCopying() {
    let p = Lab::empty();
    let db = p.core();
    db.execute_batch("CREATE TABLE items(value TEXT);INSERT INTO items VALUES('alpha')")
        .unwrap();
    let reader = connect(&p.db, true).unwrap();
    assert_eq!(Path::new(reader.path().unwrap()), p.db);
    let value = || {
        reader
            .query_row("SELECT value FROM items", [], |r| r.get::<_, String>(0))
            .unwrap()
    };
    assert_eq!(value(), "alpha");
    assert!(
        reader
            .execute_batch("UPDATE items SET value='failed'")
            .is_err()
    );
    db.execute_batch("UPDATE items SET value='beta'").unwrap();
    assert_eq!(value(), "beta")
}
#[test]
fn TestOpenReadOnlyReadsCommittedWAL() {
    let p = Lab::empty();
    let writer = p.core();
    writer.execute_batch("PRAGMA wal_autocheckpoint=0;CREATE TABLE rows(id INTEGER PRIMARY KEY,value TEXT); INSERT INTO rows VALUES(1,'first'); INSERT INTO rows VALUES(2,'second'); BEGIN; INSERT INTO rows VALUES(3,'pending')").unwrap();
    let reader = connect(&p.db, true).unwrap();
    assert_eq!(
        reader
            .query_row("SELECT count(*) FROM rows", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    writer.execute_batch("COMMIT").unwrap();
    assert_eq!(
        reader
            .query_row("SELECT count(*) FROM rows", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        3
    )
}
fn child(p: &Lab, test: &str) -> Command {
    let mut c = Command::new(env::current_exe().unwrap());
    c.current_dir(&p.home)
        .env_clear()
        .env("HOME", &p.home)
        .env("TMPDIR", &p.home)
        .env("TMP", &p.home)
        .env("TEMP", &p.home)
        .env("ROCA_SVC_CHILD", "1")
        .arg("--exact")
        .arg(format!(
            "{}::{test}",
            module_path!().split_once("::").unwrap().1
        ));
    #[cfg(windows)]
    if let Some(root) = env::var_os("SystemRoot") {
        c.env("SystemRoot", root);
    }
    c
}
fn in_child() -> bool {
    if env::var_os("ROCA_SVC_CHILD").is_none() {
        return false;
    }
    assert_eq!(
        env::current_dir().unwrap().parent().unwrap(),
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(".scratch")
            .canonicalize()
            .unwrap()
    );
    true
}
fn wait_ready(path: &Path) {
    let start = Instant::now();
    while !path.is_file() {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "barrier timed out: {path:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
#[cfg(unix)]
#[test]
fn TestOpenReadOnlyKillLeavesNoDirectory() {
    if in_child() {
        let reader = connect(Path::new(".roca/roca.db"), true).unwrap();
        assert_eq!(rows(&reader), 0);
        fs::write("ready", []).unwrap();
        std::thread::sleep(Duration::from_secs(20));
        return;
    }
    for signal in [libc::SIGKILL, libc::SIGINT, libc::SIGTERM] {
        let p = Lab::new();
        let mut c = child(&p, "TestOpenReadOnlyKillLeavesNoDirectory")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        wait_ready(&p.home.join("ready"));
        // SAFETY: The process id is owned by this test and has not been reaped.
        assert_eq!(unsafe { libc::kill(c.id() as i32, signal) }, 0);
        assert!(!c.wait().unwrap().success());
        for e in fs::read_dir(&p.home).unwrap() {
            let e = e.unwrap();
            assert!(
                e.path() == p.data || e.file_name() == "ready",
                "leftover: {e:?}"
            )
        }
    }
}
fn writer(db: &Connection) {
    for _ in 0..5 {
        let tx = db.unchecked_transaction().unwrap();
        let n = rows(&tx);
        tx.execute_batch(INSERT).unwrap();
        assert_eq!(rows(&tx), n + 1);
        tx.commit().unwrap()
    }
}
#[test]
fn TestChildWriter() {
    if !in_child() {
        let p = Lab::new();
        let db = p.core();
        writer(&db);
        assert_eq!(rows(&db), 5);
        return;
    }
    let db = connect(Path::new(".roca/roca.db"), false).unwrap();
    fs::write(format!("ready-{}", std::process::id()), []).unwrap();
    wait_ready(Path::new("barrier"));
    writer(&db)
}
#[test]
fn TestEightProcessesWriteWithoutLosingTransactions() {
    let p = Lab::new();
    let mut children: Vec<_> = (0..8)
        .map(|_| {
            child(&p, "TestChildWriter")
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for c in &children {
        wait_ready(&p.home.join(format!("ready-{}", c.id())))
    }
    fs::write(p.home.join("barrier"), []).unwrap();
    for c in children.drain(..) {
        let output = c.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        )
    }
    assert_eq!(rows(&p.core()), 40)
}

#[test]
fn TestCutoverReopenFailureRollsBackTheMarker() {
    use crate::reader::reading_tests::{bundled, seed_memory};
    let p = bundled(true);
    seed_memory(&p, 15, "Synthetic reopen marker");
    adoption::adopt(&p.core(), &p).unwrap();
    connect(&p.ops, false)
        .unwrap()
        .execute_batch("DROP VIEW memory_compatibility")
        .unwrap();
    let cfg = config_toml(&p).unwrap();
    assert_eq!(layout(&cfg), "cutover");
    let e = open_prepared(&p, true, false, Some(""), &cfg, &|_| {}).unwrap_err();
    assert!(e.contains("compatibility route"), "{e}");
    assert_eq!(layout(&config_toml(&p).unwrap()), "cutover");
    let (reopened, _) = open_prepared(&p, false, false, Some(""), &cfg, &|_| {}).unwrap();
    assert_eq!(layout(&config_toml(&p).unwrap()), "legacy-serving");
    assert_eq!(Path::new(reopened.path().unwrap()), p.db);
}
