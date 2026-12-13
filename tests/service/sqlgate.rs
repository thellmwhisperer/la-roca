#![allow(non_snake_case)]
use super::{Connection, hidden, limit, schemas, validate};

fn check(db: &Connection, q: &str) -> Result<String, String> {
    let bounded = limit(q)?;
    validate(db, &schemas(db)?, &bounded)?;
    Ok(bounded)
}
fn core() -> Connection {
    Connection::open_in_memory().unwrap()
}
fn plugins() -> Connection {
    let db = core();
    db.execute_batch(
        "
 ATTACH ':memory:' AS plugin_roca_ops;
 CREATE TABLE plugin_roca_ops.memories(id,content,layer,created_at);
 CREATE TABLE plugin_roca_ops.layers(name);
 CREATE VIRTUAL TABLE plugin_roca_ops.memories_fts USING fts5(content);
 ATTACH ':memory:' AS plugin_roca_corpus;
 CREATE TABLE plugin_roca_corpus.memories(id,content);
 CREATE TABLE plugin_roca_corpus.sessions(session_id);
 ",
    )
    .unwrap();
    db
}

#[test]
fn TestTheGateAcceptsLexicalIndexSearch() {
    let db = core();
    for q in [
        "SELECT rowid, bm25(memories_fts) FROM memories_fts WHERE memories_fts MATCH '\"go\"' LIMIT 10",
        "SELECT m.id, m.content FROM (SELECT rowid AS fila, bm25(memories_fts) AS rango FROM memories_fts WHERE memories_fts MATCH '\"go\"' ORDER BY rango LIMIT 50) AS f JOIN memories AS m ON m.id = f.fila LIMIT 10",
        "SELECT rowid FROM exchanges_fts WHERE exchanges_fts MATCH '{human_text} : (\"go\")' LIMIT 5",
        "SELECT rowid FROM thinking_fts WHERE thinking_fts MATCH '\"go\"' LIMIT 5",
        "SELECT rowid FROM sessions_fts WHERE sessions_fts MATCH '\"go\"' LIMIT 5",
    ] {
        check(&db, q).unwrap_or_else(|e| panic!("{q}: {e}"));
    }
}

#[test]
fn TestTheGateAcceptsFTSMatchOnAttachedPluginTables() {
    let db = core();
    db.execute_batch(
        "
 ATTACH ':memory:' AS plugin_books;
 CREATE TABLE plugin_books.exchanges(id,session_id,human_text,agent_text,human_timestamp);
 CREATE TABLE plugin_books.memories(id,content);
 CREATE TABLE plugin_books.receipts_fts(content);
 CREATE VIRTUAL TABLE plugin_books.documents_search USING fts5(human_text,agent_text);
 ATTACH ':memory:' AS plugin_records;
 CREATE TABLE plugin_records.records(documents_search);
 CREATE TABLE plugin_records.documents_search(body);
 CREATE TABLE plugin_records.documents_search_data(body);",
    )
    .unwrap();
    for q in [
        "SELECT rowid FROM plugin_books.documents_search WHERE documents_search MATCH '\"la\"' LIMIT 5",
        "SELECT rowid, bm25(documents_search) FROM plugin_books.documents_search WHERE documents_search MATCH '\"la\"' LIMIT 5",
        "SELECT body FROM plugin_records.documents_search_data LIMIT 5",
        "SELECT source, id, session_id, mentioned_at, text, \"database\" FROM ( SELECT 'human' AS source, e.id AS id, e.session_id AS session_id, e.human_timestamp AS mentioned_at, e.human_text AS text, 'plugin:roca-corpus' AS \"database\" FROM (SELECT rowid AS fila FROM plugin_books.documents_search WHERE documents_search MATCH '{human_text} : (\"la\" \"roca\")') AS f JOIN plugin_books.exchanges AS e ON e.id = f.fila ) AS mentions ORDER BY mentioned_at ASC LIMIT 1",
    ] {
        check(&db, q).unwrap_or_else(|e| panic!("{q}: {e}"));
    }
    for q in [
        "SELECT content FROM plugin_books.memories WHERE content MATCH '\"la\"' LIMIT 1",
        "SELECT content FROM plugin_books.receipts_fts WHERE receipts_fts MATCH '\"la\"' LIMIT 1",
        "SELECT body FROM plugin_records.documents_search WHERE documents_search MATCH '\"la\"' LIMIT 1",
        "SELECT documents_search FROM plugin_records.records WHERE documents_search MATCH '\"la\"' LIMIT 1",
        "SELECT documents_search FROM (SELECT documents_search FROM plugin_records.records) AS r WHERE documents_search MATCH '\"la\"' LIMIT 1",
        "SELECT EXISTS(SELECT 1 FROM plugin_records.records WHERE documents_search MATCH '\"la\"') FROM plugin_books.documents_search LIMIT 1",
        "WITH documents_search AS (SELECT documents_search FROM plugin_records.records) SELECT documents_search FROM documents_search WHERE documents_search MATCH '\"la\"' LIMIT 1",
        "SELECT * FROM plugin_books.documents_search_data LIMIT 1",
    ] {
        assert!(check(&db, q).is_err(), "{q}");
    }
}

