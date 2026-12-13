#![allow(non_snake_case)]
use super::*;
use crate::{port_home::paths, port_lab::Lab};
fn version(p: &Paths, b: Bundle) -> Value {
    serde_json::from_slice(&fs::read(p.plugins.join(b.name).join(".roca-plugin.json")).unwrap())
        .unwrap()
}
fn old(p: &Paths, b: Bundle) {
    ensure_for_install(p, b, true).unwrap();
    let mut m = version(p, b);
    m["version"] = json!("old");
    fs::write(
        p.plugins.join(b.name).join(".roca-plugin.json"),
        m.to_string(),
    )
    .unwrap();
}
fn pair(p: &Paths) {
    for b in [OPS, CRON] {
        old(p, b);
    }
}
fn precheck(p: &Paths) -> Res<()> {
    let both = [OPS, CRON];
    preflight(p, &both)?;
    for b in both {
        ensure_for_install(p, b, true)?;
    }
    Ok(())
}
fn count(path: &Path, sql: &str) -> i64 {
    connect(path, true)
        .unwrap()
        .query_row(sql, [], |r| r.get(0))
        .unwrap()
}
#[test]
fn TestApplyingPluginSchemasTwicePreservesOldFrozenHomes() {
    let d = Lab::new();
    for (b, setup, check) in [
        (
            OPS,
            r"CREATE TABLE memories ( 				id INTEGER PRIMARY KEY AUTOINCREMENT, layer TEXT NOT NULL, content TEXT NOT NULL, 				metadata TEXT DEFAULT '{}', origin TEXT NOT NULL, source_agent TEXT, source_model TEXT, 				source_surface TEXT, source_session TEXT, source_sequence INTEGER, project TEXT, 				status TEXT DEFAULT 'active', supersedes INTEGER, 				created_at TEXT DEFAULT (datetime('now')), expires_at TEXT); INSERT INTO memories (layer, content, origin) VALUES ('handoff', 'frozen ops row', 'agent')",
            r"SELECT COUNT(*) FROM memories WHERE content = 'frozen ops row'",
        ),
        (
            CORPUS,
            r"CREATE TABLE sessions ( 				session_id TEXT PRIMARY KEY, source_agent TEXT DEFAULT 'claude-code', project TEXT, 				started_at TEXT, ended_at TEXT, duration_minutes INTEGER, title TEXT, 				metadata TEXT DEFAULT '{}'); 				CREATE TABLE exchanges ( 				id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT, exchange_number INTEGER, 				human_text TEXT, agent_text TEXT, model TEXT, provider TEXT); INSERT INTO sessions (session_id, source_agent, title) 				VALUES ('frozen-session', 'grok', 'frozen corpus row'); 				INSERT INTO exchanges (session_id, exchange_number, model, provider) 				VALUES ('frozen-session', 1, 'grok-4.6-build', 'xai')",
            r"SELECT COUNT(*) FROM sessions WHERE title = 'frozen corpus row'",
        ),
        (
            CRON,
            r"CREATE TABLE journeys ( 				id INTEGER PRIMARY KEY AUTOINCREMENT, train TEXT NOT NULL, ride TEXT NOT NULL, 				plugin TEXT NOT NULL, started_at TEXT NOT NULL, ended_at TEXT NOT NULL, 				duration_ms INTEGER NOT NULL, exit_code INTEGER, error TEXT NOT NULL DEFAULT '', 				gate_status TEXT NOT NULL, stdout TEXT NOT NULL DEFAULT '', stderr TEXT NOT NULL DEFAULT ''); INSERT INTO journeys 				(train, ride, plugin, started_at, ended_at, duration_ms, gate_status) 				VALUES ('nightly', 'frozen-cron-row', 'synthetic', 'start', 'end', 1, 'ready')",
            r"SELECT COUNT(*) FROM journeys WHERE ride = 'frozen-cron-row'",
        ),
    ] {
        let file = d.join(b.name);
        Connection::open(&file)
            .unwrap()
            .execute_batch(setup)
            .unwrap();
        for _ in 0..2 {
            schema(&file, b).unwrap();
            assert_eq!(count(&file, check), 1);
            assert_eq!(
                count(&file, "SELECT schema_version FROM plugin_schema"),
                b.schema
            );
            if b.name == OPS.name {
                assert_eq!(
                    count(
                        &file,
                        "SELECT count(*) FROM memories_fts WHERE memories_fts MATCH 'frozen'"
                    ),
                    1
                )
            }
            if b.name == CORPUS.name {
                assert_eq!(
                    count(
                        &file,
                        "SELECT count(*) FROM sessions JOIN exchanges USING(session_id) WHERE source_surface='Grok Build' AND model='grok-4.6' AND provider IS NULL"
                    ),
                    1
                )
            }
        }
    }
}

#[test]
fn TestAnInterruptedUpgradeLeavesTheManifestOnTheVersionItsSchemaReached() {
    let d = Lab::new();
    let p = paths(&d);
    old(&p, CRON);
    let fail = Bundle {
        ddl: "DROP TABLE journeys; INVALID",
        schema: 2,
        ..CRON
    };
    assert!(ensure_for_install(&p, fail, true).is_err());
    assert_eq!(version(&p, CRON)["version"], "old");
    assert_eq!(
        count(&p.cron, "SELECT schema_version FROM plugin_schema"),
        1
    );
    assert_eq!(count(&p.cron, "SELECT count(*) FROM journeys"), 0);
    ensure_for_install(&p, CRON, true).unwrap();
    assert_eq!(version(&p, CRON)["version"], crate::VERSION);
}

