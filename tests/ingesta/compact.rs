use super::lab::Home;
use serde_json::Value;
const DB: &str = ".roca/plugins/roca-corpus/roca-corpus.db";
fn seeded(sql: &str) -> Home {
    let h = Home::new();
    h.init();
    h.corpus().execute_batch(sql).unwrap();
    h
}
fn compact(h: &Home) -> Value {
    h.run(&["compact", DB])
}
fn report(h: &Home, r: &Value, want: [i64; 4]) {
    for (table, n) in ["sessions", "exchanges", "thinking_blocks", "tool_uses"]
        .into_iter()
        .zip(want)
    {
        assert_eq!(r[table], n);
        assert_eq!(h.count(table), n);
    }
    assert_eq!(r["vacuum_freelist"], 0);
    assert_eq!(h.value::<i64>("PRAGMA freelist_count"), 0);
}
#[test]
fn TestCompactRefusesSchemaAdvanceWithoutMutatingCorpus() {
    let h = seeded("UPDATE plugin_schema SET schema_version=schema_version-1");
    let path = h.0.join(DB);
    let before = std::fs::read(&path).unwrap();
    let result = h.raw(&["compact", DB]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("refusing to migrate roca-corpus from schema 8 to 9"),
        "{result:?}"
    );
    assert_eq!(std::fs::read(path).unwrap(), before);
}
#[test]
fn TestCompactRewritesAFatCorpusWithoutLosingCurrentRows() {
    let h = seeded(include_str!("fixtures/archive-history.sql"));
    let r = compact(&h);
    report(&h, &r, [1, 1, 1, 1]);
    let after = r["bytes_after"].as_u64().unwrap();
    assert!(
        after > 0 && after <= r["bytes_before"].as_u64().unwrap(),
        "{r}"
    );
    for sql in [
        r##"SELECT COUNT(*) FROM custody_memberships"##,
        r##"SELECT COUNT(*) FROM corpus_source_rows"##,
        r##"SELECT COUNT(*) FROM exchange_versions"##,
        r##"SELECT COUNT(*) FROM thinking_block_versions"##,
    ] {
        assert_eq!(h.value::<i64>(sql), 0);
    }
    assert!(h.value::<String>(r##"SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'idx_exchanges_exact_payload'"##).contains("roca_payload_hash("));
    for (table, removed) in [
        ("exchange_versions", vec!["human_text", "agent_text"]),
        ("session_versions", vec!["title", "metadata"]),
        ("thinking_block_versions", vec!["full_text"]),
        (
            "tool_use_versions",
            vec!["tool_params_summary", "error_message"],
        ),
    ] {
        assert_eq!(
            h.count(&format!("sqlite_master WHERE name='{table}_fts'")),
            0
        );
        let names = h.column(&format!("SELECT name FROM pragma_table_info('{table}')"));
        assert!(!names.is_empty());
        for field in removed {
            assert!(!names.iter().any(|x| x == field), "{table}.{field}");
        }
    }
}
#[test]
fn TestCompactRefusesANonCorpusDatabase() {
    let h = Home::new();
    let db = rusqlite::Connection::open(h.0.join("other.db")).unwrap();
    for s in [
        r##"CREATE TABLE sessions (
  session_id    TEXT PRIMARY KEY,
  source_agent  TEXT DEFAULT 'claude-code',
  project       TEXT,
  started_at    TEXT,
  ended_at      TEXT,
  duration_minutes INTEGER,
  title         TEXT,
  metadata      TEXT DEFAULT '{}',
  source_surface TEXT
)"##,
        r##"CREATE TABLE exchanges (
  id                    INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id            TEXT,
  exchange_number       INTEGER,
  is_after_compaction   INTEGER DEFAULT 0,
  human_text            TEXT,
  agent_text            TEXT,
  human_timestamp       TEXT,
  agent_timestamp       TEXT,
  response_latency_ms   INTEGER,
  model                 TEXT,
  provider              TEXT,
  tokens_in             INTEGER,
  tokens_out            INTEGER,
  tokens_reasoning      INTEGER,
  cost_usd              REAL
)"##,
        r##"CREATE TABLE tool_uses (
  id                    INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id            TEXT,
  exchange_number       INTEGER,
  tool_name             TEXT,
  tool_params_summary   TEXT,
  had_error             INTEGER DEFAULT 0,
  error_message         TEXT,
  initiative_type       TEXT
)"##,
        r##"CREATE TABLE thinking_blocks (
  id                    INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id            TEXT,
  exchange_number       INTEGER,
  position_in_session   REAL,
  depth                 TEXT,
  caution_ratio         REAL,
  word_count            INTEGER,
  is_after_compaction   INTEGER DEFAULT 0,
  full_text             TEXT
)"##,
    ] {
        db.execute_batch(s).unwrap();
    }
    let output = h.raw(&["compact", "other.db"]);
    assert!(!output.status.success());
    assert_eq!(db.query_row(r##"SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'plugin_schema'"##,[],|r|r.get::<_,i64>(0)).unwrap(),0);
}
#[test]
fn TestCompactIsIdempotentOnAnAlreadySlimDatabase() {
    let h = seeded("");
    let a = compact(&h);
    h.corpus()
        .execute_batch(
            r##"CREATE TABLE compact_freelist_fixture(payload BLOB);
		INSERT INTO compact_freelist_fixture(payload) VALUES (zeroblob(1048576));
		DROP TABLE compact_freelist_fixture"##,
        )
        .unwrap();
    let b = compact(&h);
    for key in ["sessions", "exchanges"] {
        assert_eq!(a[key], b[key]);
    }
    assert!(h.0.join(DB).metadata().unwrap().len() > 0);
    assert_eq!(h.value::<i64>(r##"PRAGMA freelist_count"##), 0);
}
#[test]
fn TestCompactRefusesToReportMissingHashGuards() {
    let h = seeded(include_str!("fixtures/archive-history.sql"));
    h.corpus()
        .execute_batch(
            r##"DROP INDEX idx_sessions_exact_payload;
		INSERT INTO sessions(session_id, source_agent, title, metadata)
		VALUES ('duplicate-a', 'claude', 'same', '{}'),
		       ('duplicate-b', 'claude', 'same', '{}')"##,
        )
        .unwrap();
    let result = h.raw(&["compact", DB]);
    assert!(!result.status.success());
    assert_eq!(
        h.count("pragma_table_info('exchange_versions') WHERE name='human_text'"),
        1
    );
    for query in [
        r##"SELECT COUNT(*) FROM custody_memberships"##,
        r##"SELECT COUNT(*) FROM corpus_source_rows"##,
        r##"SELECT COUNT(*) FROM exchange_versions"##,
    ] {
        assert_eq!(h.value::<i64>(query), 1);
    }
}
#[test]
fn TestCompactAdoptsThinkingIdentityBeforeCountingCurrentRows() {
    let h = seeded(r##"DROP INDEX idx_thinking_blocks_identity"##);
    for statement in [
        r##"INSERT INTO sessions(session_id, source_agent) VALUES ('growing', 'claude')"##,
        r##"INSERT INTO thinking_blocks(id, session_id, exchange_number, position_in_session, full_text)
		 VALUES (1, 'growing', 1, 1.0, 'shared thought'),
		        (2, 'growing', 1, 0.5, 'shared thought'),
		        (3, 'growing', 1, 0.75, 'distinct thought')"##,
    ] {
        h.corpus().execute_batch(statement).unwrap();
    }
    for _ in 0..2 {
        report(&h, &compact(&h), [1, 0, 2, 0]);
    }
    assert_eq!(
        h.value::<i64>(r##"SELECT COUNT(*) FROM thinking_blocks WHERE id IN (2, 3)"##),
        2
    );
    assert_eq!(
        h.value::<i64>(r##"SELECT COUNT(*) FROM thinking_fts WHERE thinking_fts MATCH 'thought'"##),
        2
    );
}
fn dedup(h: &Home, manifest: &Value, backup: &str, run: &str) -> std::process::Output {
    h.raw(&[
        "dedup",
        DB,
        "--apply",
        "--expected-manifest",
        manifest["backup"]["manifest_sha256"].as_str().unwrap(),
        "--backup",
        backup,
        "--run-id",
        run,
    ])
}
#[test]
fn TestExactDedupReconcilesThinkingIdentityBeforeSessionRemap() {
    for exchange in ["1", "NULL"] {
        let h = seeded(r##"DROP INDEX idx_sessions_exact_payload"##);
        let db = h.corpus();
        for sql in [r##"CREATE INDEX idx_sessions_exact_payload ON sessions(source_agent, title)"##,r##"DROP INDEX idx_thinking_blocks_identity"##,r##"INSERT INTO sessions(session_id, source_agent, title) VALUES
				 ('a', 'claude', 'same'), ('b', 'claude', 'same'), ('c', 'claude', 'same')"##,&r##"INSERT INTO thinking_blocks(id, session_id, exchange_number, position_in_session, full_text) VALUES
				 (1, 'a', %[1]s, 1.0, 'shared thought'),
				 (2, 'b', %[1]s, 0.5, 'shared thought'),
				 (3, 'c', %[1]s, 0.25, 'shared thought'),
				 (4, 'b', %[1]s, 0.75, 'distinct thought')"##.replace("%[1]s",exchange)]{db.execute_batch(sql).unwrap();}
        db.execute_batch("UPDATE plugin_schema SET schema_version=schema_version-1")
            .unwrap();
        let result = h
            .command(&["init"])
            .env("ROCA_ALLOW_HOME_MIGRATE", "1")
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(h.count("sqlite_master WHERE name='idx_thinking_blocks_identity' AND sql LIKE '%roca_payload_hash%'"),1);
        assert_eq!(
            h.value::<i64>(r##"SELECT COUNT(*) FROM thinking_blocks"##),
            4
        );
        let before = h.run(&["dedup", DB, "--backup-out", "before.db"]);
        let plan = before["databases"][0]["tables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["table"] == "thinking_blocks")
            .unwrap();
        assert_eq!(plan["apply_losers"], 2);
        assert_eq!(plan["after"], 2);
        let out = dedup(&h, &before, "before.db", "thinking-remap");
        assert!(out.status.success(), "{out:?}");
        for (sql, n) in [
            (r##"SELECT COUNT(*) FROM sessions"##, 1),
            (r##"SELECT COUNT(*) FROM thinking_blocks"##, 2),
            (
                r##"SELECT COUNT(*) FROM thinking_blocks
				WHERE id = 3 AND session_id = 'a' AND position_in_session = 0.25 AND full_text = 'shared thought'"##,
                1,
            ),
            (
                r##"SELECT COUNT(*) FROM thinking_blocks
				WHERE id = 4 AND session_id = 'a' AND full_text = 'distinct thought'"##,
                1,
            ),
            (
                r##"SELECT COUNT(*) FROM thinking_block_id_remaps
				WHERE old_id IN (1, 2) AND canonical_id = 3"##,
                2,
            ),
            (
                r##"SELECT COUNT(*) FROM thinking_fts WHERE thinking_fts MATCH 'thought'"##,
                2,
            ),
        ] {
            assert_eq!(h.value::<i64>(sql), n, "{sql}");
        }
        assert!(
            db.execute_batch(
                &r##"INSERT INTO thinking_blocks
				(session_id, exchange_number, position_in_session, full_text)
				VALUES ('a', %s, 0.125, 'shared thought')"##
                    .replace("%s", exchange)
            )
            .is_err()
        );
        assert!(
            !dedup(&h, &before, "before.db", "stale-remap")
                .status
                .success()
        );
        db.execute_batch(&r##"DROP INDEX idx_sessions_exact_payload;
				INSERT INTO sessions(session_id, source_agent, project, started_at, ended_at,
				 duration_minutes, title, metadata, source_surface, machine)
				SELECT 'd', source_agent, project, started_at, ended_at,
				 duration_minutes, title, metadata, source_surface, machine FROM sessions WHERE session_id = 'a';
				INSERT INTO thinking_blocks(id, session_id, exchange_number, position_in_session, full_text)
				VALUES (5, 'd', %s, 0.125, 'shared thought')"##.replace("%s",exchange)).unwrap();
        let next = h.run(&["dedup", DB, "--backup-out", "next.db"]);
        let out = dedup(&h, &next, "next.db", "next-remap");
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            h.value::<i64>(
                r##"SELECT COUNT(*) FROM thinking_block_id_remaps
				WHERE old_id IN (1, 2, 3) AND canonical_id = 5"##
            ),
            3
        );
        assert_eq!(
            h.value::<i64>(
                r##"SELECT COUNT(*) FROM thinking_blocks WHERE id = 5 AND session_id = 'a'"##
            ),
            1
        );
    }
}