#[test]
fn TestTheGateDeniesTheIndexShadowTables() {
    for table in [
        "memories_fts_data",
        "memories_fts_idx",
        "memories_fts_docsize",
        "memories_fts_config",
        "exchanges_fts_data",
    ] {
        assert!(check(&core(), &format!("SELECT * FROM {table} LIMIT 1")).is_err());
    }
}

#[test]
fn TestTheGateDeniesTheInternalSearchTables() {
    assert!(
        check(&core(), "SELECT * FROM search_state LIMIT 1")
            .unwrap_err()
            .contains("no such table")
    );
}

#[test]
fn TestTheGateStillDeniesWritingToTheIndex() {
    let db = core();
    for q in [
        "INSERT INTO memories_fts(memories_fts) VALUES ('rebuild')",
        "DELETE FROM memories_fts",
    ] {
        let e = check(&db, q).unwrap_err();
        assert!(e.contains("Only SELECT"), "{q}: {e}");
    }
}

#[test]
fn TestQualifiedFTSMatchNamesTheBareTable() {
    let e=check(&plugins(),"SELECT content FROM plugin_roca_ops.memories_fts WHERE plugin_roca_ops.memories_fts MATCH 'x'").unwrap_err();
    assert!(
        e.contains("MATCH takes the bare FTS table name")
            && e.contains("FROM plugin_roca_ops.memories_fts WHERE memories_fts MATCH"),
        "{e}"
    );
}

#[test]
fn TestUnknownColumnListsReferencedTableColumns() {
    let e = check(
        &plugins(),
        "SELECT nombre FROM plugin_roca_ops.memories LIMIT 1",
    )
    .unwrap_err();
    for part in [
        "no such column: \"nombre\"",
        "plugin_roca_ops.memories",
        "content",
    ] {
        assert!(e.contains(part), "{e}");
    }
}

#[test]
fn TestTheGateResolvesColumnsAcrossAJoin() {
    let db = core();
    for q in [
        "SELECT s.source_agent, t.tool_name, COUNT(*) AS uses FROM tool_uses t JOIN sessions s ON t.session_id = s.session_id WHERE s.source_agent = 'pi' GROUP BY t.tool_name ORDER BY uses DESC LIMIT 10",
        "SELECT sessions.source_agent, tool_uses.tool_name FROM tool_uses, sessions WHERE tool_uses.session_id = sessions.session_id LIMIT 5",
        "SELECT tool_name, source_agent FROM tool_uses JOIN sessions ON tool_uses.session_id = sessions.session_id LIMIT 5",
        "SELECT source_agent, tool_name FROM tool_uses JOIN sessions USING (session_id) LIMIT 5",
        "SELECT s.project, COUNT(t.id) FROM sessions s LEFT JOIN tool_uses t ON t.session_id = s.session_id GROUP BY s.project LIMIT 10",
        "SELECT s.source_agent, e.human_text, t.tool_name FROM sessions s JOIN exchanges e ON e.session_id = s.session_id JOIN tool_uses t ON t.session_id = s.session_id LIMIT 5",
        "SELECT project FROM sessions WHERE session_id IN ( SELECT t.session_id FROM tool_uses t JOIN sessions s ON s.session_id = t.session_id WHERE s.source_agent = 'pi') LIMIT 10",
        "SELECT t.tool_name, COUNT(*) AS uses FROM tool_uses t JOIN sessions s ON s.session_id = t.session_id WHERE s.source_agent = 'pi' GROUP BY t.tool_name ORDER BY uses DESC LIMIT 10",
        "SELECT project, MAX(duration_minutes) AS longest FROM sessions WHERE started_at >= datetime('now', '-1 month') GROUP BY project ORDER BY longest DESC LIMIT 10",
    ] {
        check(&db, q).unwrap_or_else(|e| panic!("{q}: {e}"));
    }
}

