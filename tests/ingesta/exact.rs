use super::*;
fn corpus() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    sqlite_functions(&db).unwrap();
    db.execute_batch(CORPUS.ddl).unwrap();
    db.execute("INSERT INTO sessions(session_id,source_agent,title,started_at,metadata) VALUES('session-a','fixture','hash fixture','2026-08-16T10:00:00Z','{}')",[]).unwrap();
    hash_indexes(&db).unwrap();
    db
}
#[test]
fn TestExactPayloadGuardIndexesAHashNotThePayload() {
    let db = corpus();
    db.execute(
        r##"INSERT INTO exchanges(session_id, exchange_number, human_text, agent_text)
		VALUES ('session-a', 1, 'a long unique prompt that must not live in the index', 'answer')"##,
        [],
    )
    .unwrap();
    hash_indexes(&db).unwrap();
    let sql:String=db.query_row(r##"SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'idx_exchanges_exact_payload'"##,[],|r|r.get(0)).unwrap();
    assert!(sql.to_lowercase().contains("roca_payload_hash("));
    assert!(
        db.execute(
            r##"INSERT INTO exchanges(session_id, exchange_number, human_text, agent_text)
		VALUES ('session-a', 1, 'a long unique prompt that must not live in the index', 'answer')"##,
            []
        )
        .is_err()
    );
    db.execute(
        r##"INSERT INTO exchanges(session_id, exchange_number, human_text, agent_text)
		VALUES ('session-a', 2, 'a different prompt', 'answer')"##,
        [],
    )
    .unwrap();
}
#[test]
fn TestExactPayloadGuardFramesEmbeddedNULValues() {
    let db = corpus();
    for human in ["a\0x", "a\0y"] {
        db.execute(
            r##"INSERT INTO exchanges(session_id, exchange_number, human_text, agent_text)
			VALUES ('session-a', 1, ?, 'answer')"##,
            [human],
        )
        .unwrap();
    }
    assert!(
        db.execute(
            r##"INSERT INTO exchanges(session_id, exchange_number, human_text, agent_text)
		VALUES ('session-a', 1, ?, 'answer')"##,
            ["a\0x"]
        )
        .is_err()
    );
}
#[test]
fn TestExactPayloadGuardCanonicalizesSignedZero() {
    let db = corpus();
    db.execute_batch("DROP INDEX IF EXISTS idx_thinking_blocks_identity")
        .unwrap();
    let insert = r##"INSERT INTO thinking_blocks
		(session_id, exchange_number, position_in_session, caution_ratio, full_text)
		VALUES ('session-a', 1, 1, ?, 'same thought')"##;
    db.execute(insert, [0.0_f64]).unwrap();
    assert!(
        db.execute(insert, [-0.0_f64])
            .unwrap_err()
            .to_string()
            .contains("idx_thinking_blocks_exact_payload")
    );
}
#[test]
fn TestEnsureCorpusUpdateGuardsLeavesPriorIndexWhenSessionDuplicatesRemain() {
    let db = corpus();
    db.execute(r##"DROP INDEX IF EXISTS idx_sessions_exact_payload"##, [])
        .unwrap();
    db.execute(
        r##"CREATE INDEX idx_sessions_exact_payload ON sessions(source_agent, title, metadata)"##,
        [],
    )
    .unwrap();
    for id in ["duplicate-a", "duplicate-b"] {
        db.execute(
            r##"INSERT INTO sessions(session_id, source_agent, title, started_at, metadata)
			VALUES (?, 'fixture', 'same', '2026-08-16T10:00:00Z', '{}')"##,
            [id],
        )
        .unwrap();
    }
    let tx = db.unchecked_transaction().unwrap();
    assert!(hash_indexes(&tx).is_err());
    tx.rollback().unwrap();
    let sql:String=db.query_row(r##"SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'idx_sessions_exact_payload'"##,[],|r|r.get(0)).unwrap();
    assert!(!sql.contains("roca_payload_hash"));
    assert!(sql.contains("source_agent, title, metadata"));
}
#[test]
fn TestEnsureGuardsRejectsDuplicateMemoriesWithoutPriorGuard() {
    let db = corpus();
    db.execute(r##"DROP INDEX IF EXISTS idx_memories_exact_payload"##, [])
        .unwrap();
    for _ in 0..2 {
        db.execute(
            r##"INSERT INTO memories(layer, content, metadata, origin, status)
			VALUES ('project', 'duplicate memory', '{}', 'agent', 'active')"##,
            [],
        )
        .unwrap();
    }
    assert!(
        hash_indexes(&db)
            .unwrap_err()
            .to_string()
            .contains("idx_memories_exact_payload")
    );
}
#[test]
fn TestBackfillSkipsSourceSurfaceWhenExactPayloadWouldCollide() {
    let db = Connection::open_in_memory().unwrap();
    for sql in [
        r##"CREATE TABLE sessions (
			session_id TEXT PRIMARY KEY,
			source_agent TEXT,
			title TEXT,
			started_at TEXT,
			metadata TEXT,
			source_surface TEXT
		)"##,
        r##"CREATE UNIQUE INDEX idx_sessions_exact_payload
			ON sessions(source_agent, title, started_at, metadata, source_surface)"##,
        r##"CREATE TABLE memories (
			id INTEGER PRIMARY KEY,
			origin TEXT,
			metadata TEXT,
			source_agent TEXT,
			source_surface TEXT
		)"##,
        r##"CREATE TABLE exchanges (
			id INTEGER PRIMARY KEY,
			session_id TEXT,
			model TEXT,
			provider TEXT
		)"##,
        r##"INSERT INTO sessions(session_id, source_agent, title, started_at, metadata, source_surface)
			VALUES ('labeled', 'claude', 'same', '2026-08-16T10:00:00Z', '{}', 'Claude Code')"##,
        r##"INSERT INTO sessions(session_id, source_agent, title, started_at, metadata, source_surface)
			VALUES ('unlabeled', 'claude', 'same', '2026-08-16T10:00:00Z', '{}', '')"##,
        r##"INSERT INTO sessions(session_id, source_agent, title, started_at, metadata, source_surface)
			VALUES ('fillable', 'claude', 'other', '2026-08-16T10:00:00Z', '{}', '')"##,
    ] {
        db.execute_batch(sql).unwrap();
    }
    for _ in 0..2 {
        upgrade::provenance(&db).unwrap();
    }
    for (id, surface) in [
        ("labeled", "Claude Code"),
        ("unlabeled", ""),
        ("fillable", "Claude Code"),
    ] {
        assert_eq!(
            db.query_row(
                "SELECT source_surface FROM sessions WHERE session_id=?",
                [id],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            surface
        );
    }
}
