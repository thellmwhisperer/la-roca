use super::*;
use crate::port_lab::Lab;
fn fixture() -> (Lab, PathBuf, Connection) {
    let h = Lab::new();
    let path = h.join("roca-corpus.db");
    schema(&path, CORPUS).unwrap();
    let db = connect(&path, false).unwrap();
    (h, path, db)
}
fn exec(db: &Connection, statements: &[&str]) {
    for sql in statements {
        db.execute_batch(sql)
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
}
fn value<T: rusqlite::types::FromSql>(db: &Connection, sql: &str) -> T {
    db.query_row(sql, [], |r| r.get(0))
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
}
fn check(db: &Connection, sql: &str, n: i64) {
    assert_eq!(value::<i64>(db, sql), n, "{sql}");
}
const FAT: &str = include_str!("fixtures/archive-history.sql");
const OLD: &str = "UPDATE plugin_schema SET schema_version=schema_version-1";
#[test]
fn TestApplySchemaPreservesVersionObservedTimes() {
    let (_h, p, db) = fixture();
    exec(&db, &[FAT]);
    drop(db);
    schema(&p, CORPUS).unwrap();
    let db = connect(&p, true).unwrap();
    for (table, _) in PAYLOADS {
        assert_eq!(
            value::<String>(&db, &format!("SELECT observed_at FROM {table}")),
            "2001-02-03T04:05:06Z"
        );
    }
}
#[test]
fn TestApplySchemaDropsVersionFTSBeforeAddingObservedTime() {
    let (_h, p, db) = fixture();
    exec(
        &db,
        &[
            r##"DROP VIEW IF EXISTS exchange_version_memberships"##,
            r##"DROP TABLE IF EXISTS exchange_versions_fts"##,
            r##"DROP TABLE exchange_versions"##,
            r##"CREATE TABLE exchange_versions (
			id INTEGER PRIMARY KEY AUTOINCREMENT,
			version_digest TEXT NOT NULL UNIQUE,
			session_id TEXT NOT NULL,
			exchange_number INTEGER,
			is_after_compaction INTEGER,
			human_text TEXT,
			agent_text TEXT,
			human_timestamp TEXT,
			agent_timestamp TEXT,
			response_latency_ms INTEGER,
			model TEXT,
			provider TEXT,
			tokens_in INTEGER,
			tokens_out INTEGER,
			tokens_reasoning INTEGER,
			cost_usd REAL)"##,
            &[
                r##"INSERT INTO exchange_versions
			(version_digest, session_id, exchange_number, human_text, agent_text)
		 VALUES ('"##,
                &"a".repeat(64),
                r##"', 'sess-1', 1, 'prompt', 'answer')"##,
            ]
            .concat(),
            r##"CREATE VIRTUAL TABLE exchange_versions_fts USING fts5(
			human_text, agent_text, content='exchange_versions', content_rowid='id')"##,
            r##"INSERT INTO exchange_versions_fts(exchange_versions_fts) VALUES ('rebuild')"##,
        ],
    );
    schema(&p, CORPUS).unwrap();
    assert!(!exists(&db, "exchange_versions_fts").unwrap());
    assert!(!column(&db, "exchange_versions", "human_text").unwrap());
    assert!(!value::<String>(&db, r##"SELECT observed_at FROM exchange_versions"##).is_empty());
}
fn index_pages(db: &Connection) -> Vec<String> {
    let mut pages = vec![];
    for index in ["sessions_fts", "exchanges_fts", "thinking_fts"] {
        for (suffix, columns, order) in [
            ("data", "quote(id)||':'||quote(block)", "id"),
            (
                "idx",
                "quote(segid)||':'||quote(term)||':'||quote(pgno)",
                "segid,term",
            ),
            ("docsize", "quote(id)||':'||quote(sz)", "id"),
            ("config", "quote(k)||':'||quote(v)", "k"),
        ] {
            let sql = format!("SELECT {columns} FROM {index}_{suffix} ORDER BY {order}");
            let mut stmt = db.prepare(&sql).unwrap();
            for row in stmt.query_map([], |r| r.get::<_, String>(0)).unwrap() {
                pages.push(format!("{index}_{suffix}:{}", row.unwrap()));
            }
        }
    }
    pages
}
const TRIGGERS: &str = r##"
		DROP TRIGGER sessions_au;
		CREATE TRIGGER sessions_au AFTER UPDATE ON sessions BEGIN
		  INSERT INTO sessions_fts(sessions_fts, rowid, title, project) VALUES ('delete', old.rowid, old.title, old.project);
		  INSERT INTO sessions_fts(rowid, title, project) VALUES (new.rowid, new.title, new.project);
		END;
		DROP TRIGGER exchanges_au;
		CREATE TRIGGER exchanges_au AFTER UPDATE ON exchanges BEGIN
		  INSERT INTO exchanges_fts(exchanges_fts, rowid, human_text, agent_text) VALUES ('delete', old.id, old.human_text, old.agent_text);
		  INSERT INTO exchanges_fts(rowid, human_text, agent_text) VALUES (new.id, new.human_text, new.agent_text);
		END;
		DROP TRIGGER thinking_au;
		CREATE TRIGGER thinking_au AFTER UPDATE ON thinking_blocks BEGIN
		  INSERT INTO thinking_fts(thinking_fts, rowid, full_text) VALUES ('delete', old.id, old.full_text);
		  INSERT INTO thinking_fts(rowid, full_text) VALUES (new.id, new.full_text);
		END;"##;
fn replacement(db: &Connection, idx: &str, original: &str) {
    for (term, n) in [("replacement", 1), (original, 0)] {
        check(
            db,
            &format!("SELECT count(*) FROM {idx} WHERE {idx} MATCH '{term}'"),
            n,
        );
    }
}
#[test]
fn TestApplySchemaBackfillsMachineOnUpgrade() {
    let (_h, p, db) = fixture();
    exec(
        &db,
        &[
            r##"INSERT INTO sessions(session_id, source_agent, title, project) VALUES ('historical', 'claude', 'fixture title', 'demo')"##,
            r##"INSERT INTO exchanges(session_id, exchange_number, human_text, agent_text) VALUES ('historical', 1, 'question', 'answer')"##,
            r##"INSERT INTO thinking_blocks(session_id, exchange_number, position_in_session, full_text) VALUES ('historical', 1, 1, 'thought')"##,
            r##"INSERT INTO tool_uses(session_id, exchange_number, tool_name) VALUES ('historical', 1, 'Read')"##,
            TRIGGERS,
            OLD,
        ],
    );
    let pages = index_pages(&db);
    schema(&p, CORPUS).unwrap();
    let machine = crate::ingest::hostname();
    for table in ["sessions", "exchanges", "thinking_blocks", "tool_uses"] {
        assert_eq!(
            value::<String>(
                &db,
                &format!("SELECT machine FROM {table} WHERE session_id='historical'")
            ),
            machine
        );
    }
    assert_eq!(pages, index_pages(&db));
    for table in ["sessions", "exchanges", "thinking_blocks"] {
        db.execute(&format!("UPDATE {table} SET machine='remote'"), [])
            .unwrap();
    }
    assert_eq!(pages, index_pages(&db));
    for (table, column, index, old) in [
        ("sessions", "title", "sessions_fts", "fixture"),
        ("exchanges", "human_text", "exchanges_fts", "question"),
        ("thinking_blocks", "full_text", "thinking_fts", "thought"),
    ] {
        db.execute(&format!("UPDATE {table} SET {column}='replacement'"), [])
            .unwrap();
        replacement(&db, index, old);
    }
}
#[test]
fn TestApplySchemaProvenanceFailureRollsBackMachineAndTriggers() {
    let (_h, p, db) = fixture();
    exec(
        &db,
        &[
            r##"INSERT INTO sessions(session_id, source_agent, title)
		VALUES ('historical', 'claude', 'original');
		CREATE TRIGGER reject_provenance BEFORE UPDATE OF source_surface ON sessions
		BEGIN SELECT RAISE(ABORT, 'fixture provenance failure'); END;"##,
            TRIGGERS,
            OLD,
        ],
    );
    let before = index_pages(&db);
    assert!(
        schema(&p, CORPUS)
            .unwrap_err()
            .contains("fixture provenance failure")
    );
    check(
        &db,
        "SELECT count(*) FROM sessions WHERE machine IS NULL",
        1,
    );
    assert_eq!(before, index_pages(&db));
    exec(&db, &[r##"UPDATE sessions SET title = 'replacement'"##]);
    replacement(&db, "sessions_fts", "original");
}
#[test]
fn TestApplySchemaCollapsesThinkingCopiesThatOnlyDifferByPosition() {
    let (_h, p, db) = fixture();
    exec(
        &db,
        &[
            r##"INSERT INTO sessions(session_id, source_agent) VALUES ('open-session', 'claude')"##,
            r##"INSERT INTO exchanges(session_id, exchange_number, human_text, agent_text)
		   VALUES ('open-session', 1, 'first', 'answer')"##,
            r##"DROP INDEX IF EXISTS idx_thinking_blocks_identity"##,
            r##"INSERT INTO thinking_blocks(session_id, exchange_number, position_in_session, word_count, full_text)
		   VALUES ('open-session', 1, 1.0, 3, 'keep this thought')"##,
            r##"INSERT INTO thinking_blocks(session_id, exchange_number, position_in_session, word_count, full_text)
		   VALUES ('open-session', 1, 0.5, 3, 'keep this thought')"##,
            r##"INSERT INTO thinking_blocks(session_id, exchange_number, position_in_session, word_count, full_text)
		   VALUES ('open-session', 1, 0.5, 2, 'a different thought')"##,
            OLD,
        ],
    );
    schema(&p, CORPUS).unwrap();
    check(
        &db,
        r##"SELECT COUNT(*) FROM thinking_blocks
		WHERE session_id = 'open-session' AND exchange_number = 1 AND full_text = 'keep this thought'"##,
        1,
    );
    assert_eq!(
        value::<f64>(
            &db,
            r##"SELECT position_in_session FROM thinking_blocks
		WHERE session_id = 'open-session' AND exchange_number = 1 AND full_text = 'keep this thought'"##
        ),
        0.5
    );
    check(
        &db,
        r##"SELECT COUNT(*) FROM thinking_blocks
		WHERE session_id = 'open-session' AND exchange_number = 1"##,
        2,
    );
    check(
        &db,
        r##"SELECT COUNT(*) FROM (
		SELECT session_id, exchange_number,
			roca_payload_hash(
				typeof(full_text),
				CASE WHEN typeof(full_text) = 'text' THEN CAST(full_text AS BLOB) ELSE full_text END
			) AS text_hash,
			COUNT(*) AS n
		FROM thinking_blocks GROUP BY 1, 2, 3 HAVING n > 1)"##,
        0,
    );
    assert!(exists(&db, "idx_thinking_blocks_identity").unwrap());
}
#[test]
fn TestThinkingIdentityUpgradeRetargetsAliasesAtomically() {
    for exchange in ["1", "NULL"] {
        for fail in [true, false] {
            let (_h, p, db) = fixture();
            exec(&db,&[r##"DROP INDEX idx_thinking_blocks_identity"##,r##"INSERT INTO sessions(session_id, source_agent) VALUES ('growing', 'claude')"##,&r##"INSERT INTO thinking_blocks(id, session_id, exchange_number, position_in_session, full_text)
					 VALUES (1, 'growing', %[1]s, 1.0, 'shared thought'),
					        (3, 'growing', %[1]s, 0.5, 'shared thought'),
					        (4, 'growing', %[1]s, 0.75, 'distinct thought')"##.replace("%[1]s",exchange),r##"CREATE TABLE dedup_runs (
					 run_id TEXT PRIMARY KEY, manifest_sha256 TEXT NOT NULL, started_at TEXT NOT NULL, committed_at TEXT);
					 INSERT INTO dedup_runs VALUES ('previous', 'fixture', datetime('now'), datetime('now'));
					 CREATE TABLE thinking_block_id_remaps (
					 old_id INTEGER PRIMARY KEY, canonical_id INTEGER NOT NULL REFERENCES thinking_blocks(id),
					 dedup_run_id TEXT NOT NULL REFERENCES dedup_runs(run_id), payload_sha256 TEXT NOT NULL,
					 mapped_at TEXT NOT NULL DEFAULT (datetime('now')));
					 INSERT INTO thinking_block_id_remaps(old_id, canonical_id, dedup_run_id, payload_sha256)
					 VALUES (2, 1, 'previous', 'shared'), (5, 4, 'previous', 'distinct')"##,OLD]);
            if fail {
                exec(
                    &db,
                    &[r##"CREATE TRIGGER thinking_collapse_failure
					 BEFORE DELETE ON thinking_blocks BEGIN SELECT RAISE(ABORT, 'fixture collapse failure'); END"##],
                );
                assert!(
                    schema(&p, CORPUS)
                        .unwrap_err()
                        .contains("fixture collapse failure")
                );
            } else {
                schema(&p, CORPUS).unwrap();
            }
            let (id, rows) = if fail { ("1", 3) } else { ("3", 2) };
            check(
                &db,
                &r##"SELECT COUNT(*) FROM thinking_block_id_remaps
				 WHERE old_id = 2 AND canonical_id = %d AND dedup_run_id = 'previous'"##
                    .replace("%d", id),
                1,
            );
            check(
                &db,
                r##"SELECT COUNT(*) FROM thinking_block_id_remaps WHERE old_id = 5 AND canonical_id = 4"##,
                1,
            );
            check(&db, r##"SELECT COUNT(*) FROM thinking_blocks"##, rows);
            check(
                &db,
                r##"SELECT COUNT(*) FROM thinking_fts WHERE thinking_fts MATCH 'thought'"##,
                rows,
            );
            check(&db, r##"SELECT COUNT(*) FROM pragma_foreign_key_check"##, 0);
            if !fail {
                hash_indexes(&db).unwrap();
                let backup = _h.join("after-adoption.db");
                db.execute("VACUUM INTO ?", [backup.to_str().unwrap()])
                    .unwrap();
                check(
                    &connect(&backup, true).unwrap(),
                    "SELECT count(*) FROM pragma_foreign_key_check",
                    0,
                );
            }
        }
    }
}
#[test]
fn TestApplySchemaBeforeNamedMigrationLedger() {
    let (_h, p, db) = fixture();
    exec(&db, &[FAT, r##"DROP TABLE plugin_migrations"##]);
    schema(&p, CORPUS).unwrap();
    check(
        &db,
        r##"SELECT COUNT(*) FROM exchanges
		WHERE human_text = 'diet prompt' AND agent_text = 'diet answer'"##,
        1,
    );
    check(
        &db,
        r##"SELECT COUNT(*) FROM exchange_versions
		WHERE session_id = 'sess-1' AND length(version_digest) = 64"##,
        1,
    );
    check(
        &db,
        r##"SELECT COUNT(*) FROM plugin_migrations
		WHERE migration = 'corpus-archive-reconciliation-v1' AND migration_state = 'verified'"##,
        0,
    );
}
#[test]
fn TestCorpusChangeFrontierUpgrade() {
    let (_h, p, db) = fixture();
    for table in ["sessions", "exchanges", "thinking_blocks", "memories"] {
        for action in ["insert", "update", "delete"] {
            db.execute_batch(&format!("DROP TRIGGER vector_changes_{table}_{action}"))
                .unwrap();
        }
    }
    exec(
        &db,
        &[
            r##"DROP TABLE vector_changes; UPDATE plugin_schema SET schema_version=8;
 INSERT INTO ingest_file_state(path,source_kind) VALUES ('fixture','fixture');"##,
        ],
    );
    schema(&p, CORPUS).unwrap();
    let before = value::<i64>(&db, r##"SELECT COUNT(*) FROM vector_changes"##);
    exec(
        &db,
        &[
            r##"INSERT INTO sessions(session_id,title) VALUES ('frontier','Original title');
 INSERT INTO exchanges(session_id,human_text,agent_text) VALUES ('frontier','Question','Answer');
 UPDATE ingest_file_state SET fingerprint='different';
 UPDATE sessions SET ended_at='2026-09-20' WHERE session_id='frontier';"##,
        ],
    );
    let after = value::<i64>(&db, r##"SELECT COUNT(*) FROM vector_changes"##);
    assert_eq!(after - before, 2);
    exec(
        &db,
        &[r##"UPDATE sessions SET title='Corrected title' WHERE session_id='frontier'"##],
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(DISTINCT source_kind) FROM vector_changes WHERE sequence>?",
            [after],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
}
#[test]
fn TestTheBundledCorpusOwnsThePerennialHarvestSchema() {
    let h = Lab::new();
    let p = crate::port_home::paths(&h);
    ensure_for_install(&p, CORPUS, true).unwrap();
    let dir = p.corpus.parent().unwrap();
    assert!(!dir.join("roca").exists());
    assert!(!dir.join("semantic.yaml").exists());
    let manifest: Value =
        serde_json::from_slice(&fs::read(dir.join("plugin.json")).unwrap()).unwrap();
    assert_eq!(manifest["name"], "roca-corpus");
    assert_eq!(manifest["version"], crate::VERSION);
    assert_eq!(manifest["binary"], "roca");
    assert_eq!(manifest["databases"].as_array().unwrap().len(), 1);
    let data = &manifest["databases"][0];
    assert_eq!(data["alias"], "plugin_roca_corpus");
    assert_eq!(data["attachment"], "resident");
    assert_eq!(data["custody"], true);
    assert_eq!(manifest["verbs"].as_array().unwrap().len(), 1);
    assert_eq!(manifest["verbs"][0]["name"], "ingest");
    let db = connect(&p.corpus, false).unwrap();
    let tables = manifest["semantic"]["databases"][0]["tables"]
        .as_array()
        .unwrap();
    assert_eq!(
        tables
            .iter()
            .filter(|t| !crate::sql::hidden(t["name"].as_str().unwrap()))
            .count(),
        10
    );
    for table in tables {
        assert!(exists(&db, table["name"].as_str().unwrap()).unwrap());
    }
    exec(
        &db,
        &[
            r##"INSERT INTO sessions (session_id, title) VALUES ('fixture-session', 'cobalt atlas')"##,
            r##"INSERT INTO memories (layer, content, origin) VALUES ('project', 'preserved cobalt atlas', 'cron')"##,
        ],
    );
    assert!(
        db.execute(
            r##"INSERT INTO memories (layer, content, origin, provenance)
		VALUES ('project', 'operational record', 'agent', 'agent')"##,
            []
        )
        .is_err()
    );
    assert_eq!(
        value::<String>(&db, "SELECT provenance FROM memories"),
        "harvest-file"
    );
    check(
        &db,
        r##"SELECT COUNT(*) FROM memories_fts WHERE memories_fts MATCH 'cobalt'"##,
        1,
    );
    check(
        &db,
        r##"SELECT COUNT(*) FROM sessions_fts WHERE sessions_fts MATCH 'atlas'"##,
        1,
    );
}
#[test]
fn TestStorageLawRewriteHonorsCancellation() {
    let (_h, _p, db) = fixture();
    exec(
        &db,
        &[r##"ALTER TABLE session_versions ADD COLUMN title TEXT"##],
    );
    db.progress_handler(1, Some(|| true)).unwrap();
    let result = rewrite(&db, false);
    db.progress_handler(0, None::<fn() -> bool>).unwrap();
    assert!(result.is_err());
    assert!(column(&db, "session_versions", "title").unwrap());
}
#[test]
fn TestVacuumHonorsCancellation() {
    let (_h, _p, db) = fixture();
    db.progress_handler(1, Some(|| true)).unwrap();
    let error = vacuum(&db).unwrap_err();
    assert_eq!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::OperationInterrupted)
    );
}
fn clone_cases(install: bool) {
    for variant in 0..3 {
        let h = Lab::new();
        let p = crate::port_home::paths(&h);
        ensure_for_install(&p, CORPUS, true).unwrap();
        let db = connect(&p.corpus, false).unwrap();
        let machine = crate::ingest::hostname();
        match variant {
            0 => exec(
                &db,
                &[
                    r##"DROP INDEX idx_sessions_exact_payload"##,
                    r##"CREATE INDEX idx_sessions_exact_payload ON sessions(source_agent, title, metadata)"##,
                    r##"INSERT INTO sessions(session_id, source_agent, title, started_at, metadata)
		 VALUES ('duplicate-a', 'fixture', 'same', '2026-08-16T10:00:00Z', '{}')"##,
                    r##"INSERT INTO sessions(session_id, source_agent, title, started_at, metadata)
		 VALUES ('duplicate-b', 'fixture', 'same', '2026-08-16T10:00:00Z', '{}')"##,
                ],
            ),
            1 => exec(
                &db,
                &[
                    r##"INSERT INTO sessions(session_id, source_agent, title, started_at, metadata, source_surface)
		 VALUES ('labeled', 'claude', 'same', '2026-08-16T10:00:00Z', '{}', 'Claude Code')"##,
                    r##"INSERT INTO sessions(session_id, source_agent, title, started_at, metadata, source_surface)
		 VALUES ('unlabeled', 'claude', 'same', '2026-08-16T10:00:00Z', '{}', '')"##,
                    r##"INSERT INTO sessions(session_id, source_agent, title, started_at, metadata, source_surface)
		 VALUES ('fillable', 'claude', 'other', '2026-08-16T10:00:00Z', '{}', '')"##,
                    OLD,
                ],
            ),
            _ => {
                db.execute(r##"INSERT INTO sessions(session_id, source_agent, title, started_at, metadata, source_surface, machine)
		 VALUES ('labeled-machine', 'claude', 'same', '2026-08-16T10:00:00Z', '{}', 'Claude Code', ?)"##,[&machine]).unwrap();
                exec(
                    &db,
                    &[
                        r##"INSERT INTO sessions(session_id, source_agent, title, started_at, metadata, source_surface)
		 VALUES ('unlabeled-machine', 'claude', 'same', '2026-08-16T10:00:00Z', '{}', 'Claude Code')"##,
                        OLD,
                    ],
                );
            }
        }
        drop(db);
        for _ in 0..2 {
            if install {
                ensure_for_install(&p, CORPUS, true).unwrap();
            } else {
                schema(&p.corpus, CORPUS).unwrap();
            }
        }
        let db = connect(&p.corpus, true).unwrap();
        assert_eq!(
            value::<String>(
                &db,
                r##"SELECT sql FROM sqlite_master
		WHERE type = 'index' AND name = 'idx_sessions_exact_payload'"##
            )
            .contains("roca_payload_hash"),
            variant != 0
        );
        check(
            &db,
            r##"SELECT COUNT(*) FROM sessions"##,
            if variant == 1 { 3 } else { 2 },
        );
        if variant == 1 {
            for (id, expected) in [
                ("labeled", "Claude Code"),
                ("unlabeled", ""),
                ("fillable", "Claude Code"),
            ] {
                assert_eq!(
                    db.query_row(
                        r##"SELECT source_surface FROM sessions WHERE session_id = ?"##,
                        [id],
                        |r| r.get::<_, String>(0)
                    )
                    .unwrap(),
                    expected
                );
            }
        }
        if variant == 2 {
            for (id, expected) in [
                ("labeled-machine", Some(machine)),
                ("unlabeled-machine", None),
            ] {
                assert_eq!(
                    db.query_row(
                        r##"SELECT machine FROM sessions WHERE session_id = ?"##,
                        [id],
                        |r| r.get::<_, Option<String>>(0)
                    )
                    .unwrap(),
                    expected
                );
            }
        }
        let m: Value =
            serde_json::from_slice(&fs::read(p.corpus.with_file_name("plugin.json")).unwrap())
                .unwrap();
        assert_eq!(m["version"], crate::VERSION);
    }
}
#[test]
fn TestApplySchemaKeepsPriorGuardWhenExactDuplicatesRemain() {
    clone_cases(false);
}
#[test]
fn TestEnsureAllPlacesCorpusWhenExactSessionDuplicatesRemain() {
    clone_cases(true);
}
#[test]
fn TestCanceledCompactRestoresSchemaAfterCommittedRewrite() {
    let (_h, p, db) = fixture();
    exec(
        &db,
        &[r##"ALTER TABLE session_versions ADD COLUMN title TEXT"##],
    );
    let tx = db.unchecked_transaction().unwrap();
    assert!(rewrite(&tx, false).unwrap());
    tx.commit().unwrap();
    check(
        &db,
        r##"SELECT COUNT(*) FROM sqlite_master
		WHERE type = 'view' AND name = 'exchange_version_memberships'"##,
        0,
    );
    prepare_compact(&db).unwrap();
    db.progress_handler(1, Some(|| true)).unwrap();
    assert!(vacuum(&db).is_err());
    db.progress_handler(0, None::<fn() -> bool>).unwrap();
    check(
        &db,
        r##"SELECT COUNT(*) FROM sqlite_master
		WHERE type = 'view' AND name = 'exchange_version_memberships'"##,
        1,
    );
    check(
        &db,
        "SELECT count(*) FROM sqlite_master WHERE type='index' AND name LIKE '%_exact_payload' AND sql LIKE '%roca_payload_hash%'",
        4,
    );
    assert!(p.is_file());
}