#[test]
fn TestAcrossAJoinAColumnThatExistsNowhereIsStillRejected() {
    let db = core();
    for q in [
        "SELECT t.tool_name FROM tool_uses t JOIN sessions s ON t.session_id = s.session_id WHERE t.invented_column = 'x' LIMIT 5",
        "SELECT invented_column FROM tool_uses JOIN sessions ON tool_uses.session_id = sessions.session_id LIMIT 5",
    ] {
        let e = check(&db, q).unwrap_err();
        assert!(e.contains("no such column"), "{q}: {e}");
    }
}

#[test]
fn TestAColumnOfAnotherTableWithoutTheJoinIsRejected() {
    let db = core();
    for q in [
        "SELECT tool_name, COUNT(*) AS usage_count FROM tool_uses WHERE source_agent = 'pi' GROUP BY tool_name ORDER BY usage_count DESC LIMIT 10",
    ] {
        let e = check(&db, q).unwrap_err();
        assert!(e.contains("no such column"), "{q}: {e}");
    }
}

#[test]
fn TestAJoinCannotReachAHiddenTable() {
    let db = core();
    for q in [
        "SELECT s.project, i.path FROM sessions s JOIN ingest_file_state i ON i.path = s.session_id LIMIT 5",
    ] {
        let e = check(&db, q).unwrap_err();
        assert!(e.contains("no such table"), "{q}: {e}");
    }
}

#[test]
fn TestTheGateAcceptsAReadOfTheVisibleTables() {
    let db = core();
    for q in [
        "SELECT COUNT(*) FROM memories WHERE supersedes IS NULL LIMIT 1",
        "SELECT id, content, created_at FROM memories WHERE layer = 'feedback' LIMIT 5",
        "SELECT AVG(response_latency_ms) FROM exchanges LIMIT 1",
        "SELECT s.project, COUNT(*) FROM sessions s GROUP BY s.project LIMIT 10",
        "SELECT substr(full_text, 1, 200) FROM thinking_blocks LIMIT 3",
        "SELECT json_extract(metadata, '$.for_agent') FROM memories LIMIT 1",
        "SELECT metadata -> '$.for_agent' FROM memories LIMIT 1",
        "SELECT metadata ->> '$.for_agent' FROM memories LIMIT 1",
        "SELECT DATE(started_at) FROM sessions LIMIT 1",
        "SELECT CURRENT_DATE, CURRENT_TIME, CURRENT_TIMESTAMP LIMIT 1",
        "SELECT 'memory' AS source, id FROM memories UNION ALL SELECT 'tool', id FROM tool_uses LIMIT 4",
    ] {
        check(&db, q).unwrap_or_else(|e| panic!("{q}: {e}"));
    }
}

#[test]
fn TestTheGateLetsOnlySelectThrough() {
    let db = core();
    for q in [
        "DELETE FROM memories",
        "UPDATE memories SET content = 'x'",
        "INSERT INTO memories (layer, content, origin) VALUES ('x', 'y', 'agent')",
        "DROP TABLE memories",
        "CREATE TABLE nueva (id INTEGER)",
        "ALTER TABLE memories ADD COLUMN x TEXT",
    ] {
        let e = check(&db, q).unwrap_err();
        assert!(e.contains("Only SELECT statements are allowed"), "{q}: {e}");
    }
}

#[test]
fn TestTheGateRejectsAChainedStatement() {
    let db = core();
    for q in [
        "SELECT 1; DROP TABLE memories",
        "SELECT id FROM memories LIMIT 1; DELETE FROM memories",
    ] {
        let e = check(&db, q).unwrap_err();
        assert!(e.contains("one statement"), "{q}: {e}");
    }
}

#[test]
fn TestTheEngineIsTheOneThatSaysWhatDoesNotExist() {
    for table in [
        "no_existe",
        "ingest_file_state",
        "proposals",
        "sqlite_master",
        "pragma_database_list",
    ] {
        let e = check(&core(), &format!("SELECT * FROM {table} LIMIT 1")).unwrap_err();
        assert!(e.contains("no such table"), "{e}");
    }
    assert!(
        check(&core(), "SELECT no_existe FROM memories LIMIT 1")
            .unwrap_err()
            .contains("no such column")
    );
}

#[test]
fn TestAnAttachedOnlyGateRejectsCoreTables() {
    let db = core();
    db.execute_batch(
        "ATTACH ':memory:' AS plugin_receipts; CREATE TABLE plugin_receipts.memories(id,content)",
    )
    .unwrap();
    let schemas = vec![String::from("plugin_receipts")];
    validate(
        &db,
        &schemas,
        "SELECT content FROM plugin_receipts.memories LIMIT 5",
    )
    .unwrap();
    assert!(validate(&db, &schemas, "SELECT content FROM memories LIMIT 5").is_err());
}

