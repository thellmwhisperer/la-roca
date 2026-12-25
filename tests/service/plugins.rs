#![allow(non_snake_case)]
use super::*;
use crate::memory::service_tests::Lab;

use crate::{db, sql};
fn lab() -> Lab {
    let p = Lab::new();
    fs::write(&p.config, "[features]\nplugins=true\nroca_ops=false\n").unwrap();
    p
}
fn setup(p: &Paths, name: &str, columns: &str) -> PathBuf {
    let dir = p.plugins.join(name);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("records.db");
    Connection::open(&path).unwrap().execute_batch("CREATE TABLE records(id INTEGER PRIMARY KEY, value TEXT); INSERT INTO records VALUES(1,'cobalt')").unwrap();
    fs::write(dir.join("semantic.yaml"),format!("version: 1\ndescription: Synthetic records.\ncustody: {}\nquestions: [Which records exist?]\ntables:\n  - name: records\n    description: One record.\n    columns: [{columns}]\n",name=="custodial")).unwrap();
    path
}
fn package(name: &str, alias: &str) -> Value {
    json!({"name":name,"binary":format!("roca-{name}"),"schema":1,"version":"1.0.0",
 "databases":[{"name":"records","path":"records.db","alias":alias,"attachment":"resident","retention":"Keep the full history."}],
 "semantic":{"databases":[{"database":"records","description":"Records.","questions":["Which records?"],"tables":[{"name":"records","description":"One record.","columns":["id","value"]}]}]},
 "verbs":[{"name":"inspect","description":"Inspect records.","capability":"inspect"}],
 "capabilities":[{"name":"inspect","command":["inspect"]}]})
}
fn declare(p: &Paths, m: &Value) -> PathBuf {
    let dir = p.plugins.join(field(m, "name"));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("plugin.json"), m.to_string()).unwrap();
    dir
}
fn clean(p: &Paths) -> Vec<(PathBuf, Value)> {
    let d = checked(p).unwrap();
    assert!(d.warnings.is_empty(), "{:?}", d.warnings);
    d.packages
}
fn saved(p: &Paths) -> Value {
    super::super::registry(p, &crate::db::config_toml(p).unwrap()).unwrap();
    serde_json::from_slice(&fs::read(p.plugins.join("vector-registry.json")).unwrap()).unwrap()
}
#[test]
fn TestAnUndeclaredTableIsAnOrphanThePluginServesWithout() {
    let p = lab();
    let file = setup(&p, "well-formed", "id,value");
    let db = Connection::open(file).unwrap();
    db.execute_batch("CREATE TABLE layers(name TEXT PRIMARY KEY,description TEXT NOT NULL,added_by TEXT DEFAULT 'kernel');INSERT INTO layers(name,description) VALUES('knowledge','#461 fixture')").unwrap();
    let d = checked(&p).unwrap();
    assert_eq!(d.packages.len(), 1);
    assert_eq!(d.warnings.len(), 1);
    assert!(d.warnings[0].contains("layers"));
    let query = |q| sql::execute(&p, true, q, 0, 0);
    assert!(
        query("SELECT * FROM plugin_well_formed.layers")
            .unwrap_err()
            .contains("layers")
    );
    assert_eq!(
        query("SELECT value FROM plugin_well_formed.records").unwrap()["rows"][0]["value"],
        "cobalt"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM layers", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    )
}
#[test]
fn TestDeclaredTableDriftStaysFatalAroundOrphanTolerance() {
    let p = lab();
    let path = setup(&p, "well-formed", "id,value");
    let db = Connection::open(path).unwrap();
    db.execute_batch("DROP TABLE records;CREATE TABLE undeclared_leftover (fixture TEXT)")
        .unwrap();
    let d = checked(&p).unwrap();
    assert!(d.packages.is_empty());
    assert!(d.warnings[0].contains("missing database table records"));
    db.execute_batch("CREATE TABLE records(id,value,extra_column TEXT)")
        .unwrap();
    let next = checked(&p).unwrap();
    assert!(next.packages.is_empty());
    assert!(next.warnings[0].contains("columns for records"))
}
#[test]
fn TestFixturePluginsDiscoverValidateAndDeclareCustody() {
    let p = lab();
    let path = setup(&p, "well-formed", "id,value");
    setup(&p, "lying", "id,outstanding_cents");
    setup(&p, "custodial", "id,value");
    let d = discover(&p).unwrap();
    assert_eq!(d.packages.len(), 3);
    assert!(d.warnings.is_empty());
    assert_eq!(d.packages[0].1["databases"][0]["custody"], true);
    let db = Connection::open(path).unwrap();
    for table in [
        "dedup_runs",
        "memory_id_remaps",
        "session_id_remaps",
        "exchange_id_remaps",
        "thinking_block_id_remaps",
    ] {
        db.execute_batch(&format!("CREATE TABLE {table}(fixture TEXT)"))
            .unwrap()
    }
    let valid = checked(&p).unwrap();
    assert_eq!(valid.packages.len(), 2);
    assert!(
        valid
            .warnings
            .iter()
            .any(|s| s.contains("outstanding_cents"))
    )
}
#[test]
fn TestValidationPreservesInspectedFTS5Kind() {
    let p = lab();
    let mut m = package("synthetic", "synthetic_records");
    m["semantic"]["databases"][0]["tables"] = json!(
        ["documents_search", "receipts_fts"]
            .map(|name| json!({"name":name,"description":"Search.","columns":["body"]}))
    );
    let dir = declare(&p, &m);
    Connection::open(dir.join("records.db")).unwrap().execute_batch("CREATE VIRTUAL TABLE documents_search USING fts5(body);CREATE TABLE receipts_fts(body TEXT);INSERT INTO documents_search VALUES('wharf')").unwrap();
    assert_eq!(clean(&p).len(), 1);
    let search = |name: &str| {
        sql::execute(
            &p,
            true,
            &format!("SELECT body FROM synthetic_records.{name} WHERE {name} MATCH 'wharf'"),
            0,
            0,
        )
    };
    assert_eq!(search("documents_search").unwrap()["row_count"], 1);
    assert!(search("receipts_fts").is_err())
}
#[test]
fn TestReadOnlyValidationTracksCommittedWALWithoutChangingSharedMemory() {
    if let Some(home) = std::env::var_os("ROCA_TEST_WAL_VALIDATION") {
        let home = PathBuf::from(home);
        assert!(home.starts_with(Path::new(env!("CARGO_MANIFEST_DIR")).join(".scratch")));
        let p = Paths::resolve(None).unwrap();
        assert_eq!(p.home, home);
        assert_eq!(clean(&p).len(), 1);
        let path = p.plugins.join("live/records.db");
        return check_committed(&path);
    }
    let p = lab();
    let path = setup(&p, "live", "id,value");
    let writer = Connection::open(&path).unwrap();
    writer.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; INSERT INTO records VALUES(2,'second')").unwrap();
    let shared = path.with_extension("db-shm");
    let before = fs::read(&shared).unwrap();
    // The writer already has the shared index mapped writable. Use a
    // separate reader process so SQLite cannot reuse the writer's mapping.
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env("HOME", &p.home)
        .env("USERPROFILE", &p.home)
        .env("TMPDIR", &p.home)
        .env("ROCA_TEST_WAL_VALIDATION", &p.home)
        .arg("TestReadOnlyValidationTracksCommittedWALWithoutChangingSharedMemory")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(fs::read(shared).unwrap() == before);
    assert!(!fs::read_dir(&p.home).unwrap().flatten().any(|f| {
        f.file_name()
            .to_string_lossy()
            .starts_with("roca-read-only-snapshot-")
    }))
}
fn check_committed(path: &Path) {
    let reader = db::connect(path, true).unwrap();
    assert_eq!(
        reader
            .query_row("SELECT count(*) FROM records", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(reader.path().unwrap(), path.to_str().unwrap());
    assert!(reader.is_readonly("main").unwrap());
    let uri = ro_uri(path);
    assert!(uri.contains("mode=ro") && !uri.contains("immutable"));
}
#[test]
fn TestSchemaNamesThatNormalizeTheSameRemainUnambiguous() {
    let p = lab();
    for slug in ["a-b", "a_b"] {
        setup(&p, slug, "id,value");
    }
    let dbs = clean(&p);
    assert_eq!(dbs.len(), 2);
    let names: Vec<_> = dbs
        .iter()
        .map(|(_, doc)| field(&doc["databases"][0], "alias"))
        .collect();
    assert_ne!(names[0], names[1]);
    assert!(names.iter().all(|name| name.starts_with("plugin_a_b_")))
}
#[test]
fn TestInstallerScratchDirectoriesAreNeverDiscoveredAsPlugins() {
    let p = lab();
    for name in ["well-formed", ".well-formed.previous", ".install-2451"] {
        setup(&p, name, "id,value");
    }
    let list = clean(&p);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].1["name"], "well-formed")
}
#[test]
fn TestExecutableOnlyPackagesAreNotDataPlugins() {
    let p = lab();
    setup(&p, "well-formed", "id,value");
    setup(&p, "synthetic-exec", "id,value");
    fs::write(
        p.plugins.join("synthetic-exec/.roca-plugin.json"),
        r#"{"schema":1,"kind":"executable"}"#,
    )
    .unwrap();
    let d = clean(&p);
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].1["name"], "well-formed")
}
#[test]
fn TestAPluginReachedThroughARelativeRootStillOpensReadOnly() {
    let lab = lab();
    let file = setup(&lab, "well-formed", "id,value");
    let mut p: Paths = (*lab).clone();
    p.plugins = p
        .plugins
        .strip_prefix(env!("CARGO_MANIFEST_DIR"))
        .unwrap()
        .into();
    assert_eq!(clean(&p).len(), 1);
    let query = "SELECT value FROM plugin_well_formed.records";
    let c = db::open_sql(&p, true, query).unwrap();
    assert_eq!(
        c.query_row(query, [], |r| r.get::<_, String>(0)).unwrap(),
        "cobalt"
    );
    assert!(c.is_readonly("plugin_well_formed").unwrap());
    let db = connect(&file, true).unwrap();
    assert_eq!(
        db.query_row("pragma busy_timeout", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        15000
    )
}
#[test]
fn TestManifestEngineDiscoversAttachesComposesAndRegisters() {
    let p = lab();
    let mut m = package("synthetic", "synthetic_records");
    m["semantic"]["databases"][0]["tables"][0]["columns"] = json!(["id", "value", "created_at"]);
    m["semantic"]["databases"].as_array_mut().unwrap().push(json!({"database":"runs","description":"History.","questions":["Which runs failed?"],"tables":[{"name":"runs","description":"One run.","columns":["id","error"]}]}));
    m["databases"].as_array_mut().unwrap().push(json!({"name":"runs","path":"runs.db","alias":"synthetic_runs","attachment":"resident","retention":"keep failures"}));
    m["vector"] = json!({"databases":[{"database":"records","tables":[{"name":"records","id_column":"id","text_columns":["value"],"time_columns":["created_at"],"chunking":{"max_chars":2400,"overlap_chars":240}}]}]});
    let dir = declare(&p, &m);
    Connection::open(dir.join("records.db")).unwrap().execute_batch("CREATE TABLE records(id INTEGER PRIMARY KEY,value TEXT,created_at TEXT);INSERT INTO records(value,created_at) VALUES('cobalt','2026-01-01')").unwrap();
    Connection::open(dir.join("runs.db")).unwrap().execute_batch("CREATE TABLE runs(id INTEGER PRIMARY KEY,error TEXT);INSERT INTO runs(error) VALUES('synthetic failure')").unwrap();
    let docs = clean(&p);
    let doc = &docs[0].1;
    assert_eq!(doc["databases"].as_array().unwrap().len(), 2);
    assert_eq!(doc["binary"], "roca-synthetic");
    assert_eq!(
        doc["verbs"][0]["capability"],
        doc["capabilities"][0]["name"]
    );
    assert_eq!(doc["capabilities"][0]["command"], json!(["inspect"]));
    let registry = saved(&p);
    assert_eq!(registry["routes"].as_array().unwrap().len(), 2);
    assert_eq!(registry["routes"][0]["database"], "records");
    assert_eq!(registry["routes"][1]["database"], "runs");
    assert_eq!(registry["databases"].as_array().unwrap().len(), 1);
    let first = &registry["databases"][0];
    assert_eq!(first["alias"], "synthetic_records");
    assert_eq!(first["path"], "records.db");
    assert_eq!(
        first["tables"][0]["columns"],
        json!(["id", "value", "created_at"])
    );
    assert_eq!(first["tables"][0]["text_columns"], json!(["value"]));
    let query = "SELECT value,error FROM synthetic_records.records CROSS JOIN synthetic_runs.runs";
    let row = &sql::execute(&p, true, query, 0, 0).unwrap()["rows"][0];
    assert_eq!(row["value"], "cobalt");
    assert_eq!(row["error"], "synthetic failure");
    let reader = db::open_sql(&p, true, query).unwrap();
    assert!(
        reader
            .execute(
                "INSERT INTO synthetic_records.records(value) VALUES('forbidden')",
                []
            )
            .is_err()
    );
    m["databases"][0]["path"] = json!("/outside.db");
    declare(&p, &m);
    assert!(discover(&p).unwrap().packages.is_empty());
    assert!(saved(&p)["databases"].as_array().unwrap().is_empty())
}
#[test]
fn TestManifestAliasCollisionsAreReportedInsteadOfSilentlyRewritten() {
    let p = lab();
    for name in ["alpha", "beta"] {
        setup(&p, name, "id,value");
        declare(&p, &package(name, "shared_alias"));
    }
    let both = discover(&p).unwrap();
    assert!(both.packages.is_empty());
    assert_eq!(both.warnings.len(), 1);
    assert!(both.warnings[0].contains("shared_alias") && both.warnings[0].contains("alpha, beta"));
    fs::write(
        p.plugins.join("alpha/.roca-plugin.json"),
        r#"{"schema":1,"source":"bundled:roca"}"#,
    )
    .unwrap();
    let kept = discover(&p).unwrap();
    assert_eq!(kept.packages.len(), 1);
    assert_eq!(kept.packages[0].1["name"], "alpha");
    assert_eq!(kept.packages[0].1["databases"][0]["alias"], "shared_alias");
    assert_eq!(kept.warnings.len(), 1);
    assert!(kept.warnings[0].contains("beta is unavailable"))
}
#[test]
fn TestADerivedAliasYieldsToTheDeclaredAliasItCollidesWith() {
    let p = lab();
    for name in ["roca_corpus", "declared"] {
        setup(&p, name, "id,value");
    }
    declare(&p, &package("declared", "plugin_roca_corpus"));
    let found = clean(&p);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].1["databases"][0]["alias"], "plugin_roca_corpus");
    assert!(field(&found[1].1["databases"][0], "alias").starts_with("plugin_roca_corpus_"))
}
#[test]
fn TestMalformedManifestNeverFallsBackToALegacySemanticFile() {
    let p = lab();
    setup(&p, "synthetic", "id,value");
    fs::write(
        p.plugins.join("synthetic/plugin.json"),
        r#"{"schema":1,"databases":[}"#,
    )
    .unwrap();
    let d = discover(&p).unwrap();
    assert!(d.packages.is_empty());
    assert_eq!(d.warnings.len(), 1);
    assert!(d.warnings[0].contains("plugin.json"))
}
#[test]
fn TestMissingChronologicalColumnsDoNotExpelAPlugin() {
    let p = lab();
    let mut m = package("synthetic", "plugin_synthetic_records");
    m["semantic"]["databases"][0]["tables"][0] =
        json!({"name":"sessions","description":"One session.","columns":["session_id","title"]});
    m["vector"] = json!({"databases":[{"database":"records","tables":[{"name":"sessions","id_column":"session_id","text_columns":["title"]}]}]});
    let dir = declare(&p, &m);
    Connection::open(dir.join("records.db")).unwrap().execute_batch("CREATE TABLE sessions(session_id TEXT PRIMARY KEY,title TEXT);INSERT INTO sessions VALUES('s1','synthetic title')").unwrap();
    assert_eq!(clean(&p).len(), 1);
    let registry = saved(&p);
    let table = &registry["databases"][0]["tables"][0];
    assert_eq!(table["name"], "sessions");
    assert!(table["time_columns"].is_null() && table["time_join"].is_null())
}
/// One declared table, one undeclared table and the declared views over them.
fn views(p: &Paths, declared: &[(&str, &str)], ddl: &str) -> PathBuf {
    let mut m = package("synthetic", "synthetic_records");
    let tables = m["semantic"]["databases"][0]["tables"]
        .as_array_mut()
        .unwrap();
    for (name, column) in declared {
        tables.push(json!({"name":name,"description":"A view.","columns":[column]}));
    }
    let path = declare(p, &m).join("records.db");
    Connection::open(&path)
        .unwrap()
        .execute_batch(&format!(
            "CREATE TABLE records(id INTEGER PRIMARY KEY,value TEXT);
             INSERT INTO records VALUES(1,'cobalt');
             CREATE TABLE private(secret TEXT);
             INSERT INTO private VALUES('synthetic secret');
             {ddl}"
        ))
        .unwrap();
    path
}
#[test]
fn TestADeclaredViewCannotReadAnUndeclaredTable() {
    let p = lab();
    views(
        &p,
        &[
            ("plain", "secret"),
            ("joined", "value"),
            ("nested", "secret"),
            ("presence", "n"),
            ("tally", "n"),
            ("filtered", "value"),
            ("catalog", "sql"),
        ],
        "CREATE VIEW plain AS SELECT secret FROM private;
         CREATE VIEW joined AS SELECT r.value FROM records r JOIN private p ON p.secret<>r.value;
         CREATE VIEW helper AS SELECT secret FROM private;
         CREATE VIEW nested AS SELECT secret FROM helper;
         CREATE VIEW presence AS SELECT 1 AS n FROM PRIVATE;
         CREATE VIEW tally AS SELECT count(*) AS n FROM private;
         CREATE VIEW filtered AS SELECT value FROM records WHERE EXISTS(SELECT 1 FROM private);
         CREATE VIEW catalog AS SELECT sql FROM sqlite_schema;",
    );
    for (view, table) in [
        ("plain", "private"),
        ("joined", "private"),
        ("nested", "private"),
        ("presence", "private"),
        ("tally", "private"),
        ("filtered", "private"),
        ("catalog", "sqlite_"),
    ] {
        for q in [
            format!("SELECT * FROM synthetic_records.{view}"),
            format!("SELECT count(*) AS n FROM synthetic_records.{view}"),
            format!("WITH c AS (SELECT * FROM synthetic_records.{view}) SELECT * FROM c"),
        ] {
            let e = match sql::execute(&p, true, &q, 0, 0) {
                Ok(v) => panic!("{q} answered {v}"),
                Err(e) => e.to_ascii_lowercase(),
            };
            assert!(
                e.contains(table) && e.contains("is not a table this query can read"),
                "{q}: {e}"
            )
        }
    }
    // The vector reader pages through its own statement on the same gate.
    let q = "SELECT secret FROM synthetic_records.plain";
    let db = db::open_sql(&p, true, q).unwrap();
    assert!(
        sql::prepare_cursor(&db, q)
            .unwrap_err()
            .contains("is not a table this query can read")
    );
}
#[test]
fn TestADeclaredViewOverDeclaredTablesStillAnswers() {
    let p = lab();
    views(
        &p,
        &[
            ("plain", "value"),
            ("nested", "value"),
            ("tally", "n"),
            ("words", "word"),
            ("parts", "n"),
            ("documents", "body"),
            ("found", "body"),
            ("through", "value"),
        ],
        "CREATE VIEW plain AS SELECT value FROM RECORDS;
         CREATE VIEW nested AS SELECT value FROM plain;
         CREATE VIEW tally AS WITH private AS (SELECT value FROM records) SELECT count(*) AS n FROM private;
         CREATE VIEW words AS SELECT j.value AS word FROM records, json_each('[\"amber\"]') j;
         CREATE VIEW parts AS SELECT count(*) AS n FROM records, json_each('[1,2,3]');
         CREATE VIRTUAL TABLE documents USING fts5(body);
         INSERT INTO documents VALUES('wharf');
         CREATE VIEW found AS SELECT body FROM documents WHERE documents MATCH 'wharf';
         CREATE VIEW bridge AS SELECT value FROM records;
         CREATE VIEW through AS SELECT value FROM bridge;",
    );
    for (view, column, want) in [
        ("plain", "value", json!("cobalt")),
        ("nested", "value", json!("cobalt")),
        ("tally", "n", json!(1)),
        ("words", "word", json!("amber")),
        ("parts", "n", json!(3)),
        ("found", "body", json!("wharf")),
        ("through", "value", json!("cobalt")),
    ] {
        let q = format!("SELECT {column} FROM synthetic_records.{view}");
        let v = sql::execute(&p, true, &q, 0, 0).unwrap_or_else(|e| panic!("{q}: {e}"));
        assert_eq!(v["row_count"], 1, "{q}");
        assert_eq!(v["rows"][0][column], want, "{q}");
        let q = format!("SELECT count(*) AS n FROM synthetic_records.{view}");
        let v = sql::execute(&p, true, &q, 0, 0).unwrap_or_else(|e| panic!("{q}: {e}"));
        assert_eq!(v["rows"][0]["n"], 1, "{q}");
    }
    // A name the query gives its own CTE is not the table the plugin hides.
    let q = "WITH private AS (SELECT value FROM synthetic_records.plain) SELECT count(*) AS n FROM private";
    assert_eq!(sql::execute(&p, true, q, 0, 0).unwrap()["rows"][0]["n"], 1);
}
