#![allow(non_snake_case)]
use super::*;
use crate::memory::service_tests::Lab;

const OLD: i64 = 1_152_921_504_606_853_945;
fn db(file: &Path, sql: &str) -> Connection {
    let c = Connection::open(file).unwrap();
    c.execute_batch(sql).unwrap();
    c
}
fn number(c: &Connection, q: &str) -> i64 {
    c.query_row(q, [], |r| r.get(0))
        .unwrap_or_else(|e| panic!("{q}: {e}"))
}
fn text(c: &Connection, q: &str) -> String {
    c.query_row(q, [], |r| r.get(0)).unwrap()
}
fn sources(p: &Paths, short: i64) -> Connection {
    db(
        &p.db,
        &format!(
            "CREATE TABLE memories(id INTEGER PRIMARY KEY, legacy_id INTEGER, content TEXT); INSERT INTO memories VALUES({short},{OLD},'old memory')"
        ),
    )
}
fn sidecar(path: &Path, id: i64) -> Connection {
    let c=db(&path.with_extension("vector.db"),
 "CREATE TABLE chunks(id INTEGER PRIMARY KEY,source_kind TEXT NOT NULL,source_id TEXT NOT NULL,text_column TEXT NOT NULL DEFAULT '',chunk_index INTEGER NOT NULL,fingerprint TEXT NOT NULL,locator TEXT NOT NULL,UNIQUE(source_kind,source_id,text_column,chunk_index));
 CREATE TABLE sources(source_kind TEXT NOT NULL,source_id TEXT NOT NULL,raw_source_id TEXT NOT NULL,source_fingerprint TEXT NOT NULL,chunk_count INTEGER NOT NULL,PRIMARY KEY(source_kind,source_id))");
    let source = format!("memories/{id}");
    c.execute(
        "INSERT INTO chunks VALUES(1,'memories',?,'content',0,'fp',?)",
        (
            &source,
            json!({"source_id":id.to_string(),"identity":"old"}).to_string(),
        ),
    )
    .unwrap();
    c.execute(
        "INSERT INTO sources VALUES('memories',?,?,'src',1)",
        (source, id.to_string()),
    )
    .unwrap();
    c
}
#[test]
fn TestRemapLegacyIDsRewritesSidecarSourceAndLocator() {
    let p = Lab::empty();
    let source = sources(&p, 4);
    let c = sidecar(&p.db, OLD);
    assert!(stale_legacy_ids(&c, &p.db).unwrap());
    assert_eq!(remap_sidecar(&p.db, &source).unwrap(), 1);
    assert!(!stale_legacy_ids(&c, &p.db).unwrap());
    assert_eq!(text(&c, "SELECT source_id FROM chunks"), "memories/4");
    let locator: Value = serde_json::from_str(&text(&c, "SELECT locator FROM chunks")).unwrap();
    assert_eq!(locator["source_id"], "4");
    assert_eq!(
        locator["identity"],
        roca::incrementality::content_fingerprint(&["memories\x004"])
    );
    assert_eq!(text(&c, "SELECT raw_source_id FROM sources"), "4")
}
#[test]
fn TestRemapLegacyIDsPreservesDuplicatesForVectorCleanup() {
    let p = Lab::empty();
    let source = sources(&p, 1);
    let c = sidecar(&p.db, OLD);
    c.execute_batch("INSERT INTO chunks VALUES(2,'memories','memories/1','content',0,'new','{}')")
        .unwrap();
    assert_eq!(remap_sidecar(&p.db, &source).unwrap(), 0);
    assert_eq!(number(&c, "SELECT COUNT(*) FROM chunks"), 2);
    assert_eq!(
        text(
            &c,
            "SELECT fingerprint FROM chunks WHERE source_id='memories/1'"
        ),
        "new"
    )
}
#[test]
fn TestRemapLegacyIDsIsANoOpWithoutSidecarOrLegacyColumn() {
    let p = Lab::empty();
    let no_source = Connection::open_in_memory().unwrap();
    assert_eq!(remap_sidecar(&p.db, &no_source).unwrap(), 0);
    assert!(!p.db.exists());
    let c = db(
        &p.db,
        "CREATE TABLE memories(id INTEGER PRIMARY KEY,content TEXT)",
    );
    assert_eq!(remap_sidecar(&p.db, &c).unwrap(), 0);
    let _side = sidecar(&p.db, OLD);
    assert_eq!(remap_sidecar(&p.db, &c).unwrap(), 0)
}
#[test]
fn TestHasStaleLegacyIDsHonorsCancellation() {
    let p = Lab::empty();
    let _source = sources(&p, 4);
    let c = sidecar(&p.db, OLD);
    c.progress_handler(1, Some(|| true)).unwrap();
    assert_eq!(
        stale_legacy_ids(&c, &p.db).unwrap_err().sqlite_error_code(),
        Some(rusqlite::ErrorCode::OperationInterrupted)
    )
}
#[test]
fn TestLegacyIDsAcrossLargeRepairedIndex() {
    let p = Lab::empty();
    let source=db(&p.db,"CREATE TABLE memories(id INTEGER PRIMARY KEY,legacy_id INTEGER);
 WITH RECURSIVE ids(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM ids WHERE n<16000) INSERT INTO memories SELECT n,1152921504606846976+n FROM ids");
    let c=db(&p.db.with_extension("vector.db"),"CREATE TABLE chunks(id INTEGER PRIMARY KEY,source_kind TEXT,source_id TEXT,locator TEXT NOT NULL DEFAULT '{}');
 CREATE INDEX chunk_sources ON chunks(source_kind,source_id);
 WITH RECURSIVE ids(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM ids WHERE n<16000)
 INSERT INTO chunks(id,source_kind,source_id) SELECT n,'memories','memories/'||n FROM ids");
    let stale = || stale_legacy_ids(&c, &p.db).unwrap();
    let remap = || remap_sidecar(&p.db, &source).unwrap();
    assert!(!stale());
    assert_eq!(remap(), 0);
    c.execute_batch("UPDATE chunks SET source_id='memories/1152921504606862976' WHERE id=16000")
        .unwrap();
    assert!(stale());
    assert_eq!(remap(), 1);
    assert!(!stale())
}
fn installed() -> Lab {
    let p = Lab::empty();
    ensure(&p, OPS).unwrap();
    p
}
fn legacy_db(p: &Paths) -> Connection {
    let db = connect(&p.ops, false).unwrap();
    db.execute("INSERT INTO memories(id,layer,content,origin) VALUES(?,'discovery','before compaction','agent')",[OLD]).unwrap();
    db
}
#[test]
fn TestCompactMemoryIDsRestoresMemoryFTSBehavior() {
    let p = installed();
    let c = legacy_db(&p);
    schema(&p.ops, OPS).unwrap();
    assert_eq!(
        number(
            &c,
            "SELECT id FROM memories WHERE content='before compaction'"
        ),
        1
    );
    let matches = |word: &str| {
        number(
            &c,
            &format!("SELECT COUNT(*) FROM memories_fts WHERE memories_fts MATCH '{word}'"),
        )
    };
    assert_eq!(matches("before compaction"), 1);
    c.execute_batch(
        "INSERT INTO memories(layer,content,origin) VALUES('discovery','after insert','agent')",
    )
    .unwrap();
    assert_eq!(matches("after insert"), 1);
    c.execute_batch("UPDATE memories SET content='after update' WHERE id=1")
        .unwrap();
    assert_eq!(matches("before compaction"), 0);
    assert_eq!(matches("after update"), 1);
    c.execute_batch("DELETE FROM memories WHERE content='after update'")
        .unwrap();
    assert_eq!(matches("after update"), 0);
}
#[test]
fn TestCompactMemoryIDsRemapsVectorSidecar() {
    let p = installed();
    let c = legacy_db(&p);
    let vector = sidecar(&p.ops, OLD);
    schema(&p.ops, OPS).unwrap();
    assert_eq!(number(&c, "SELECT id FROM memories"), 1);
    assert_eq!(text(&vector, "SELECT source_id FROM chunks"), "memories/1");
    assert_eq!(
        text(
            &vector,
            "SELECT json_extract(locator,'$.source_id') FROM chunks"
        ),
        "1"
    )
}
#[test]
fn TestCompactMemoryIDsClearsLegacySequenceWhenMemoriesAreEmpty() {
    let p = installed();
    let c = legacy_db(&p);
    c.execute_batch("DELETE FROM memories").unwrap();
    assert_eq!(
        number(&c, "SELECT seq FROM sqlite_sequence WHERE name='memories'"),
        OLD
    );
    schema(&p.ops, OPS).unwrap();
    c.execute_batch(
        "INSERT INTO memories(layer,content,origin) VALUES('discovery','fresh','agent')",
    )
    .unwrap();
    assert_eq!(c.last_insert_rowid(), 1)
}
#[test]
fn TestFreshOpsSchemaDoesNotSeedMemoryIds() {
    let p = installed();
    let c = connect(&p.ops, false).unwrap();
    assert_eq!(
        number(
            &c,
            "SELECT coalesce(max(seq),0) FROM sqlite_sequence WHERE name='memories'"
        ),
        0
    );
    c.execute_batch(
        "INSERT INTO memories(layer,content,origin) VALUES('handoff','synthetic row','agent')",
    )
    .unwrap();
    assert!((1..=MAX_SAFE).contains(&c.last_insert_rowid()))
}
#[test]
fn TestCompactionRemapsMemoryAliasesAndPreservesOrphanSupersedes() {
    let p = installed();
    let c = connect(&p.ops, false).unwrap();
    c.execute_batch("CREATE TABLE IF NOT EXISTS memory_id_remaps(old_id INTEGER PRIMARY KEY, canonical_id INTEGER NOT NULL REFERENCES memories(id))").unwrap();
    for i in 0..4_i64 {
        c.execute("INSERT INTO memories(id,layer,content,origin,supersedes,created_at) VALUES(?,'discovery',?,'agent',?,?)",(OLD+i,format!("synthetic {i}"),(i==3).then_some(OLD+2),format!("2026-01-01 00:00:0{i}"))).unwrap();
    }
    c.execute("DELETE FROM memories WHERE id IN (?,?)", [OLD + 1, OLD + 2])
        .unwrap();
    c.execute(
        "INSERT INTO memory_id_remaps(old_id,canonical_id) VALUES(?,?)",
        [OLD + 1, OLD],
    )
    .unwrap();
    schema(&p.ops, OPS).unwrap();
    assert_eq!(number(&c, "SELECT canonical_id FROM memory_id_remaps"), 1);
    assert_eq!(
        number(&c, "SELECT supersedes FROM memories WHERE id=2"),
        OLD + 2
    )
}
#[test]
fn TestEnsureChecksSchemaReadOnlyWhenTheInstalledVersionMatches() {
    let p = installed();
    let c = connect(&p.ops, false).unwrap();
    c.execute_batch("BEGIN IMMEDIATE;INSERT INTO memories(layer,content,origin) VALUES('handoff','synthetic resident writer','agent')").unwrap();
    ensure(&p, OPS).unwrap();
    c.execute_batch("ROLLBACK").unwrap();
    drop(c);
    let marker = "custody database bytes are not an install-time migration target";
    fs::write(&p.ops, marker).unwrap();
    assert!(ensure(&p, OPS).is_err());
    assert_eq!(fs::read_to_string(&p.ops).unwrap(), marker)
}
#[test]
fn TestEnsureInstallsTheBundledResidentDataOnlyPluginAndPreservesItsDatabase() {
    let p = installed();
    let dir = p.ops.parent().unwrap();
    let receipt = dir.join(".roca-plugin.json");
    let load =
        |name: &str| serde_json::from_slice::<Value>(&fs::read(dir.join(name)).unwrap()).unwrap();
    let mut owned = load(".roca-plugin.json");
    assert_eq!(owned["kind"], "data");
    assert_eq!(owned["risk"], "data-only");
    assert!(!dir.join("semantic.yaml").exists() && !dir.join("roca-roca-ops").exists());
    let meta = load("plugin.json");
    let d = &meta["databases"][0];
    assert_eq!(d["custody"], true);
    assert_eq!(d["attachment"], "resident");
    let visible = meta["semantic"]["databases"][0]["tables"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| !crate::sql::hidden(t["name"].as_str().unwrap()))
        .count();
    assert_eq!(visible, 5);
    let verbs = meta["verbs"].as_array().unwrap();
    assert_eq!(verbs.len(), 4);
    for (name, command) in [
        ("store", json!(["store"])),
        ("query", json!(["query"])),
        ("exec", json!(["exec"])),
        ("sql", json!(["query", "--sql-only"])),
    ] {
        let verb = verbs.iter().find(|v| v["name"] == name).unwrap();
        let cap = meta["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == verb["capability"])
            .unwrap();
        assert_eq!(cap["command"], command)
    }
    let c = connect(&p.ops, false).unwrap();
    c.execute_batch(
        "INSERT INTO memories(layer,content,origin) VALUES('discovery','preserved marker','agent')",
    )
    .unwrap();
    owned["version"] = json!("old");
    fs::write(&receipt, owned.to_string()).unwrap();
    ensure(&p, OPS).unwrap();
    assert_eq!(load(".roca-plugin.json")["version"], crate::VERSION);
    assert_eq!(
        number(
            &c,
            "SELECT COUNT(*) FROM pragma_table_info('memories') WHERE name='expires_at'"
        ),
        1
    );
    assert_eq!(
        text(
            &connect(&p.ops, true).unwrap(),
            "SELECT content FROM memories"
        ),
        "preserved marker"
    );
    c.execute_batch("UPDATE memories SET content='in place'")
        .unwrap();
    assert_eq!(
        text(
            &connect(&p.ops, true).unwrap(),
            "SELECT content FROM memories"
        ),
        "in place"
    );
    fs::remove_file(receipt).unwrap();
    assert!(ensure(&p, OPS).is_err())
}