#[test]
fn TestAnAttachedSchemaUsesTheSameTableColumnAndFunctionGate() {
    let db = core();
    db.execute_batch("ATTACH ':memory:' AS plugin_receipts; CREATE TABLE plugin_receipts.receipts(id,title); CREATE TABLE plugin_receipts.ingest_file_state(path)").unwrap();
    check(&db, "SELECT title FROM plugin_receipts.receipts LIMIT 5").unwrap();
    for q in [
        "SELECT invented FROM plugin_receipts.receipts LIMIT 5",
        "SELECT path FROM plugin_receipts.ingest_file_state LIMIT 5",
        "SELECT readfile(title) FROM plugin_receipts.receipts LIMIT 5",
    ] {
        assert!(check(&db, q).is_err(), "{q}")
    }
}

#[test]
fn TestHiddenTableClassificationIsSharedAcrossSchemas() {
    for table in [
        "ingest_file_state",
        "sqlite_master",
        "pragma_database_list",
        "plugin_schema",
        "plugin_migrations",
        "migration_batches",
        "custody_memberships",
        "memory_records",
        "memory_records_fts",
        "memory_provenance",
        "memory_compatibility",
        "dedup_runs",
        "memory_id_remaps",
        "session_id_remaps",
        "exchange_id_remaps",
        "thinking_block_id_remaps",
    ] {
        assert!(hidden(table), "{table}");
    }
    assert!(!hidden("receipts"));
    assert!(!hidden("notes_fts_data"));
    assert!(hidden("plugin_roca_corpus.ingest_file_state"));
}

#[test]
fn TestTheGateRejectsFunctionsNotOnTheList() {
    let db = core();
    for q in [
        "SELECT load_extension('x') FROM memories LIMIT 1",
        "SELECT readfile('/etc/passwd') FROM memories LIMIT 1",
        "SELECT writefile('x', content) FROM memories LIMIT 1",
    ] {
        let e = check(&db, q).unwrap_err();
        assert!(e.contains("not allowed"), "{q}: {e}");
    }
}

#[test]
fn TestTheLimitIsAddedAndClamped() {
    for q in [
        "SELECT id FROM memories",
        "SELECT id FROM memories LIMIT 500000",
    ] {
        assert_eq!(
            check(&core(), q).unwrap(),
            "SELECT id FROM memories LIMIT 1000"
        );
    }
    assert!(check(&core(), "SELECT id FROM memories LIMIT 'muchas'").is_err());
}

#[test]
fn TestTheLimitClampHandlesWhitespaceOffsetsAndBothSQLiteForms() {
    for (q, want) in [
        ("\n  SELECT id FROM memories LIMIT 2000", "LIMIT 1000"),
        (
            "SELECT id FROM memories LIMIT 2000 OFFSET 4",
            "LIMIT 1000 OFFSET 4",
        ),
        ("SELECT id FROM memories LIMIT 4, 2000", "LIMIT 4, 1000"),
        (
            "SELECT id FROM memories LIMIT 2000 /* gap */ OFFSET 4",
            "LIMIT 1000 /* gap */ OFFSET 4",
        ),
        ("SELECT id AS [memory;id] FROM memories LIMIT 1", "LIMIT 1"),
        ("SELECT id AS [limit;id] FROM memories", "LIMIT 1000"),
    ] {
        assert!(limit(q).unwrap().contains(want), "{q}");
    }
    for q in [
        "SELECT id FROM memories LIMIT 1+100000",
        "SELECT id FROM memories LIMIT 1e6",
        "SELECT id FROM memories LIMIT 1 + 100000",
        "SELECT id FROM memories LIMIT 1 OFFSET 1+100000",
        "SELECT id FROM memories LIMIT 1, 1e6",
        "SELECT id FROM memories LIMIT +1",
        "SELECT id FROM memories LIMIT -1",
    ] {
        assert_eq!(limit(q).unwrap_err(), "LIMIT must be a numeric literal");
    }
}

#[test]
fn TestTheLimitIsEffectiveBeforeTrailingComments() {
    for q in [
        "SELECT id FROM memories -- trailing comment",
        "SELECT id FROM memories /* trailing comment",
        "SELECT id FROM memories LIMIT 500000 -- trailing comment",
    ] {
        let bounded = check(&core(), q).unwrap();
        assert!(
            bounded.starts_with("SELECT id FROM memories LIMIT 1000"),
            "{bounded}"
        );
    }
}