#[test]
fn TestOpenDatabaseSharesBusyTimeoutAndReadOnlyMode() {
    let d = Lab::new();
    for ro in [false, true] {
        let db = connect(&d.join("a"), ro).unwrap();
        assert_eq!(
            db.query_row("PRAGMA busy_timeout", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            15000
        );
        assert_eq!(
            db.execute_batch("CREATE TABLE IF NOT EXISTS r(i);INSERT INTO r VALUES(1)")
                .is_err(),
            ro
        );
    }
}

#[test]
fn TestApplySchemaRefusesBeforeAnySchemaMutation() {
    let d = Lab::new();
    let p = paths(&d);
    old(&p, CRON);
    let denied = Bundle {
        ddl: "DROP TABLE journeys",
        schema: 2,
        ..CRON
    };
    assert!(
        ensure_for_install(&p, denied, false)
            .unwrap_err()
            .contains("from schema 1 to 2")
    );
    assert_eq!(count(&p.cron, "SELECT count(*) FROM journeys"), 0);
    assert_eq!(
        count(&p.cron, "SELECT schema_version FROM plugin_schema"),
        1
    );
}

#[test]
fn TestEnsureAllPreflightsInstalledSchemasBeforeUpdatingAny() {
    let d = Lab::new();
    let p = paths(&d);
    pair(&p);
    let db = connect(&p.cron, false).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL; UPDATE plugin_schema SET schema_version=2")
        .unwrap();
    assert!(precheck(&p).unwrap_err().contains("newer than supported"));
    assert_eq!(version(&p, OPS)["version"], "old");
}

#[test]
fn TestEnsureAllRejectsAReadOnlyDatabaseBeforeUpdatingAny() {
    let d = Lab::new();
    let p = paths(&d);
    pair(&p);
    // A newer index needs a real migration, not just a new version label.
    let bump = Bundle {
        index: CRON.index + 1,
        ..CRON
    };
    fs::set_permissions(&p.cron, fs::Permissions::from_mode(0o400)).unwrap();
    assert!(preflight(&p, &[OPS, bump]).is_err());
    assert_eq!(version(&p, OPS)["version"], "old");
}

#[test]
fn TestEnsureRefusesANewerSchemaAgainstAHomeItDidNotInstall() {
    let d = Lab::new();
    let p = paths(&d);
    ensure(&p, CRON).unwrap();
    let bump = Bundle { schema: 2, ..CRON };
    assert!(ensure(&p, bump).unwrap_err().contains("did not install"));
    assert_eq!(
        count(&p.cron, "SELECT schema_version FROM plugin_schema"),
        1
    );
    ensure_for_install(&p, bump, true).unwrap();
    assert_eq!(
        count(&p.cron, "SELECT schema_version FROM plugin_schema"),
        2
    );
}

#[test]
fn TestEnsureAllConvergesMixedVersionsOnNextStartup() {
    let d = Lab::new();
    let p = paths(&d);
    pair(&p);
    ensure(&p, OPS).unwrap();
    assert_eq!(version(&p, OPS)["version"], crate::VERSION);
    assert_eq!(version(&p, CRON)["version"], "old");
    precheck(&p).unwrap();
    for b in [CRON, OPS] {
        assert_eq!(version(&p, b)["version"], crate::VERSION)
    }
}

#[test]
fn TestEnsureHoldsBothKindsOfStagingLock() {
    let d = Lab::new();
    let p = paths(&d);
    mkdir(&p.plugins).unwrap();
    for kind in ["schema-preflight", "bundle"] {
        staged(&p, OPS, kind, |dir| {
            let f = fs::File::open(dir.join(".held")).unwrap();
            assert!(matches!(
                f.try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ));
            Ok(())
        })
        .unwrap();
    }
}

#[test]
fn TestPreflightFinishesOnAClosedWalDatabaseLargerThanOneBackupStep() {
    let d = Lab::new();
    let p = paths(&d);
    pair(&p);
    // A WAL database of more than 100 pages, no open connection, and an
    // empty -wal left on disk. Opened with readonly_shm, an incremental
    // backup restarted at every step and never ended.
    let file = p.plugins.join(OPS.name).join(format!("{}.db", OPS.name));
    Connection::open(&file)
        .unwrap()
        .execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE filler(b BLOB);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<300)
             INSERT INTO filler SELECT zeroblob(4000) FROM n;",
        )
        .unwrap();
    fs::write(format!("{}-wal", file.display()), b"").unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let q = p.clone();
    std::thread::spawn(move || tx.send(precheck(&q)).unwrap());
    rx.recv_timeout(std::time::Duration::from_secs(30))
        .expect("preflight did not finish within 30 s")
        .unwrap();
    assert_eq!(count(&file, "SELECT count(*) FROM filler"), 300);
}

#[test]
fn TestAVersionOnlyUpdateRelabelsTheManifestWithoutTouchingTheDatabase() {
    let d = Lab::new();
    let p = paths(&d);
    pair(&p);
    // Same schema and index, older version label. A read-only database file
    // proves no write, copy or migration path is taken.
    let files = [OPS, CRON].map(|b| p.plugins.join(b.name).join(format!("{}.db", b.name)));
    let before = files.clone().map(|f| fs::read(f).unwrap());
    for f in &files {
        fs::set_permissions(f, fs::Permissions::from_mode(0o400)).unwrap();
    }
    precheck(&p).unwrap();
    for (f, bytes) in files.iter().zip(before) {
        assert_eq!(fs::read(f).unwrap(), bytes);
    }
    for b in [OPS, CRON] {
        assert_eq!(version(&p, b)["version"], crate::VERSION);
        let dir = p.plugins.join(b.name);
        assert!(verified(&dir, b, false).unwrap());
    }
    assert!(fs::read_dir(&p.plugins).unwrap().all(|e| {
        !e.unwrap()
            .file_name()
            .to_string_lossy()
            .contains("schema-preflight")
    }));
}
