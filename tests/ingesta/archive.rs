use super::*;
use crate::port_lab::Lab;

fn destination(h: &Lab) -> Connection {
    let path = h.join("destination.db");
    bundles::schema(&path, bundles::CORPUS).unwrap();
    connect(&path, false).unwrap()
}
fn origin(source: &'static str, p: &Path) -> Snapshot {
    Snapshot {
        source,
        db: connect(p, true).unwrap(),
        hash: hash_file(p).unwrap(),
    }
}
fn frozen(h: &Lab, source: &'static str, seed: impl FnOnce(&Connection)) -> Snapshot {
    let path = h.join(source.replace(':', "-"));
    let db = Connection::open(&path).unwrap();
    sqlite_functions(&db).unwrap();
    db.execute_batch(include_str!("../../src/db/schema/schema.sql"))
        .unwrap();
    seed(&db);
    drop(db);
    origin(source, &path)
}
fn seed(db: &Connection, id: &str, title: &str) {
    db.execute(
        r##"INSERT INTO sessions
		(session_id, source_agent, source_surface, project, started_at, title, metadata)
		VALUES (?, 'synthetic-agent', 'synthetic-cli', 'synthetic-project',
		        '2026-08-15T00:00:00Z', ?, '{}')"##,
        (id, title),
    )
    .unwrap();
}
fn exchange(db: &Connection, id: i64, session: &str, n: i64, q: &str, a: &str) {
    db.execute(
        r##"INSERT INTO exchanges
		(id, session_id, exchange_number, human_text, agent_text, model, provider)
		VALUES (?, ?, ?, ?, ?, 'synthetic-model', 'synthetic-provider')"##,
        params![id, session, n, q, a],
    )
    .unwrap();
}
fn file(db: &Connection, path: &str, fingerprint: &str) {
    db.execute(
        r##"INSERT INTO ingest_file_state
		(path, source_kind, source_agent, project, fingerprint, last_synced_at, metadata)
		VALUES (?, 'synthetic-kind', 'synthetic-agent', 'synthetic-project', ?,
		        '2026-08-15T00:00:00Z', '{}')"##,
        (path, fingerprint),
    )
    .unwrap();
}
fn original(db: &Connection) {
    seed(db, "exact", "exact title");
    seed(db, "divergent", "core divergent");
    seed(db, "core-only", "coreonly title");
    exchange(db, 1, "exact", 1, "exact question", "exactanswer");
    exchange(db, 2, "divergent", 1, "question", "core answer");
    exchange(db, 3, "divergent", 2, "core extra", "core extra answer");
    exchange(db, 4, "core-only", 1, "core only", "core only answer");
    db.execute_batch(
        r##"INSERT INTO tool_uses
		(id, session_id, exchange_number, tool_name, tool_params_summary,
		 had_error, error_message, initiative_type) VALUES
		(10, 'exact', 1, 'Read', 'shared params', 0, NULL, 'responsive'),
		(11, 'exact', 1, 'Read', 'shared params', 0, NULL, 'responsive'),
		(12, 'divergent', 1, 'Write', 'core params', 0, NULL, 'proactive')"##,
    )
    .unwrap();
    db.execute_batch(
        r##"INSERT INTO thinking_blocks
		(id, session_id, exchange_number, position_in_session, depth, caution_ratio,
		 word_count, is_after_compaction, full_text) VALUES
		(1, 'exact', 1, 1.0, 'medium', 0.1, 2, 0, 'sharedthought'),
		(2, 'divergent', 1, 1.0, 'deep', 0.2, 2, 0, 'core thought')"##,
    )
    .unwrap();
    file(db, "/shared/transcript", "core-older");
    file(db, "/core/transcript", "core-only");
}
fn existing(db: &Connection) {
    seed(db, "exact", "exact title");
    seed(db, "divergent", "corpus divergent");
    seed(db, "corpus-only", "corpus only");
    exchange(db, 100, "exact", 1, "exact question", "exactanswer");
    exchange(db, 101, "divergent", 1, "question", "corpus answer");
    exchange(
        db,
        102,
        "divergent",
        3,
        "corpus extra",
        "corpus extra answer",
    );
    db.execute_batch(
        r##"INSERT INTO tool_uses
		(id, session_id, exchange_number, tool_name, tool_params_summary,
		 had_error, error_message, initiative_type) VALUES
		(10, 'exact', 1, 'Different', 'colliding integer id', 1, 'synthetic error', 'responsive'),
		(99, 'exact', 1, 'Read', 'shared params', 0, NULL, 'responsive')"##,
    )
    .unwrap();
    db.execute_batch(
        r##"INSERT INTO thinking_blocks
		(id, session_id, exchange_number, position_in_session, depth, caution_ratio,
		 word_count, is_after_compaction, full_text) VALUES
		(1, 'exact', 1, 1.0, 'medium', 0.1, 2, 0, 'sharedthought')"##,
    )
    .unwrap();
    file(db, "/shared/transcript", "corpus-newer");
    file(db, "/corpus/transcript", "corpus-only");
}
fn verify_query(db: &Connection, q: &str, n: i64) {
    let observed: i64 = db.query_row(q, [], |row| row.get(0)).unwrap();
    assert_eq!(observed, n, "{q}");
}
fn family(v: &Value, t: &str, a: [i64; 4]) {
    assert_eq!(
        v["families"][t],
        json!({"identities":a[0],"physical_rows":a[1],"exact_aliases":a[2],"divergent_keys":a[3]})
    );
}
#[test]
fn TestMergePreservesAliasesDivergenceAndSourceScopedChildIdentity() {
    let h = Lab::new();
    let db = destination(&h);
    let a = frozen(&h, CORPUS, existing);
    let b = frozen(&h, CORE, original);
    let pair = [&a, &b];
    let report = merge(&db, &pair, 1).unwrap();
    assert!(!report["verification_digest"].as_str().unwrap().is_empty());
    for ((f, totals), rows) in TABLES
        .iter()
        .zip([
            [6, 5, 1, 1],
            [7, 6, 1, 1],
            [5, 3, 2, 0],
            [3, 2, 1, 0],
            [4, 4, 0, 0],
        ])
        .zip([4, 5, 3, 2, 3])
    {
        family(&report, f.0, totals);
        assert_eq!(count(&db, f.0).unwrap(), rows);
        let ledger:(String,String,String)=db.query_row("SELECT migration_state,destination_table,verification_digest FROM plugin_migrations WHERE migration=?",[f.migration()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(
            ledger,
            (
                "verified".into(),
                f.1.into(),
                report["ledger_digest"].as_str().unwrap().into()
            )
        );
    }
    for (q, n) in [
        (
            r##"SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'
		AND name IN ('session_versions_fts', 'exchange_versions_fts', 'thinking_block_versions_fts')"##,
            0,
        ),
        (
            r##"SELECT COUNT(*) FROM pragma_table_info('exchange_versions')
		WHERE name IN ('human_text', 'agent_text')"##,
            0,
        ),
        (
            r##"SELECT COUNT(*) FROM pragma_table_info('thinking_block_versions')
		WHERE name = 'full_text'"##,
            0,
        ),
        (
            r##"SELECT COUNT(*) FROM pragma_table_info('session_versions')
		WHERE name IN ('title', 'metadata')"##,
            0,
        ),
        (
            r##"SELECT COUNT(*) FROM pragma_table_info('tool_use_versions')
		WHERE name IN ('tool_params_summary', 'error_message')"##,
            0,
        ),
        (
            r##"SELECT COUNT(*) FROM sessions WHERE session_id = 'core-only'
		AND title = 'coreonly title'"##,
            1,
        ),
        (
            r##"SELECT COUNT(*) FROM exchanges WHERE session_id = 'divergent'
		AND exchange_number = 2 AND human_text = 'core extra'"##,
            1,
        ),
        (
            r##"SELECT COUNT(*) FROM exchanges WHERE session_id = 'divergent'
		AND exchange_number = 1 AND agent_text = 'core answer'"##,
            0,
        ),
        (
            r##"SELECT COUNT(*) FROM tool_uses WHERE session_id = 'divergent'
		AND tool_name = 'Write'"##,
            1,
        ),
        (
            r##"SELECT COUNT(*) FROM thinking_blocks WHERE session_id = 'divergent'
		AND full_text = 'core thought'"##,
            1,
        ),
        (
            r##"SELECT COUNT(*) FROM tool_use_version_memberships
		WHERE source_database = 'core' AND source_row_id IN (10, 11)
		  AND occurrence_ordinal IN (0, 1)"##,
            2,
        ),
        (
            r##"SELECT COUNT(DISTINCT version_digest)
		FROM tool_use_version_memberships
		WHERE tool_name = 'Read'"##,
            1,
        ),
        (
            r##"SELECT COUNT(*) FROM corpus_source_rows
		WHERE source_table IN ('tool_uses', 'thinking_blocks')
		  AND source_key IN ('1', '2', '10', '11')"##,
            0,
        ),
    ] {
        verify_query(&db, q, n);
    }
    let head: (String, String) = db
        .query_row(
            r##"SELECT v.fingerprint, h.source_database
		FROM ingest_file_state_heads AS h
		JOIN ingest_file_state_versions AS v USING (version_digest)
		WHERE h.path = '/shared/transcript'"##,
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(head, ("corpus-newer".into(), CORPUS.into()));
    let batches = count(&db, "migration_batches").unwrap();
    assert_eq!(
        merge(&db, &pair, 1).unwrap()["verification_digest"],
        report["verification_digest"]
    );
    assert_eq!(count(&db, "migration_batches").unwrap(), batches);
    let extra = frozen(&h, "plugin:additional-corpus", |_| {});
    assert!(
        merge(&db, &[&a, &b, &extra], 1)
            .unwrap_err()
            .contains("absent from the verified archive")
    );
}
fn alias(db: &Connection, id: &str) {
    seed(db, id, "same session");
    exchange(db, 1, id, 1, "same question", "same answer");
}
#[test]
fn TestMergeMaterializesExactSessionAliasesAsOneCurrentFact() {
    let h = Lab::new();
    let db = destination(&h);
    let a = frozen(&h, CORPUS, |db| alias(db, "corpus-canonical"));
    let b = frozen(&h, CORE, |db| alias(db, "core-alias"));
    import(&db, [&a, &b]).unwrap();
    assert_eq!(count(&db, "sessions").unwrap(), 1);
    assert_eq!(count(&db, "exchanges").unwrap(), 1);
    verify_query(
        &db,
        r##"SELECT COUNT(*) FROM exchanges
		WHERE session_id = 'corpus-canonical' AND exchange_number = 1"##,
        1,
    );
}
#[test]
fn TestMergeUsesDestinationSessionAsCurrentCanonical() {
    let h = Lab::new();
    let db = destination(&h);
    let a = frozen(&h, CORPUS, |_| {});
    let b = frozen(&h, CORE, |db| {
        seed(db, "core-alias", "same session");
        exchange(db, 1, "core-alias", 1, "question", "answer")
    });
    seed(&db, "destination-canonical", "same session");
    import(&db, [&a, &b]).unwrap();
    assert_eq!(count(&db, "sessions").unwrap(), 1);
    verify_query(
        &db,
        r##"SELECT COUNT(*) FROM sessions
		WHERE session_id = 'destination-canonical'"##,
        1,
    );
    verify_query(
        &db,
        r##"SELECT COUNT(*) FROM exchanges
		WHERE session_id = 'destination-canonical' AND exchange_number = 1"##,
        1,
    );
}
#[test]
fn TestMergeRejectsAnUnverifiedOrWritableSourceIdentity() {
    let h = Lab::new();
    let db = destination(&h);
    let mut a = frozen(&h, CORPUS, existing);
    let digest = std::mem::replace(&mut a.hash, "0".repeat(64));
    assert!(merge(&db, &[&a], 1).unwrap_err().contains("digest is"));
    a.hash = digest;
    let writable = Connection::open(a.db.path().unwrap()).unwrap();
    assert!(
        merge(&writable, &[&a], 1)
            .unwrap_err()
            .contains("writable destination")
    );
    fs::write(format!("{}-wal", a.db.path().unwrap()), "committed pages").unwrap();
    assert!(merge(&db, &[&a], 1).unwrap_err().contains("-wal sidecar"));
}
#[test]
fn TestMergeRefusesARawWriteAheadLogCopyAndTakesItsVacuumedClone() {
    let h = Lab::new();
    let db = destination(&h);
    let source = frozen(&h, CORPUS, |s| {
        s.execute_batch("PRAGMA journal_mode=WAL").unwrap();
        existing(s)
    });
    let wal = format!("{}-wal", source.db.path().unwrap());
    assert!(!fs::metadata(wal).is_ok_and(|m| m.len() > 0));
    assert!(
        merge(&db, &[&source], 1)
            .unwrap_err()
            .contains("VACUUM INTO")
    );
    let clean = h.join("clone.db");
    let clone = freeze(CORPUS, Path::new(source.db.path().unwrap()), &clean).unwrap();
    family(&merge(&db, &[&clone], 1).unwrap(), "sessions", [3, 3, 0, 0]);
}
#[test]
fn TestMergeRefusesAChildWithoutDeterministicParentIdentity() {
    let h = Lab::new();
    let source = frozen(&h, CORPUS, |db| {
        db.execute_batch(
            r##"INSERT INTO tool_uses
			(id, session_id, exchange_number, tool_name) VALUES (1, NULL, NULL, 'Read')"##,
        )
        .unwrap()
    });
    assert!(
        merge(&destination(&h), &[&source], 1)
            .unwrap_err()
            .contains("no deterministic parent turn")
    );
}
#[test]
fn TestMergeEncodesEmptyLegacyIdentitiesAsNonemptyMemberships() {
    let h = Lab::new();
    let db = destination(&h);
    let source = frozen(&h, CORPUS, |s| {
        seed(s, "", "empty legacy identity");
        for q in [
            r##"INSERT INTO exchanges
			(id, session_id, exchange_number, human_text, agent_text)
			VALUES (1, '', NULL, 'legacy fork', 'legacy answer')"##,
            r##"INSERT INTO tool_uses
			(id, session_id, exchange_number, tool_name) VALUES (1, '', NULL, 'Read')"##,
            r##"INSERT INTO thinking_blocks
			(id, session_id, exchange_number, full_text) VALUES (1, '', NULL, 'legacy thought')"##,
        ] {
            s.execute_batch(q).unwrap();
        }
        file(s, "", "empty legacy path");
    });
    merge(&db, &[&source], 1).unwrap();
    for t in ["sessions", "ingest_file_state"] {
        let key: String = db
            .query_row(
                r##"SELECT source_key FROM corpus_source_rows
			WHERE source_table = ?"##,
                [t],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!key.is_empty());
    }
    assert_eq!(
        db.query_row(
            r##"SELECT session_id FROM corpus_source_rows
		WHERE source_table = 'sessions'"##,
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        ""
    );
    verify_query(
        &db,
        r##"SELECT COUNT(*) FROM corpus_source_rows
		WHERE source_table IN ('exchanges', 'tool_uses', 'thinking_blocks')
		  AND exchange_number IS NULL AND occurrence_ordinal = 0"##,
        3,
    );
}
fn session<'a>(v: &'a Value, source: &str, id: &str, n: i64) -> &'a Value {
    let s = v["reconciliation"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session_id"] == id && s["database"] == source)
        .unwrap();
    assert_eq!(s["expected_exchanges"], n);
    assert_eq!(s["observed_exchanges"], n);
    assert_eq!(s["model_provenance_preserved"], true);
    assert_eq!(s["status"], "green");
    s
}
#[test]
fn TestMergePreservesDuplicateNumberedExchangeOccurrences() {
    let h = Lab::new();
    let db = destination(&h);
    let source = frozen(&h, CORPUS, |s| {
        seed(s, "duplicate-turn", "duplicate numbered exchange");
        for id in 1..=2 {
            exchange(s, id, "duplicate-turn", 1, "same question", "same answer");
        }
    });
    let report = merge(&db, &[&source], 1).unwrap();
    family(&report, "exchanges", [2, 1, 1, 0]);
    verify_query(
        &db,
        r##"SELECT COUNT(*) FROM corpus_source_rows
		WHERE source_table = 'exchanges' AND occurrence_ordinal IN (0, 1)"##,
        2,
    );
    let v = session(&report, CORPUS, "duplicate-turn", 2);
    assert_eq!(v["exact_payload_aliases"], 1);
    assert_eq!(v["duplicate_memberships"], 0);
}
fn green(report: Value) {
    assert_eq!(report["reconciliation"]["status"], "green");
    assert_eq!(report["reconciliation"]["coverage_percent"], 100);
}
#[test]
fn TestMergeReconcilesLegacyFragmentsAndOpenCodeProvenancePerSession() {
    let h = Lab::new();
    let db = destination(&h);
    let id = "legacy-fragments";
    let core = frozen(&h, CORE, |s| {
        seed(s, id, "legacy fragments");
        for (n, part) in [(1, "one"), (2, "two"), (3, "three")] {
            exchange(s, n, id, 1, "same prompt", &format!("fragment {part}"));
        }
        seed(s, "opencode-model", "OpenCode provenance");
        s.execute_batch(
            r##"UPDATE sessions SET source_agent = 'opencode'
			WHERE session_id = 'opencode-model'"##,
        )
        .unwrap();
        s.execute_batch(
            r##"INSERT INTO exchanges
			(id, session_id, exchange_number, human_text, agent_text, model, provider,
			 tokens_in, tokens_out, tokens_reasoning, cost_usd)
			VALUES (4, 'opencode-model', 1, 'ship it', 'done', 'gpt-opencode',
			        'openai', 10, 20, 3, 0.25)"##,
        )
        .unwrap();
    });
    let corpus = frozen(&h, CORPUS, |s| {
        seed(s, id, "normalized turn");
        exchange(
            s,
            10,
            id,
            1,
            "same prompt",
            "fragment one\nfragment two\nfragment three",
        );
    });
    let v = merge(&db, &[&corpus, &core], 1).unwrap();
    session(&v, CORE, id, 3);
    session(&v, CORPUS, id, 1);
    let o = session(&v, CORE, "opencode-model", 1);
    assert_eq!(o["expected_provenance_hash"], o["observed_provenance_hash"]);
    green(v);
}
#[test]
fn TestVerifyRejectsEveryReconciliationMismatch() {
    for (i, error) in [
        "custody mismatch",
        "custody mismatch",
        "custody mismatch",
        "custody mismatch",
        "custody mismatch",
        "duplicate_physical_rows=1",
        "session mismatch",
        "duplicate_memberships=1",
    ]
    .into_iter()
    .enumerate()
    {
        let h = Lab::new();
        let db = destination(&h);
        let source = frozen(&h, CORPUS, |s| {
            seed(s, "verified-session", "verified session");
            exchange(s, 1, "verified-session", 1, "question", "answer");
            file(s, "/verified/transcript", "verified-fingerprint");
        });
        let verify = || merge(&db, &[&source], 1);
        let first = verify().unwrap();
        assert_eq!(
            verify().unwrap()["verification_digest"],
            first["verification_digest"]
        );
        match i {
            0 => db
                .execute_batch(
                    r##"DELETE FROM custody_memberships WHERE
					(migration, source_database, source_table, source_key) IN (
					 SELECT migration, source_database, source_table, source_key
					 FROM custody_memberships
					 WHERE migration = 'corpus-archive-exchanges' LIMIT 1)"##,
                )
                .unwrap(),
            1 => {
                db.execute(
                    r##"UPDATE exchange_versions SET version_digest = ?"##,
                    ["c".repeat(64)],
                )
                .unwrap();
            }
            2 => db
                .execute_batch(r##"UPDATE ingest_file_state_versions SET source_agent = NULL"##)
                .unwrap(),
            3 => db
                .execute_batch(r##"UPDATE session_versions SET project = 'corrupt'"##)
                .unwrap(),
            4 => {
                let d = "f".repeat(64);
                db.execute_batch(r##"PRAGMA foreign_keys = OFF"##).unwrap();
                db.execute(r##"UPDATE session_versions SET version_digest = ?"##, [&d])
                    .unwrap();
                db.execute(
                    r##"UPDATE custody_memberships
					SET destination_key = ?, canonical_digest = ?
					WHERE migration = 'corpus-archive-sessions'"##,
                    [&d, &d],
                )
                .unwrap();
                db.execute(
                    r##"UPDATE corpus_source_rows SET version_digest = ?
					WHERE source_table = 'sessions'"##,
                    [&d],
                )
                .unwrap();
            }
            5 => {
                db.execute(
                    r##"INSERT INTO ingest_file_state_versions
					(version_digest, path, source_kind, source_agent, project, fingerprint,
					 last_synced_at, last_error, metadata)
					SELECT ?, path, source_kind, source_agent, project, fingerprint,
					       last_synced_at, last_error, metadata
					FROM ingest_file_state_versions LIMIT 1"##,
                    ["e".repeat(64)],
                )
                .unwrap();
            }
            6 => db
                .execute_batch(r##"UPDATE exchange_versions SET model = NULL, provider = NULL"##)
                .unwrap(),
            _ => {
                db.execute_batch(r##"PRAGMA foreign_keys = OFF"##).unwrap();
                db.execute_batch(
                    r##"CREATE TABLE custody_memberships_corrupt AS
					SELECT * FROM custody_memberships"##,
                )
                .unwrap();
                for f in TABLES {
                    db.execute_batch(&format!(
                        "DROP VIEW {}_memberships",
                        f.1.trim_end_matches('s')
                    ))
                    .unwrap();
                }
                for q in [
                    r##"DROP TABLE custody_memberships"##,
                    r##"ALTER TABLE custody_memberships_corrupt
					RENAME TO custody_memberships"##,
                    r##"INSERT INTO custody_memberships
					SELECT * FROM custody_memberships
					WHERE migration = 'corpus-archive-exchanges' LIMIT 1"##,
                ] {
                    db.execute_batch(q).unwrap();
                }
            }
        }
        let e = verify().unwrap_err();
        assert!(e.contains("status=red") && e.contains(error), "{i}: {e}");
        if i == 6 {
            assert!(
                e.contains("model_provenance_preserved=false") && e.contains("verified-session")
            );
        }
        if i == 7 {
            assert!(e.contains("custody mismatch") && e.contains("exchanges"));
        }
    }
}
#[test]
fn TestMergeUpgradesPreReconciliationSessionCustody() {
    let h = Lab::new();
    let db = destination(&h);
    let source = frozen(&h, CORPUS, |s| {
        seed(s, "upgrade-session", "upgrade session")
    });
    merge(&db, &[&source], 1).unwrap();
    for q in [
        r##"DROP VIEW IF EXISTS session_version_memberships"##,
        r##"DROP TABLE IF EXISTS session_versions_fts"##,
        r##"ALTER TABLE session_versions DROP COLUMN source_surface"##,
        r##"CREATE VIRTUAL TABLE session_versions_fts USING fts5(
			project, content='session_versions', content_rowid='id')"##,
        r##"UPDATE plugin_schema SET schema_version = 3"##,
        r##"DELETE FROM migration_batches WHERE migration = 'corpus-archive-reconciliation-v1'"##,
        r##"DELETE FROM plugin_migrations WHERE migration = 'corpus-archive-reconciliation-v1'"##,
    ] {
        db.execute_batch(q).unwrap();
    }
    drop(db);
    let db = destination(&h);
    let path = Path::new(db.path().unwrap());
    assert_eq!(state(path, ARCHIVE), None);
    green(merge(&db, &[&source], 1).unwrap());
    assert_eq!(
        db.query_row(
            r##"SELECT source_surface FROM session_versions
		WHERE session_id = 'upgrade-session'"##,
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "synthetic-cli"
    );
    verify_query(
        &db,
        r##"SELECT COUNT(*) FROM sqlite_master
		WHERE type = 'table' AND name = 'session_versions_fts'"##,
        0,
    );
    assert_eq!(state(path, ARCHIVE).as_deref(), Some("verified"));
}