#[test]
fn TestTableValuedPragmasCannotReadSchemaIndirectly() {
    for q in [
        "SELECT * FROM pragma_table_info('memories')",
        "WITH hidden AS (SELECT * FROM pragma_table_info('ingest_file_state')) SELECT * FROM hidden",
        "SELECT id FROM memories WHERE id IN (SELECT cid FROM pragma_table_info('memories'))",
    ] {
        assert!(check(&core(), q).is_err(), "{q}")
    }
}

#[test]
fn TestTheGateRejectsWhatIsNotEvenAQuery() {
    for q in [
        "",
        "   ",
        "ATTACH DATABASE 'other.db' AS other",
        "PRAGMA table_info(memories)",
        "this is not sql",
        "SELECT id FROM memories\0",
    ] {
        assert!(check(&core(), q).is_err(), "{q}");
    }
    let e = check(
        &core(),
        "WITH results AS (SELECT id FROM memories UNION ALL SELECT id FROM (",
    )
    .unwrap_err();
    assert!(e.contains("SQL parse error") && !e.contains("EOF"), "{e}");
}

#[test]
fn TestTheGatePreparesTheLiveUnionShapes() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("internal/provider/query/sqlgate/testdata/union_coalesce");
    let mut n = 0;
    for entry in std::fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let q = std::fs::read_to_string(entry.path()).unwrap();
        let outcome = check(&core(), &q);
        if entry.file_name() == "01_fts_four_branch.sql" {
            outcome.unwrap();
        } else if let Err(e) = outcome {
            assert!(!e.contains("EOF"), "{e}");
        }
        n += 1;
    }
    assert_eq!(n, 5);
}

#[test]
fn TestTheGateAlsoLooksAtSubqueries() {
    let db = core();
    for q in [
        "SELECT id FROM memories WHERE id IN (SELECT id FROM proposals) LIMIT 1",
        "SELECT (SELECT COUNT(*) FROM ingest_file_state) AS n FROM memories LIMIT 1",
    ] {
        let e = check(&db, q).unwrap_err();
        assert!(e.contains("no such table"), "{q}: {e}");
    }
}

#[test]
fn TestRejectUnqualifiedNamesTheAttachedCandidates() {
    let db = plugins();
    for (q, want) in [
        (
            "SELECT content FROM memories WHERE content LIKE '%PROCESO ALPHA%'",
            "unqualified table \"memories\"; candidates: plugin_roca_ops.memories, plugin_roca_corpus.memories",
        ),
        (
            "SELECT content FROM plugin_roca_ops.memories WHERE content LIKE '%PROCESO ALPHA%'",
            "",
        ),
        (
            "SELECT content FROM plugin_roca_corpus.memories LIMIT 5",
            "",
        ),
        ("SELECT 1 AS n", ""),
        ("SELECT CURRENT_DATE, CURRENT_TIME", ""),
        (
            "SELECT name FROM layers",
            "unqualified table \"layers\"; candidates: plugin_roca_ops.layers",
        ),
        (
            "SELECT session_id FROM sessions",
            "unqualified table \"sessions\"; candidates: plugin_roca_corpus.sessions",
        ),
        (
            "WITH memories AS (SELECT 1 AS content) SELECT content FROM memories",
            "",
        ),
        (
            "WITH hits AS (SELECT content FROM memories) SELECT content FROM hits",
            "unqualified table \"memories\"; candidates: plugin_roca_ops.memories, plugin_roca_corpus.memories",
        ),
        ("SELECT content FROM main.memories", ""),
        (
            "SELECT 1 WHERE EXISTS (SELECT 1 FROM memories)",
            "unqualified table \"memories\"; candidates: plugin_roca_ops.memories, plugin_roca_corpus.memories",
        ),
        (
            "SELECT 1 FROM ingest_file_state",
            "no such table: \"ingest_file_state\" is not a table this query can read",
        ),
    ] {
        let result = check(&db, q);
        if want.is_empty() {
            result.unwrap();
        } else {
            assert_eq!(result.unwrap_err(), want, "{q}")
        }
    }
}

#[test]
fn TestRejectUnqualifiedUsesTheGateAttachedSchemas() {
    let db = plugins();
    check(&db, "SELECT content FROM plugin_roca_ops.memories LIMIT 5").unwrap();
    let e = check(&db, "SELECT content FROM memories LIMIT 5").unwrap_err();
    assert!(e.contains("plugin_roca_ops.memories"), "{e}");
}

