#![allow(non_snake_case)]
use super::*;
use crate::memory::service_tests::Lab;

fn blank() -> Lab {
    let p = Lab::empty();
    fs::create_dir_all(p.ops.parent().unwrap()).unwrap();
    fs::create_dir_all(p.corpus.parent().unwrap()).unwrap();
    bundles::schema(&p.ops, bundles::OPS).unwrap();
    for (path, provenance) in [
        (&p.db, ""),
        (
            &p.corpus,
            ",provenance TEXT NOT NULL DEFAULT 'harvest-file'",
        ),
    ] {
        Connection::open(path).unwrap().execute_batch(&format!("CREATE TABLE memories(id INTEGER PRIMARY KEY,layer TEXT NOT NULL,content TEXT NOT NULL,metadata TEXT DEFAULT '{{}}',origin TEXT NOT NULL DEFAULT 'agent',source_agent TEXT,source_model TEXT,source_surface TEXT,source_session TEXT,source_sequence INTEGER,project TEXT,status TEXT DEFAULT 'active',supersedes INTEGER,created_at TEXT DEFAULT '2026-08-01'{provenance})")).unwrap();
    }
    p
}
fn existing(p: &Paths, n: i64) {
    Connection::open(&p.ops).unwrap().execute("WITH RECURSIVE rows(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM rows WHERE i+1<?)
 INSERT INTO memories(layer,content,metadata,origin,status,created_at) SELECT 'handoff','existing ops '||i,'{}','agent','active','2026-08-04 00:00:00' FROM rows",[n]).unwrap();
}
fn small() -> Lab {
    let p = blank();
    p.core().execute_batch("INSERT INTO memories(id,layer,content) VALUES (10,'project','shared alpha'),(11,'project','shared alpha'),(12,'project','core beta'),(13,'project','core gamma')").unwrap();
    Connection::open(&p.corpus).unwrap().execute_batch("INSERT INTO memories(id,layer,content,origin) VALUES(1,'project','shared alpha','agent'),(2,'project','shared alpha','agent'),(3,'project','corpus delta','cron')").unwrap();
    existing(&p, 1);
    p
}
fn ops(p: &Paths) -> Connection {
    connect(&p.ops, false).unwrap()
}
fn value(db: &Connection, sql: &str) -> String {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}
fn population(db: &Connection, members: i64, physical: i64) {
    for (table, n) in [
        (
            "custody_memberships WHERE migration='data2-memory-custody'",
            members,
        ),
        ("memory_records", physical),
        ("memory_records_fts_docsize", physical),
    ] {
        assert_eq!(count(db, table).unwrap(), n, "{table}");
    }
}
fn verified(p: &Paths, members: i64, physical: i64) -> String {
    assert_eq!(
        state(&p.ops, MEMORY).unwrap(),
        if members == 0 {
            "verified-empty"
        } else {
            "verified"
        }
    );
    let db = ops(p);
    population(&db, members, physical);
    let digest = value(
        &db,
        "SELECT verification_digest FROM plugin_migrations WHERE migration='data2-memory-custody'",
    );
    assert!(!digest.is_empty());
    digest
}
fn carry(p: &Paths, batch: usize) {
    let snapshots = import_memories(p, &|_| Ok(()), batch).unwrap();
    assert_eq!(snapshots.len(), 3);
}
fn times(p: &Paths) -> BTreeMap<String, std::time::SystemTime> {
    fs::read_dir(p.data.join("backups/data-split"))
        .unwrap()
        .map(|f| {
            let f = f.unwrap();
            (
                f.file_name().into_string().unwrap(),
                f.metadata().unwrap().modified().unwrap(),
            )
        })
        .collect()
}
#[test]
fn TestDATA2MovesEveryMemoryIdentityIntoVerifiedOpsShadowCustody() {
    let p = blank();
    p.core().execute_batch("WITH RECURSIVE rows(i) AS(SELECT 0 UNION ALL SELECT i+1 FROM rows WHERE i<2113)
 INSERT INTO memories(id,layer,content,metadata,created_at,supersedes)
 SELECT 9346+i,'project',
 CASE WHEN i<1035 THEN printf('duplicate dupmarker%03d',CASE WHEN i<27 THEN i/9 ELSE 3+(i-27)/8 END) ELSE 'unique-core-'||i END,
 CASE WHEN i<1035 THEN '{}' ELSE json_object('core',i) END,'2026-08-02 00:00:00', CASE WHEN i=2113 THEN 11458 END FROM rows").unwrap();
    let corpus = Connection::open(&p.corpus).unwrap();
    corpus
        .execute("ATTACH ? AS source", [p.db.to_string_lossy()])
        .unwrap();
    corpus.execute_batch("INSERT INTO memories(id,layer,content,metadata,created_at) SELECT id-9345,layer,content,metadata,created_at FROM source.memories WHERE id<9346+166;
 INSERT INTO memories(id,layer,content,metadata,created_at) SELECT 167,layer,content,'{\"divergent\":true}',created_at FROM source.memories WHERE id=9346+1035;
 WITH RECURSIVE rows(i) AS (SELECT 167 UNION ALL SELECT i+1 FROM rows WHERE i<480)
 INSERT INTO memories(id,layer,content,metadata,origin,created_at) SELECT i+1,'project','unique-corpus-'||i,json_object('corpus',i),'cron','2026-08-03 00:00:00' FROM rows;
 DETACH source").unwrap();
    existing(&p, 25);
    carry(&p, 73);
    let digest = verified(&p, 2620, 2454);
    let db = ops(&p);
    for (table, n) in [
        ("memories", 25),
        (
            "memory_compatibility c JOIN memories m ON c.source_database='plugin:roca-ops' AND c.id=m.id AND c.content=m.content",
            25,
        ),
        (
            "(SELECT DISTINCT physical_id FROM memory_compatibility WHERE source_database='core')",
            2114,
        ),
        (
            "(SELECT physical_id FROM memory_compatibility GROUP BY physical_id HAVING COUNT(DISTINCT source_database)>1)",
            166,
        ),
        (
            "memory_compatibility WHERE source_database='core' AND content='duplicate dupmarker000'",
            9,
        ),
        (
            "memory_compatibility WHERE source_database='plugin:roca-corpus' AND content='duplicate dupmarker000'",
            9,
        ),
        (
            "(SELECT DISTINCT physical_id FROM memory_compatibility WHERE content='duplicate dupmarker000')",
            9,
        ),
        (
            "memory_records_fts f JOIN memory_compatibility c ON c.physical_id=f.rowid WHERE memory_records_fts MATCH 'dupmarker000'",
            18,
        ),
        (
            "memory_compatibility WHERE source_database='core' AND id=9346",
            1,
        ),
        (
            "memory_compatibility WHERE source_database='plugin:roca-corpus' AND id=1 AND provenance='harvest-file'",
            1,
        ),
        (
            "(SELECT DISTINCT physical_id FROM memory_compatibility WHERE content='unique-core-1035')",
            2,
        ),
        (
            "memory_compatibility WHERE source_database='core' AND supersedes=11458",
            1,
        ),
    ] {
        assert_eq!(count(&db, table).unwrap(), n, "{table}")
    }
    assert_eq!(count(&p.core(), "memories").unwrap(), 2114);
    assert_eq!(count(&corpus, "memories").unwrap(), 481);
    let before = times(&p);
    carry(&p, 73);
    assert_eq!(times(&p), before);
    assert_eq!(verified(&p, 2620, 2454), digest);
}
fn interrupted(stop: &str) -> Lab {
    let p = small();
    let db = ops(&p);
    db.execute_batch(&format!("CREATE TRIGGER interrupt BEFORE INSERT ON custody_memberships WHEN NEW.source_database='core' AND NEW.source_key='{stop}' BEGIN SELECT RAISE(ABORT,'synthetic stop'); END")).unwrap();
    let e = import_memories(&p, &|_| Ok(()), 2).err().unwrap();
    assert!(e.contains("synthetic stop"), "{e}");
    db.execute_batch("DROP TRIGGER interrupt").unwrap();
    assert_eq!(
        value(
            &db,
            "SELECT migration_state FROM plugin_migrations WHERE migration='data2-memory-custody'"
        ),
        "batch-in-progress"
    );
    assert_eq!(times(&p).len(), 3);
    p
}
#[test]
fn TestDATA2ResumesAfterACommittedBatchWithoutHalfRows() {
    let p = interrupted("12");
    let db = ops(&p);
    assert_eq!(count(&db, "migration_batches").unwrap(), 2);
    assert_eq!(count(&db, "custody_memberships").unwrap(), 3);
    assert_eq!(count(&db, "memory_records").unwrap(), 3);
    let before = times(&p);
    p.core().execute_batch("UPDATE memories SET content='rewritten' WHERE id=10; DELETE FROM memories WHERE id=11; INSERT INTO memories(id,layer,content) VALUES (14,'project','new')").unwrap();
    carry(&p, 2);
    verified(&p, 8, 6);
    assert_eq!(before, times(&p));
    assert_eq!(count(&db,"memory_compatibility WHERE source_database='core' AND id IN (10,11) AND content='shared alpha'").unwrap(),2);
    assert_eq!(
        count(
            &db,
            "memory_records_fts WHERE memory_records_fts MATCH 'rewritten'"
        )
        .unwrap(),
        0
    );
}
#[test]
fn TestDATA2ResumesWithoutRefreezingAMatchingSnapshot() {
    let p = interrupted("12");
    let before = times(&p);
    let log = std::cell::RefCell::new(Vec::new());
    import_memories(
        &p,
        &|s| {
            log.borrow_mut().push(s);
            Ok(())
        },
        2,
    )
    .unwrap();
    let log = log.into_inner();
    for source in [OPS, CORE, CORPUS] {
        let prefix = format!("stage=data2-snapshot source={source} detail=reusing the existing");
        assert_eq!(
            log.iter().filter(|s| s.starts_with(&prefix)).count(),
            1,
            "{log:?}"
        );
    }
    assert_eq!(times(&p), before);
    verified(&p, 8, 6);
}
#[test]
fn TestDATA2KeepsTheVerifiedSnapshotWhenAReplacementFails() {
    let p = interrupted("10");
    let path = p
        .data
        .join("backups/data-split/.core-schema6-index2.snapshot.db");
    let before = fs::read(&path).unwrap();
    p.core().execute_batch("DROP TABLE memories").unwrap();
    assert!(freeze(CORE, &p.db, &path).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(times(&p).keys().all(|name| !name.ends_with(".partial")));
}
#[test]
fn TestDATA2VerifiedCustodyRejectsMissingSnapshot() {
    for p in [blank(), small()] {
        carry(&p, 250);
        let file = p
            .data
            .join("backups/data-split/.core-schema6-index2.snapshot.db");
        fs::remove_file(&file).unwrap();
        let e = import_memories(&p, &|_| Ok(()), 250).err().unwrap();
        assert!(
            e.contains("verified core memory snapshot is missing"),
            "{e}"
        );
        assert!(!file.exists());
    }
}

#[test]
fn TestDATA2ImportsAfterBatchSpillsInDeleteJournalMode() {
    let p = blank();
    let db = Connection::open(&p.ops).unwrap();
    let mode = || value(&db, "PRAGMA journal_mode");
    assert_eq!(mode(), "delete");
    db.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<250)
 INSERT INTO memories(layer,content,origin,created_at) SELECT 'project',? || i,'agent','2026-01-01' FROM n",
        ["custody payload ".repeat(2048)],
    )
    .unwrap();
    prepare_ledger(&db, MEMORY, "memory_records").unwrap();
    let sources = [(OPS, &p.ops), (CORE, &p.db), (CORPUS, &p.corpus)]
        .map(|(s, path)| snapshot(&p, s, path, false, &|_| Ok(())).unwrap());
    import(&db, &sources, &|_| Ok(()), 250).unwrap();
    assert_eq!(mode(), "delete");
    assert_eq!(state(&p.ops, MEMORY).as_deref(), Some("verified"));
    population(&db, 250, 250);
}
fn empty_verified(p: &Paths, id: i64) {
    carry(p, 250);
    let first = verified(p, 0, 0);
    carry(p, 250);
    assert_eq!(verified(p, 0, 0), first);
    connect(&p.db,false).unwrap().execute("INSERT INTO memories(id,layer,content) VALUES(?,'project','written after empty verification')",[id]).unwrap();
    carry(p, 250);
    assert_eq!(verified(p, 0, 0), first);
}
#[test]
fn TestDATA2VerifiesAVirginHomeWithNothingToCarry() {
    empty_verified(&blank(), 7)
}
#[test]
fn TestDATA2VerifiesEmptyMemoriesBesideAnUnrelatedPluginBatch() {
    let p = blank();
    let db = ops(&p);
    let batch = Batch {
        migration: "other",
        id: "other-batch",
        source: CORE,
        table: "records",
        destination: "legacy_records",
    };
    prepare_ledger(&db, batch.migration, batch.destination).unwrap();
    batch
        .atomic(&db, |tx| {
            batch.membership(tx, "1", "1", "digest")?;
            batch.commit(tx, 1, "digest", "1")?;
            Ok(true)
        })
        .unwrap();
    empty_verified(&p, 3);
    assert_eq!(count(&db, "custody_memberships").unwrap(), 1);
}
#[test]
fn TestDATA2CustodyQueriesSeekTheDestinationIndex() {
    let p = small();
    carry(&p, 250);
    let db = ops(&p);
    let digest = value(&db, "SELECT canonical_digest FROM memory_records LIMIT 1");
    for (sql, args, aliases) in [
        (format!("SELECT count(*) FROM {ORPHANS}"), vec![], vec!["m"]),
        (
            EXISTING.to_owned(),
            vec![MEMORY, &digest, CORE, MEMORY, CORE],
            vec!["m", "c"],
        ),
    ] {
        let mut stmt = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let plans = stmt
            .query_map(params_from_iter(args), |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for a in aliases {
            assert!(
                !plans.iter().any(|s| s.starts_with(&format!("SCAN {a} "))),
                "{plans:?}"
            );
            assert!(
                plans.iter().any(|s| s.starts_with(&format!("SEARCH {a} "))
                    && s.contains("custody_memberships_migration_destination")
                    && s.contains("destination_key=?")),
                "{plans:?}"
            );
        }
    }
}
#[test]
fn TestDATA2ResumeAliasesAMemoryTheExactPayloadGuardRefuses() {
    let p = blank();
    p.core()
        .execute_batch("INSERT INTO memories(id,layer,content) VALUES(1,'project','core alpha')")
        .unwrap();
    existing(&p, 1);
    carry(&p, 250);
    verified(&p, 2, 2);
    let db = ops(&p);
    let keys="provenance layer content metadata origin source_agent source_model source_surface source_session source_sequence project status supersedes expires_at".split_whitespace().map(|k|format!("typeof({k}), CASE WHEN typeof({k})='text' THEN CAST({k} AS BLOB) ELSE {k} END")).collect::<Vec<_>>().join(",");
    db.execute_batch(&format!("CREATE UNIQUE INDEX idx_memory_records_exact_payload ON memory_records(roca_payload_hash({keys}));
 INSERT INTO memories(layer,content,origin,created_at) VALUES('handoff','existing ops 0','agent','2026-09-01 00:00:00');
 UPDATE plugin_migrations SET migration_state='prepared' WHERE migration='data2-memory-custody'")).unwrap();
    fs::remove_dir_all(p.data.join("backups/data-split")).unwrap();
    carry(&p, 250);
    verified(&p, 3, 2);
    assert_eq!(count(&db,"(SELECT DISTINCT destination_key FROM custody_memberships WHERE migration='data2-memory-custody' AND source_database='plugin:roca-ops' AND source_key IN ('1','2'))").unwrap(),1);
}
#[test]
fn TestAuditRemovalPreservesCustodyAndRetriesLedgerFailure() {
    for fail in [false, true] {
        let p = small();
        carry(&p, 250);
        let digest = verified(&p, 8, 6);
        let db = ops(&p);
        db.execute_batch(
            "UPDATE plugin_schema SET schema_version=4;
 CREATE TABLE call_history(id TEXT PRIMARY KEY,record_json TEXT);
 CREATE INDEX idx_call_history_timestamp ON call_history(record_json);
 INSERT INTO call_history VALUES('expired','{}');
 CREATE TABLE call_history_segments(source_file TEXT PRIMARY KEY);
 INSERT INTO call_history_segments VALUES('expired.jsonl');
 CREATE TABLE call_history_state(singleton INTEGER PRIMARY KEY);
 INSERT INTO call_history_state VALUES(1);
 CREATE TABLE operator_state(value TEXT);
 INSERT INTO operator_state VALUES('preserved');",
        )
        .unwrap();
        let check = |version| {
            assert_eq!(
                count(&db, "sqlite_master WHERE name GLOB '*call_history*'").unwrap(),
                0
            );
            assert_eq!(
                count(
                    &db,
                    &format!("plugin_schema WHERE schema_version={version} AND index_version=2")
                )
                .unwrap(),
                1
            );
            assert_eq!(
                count(&db, "operator_state WHERE value='preserved'").unwrap(),
                1
            );
            population(&db, 8, 6);
        };
        let apply = || bundles::schema(&p.ops, bundles::OPS);
        if fail {
            db.execute_batch("CREATE TRIGGER fail_audit_upgrade BEFORE UPDATE ON plugin_schema BEGIN SELECT RAISE(ABORT,'synthetic ledger failure'); END").unwrap();
            assert!(apply().unwrap_err().contains("synthetic ledger failure"));
            check(4);
            db.execute_batch("DROP TRIGGER fail_audit_upgrade").unwrap();
        }
        for _ in 0..2 {
            apply().unwrap();
            check(6);
            assert_eq!(count(&db,"plugin_migrations WHERE migration_state<>'prepared' OR verification_digest IS NOT NULL").unwrap(),0);
        }
        carry(&p, 250);
        assert_eq!(verified(&p, 8, 6), digest);
        integrity(&db).unwrap();
    }
}
