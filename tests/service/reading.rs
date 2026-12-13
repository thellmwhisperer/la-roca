#![allow(non_snake_case)]
use super::*;
use crate::memory::service_tests::Lab;

use crate::search::{parse_databases, scope};
fn database(name: &str, schema: &str) -> Database {
    Database {
        name: name.into(),
        schema: schema.into(),
        source: sql::source(schema),
        ids: vec![],
    }
}
fn inventory(entries: Vec<Database>) -> Inventory {
    let db = Connection::open_in_memory().unwrap();
    for item in &entries[1..] {
        db.execute("ATTACH ':memory:' AS ?", [&item.schema])
            .unwrap();
    }
    Inventory {
        db,
        databases: entries,
        warnings: vec![],
    }
}
#[test]
fn TestParseDatabaseList() {
    for (raw, expect) in [
        ("", vec![]),
        ("  ", vec![]),
        ("corpus", vec!["corpus"]),
        ("corpus,ops", vec!["corpus", "ops"]),
        (" cron, corpus ", vec!["cron", "corpus"]),
        ("all", vec!["all"]),
    ] {
        assert_eq!(parse_databases(raw).unwrap(), expect)
    }
    assert!(
        parse_databases("all,corpus")
            .unwrap_err()
            .contains("cannot be combined")
    );
    assert!(
        parse_databases("corpus,")
            .unwrap_err()
            .contains("empty database name")
    );
}
#[test]
fn TestResolveScopeSelectsOnlyNamedDatabases() {
    let i = inventory(vec![
        database("core", "main"),
        database("corpus", "plugin_roca_corpus"),
        database("ops", "plugin_roca_ops"),
    ]);
    for raw in ["", "all", "corpus,ops"] {
        let schemas = scope(&i.db, Some(raw)).unwrap();
        let names = i.scope(raw).unwrap();
        if raw == "corpus,ops" {
            assert_eq!(schemas, ["plugin_roca_corpus", "plugin_roca_ops"]);
            assert_eq!(names["databases"], json!(["corpus", "ops"]));
        } else {
            assert_eq!(schemas, ["main", "plugin_roca_corpus", "plugin_roca_ops"]);
            assert_eq!(names["databases"], json!(["core", "corpus", "ops"]));
        }
    }
    let expected = "unknown database \"nope\"; attached databases: core, corpus, ops";
    assert_eq!(scope(&i.db, Some("nope")).unwrap_err(), expected);
    assert_eq!(i.scope("nope").unwrap_err(), expected);
}
#[test]
fn TestDefaultScopeWithoutCorpusStillIncludesOps() {
    let i = inventory(vec![
        database("core", "main"),
        database("ops", "plugin_roca_ops"),
    ]);
    assert_eq!(scope(&i.db, None).unwrap(), ["main", "plugin_roca_ops"]);
    assert_eq!(i.scope("").unwrap()["databases"], json!(["core", "ops"]));
}
#[test]
fn TestResolveDatabaseScopeUsesTheFeatureGatedRuntimeInventory() {
    let mut i = inventory(vec![
        database("core", "main"),
        database("corpus", "plugin_roca_corpus"),
    ]);
    i.warnings.push("synthetic inventory warning".into());
    let s = i.scope("all").unwrap();
    assert_eq!(s["databases"], json!(["core", "corpus"]));
    assert_eq!(s["warnings"], json!(["synthetic inventory warning"]));
    assert_eq!(s["selected"].as_array().unwrap().len(), 2);
    assert_eq!(s["selected"][1]["source"], "plugin:roca-corpus");
}
#[test]
fn TestResolveDatabaseScopeKeepsDuplicateCanonicalNamesBySource() {
    let i = inventory(vec![
        database("core", "main"),
        database("shared", "plugin_fixture_first"),
        database("shared", "plugin_fixture_second"),
    ]);
    let s = i.scope("all").unwrap();
    assert_eq!(s["databases"], json!(["core", "shared", "shared"]));
    assert_eq!(
        s["selected"],
        json!([{"source":"core","database":"core"},{"source":"plugin:fixture-first","database":"shared"},{"source":"plugin:fixture-second","database":"shared"}])
    );
}
fn bundled(cutover: bool) -> Lab {
    let p = if cutover { Lab::empty() } else { Lab::new() };
    fs::write(
        &p.config,
        format!(
            "[features]\nplugins=true\nroca_ops=true\n[layout]\nserving='{}'\n",
            if cutover { "cutover" } else { "legacy-serving" }
        ),
    )
    .unwrap();
    for (path, ddl, doc) in [
        (
            &p.ops,
            include_str!("../../src/db/schema/ops.sql"),
            include_str!("../../src/db/schema/ops.json"),
        ),
        (
            &p.corpus,
            include_str!("../../src/db/schema/corpus.sql"),
            include_str!("../../src/db/schema/corpus.json"),
        ),
    ] {
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("plugin.json"), doc).unwrap();
        let db = db::connect(path, false).unwrap();
        db.execute_batch(ddl).unwrap();
        db.execute_batch(include_str!("../../src/db/schema/ledger.sql"))
            .unwrap();
    }
    p
}
#[test]
fn TestBundledCorpusIsAlwaysResidentWithoutTheGenericPluginFlag() {
    let p = bundled(false);
    fs::write(&p.config, "[features]\nplugins=false\nroca_ops=false\n").unwrap();
    let i = Inventory::load(&p, true).unwrap();
    let s = i.scope("").unwrap();
    assert_eq!(s["databases"], json!(["core", "corpus"]));
    assert_eq!(s["selected"][1]["source"], "plugin:roca-corpus");
    assert!(i.warnings.is_empty());
    assert_eq!(
        scope(&i.db, Some("roca-corpus")).unwrap(),
        ["plugin_roca_corpus"]
    );
}
#[test]
fn TestReadOnlyAnswersFromCoreWithoutTheBundledCorpus() {
    let p = Lab::new();
    p.core()
        .execute_batch("INSERT INTO sessions(session_id) VALUES ('local-only')")
        .unwrap();
    let i = Inventory::load(&p, true).unwrap();
    assert_eq!(i.databases.len(), 1);
    assert_eq!(i.warnings.len(), 1);
    assert!(i.warnings[0].contains("roca-corpus"));
    let s = i.scope("all").unwrap();
    assert_eq!(s["databases"], json!(["core"]));
    assert_eq!(s["warnings"], json!(i.warnings));
    let result = request(
        &p,
        &i,
        &mut HashMap::new(),
        json!({"sql":"SELECT session_id FROM sessions"}),
    )
    .unwrap();
    assert_eq!(result["rows"][0]["session_id"], "local-only");
    assert!(!p.corpus.exists());
}
#[test]
fn TestResidentQueriesAcquireIndependentReadConnections() {
    let p = bundled(false);
    let [a, b] = [0, 1]
        .map(|_| db::open_sql(&p, true, "SELECT count(*) FROM plugin_roca_ops.memories").unwrap());
    for connection in [&a, &b] {
        assert_eq!(
            connection
                .query_row("SELECT count(*) FROM plugin_roca_ops.memories", [], |r| r
                    .get::<_, i64>(
                    0
                ))
                .unwrap(),
            0
        );
    }
    a.execute("DETACH plugin_roca_ops", []).unwrap();
    assert!(
        sql::schemas(&b)
            .unwrap()
            .contains(&"plugin_roca_ops".to_owned())
    );
}
#[test]
fn TestExecReaderIndependentIngestAttachments() {
    for cutover in [false, true] {
        let p = bundled(cutover);
        for n in 0..9 {
            let name = format!("lab{n}");
            let dir = p.plugins.join(&name);
            fs::create_dir(&dir).unwrap();
            let db = db::connect(&dir.join("roca-ops.db"), false).unwrap();
            db.execute_batch(include_str!("../../src/db/schema/ops.sql"))
                .unwrap();
            db.execute_batch(include_str!("../../src/db/schema/ledger.sql"))
                .unwrap();
            db.execute_batch("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<1001)
 INSERT INTO memories(id,layer,content,origin) SELECT i,'discovery','synthetic attachment','agent' FROM n").unwrap();
            let mut m: Value =
                serde_json::from_str(include_str!("../../src/db/schema/ops.json")).unwrap();
            m["name"] = json!(name);
            m["databases"][0]["alias"] = json!(name);
            m["databases"][0]["attachment"] = json!("on-demand");
            fs::write(dir.join("plugin.json"), m.to_string()).unwrap();
        }
        let resident = || sql::schemas(&db::open(&p, true, false).unwrap()).unwrap();
        assert_eq!(
            resident(),
            ["main", "plugin_roca_ops", "plugin_roca_corpus"]
        );
        let mut cursors = HashMap::new();
        for n in 0..9 {
            let sql = format!("SELECT id FROM lab{n}.memories ORDER BY id");
            let cursor = Cursor::open(&p, &sql)
                .unwrap_or_else(|e| panic!("{e}, warnings: {:?}", db::plugin_warnings(&p)));
            let rows = cursor.next().unwrap();
            assert_eq!(rows.len(), 500);
            assert_eq!(rows[0]["id"], 1);
            cursors.insert(n, cursor);
        }
        for owner in [0, 1] {
            for n in (owner..9).step_by(2) {
                let cursor = cursors.remove(&n).unwrap();
                let page = cursor.next().unwrap();
                assert_eq!(page.len(), 500);
                assert_eq!(page[0]["id"], 501);
                drop(cursor);
                assert!(cursors.remove(&n).is_none());
            }
            assert_eq!(cursors.len(), if owner == 0 { 4 } else { 0 });
            assert_eq!(resident().len(), 3);
        }
    }
}
fn seed_memory(p: &Paths) {
    db::connect(&p.ops,false).unwrap().execute_batch("INSERT INTO memory_records(canonical_digest,provenance,layer,content,origin) VALUES('seed','core','project','Synthetic cursor marker','agent');
 INSERT INTO migration_batches(migration,batch_id,destination_table,source_database,source_table,row_count,canonical_digest,high_water_mark) VALUES('data2-memory-custody','fixture','memory_records','core','memories',1,'seed','42');
 INSERT INTO custody_memberships(migration,source_database,source_table,source_key,destination_table,destination_key,canonical_digest,batch_id) VALUES('data2-memory-custody','core','memories','42','memory_records','1','seed','fixture')").unwrap();
}
#[test]
fn TestExecReaderCutoverConnections() {
    let p = bundled(true);
    seed_memory(&p);
    // The internal cursor opener consumes SQL that has already passed the
    // public gate. Exercise the compatibility view on its own connection.
    let query = "SELECT id, content FROM memories";
    let cursor = Cursor::start(db::open_sql(&p, true, query).unwrap(), query.into(), None).unwrap();
    let mut cursors = HashMap::from([("test".into(), cursor)]);
    let i = Inventory::load(&p, true).unwrap();
    let result = request(&p, &i, &mut cursors, json!({"cursor":"test"})).unwrap();
    assert_eq!(result["row_count"], 1);
    assert_eq!(result["rows"][0]["id"], 42);
    assert_eq!(result["rows"][0]["content"], "Synthetic cursor marker");
    assert!(
        i.db.execute("CREATE TABLE forbidden_write(id INTEGER)", [])
            .is_err()
    );
    assert!(Cursor::open(&p, "DELETE FROM memories").is_err());
    assert!(cursors.is_empty());
    assert!(!p.db.exists());
}