#[test]
fn TestRejectUnqualifiedWithNoAttachedSchemasIsSilent() {
    let db = core();
    check(&db, "SELECT content FROM memories").unwrap();
    assert_eq!(schemas(&db).unwrap(), ["main"]);
}

#[test]
fn TestRejectUnqualifiedSQLiteExpressionsAndScopes() {
    let db = plugins();
    for q in [
        "SELECT content FROM (WITH hits AS (SELECT content FROM memories) SELECT content FROM hits)",
        "SELECT content FROM plugin_roca_ops.memories o ORDER BY (SELECT MAX(created_at) FROM memories WHERE content = o.content)",
        "SELECT COUNT(*) FILTER (WHERE EXISTS (SELECT 1 FROM memories)) FROM plugin_roca_ops.memories",
        "SELECT row_number() OVER (ORDER BY (SELECT MAX(created_at) FROM memories)) FROM plugin_roca_ops.memories",
        "SELECT row_number() OVER w FROM plugin_roca_ops.memories WINDOW w AS (PARTITION BY (SELECT content FROM memories))",
        "WITH hits AS (VALUES ((SELECT content FROM memories))) SELECT * FROM hits",
        "SELECT 1 WHERE 1 BETWEEN (SELECT COUNT(*) FROM memories) AND 2",
        "SELECT 1 WHERE 1 BETWEEN 0 AND (SELECT COUNT(*) FROM memories)",
        "SELECT (SELECT COUNT(*) FROM memories)",
        "SELECT * FROM memories",
        "SELECT 1 FROM memories",
        "SELECT COUNT(*) FROM memories",
        "SELECT content FROM \"memories\"",
        "SELECT content FROM [memories]",
        "SELECT content FROM 'memories'",
        "WITH hits AS (WITH memories AS (SELECT 'x' AS content) SELECT content FROM memories) SELECT m.content FROM hits h JOIN memories m ON m.content = h.content",
    ] {
        let e = check(&db, q).unwrap_err();
        assert!(
            e.contains("unqualified table") && e.contains("plugin_roca_ops.memories"),
            "{q}: {e}"
        );
        let qualified = q
            .replace("FROM memories", "FROM plugin_roca_ops.memories")
            .replace("FROM \"memories\"", "FROM plugin_roca_ops.memories")
            .replace("FROM [memories]", "FROM plugin_roca_ops.memories")
            .replace("FROM 'memories'", "FROM plugin_roca_ops.memories");
        if !q.contains("JOIN memories") {
            check(&db, &qualified).unwrap();
        }
    }
    for q in [
        "WITH memories AS (SELECT 'x' AS content) SELECT content FROM memories",
        "WITH memories AS (SELECT 'x' AS content) SELECT COUNT(*) FROM memories",
        "WITH memories AS (SELECT 'x' AS content) SELECT 1 WHERE EXISTS (SELECT 1 FROM memories)",
        "WITH memories AS (SELECT 'x' AS content), hits AS (SELECT content FROM memories) SELECT * FROM hits",
        "WITH RECURSIVE memories(content) AS (SELECT 1 UNION ALL SELECT content+1 FROM memories WHERE content<3) SELECT * FROM memories",
        "SELECT content FROM (WITH memories AS (SELECT 'x' AS content) SELECT content FROM memories)",
        "SELECT 'FROM memories' AS content /* FROM memories */",
    ] {
        check(&db, q).unwrap_or_else(|e| panic!("{q}: {e}"));
    }
    assert!(check(&db, "SELECT content FROM (").is_err());
}

#[test]
fn TestBoundConnectionCancelsAScanAfterTheFirstRow() {
    use std::time::{Duration, Instant};
    let p = crate::memory::service_tests::Lab::empty();
    let scan = |bounded| {
        let db = p.core();
        let mut stmt=db.prepare("WITH RECURSIVE t(n) AS(SELECT 1 UNION ALL SELECT n+1 FROM t WHERE n<8000000) SELECT n FROM t").unwrap();
        if bounded {
            super::bind_deadline(&db, Duration::from_millis(25)).unwrap();
        }
        let start = Instant::now();
        let mut rows = stmt.query([]).unwrap();
        assert_eq!(rows.next().unwrap().unwrap().get::<_, i64>(0).unwrap(), 1);
        let mut n = 1;
        loop {
            match rows.next() {
                Ok(Some(_)) => n += 1,
                Ok(None) => {
                    assert!(!bounded);
                    assert_eq!(n, 8_000_000);
                    break;
                }
                Err(e) => {
                    assert!(bounded);
                    assert_eq!(
                        e.sqlite_error_code(),
                        Some(rusqlite::ErrorCode::OperationInterrupted)
                    );
                    break;
                }
            }
        }
        start.elapsed()
    };
    let normal = scan(false);
    assert!(normal >= Duration::from_millis(80));
    let bounded = scan(true);
    assert!(
        bounded < normal && bounded < Duration::from_secs(1),
        "{bounded:?} vs {normal:?}"
    )
}

