#![allow(non_snake_case)]
use super::*;
use crate::memory::service_tests::Lab;

use crate::reader::reading_tests::{bundled, seed_memory};
fn hub(id: i64, content: &str) -> (Lab, Connection) {
    let p = bundled(true);
    seed_memory(&p, id, content);
    let db = db::open(&p, true, false).unwrap();
    (p, db)
}
fn compatibility(db: &Connection, sql: &str) -> Value {
    // Legacy internal SELECTs use the core schema. Exec continues to require
    // qualified table names for plugin databases visible to CLI clients.
    let names = schemas(db).unwrap();
    let sql = limit(sql).unwrap();
    let tables = validate(db, &["main".into()], &sql).unwrap();
    read_validated(db, &sql, &tables, &names, 1000, (0, 0), Instant::now()).unwrap()
}
#[test]
fn TestCutoverServesLegacyCoreReadsFromTheHubWithoutOpeningRocaDB() {
    let (p, db) = hub(42, "Synthetic cutover quartz marker");
    let v = compatibility(&db, "SELECT id,content FROM memories LIMIT 5");
    assert_eq!(v["row_count"], 1);
    assert_eq!(v["rows"][0]["id"], 42);
    assert_eq!(v["rows"][0]["database"], "core");
    assert!(!p.db.exists());
}
#[test]
fn TestCutoverPreservesLegacyFTSIdentityAndRankShape() {
    let (_p, db) = hub(101, "Quartz quartz synthetic observatory");
    db::hub::search_views(&db).unwrap();
    let v = compatibility(
        &db,
        r#"SELECT m.id,m.content,f.rank FROM
 (SELECT rowid AS row_id,bm25(memories_fts) AS rank FROM memories_fts
 WHERE memories_fts MATCH '"quartz"') AS f
 JOIN memories AS m ON m.id=f.row_id ORDER BY f.rank,m.id LIMIT 10"#,
    );
    assert_eq!(v["row_count"], 1);
    assert_eq!(v["rows"][0]["id"], 101);
    assert!(v["rows"][0]["rank"].is_number());
}
#[test]
fn TestCutoverPreservesSessionSourceSurface() {
    let p = bundled(true);
    seed_memory(&p, 109, "Synthetic session surface marker");
    db::connect(&p.corpus,false).unwrap().execute_batch("INSERT INTO sessions(session_id,source_agent,source_surface) VALUES('synthetic-opencode','opencode','opencode-cli')").unwrap();
    let db = db::open(&p, true, false).unwrap();
    let v = compatibility(
        &db,
        "SELECT source_agent,source_surface FROM sessions WHERE session_id='synthetic-opencode'",
    );
    assert_eq!(v["row_count"], 1);
    assert_eq!(v["rows"][0]["source_agent"], "opencode");
    assert_eq!(v["rows"][0]["source_surface"], "opencode-cli");
}
#[test]
fn TestCutoverOpenProbesTheCompatibilityRouteWithoutScanningRecords() {
    let (_p, db) = hub(21, "Synthetic probe marker");
    let mut probe = db.prepare(db::hub::PROBE).unwrap();
    assert!(probe.query([]).unwrap().next().unwrap().is_none());
    let v = compatibility(&db, "SELECT id FROM memories LIMIT 1");
    assert_eq!(v["row_count"], 1);
    assert_eq!(v["rows"][0]["id"], 21);
}
#[test]
fn TestCostHubFTS() {
    let p = bundled(true);
    seed_memory(&p, 101, "Synthetic quartz memory");
    db::connect(&p.ops,false).unwrap().execute_batch("INSERT INTO memories(layer,content,origin) VALUES('project','quartz operational memory','agent')").unwrap();
    db::connect(&p.corpus,false).unwrap().execute_batch("INSERT INTO sessions(session_id,source_agent,title) VALUES('lab','fixture','quartz');
 WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<10000)
 INSERT INTO exchanges(session_id,exchange_number,human_text,agent_text) SELECT 'lab',i,'quartz human','quartz agent' FROM n;
 INSERT INTO thinking_blocks(session_id,full_text) VALUES('lab','quartz thinking')").unwrap();
    let db = db::open(&p, true, false).unwrap();
    let temporary = || {
        db.query_row(
            "SELECT COUNT(*) FROM sqlite_temp_master WHERE name LIKE '%_fts%'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    for (schema, table, n) in [
        ("plugin_roca_corpus", "exchanges_fts", 10000),
        ("plugin_roca_corpus", "thinking_fts", 1),
        ("plugin_roca_corpus", "sessions_fts", 1),
        ("plugin_roca_ops", "memories_fts", 1),
    ] {
        let sql =
            format!("SELECT count(*) AS n FROM {schema}.{table} WHERE {table} MATCH 'quartz'");
        let start = Instant::now();
        let v = execute_on(&db, &p, &sql, 1000, 0).unwrap();
        assert!(
            start.elapsed() < Duration::from_millis(200),
            "{sql}: {:?}",
            start.elapsed()
        );
        assert_eq!(v["rows"][0]["n"], n);
        assert_eq!(temporary(), 0);
        let unqualified = sql.replacen(&format!("{schema}."), "", 1);
        let error = execute_on(&db, &p, &unqualified, 1000, 0).unwrap_err();
        assert!(error.contains(&format!("{schema}.{table}")), "{error}");
    }
    assert_eq!(temporary(), 0);
}
#[test]
fn TestCutoverSearchPreservesSelectedCoreSurfaces() {
    let p = bundled(true);
    seed_memory(&p, 42, "Synthetic orchard memory");
    db::connect(&p.corpus,false).unwrap().execute_batch("INSERT INTO sessions(session_id,source_agent,source_surface,title) VALUES('synthetic-search','claude','claude-code','Synthetic orchard session');
 INSERT INTO exchanges(id,session_id,human_text) VALUES(43,'synthetic-search','Synthetic orchard exchange');
 INSERT INTO thinking_blocks(id,session_id,full_text) VALUES(44,'synthetic-search','Synthetic orchard thinking')").unwrap();
    for selection in ["core", "core,ops", "core,corpus", ""] {
        let mut c = Invocation::default();
        c.args.push("orchard".into());
        if !selection.is_empty() {
            c.flags.insert("databases".into(), selection.into());
        }
        let db = db::open_search(&p, true).unwrap();
        let answer = crate::search::query_on(&c, &p, &db, true).unwrap();
        let hits = answer["hits"].as_array().unwrap();
        assert_eq!(hits.len(), 4, "{selection}: {answer}");
        for (table, id) in [
            ("memories", "42"),
            ("sessions", "synthetic-search"),
            ("exchanges", "43"),
            ("thinking_blocks", "44"),
        ] {
            assert!(
                hits.iter().any(|h| h["table"] == table
                    && h["id"] == id
                    && h["snippet"].as_str().unwrap().contains("orchard")),
                "{selection}: {hits:?}"
            );
        }
        assert!(db.execute("CREATE TABLE denied(i)", []).is_err());
    }
}
