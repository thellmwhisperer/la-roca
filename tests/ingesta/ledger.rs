use super::*;
#[path = "lab.rs"]
mod lab;
use lab::Home;
const ROWS: &str = "synthetic-rows";
const DEST: &str = "synthetic-destination";
fn ledger(h: &Home) -> Connection {
    Connection::open(h.file("plugin.db", [])).unwrap()
}
fn prepare(db: &Connection) {
    prepare_schema(db, "synthetic", 1, 2).unwrap();
    db.execute_batch(
        r##"CREATE TABLE destination_rows (id TEXT PRIMARY KEY, payload TEXT NOT NULL)"##,
    )
    .unwrap();
    prepare_ledger(db, DEST, "destination_rows").unwrap();
}
fn batch<'a>(name: &'a str, id: &'a str) -> Batch<'a> {
    let (table, destination) = if name == ROWS {
        ("rows", "rows")
    } else {
        ("memories", "destination_rows")
    };
    Batch {
        migration: name,
        id,
        source: "core",
        table,
        destination,
    }
}
fn commit(db: &Connection, b: &Batch<'_>) {
    prepare_ledger(db, b.migration, b.destination).unwrap();
    b.atomic(db, |tx| {
        if b.migration == DEST {
            tx.execute(
                r##"INSERT INTO destination_rows VALUES ('20', 'committed')"##,
                [],
            )
            .map_err(err)?;
        }
        b.membership(tx, "10", "20", &"a".repeat(64))?;
        b.commit(tx, 1, &"b".repeat(64), "10")?;
        Ok(true)
    })
    .unwrap();
}
fn counts(db: &Connection, n: i64) {
    for table in [
        "migration_batches",
        "custody_memberships",
        "destination_rows",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            n,
            "{table}"
        );
    }
}
fn status(db: &Connection, name: &str) -> String {
    declaration(db, name).unwrap().unwrap().1
}
#[test]
fn TestPrepareIsIdempotentAndASchemaUpgradeReturnsToPrepared() {
    let h = Home::new();
    let db = ledger(&h);
    prepare(&db);
    prepare_schema(&db, "synthetic", 1, 2).unwrap();
    let current = db
        .query_row(
            "SELECT plugin_name,schema_version,index_version FROM plugin_schema",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(current, ("synthetic".to_owned(), 1, 2));
    commit(&db, &batch(ROWS, "001"));
    seal(&db, ROWS, &"d".repeat(64), false).unwrap();
    prepare_schema(&db, "synthetic", 1, 2).unwrap();
    assert_eq!(status(&db, ROWS), "verified");
    prepare_schema(&db, "synthetic", 2, 2).unwrap();
    assert_eq!(installed_version(&db).unwrap(), Some(2));
    assert_eq!(status(&db, ROWS), "prepared");
    assert!(
        db.query_row(
            "SELECT verification_digest FROM plugin_migrations WHERE migration=?",
            [ROWS],
            |r| r.get::<_, Option<String>>(0)
        )
        .unwrap()
        .is_none()
    );
    seal(&db, ROWS, &"a".repeat(64), false).unwrap();
}
#[test]
fn TestABatchNamesAnAbsentLedgerAndLeavesForeignKeysAsItFoundThem() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    let b = batch(ROWS, "core-rows-0001");
    assert!(
        b.atomic(&db, |_| Ok(true))
            .unwrap_err()
            .contains("plugin migration ledger is absent")
    );
    prepare(&db);
    commit(&db, &b);
    assert!(
        !db.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, bool>(0))
            .unwrap()
    );
}
#[test]
fn TestInterruptedBatchIsAbsentAndTheSameBatchResumes() {
    let db = Connection::open_in_memory().unwrap();
    prepare(&db);
    let b = batch(DEST, "batch-1");
    b.atomic(&db, |tx| {
        assert_eq!(
            tx.query_row(
                r##"SELECT migration_state FROM plugin_migrations WHERE migration = ?"##,
                [DEST],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "batch-in-progress"
        );
        tx.execute(
            r##"INSERT INTO destination_rows VALUES ('20', 'interrupted')"##,
            [],
        )
        .map_err(err)?;
        b.membership(tx, "10", "20", &"a".repeat(64))?;
        Ok(false)
    })
    .unwrap();
    assert_eq!(status(&db, DEST), "prepared");
    counts(&db, 0);
    commit(&db, &b);
    counts(&db, 1);
    assert_eq!(status(&db, DEST), "batch-in-progress");
    assert!(b.atomic(&db, |_| Ok(true)).is_err());
    assert_eq!(
        receipt(&db, DEST, b.id).unwrap(),
        Some((
            "core".into(),
            "memories".into(),
            1,
            "b".repeat(64),
            "10".into()
        ))
    );
    assert_eq!(receipt(&db, DEST, "absent").unwrap(), None);
}
#[test]
fn TestOnlyVerifiedDatabasesAreCutoverEligible() {
    let h = Home::new();
    let db = ledger(&h);
    let path = h.0.join("plugin.db");
    prepare(&db);
    prepare_ledger(&db, ROWS, "rows").unwrap();
    assert_eq!(state(&path, ROWS).as_deref(), Some("prepared"));
    assert!(seal(&db, ROWS, &"c".repeat(64), false).is_err());
    commit(&db, &batch(ROWS, "first"));
    seal(&db, ROWS, &"c".repeat(64), false).unwrap();
    assert_eq!(state(&path, ROWS).as_deref(), Some("verified"));
    assert!(batch(ROWS, "late").begin(&db).is_err());
}
#[test]
fn TestTwoNamedMigrationsAdvanceIndependently() {
    let h = Home::new();
    let db = ledger(&h);
    prepare(&db);
    commit(&db, &batch(ROWS, "common"));
    seal(&db, ROWS, &"c".repeat(64), false).unwrap();
    assert!(seal(&db, DEST, &"d".repeat(64), false).is_err());
    seal(&db, DEST, &"a".repeat(64), true).unwrap();
    assert!(seal(&db, ROWS, &"b".repeat(64), true).is_err());
    let listed = db
        .prepare("SELECT migration,migration_state FROM plugin_migrations ORDER BY migration")
        .unwrap()
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        listed,
        [
            (DEST.into(), "verified-empty".into()),
            (ROWS.into(), "verified".into())
        ]
    );
    for (name, expected) in listed {
        assert_eq!(state(&h.0.join("plugin.db"), &name), Some(expected));
    }
    assert!(batch(ROWS, "later").begin(&db).is_err());
    commit(&db, &batch(DEST, "common"));
    for (name, want) in [(ROWS, "verified"), (DEST, "batch-in-progress")] {
        assert_eq!(status(&db, name), want);
        for table in ["migration_batches", "custody_memberships"] {
            assert_eq!(
                db.query_row(
                    &format!(
                        "SELECT count(*) FROM {table} WHERE migration=? AND batch_id='common'"
                    ),
                    [name],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
                1
            );
        }
    }
}
#[test]
fn TestAMigrationCannotWriteIntoAnotherDestination() {
    let db = Connection::open_in_memory().unwrap();
    prepare(&db);
    let b = batch(DEST, "trespass-0001");
    let result = b.atomic(&db, |tx| {
        b.membership_into(tx, "1", "rows", "1", &"a".repeat(64))?;
        Ok(true)
    });
    assert!(result.unwrap_err().contains("owns destination"));
    counts(&db, 0);
}
#[test]
fn TestAKilledProcessResumesTheSameBatch() {
    let b = batch(DEST, "crash");
    if std::env::var("ROCA_LEDGER_CRASH_CHILD").as_deref() == Ok("1") {
        let db =
            Connection::open_with_flags("plugin.db", rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
                .unwrap();
        let tx = db.unchecked_transaction().unwrap();
        b.begin(&tx).unwrap();
        tx.execute(
            r##"INSERT INTO destination_rows VALUES ('20', 'interrupted')"##,
            [],
        )
        .unwrap();
        b.membership(&tx, "10", "20", &"a".repeat(64)).unwrap();
        std::process::exit(1);
    }
    let h = Home::new();
    let db = ledger(&h);
    prepare(&db);
    drop(db);
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env("ROCA_LEDGER_CRASH_CHILD", "1")
        .env("HOME", &h.0)
        .env("TMPDIR", &h.0)
        .current_dir(&h.0)
        .arg("TestAKilledProcessResumesTheSameBatch")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    let db = Connection::open(h.0.join("plugin.db")).unwrap();
    counts(&db, 0);
    assert_eq!(status(&db, DEST), "prepared");
    commit(&db, &b);
    counts(&db, 1);
}
#[test]
fn TestALegacyLedgerAdoptsNamedMigrationsIdempotently() {
    let db = Connection::open_in_memory().unwrap();
    let d = "e".repeat(64);
    db.execute_batch(r##"
CREATE TABLE plugin_schema (
  singleton           INTEGER PRIMARY KEY CHECK (singleton = 1),
  plugin_name         TEXT NOT NULL UNIQUE,
  schema_version      INTEGER NOT NULL CHECK (schema_version > 0),
  index_version       INTEGER NOT NULL CHECK (index_version >= 0),
  migration_state     TEXT NOT NULL CHECK (migration_state IN ('prepared', 'batch-in-progress', 'verified')),
  verification_digest TEXT,
  prepared_at         TEXT NOT NULL DEFAULT (datetime('now')),
  verified_at         TEXT,
  updated_at          TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE migration_batches (
  batch_id            TEXT PRIMARY KEY,
  source_database     TEXT NOT NULL,
  source_table        TEXT NOT NULL,
  row_count           INTEGER NOT NULL CHECK (row_count >= 0),
  canonical_digest    TEXT NOT NULL,
  high_water_mark     TEXT NOT NULL,
  committed_at        TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE custody_memberships (
  source_database     TEXT NOT NULL,
  source_table        TEXT NOT NULL,
  source_key          TEXT NOT NULL,
  destination_table   TEXT NOT NULL,
  destination_key     TEXT NOT NULL,
  canonical_digest    TEXT NOT NULL,
  batch_id            TEXT NOT NULL REFERENCES migration_batches(batch_id)
                        DEFERRABLE INITIALLY DEFERRED,
  PRIMARY KEY (source_database, source_table, source_key)
);
CREATE INDEX custody_memberships_destination
  ON custody_memberships(destination_table, destination_key);
"##).unwrap();
    db.execute(r##"INSERT INTO plugin_schema (singleton, plugin_name, schema_version, index_version, migration_state)
			VALUES (1, 'synthetic', 1, 0, 'prepared')"##,[]).unwrap();
    db.execute(
        &[
            r##"INSERT INTO migration_batches
			(batch_id, source_database, source_table, row_count, canonical_digest, high_water_mark)
			VALUES ('legacy-0001', 'core', 'rows', 1, '"##,
            &d,
            r##"', '1')"##,
        ]
        .concat(),
        [],
    )
    .unwrap();
    db.execute(
        &[
            r##"INSERT INTO custody_memberships
			(source_database, source_table, source_key, destination_table, destination_key,
			 canonical_digest, batch_id)
			VALUES ('core', 'rows', '1', 'rows', '1', '"##,
            &d,
            r##"', 'legacy-0001')"##,
        ]
        .concat(),
        [],
    )
    .unwrap();
    for _ in 0..2 {
        prepare_schema(&db, "synthetic", 1, 0).unwrap();
    }
    assert_eq!(
        db.query_row(r##"SELECT migration FROM custody_memberships"##, [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap(),
        ""
    );
    prepare_ledger(&db, ROWS, "rows").unwrap();
    assert!(seal(&db, ROWS, &"c".repeat(64), false).is_err());
    commit(&db, &batch(ROWS, "new"));
    seal(&db, ROWS, &"c".repeat(64), false).unwrap();
    for table in ["custody_memberships", "migration_batches"] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            2
        );
    }
}