#[test]
fn TestTruncateMarksEveryClippedEdgeWithoutDroppingTheExcerptStart() {
    for (text, term, prefix, inside) in [
        ("0123456789".repeat(12), "", "012", ""),
        (
            "Alex, SDE: met Morgan after the synthetic launch".into(),
            "Morgan",
            "Alex, SDE",
            "Morgan",
        ),
        (
            "Our internationalization plan for the synthetic fleet".into(),
            "internationalization",
            "Our internationaliz",
            "",
        ),
    ] {
        let excerpt = super::excerpt(&text, 20, term);
        assert_eq!(excerpt.chars().count(), 20);
        assert!(
            excerpt.starts_with(prefix) && excerpt.contains(inside) && excerpt.ends_with('…'),
            "{excerpt}"
        )
    }
}
#[test]
fn TestMatchPositionTracksUnicodeCaseChanges() {
    for (text, want) in [("AȺneedle", 2), ("Kneedle", 1)] {
        assert_eq!(super::match_span(text, "needle"), Some((want, want + 6)))
    }
}
#[test]
fn TestTruncateKeepsTinyBudgetsBounded() {
    for budget in 1..=3 {
        let s = super::excerpt("Alex met Morgan after the launch", budget, "Morgan");
        assert_eq!(s.chars().count(), budget);
        assert!(s.ends_with('…'))
    }
}
#[test]
fn TestQueryExecutionBudgetDistinguishesDefaultDisabledAndConfigured() {
    for (setting, millis) in [(-1, 5000), (0, 5000), (-5000, 5000), (2750, 2750)] {
        assert_eq!(
            super::execution_budget(setting),
            std::time::Duration::from_millis(millis)
        )
    }
}

fn catalog(db: &Connection) -> (Connection, Vec<super::Table>) {
    super::validation_db(db, &schemas(db).unwrap()).unwrap()
}
#[test]
fn TestSemanticLayerListsTheVisibleTablesWithTheirColumns() {
    let (_, tables) = catalog(&core());
    for (table, cols) in [
        ("sessions", ["session_id", "source_agent"]),
        ("memories", ["content", "supersedes"]),
    ] {
        let found = tables.iter().find(|x| x.1 == table).unwrap();
        for c in cols {
            assert!(found.2.iter().any(|s| s == c), "{table}.{c}")
        }
    }
}
#[test]
fn TestSemanticLayerHidesWhatTheGateHides() {
    let (db, tables) = catalog(&core());
    assert!(tables.iter().all(|t| t.1 != "ingest_file_state"));
    assert!(db.prepare("SELECT * FROM ingest_file_state").is_err())
}
#[test]
fn TestSemanticLayerIsNotFooledByIndexesOrComments() {
    let db = core();
    db.execute_batch("ATTACH DATABASE ':memory:' AS plugin_synthetic;CREATE TABLE plugin_synthetic.memories(id INTEGER PRIMARY KEY, -- a comment that is not schema\nlayer TEXT);CREATE INDEX plugin_synthetic.idx_memories_layer ON memories(layer)").unwrap();
    let (_, tables) = catalog(&db);
    let visible: Vec<_> = tables
        .iter()
        .filter(|x| x.0 == "plugin_synthetic")
        .collect();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].1, "memories");
    assert_eq!(visible[0].2, ["id", "layer"])
}
#[test]
fn TestReadSchemaOverTheRealDDLFindsSupersedesOnlyInMemories() {
    let (_, tables) = catalog(&core());
    let carriers: Vec<_> = tables
        .iter()
        .filter(|t| t.2.iter().any(|c| c == "supersedes"))
        .map(|t| t.1.as_str())
        .collect();
    assert_eq!(carriers, ["memories"]);
    assert!(tables.iter().any(|t| t.1 == "sessions"));
    assert!(!tables.iter().any(|t| t.1 == "ingest_file_state"))
}
#[test]
fn TestTheSchemaDeclaresHowTheTablesJoin() {
    let (db, _) = catalog(&core());
    for table in ["tool_uses", "exchanges", "thinking_blocks"] {
        let join= db.query_row("SELECT \"from\"||'='||\"table\"||'.'||\"to\" FROM pragma_foreign_key_list(?) WHERE \"table\"='sessions'",[table],|r|r.get::<_,String>(0)).unwrap();
        assert_eq!(join, "session_id=sessions.session_id")
    }
}
#[test]
fn TestEveryDeclaredJoinExistsOnBothSides() {
    let (db, tables) = catalog(&core());
    let mut n = 0;
    for (_, table, columns, _) in &tables {
        let mut s = db
            .prepare("SELECT \"from\",\"table\",\"to\" FROM pragma_foreign_key_list(?)")
            .unwrap();
        for row in s
            .query_map([table], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .unwrap()
        {
            let (from, other, to) = row.unwrap();
            assert!(columns.contains(&from));
            assert!(tables.iter().any(|t| t.1 == other && t.2.contains(&to)));
            n += 1
        }
    }
    assert!(n >= 3)
}
#[test]
fn TestAJoinTowardsAHiddenTableIsNotDeclared() {
    let db = core();
    db.execute_batch("ATTACH DATABASE ':memory:' AS plugin_synthetic;CREATE TABLE plugin_synthetic.sessions(session_id TEXT PRIMARY KEY);CREATE TABLE plugin_synthetic.ingest_file_state(path TEXT PRIMARY KEY,session_id TEXT REFERENCES sessions(session_id));CREATE TABLE plugin_synthetic.tool_uses(id INTEGER PRIMARY KEY,session_id TEXT REFERENCES sessions(session_id),state_path TEXT REFERENCES ingest_file_state(path))").unwrap();
    let (checked, tables) = catalog(&db);
    assert!(!tables.iter().any(|t| t.1 == "ingest_file_state"));
    assert!(checked.prepare("SELECT u.id FROM plugin_synthetic.tool_uses u JOIN plugin_synthetic.sessions s ON u.session_id=s.session_id").is_ok());
    assert!(checked.prepare("SELECT u.id FROM plugin_synthetic.tool_uses u JOIN plugin_synthetic.ingest_file_state i ON u.state_path=i.path").is_err())
}
#[test]
fn TestReadSchemaOffersTheFTSTablesFromTheSearchDDL() {
    let (_, tables) = catalog(&core());
    for name in [
        "memories_fts",
        "exchanges_fts",
        "thinking_fts",
        "sessions_fts",
    ] {
        assert!(tables.iter().any(|t| t.1 == name && t.3), "{name}")
    }
    assert!(!tables.iter().any(|t| t.1 == "search_state"));
    assert_eq!(
        tables.iter().find(|t| t.1 == "exchanges_fts").unwrap().2,
        ["human_text", "agent_text"]
    )
}
#[test]
fn TestComposingPluginTablesLeavesTheProcessCatalogUnlabeled() {
    let (_, before) = catalog(&core());
    let db = core();
    db.execute_batch(
        "ATTACH ':memory:' AS plugin_synthetic;CREATE TABLE plugin_synthetic.receipts(id)",
    )
    .unwrap();
    let (_, composed) = catalog(&db);
    assert!(
        composed
            .iter()
            .any(|t| t.0 == "plugin_synthetic" && t.1 == "receipts")
    );
    assert_eq!(
        composed.iter().filter(|t| t.0 == "main").count(),
        before.len()
    );
    let (_, after) = catalog(&core());
    assert_eq!(after, before);
    assert!(after.iter().all(|t| t.0 == "main"))
}
#[test]
fn TestComposedPluginSchemaTeachesQueryableFTSColumns() {
    let db = plugins();
    db.execute_batch("CREATE TABLE plugin_roca_corpus.exchanges(id,session_id,human_text,agent_text,human_timestamp);CREATE VIRTUAL TABLE plugin_roca_corpus.exchanges_fts USING fts5(human_text,agent_text)").unwrap();
    let (_, tables) = catalog(&db);
    let row = tables
        .iter()
        .find(|t| t.0 == "plugin_roca_corpus" && t.1 == "exchanges_fts")
        .unwrap();
    assert!(row.3);
    assert_eq!(row.2, ["human_text", "agent_text"]);
    assert!(check(&db,"SELECT human_text,agent_text FROM plugin_roca_corpus.exchanges_fts WHERE exchanges_fts MATCH 'stone'").is_ok());
    assert!(check(&db, "SELECT sql FROM plugin_roca_corpus.sqlite_master").is_err())
}
