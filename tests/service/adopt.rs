#![allow(non_snake_case)]
use super::*;
use crate::memory::service_tests::Lab;

const ANCHOR: &str =
    "INSERT INTO memories(layer,content,origin) VALUES ('project','anchor of adoption','agent')";
fn num(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}
#[test]
fn TestADatabaseCreatedByRocaIsAdoptedUntouched() {
    let p = Lab::new();
    let db = p.core();
    let version = num(&db, "PRAGMA schema_version");
    let s = adopt(&db, &p).unwrap();
    assert_eq!(s["verdict"], "current");
    assert!(s.get("differences").is_none());
    assert_eq!(num(&db, "PRAGMA schema_version"), version);
    assert!(!p.data.join("backups").exists())
}
#[test]
fn TestDDLFormattingNoiseNeverBlocks() {
    let p = Lab::new();
    let db = p.core();
    db.execute_batch(
        "DROP TABLE ingest_file_state;
CREATE TABLE ingest_file_state (
-- estado incremental, reescrito a mano
metadata       TEXT     DEFAULT '{}',
path           TEXT     NOT NULL PRIMARY KEY,
last_error     TEXT,
fingerprint    TEXT,
source_kind    TEXT NOT NULL,
last_synced_at TEXT DEFAULT (datetime('now')),
project TEXT, source_agent TEXT);
CREATE INDEX idx_ingest_state_project ON ingest_file_state(project);
CREATE
INDEX idx_ingest_state_source_agent ON ingest_file_state(source_agent);",
    )
    .unwrap();
    assert_eq!(inspect(&db).unwrap()["verdict"], "current")
}
#[test]
fn TestOrphanTablesAreReportedAndDoNotBlock() {
    let p = Lab::new();
    let db = p.core();
    db.execute_batch("CREATE TABLE garden_notes(id INTEGER PRIMARY KEY,note TEXT);INSERT INTO garden_notes(note) VALUES('from a removed feature');CREATE TABLE messages(id INTEGER PRIMARY KEY)").unwrap();
    let a = adopt(&db, &p).unwrap();
    assert_eq!(a["verdict"], "current");
    assert_eq!(a["orphans"], json!(["garden_notes", "messages"]));
    assert_eq!(
        p.string("SELECT note FROM garden_notes"),
        "from a removed feature"
    )
}
#[test]
fn TestAMissingTableIsMigratableAndRepairedAfterBackup() {
    let p = Lab::new();
    let db = p.core();
    db.execute_batch(ANCHOR).unwrap();
    db.execute_batch("DROP INDEX idx_memories_layer").unwrap();
    assert_eq!(inspect(&db).unwrap()["verdict"], "migratable");
    let a = adopt(&db, &p).unwrap();
    let original = connect(Path::new(a["backup"].as_str().unwrap()), true).unwrap();
    assert_eq!(inspect(&original).unwrap()["verdict"], "migratable");
    assert_eq!(num(&original, "SELECT count(*) FROM memories"), 1);
    assert!(a["repairs"].to_string().contains("idx_memories_layer"));
    assert_eq!(inspect(&db).unwrap()["verdict"], "current")
}
#[test]
fn TestAdoptRepairsAnIndexDroppedAfterItsFirstInspect() {
    let p = Lab::new();
    let db = p.core();
    db.execute_batch(ANCHOR).unwrap();
    let before = inspect(&db).unwrap();
    assert_eq!(before["verdict"], "current");
    p.core()
        .execute_batch("DROP INDEX idx_memories_layer")
        .unwrap();
    let a = adopt_inspected(&db, &p, before).unwrap();
    assert_eq!(a["verdict"], "current");
    assert_eq!(inspect(&db).unwrap()["verdict"], "current");
    assert_eq!(
        p.num("SELECT COUNT(*) FROM sqlite_master WHERE name='idx_memories_layer'"),
        1
    )
}
#[test]
fn TestAuthorshipColumnsAdoptWithoutGuessingHistoricalRows() {
    let p = Lab::new();
    let db = p.core();
    db.execute_batch("ALTER TABLE memories DROP COLUMN source_model;ALTER TABLE memories DROP COLUMN source_surface;").unwrap();
    db.execute_batch(ANCHOR).unwrap();
    adopt(&db, &p).unwrap();
    assert_eq!(
        num(
            &db,
            "SELECT COUNT(*) FROM memories WHERE content='anchor of adoption' AND source_agent IS NULL AND source_model IS NULL AND source_surface IS NULL"
        ),
        1
    )
}
#[test]
fn TestIngestSurfaceAdoptsAndSanitizesOnlyDerivableHistoricalRows() {
    let p = Lab::new();
    let db = p.core();
    db.execute_batch("ALTER TABLE sessions DROP COLUMN source_surface;
INSERT INTO sessions(session_id, source_agent) VALUES ('grok-session', 'grok'),('unknown-session','synthetic-unknown');
INSERT INTO exchanges(session_id,exchange_number,model,provider) VALUES ('grok-session',1,'grok-4.6-build','xai'),('grok-session',2,'grok-4.5-build','xai'),('unknown-session',1,'grok-4.6-build',NULL)").unwrap();
    adopt(&db, &p).unwrap();
    let rows:Vec<String>=db.prepare("SELECT session_id||'|'||coalesce(source_surface,'')||'|'||model||'|'||coalesce(provider,'') FROM sessions JOIN exchanges USING(session_id) ORDER BY session_id,exchange_number").unwrap().query_map([],|r|r.get(0)).unwrap().collect::<Result<_,_>>().unwrap();
    assert_eq!(
        rows,
        [
            "grok-session|Grok Build|grok-4.6|",
            "grok-session|Grok Build|grok-4.5|",
            "unknown-session||grok-4.6-build|"
        ]
    )
}
#[test]
fn TestAColumnWithAnotherShapeIsIncompatibleAndUntouched() {
    let p = Lab::new();
    let db = p.core();
    db.execute_batch("DROP TABLE memories;CREATE TABLE memories(id INTEGER PRIMARY KEY AUTOINCREMENT,layer TEXT NOT NULL,content INTEGER,metadata TEXT DEFAULT '{}',origin TEXT NOT NULL,source_agent TEXT,source_session TEXT,source_sequence INTEGER,project TEXT,status TEXT DEFAULT 'active',supersedes INTEGER,created_at TEXT DEFAULT(datetime('now')))").unwrap();
    let s = inspect(&db).unwrap();
    assert_eq!(s["verdict"], "incompatible");
    assert!(
        s["differences"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["column"] == "content"
                && d["table"] == "memories"
                && d["repairable"] == false)
    );
    assert!(adopt(&db, &p).is_err());
    assert_eq!(
        p.string("SELECT type FROM pragma_table_info('memories') WHERE name='content'"),
        "INTEGER"
    )
}
#[test]
fn TestADatabaseWithoutIdentityTablesIsForeign() {
    let p = Lab::empty();
    let db = p.core();
    db.execute_batch("CREATE TABLE cosas(id INTEGER PRIMARY KEY)")
        .unwrap();
    let s = inspect(&db).unwrap();
    assert_eq!(s["verdict"], "foreign");
    for t in ["sessions", "memories", "exchanges"] {
        assert!(s["reason"].as_str().unwrap().contains(t))
    }
    assert!(adopt(&db, &p).is_err())
}
#[test]
fn TestAnEmptyDatabaseIsCreatedInsteadOfRejected() {
    let p = Lab::empty();
    let db = p.core();
    assert_eq!(inspect(&db).unwrap()["verdict"], "migratable");
    adopt(&db, &p).unwrap();
    assert_eq!(names(&db).unwrap().len(), 7)
}
#[test]
fn TestAMissingIdentityIndexPreservesDivergentRows() {
    let p = Lab::new();
    let db = p.core();
    db.execute_batch("DROP INDEX idx_exchanges_identity;INSERT INTO sessions(session_id) VALUES('s1');INSERT INTO exchanges(session_id,exchange_number,agent_text) VALUES ('s1',1,'first'),('s1',1,'different')").unwrap();
    assert_eq!(inspect(&db).unwrap()["verdict"], "migratable");
    adopt(&db, &p).unwrap();
    assert_eq!(
        num(&db, "SELECT count(DISTINCT agent_text) FROM exchanges"),
        2
    );
    assert_eq!(
        num(
            &db,
            "SELECT count(*) FROM sqlite_master WHERE type='index' AND name='idx_exchanges_identity'"
        ),
        1
    )
}
#[test]
fn TestBackupCreatesAVerifiedCopy() {
    let p = Lab::new();
    let db = p.core();
    db.execute_batch(ANCHOR).unwrap();
    let path = backup(&db, &p).unwrap();
    assert_eq!(path.parent().unwrap(), p.data.join("backups"));
    let saved = connect(&path, true).unwrap();
    assert_eq!(num(&saved, "SELECT COUNT(*) FROM memories"), 1)
}
#[test]
fn TestCopyDatabaseCreatesAVerifiedCopyAndLeavesTheSourceIntact() {
    let p = Lab::new();
    let path = p.data.join("source?#%.db");
    fs::rename(&p.db, &path).unwrap();
    let db = connect(&path, false).unwrap();
    db.execute_batch(ANCHOR).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let source = connect(&path, true).unwrap();
    source.execute_batch("PRAGMA query_only=OFF").unwrap();
    let dest = p.data.join("copy.db");
    copy_database(&source, &dest).unwrap();
    let saved = connect(&dest, true).unwrap();
    assert_eq!(names(&saved).unwrap().len(), 7);
    for c in [&saved, &source] {
        assert_eq!(num(c, "SELECT count(*) FROM memories"), 1)
    }
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o640
    );
    assert!(copy_database(&source, &dest).is_err());
    assert_eq!(num(&saved, "SELECT count(*) FROM memories"), 1)
}
#[test]
fn failed_backup_leaves_no_file() {
    let p = Lab::new();
    let db = p.core();
    db.execute_batch(ANCHOR).unwrap();
    // Shadows the table on the source connection only, so the counts differ.
    db.execute_batch(
        "CREATE TEMP TABLE sessions(session_id TEXT);INSERT INTO sessions VALUES('shadow')",
    )
    .unwrap();
    let dir = p.data.join("backups");
    mkdir(&dir).unwrap();
    let error = copy_database(&db, &dir.join("source.20261219T000000Z.backup.db")).unwrap_err();
    assert!(error.contains("changed sessions row count"), "{error}");
    let left: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert!(left.is_empty(), "failed backup left on disk: {left:?}");
    assert_eq!(p.num("SELECT count(*) FROM memories"), 1)
}
#[test]
fn a_backup_that_appears_during_the_copy_is_kept() {
    let p = Lab::new();
    let (temp, dest) = (p.data.join("copy.partial"), p.data.join("copy.db"));
    fs::write(&temp, "new").unwrap();
    fs::write(&dest, "earlier").unwrap();
    assert!(publish(&temp, &dest).is_err());
    assert_eq!(fs::read_to_string(&dest).unwrap(), "earlier")
}
#[test]
fn TestCopyDatabaseRebuildsSessionFTSAfterRowidRenumbering() {
    let p = Lab::new();
    let db = p.core();
    db.execute_batch(SEARCH).unwrap();
    db.execute_batch("INSERT INTO sessions(session_id,title) VALUES ('s1','first'),('s2','discarded'),('s3','target session');DELETE FROM sessions WHERE session_id='s2'").unwrap();
    let target = p.data.join("copy.db");
    copy_database(&db, &target).unwrap();
    let saved = connect(&target, true).unwrap();
    let session:String=saved.query_row("SELECT s.session_id FROM sessions_fts JOIN sessions s ON s.rowid=sessions_fts.rowid WHERE sessions_fts MATCH 'target'",[],|r|r.get(0)).unwrap();
    assert_eq!(session, "s3")
}

const INDEXES: [&str; 4] = [
    "memories_fts",
    "exchanges_fts",
    "thinking_fts",
    "sessions_fts",
];
const WORLD:&str="INSERT INTO memories(layer,content,origin) VALUES('fact','the synthetic café serves a spicy jalapeño tasting','human'),('fact','dashes','agent');
 INSERT INTO sessions(session_id,title) VALUES('s','roca');
 INSERT INTO exchanges(human_text,agent_text) VALUES('yaml','reply');
 INSERT INTO thinking_blocks(full_text) VALUES('format')";
fn matches(db: &Connection, index: &str, q: &str) -> i64 {
    db.query_row(
        &format!("SELECT count(*) FROM {index} WHERE {index} MATCH ?"),
        [q],
        |r| r.get(0),
    )
    .unwrap()
}
#[test]
fn TestEnsureSearchSchemaCreatesTheFullTextIndex() {
    let p = Lab::new();
    let db = p.core();
    db.execute_batch(SEARCH).unwrap();
    let tables = names(&db).unwrap();
    for name in INDEXES.into_iter().chain(["search_state"]) {
        assert!(tables.contains(name), "{name} missing")
    }
}
#[test]
fn TestEnsureSearchSchemaIsIdempotent() {
    let p = Lab::new();
    let db = p.core();
    db.execute_batch(SEARCH).unwrap();
    db.execute_batch(ANCHOR).unwrap();
    let v = num(&db, "PRAGMA schema_version");
    db.execute_batch(SEARCH).unwrap();
    assert_eq!(num(&db, "PRAGMA schema_version"), v);
    assert_eq!(matches(&db, "memories_fts", "anchor"), 1)
}
#[test]
fn TestTheTriggersKeepTheIndexUpToDate() {
    let p = Lab::new();
    let db = p.core();
    db.execute_batch(SEARCH).unwrap();
    db.execute_batch("INSERT INTO memories(id,layer,content,origin) VALUES(1,'fact','the team blessed a naïve Müller façade','human')").unwrap();
    let hits = |q| matches(&db, "memories_fts", q);
    assert_eq!(hits("team"), 1);
    assert_eq!(hits("muller"), 1);
    db.execute_batch("UPDATE memories SET content='now it talks about binaries' WHERE id=1")
        .unwrap();
    assert_eq!(hits("team"), 0);
    assert_eq!(hits("binaries"), 1);
    db.execute_batch("DELETE FROM memories WHERE id=1").unwrap();
    assert_eq!(hits("binaries"), 0)
}
#[test]
fn TestTheExchangesIndexCoversBothColumns() {
    let p = Lab::new();
    let db = p.core();
    db.execute_batch(SEARCH).unwrap();
    db.execute_batch("INSERT INTO exchanges(id,human_text,agent_text) VALUES(1,'human question about wallpapers','agent answer about binaries')").unwrap();
    for w in ["wallpapers", "binaries"] {
        assert_eq!(matches(&db, "exchanges_fts", w), 1)
    }
}
#[test]
fn TestTheSearchIndexDoesNotPolluteAdoption() {
    let p = Lab::new();
    let db = p.core();
    lexical(&db, true).unwrap();
    let s = inspect(&db).unwrap();
    assert_eq!(s["verdict"], "current");
    assert!(s.get("orphans").is_none())
}
fn unbuilt(db: &Connection) {
    db.execute_batch(WORLD).unwrap();
    lexical(db, true).unwrap();
    db.execute_batch(
        "DELETE FROM search_state WHERE key='lexical_index' OR key LIKE 'lexical_index:%'",
    )
    .unwrap()
}
#[test]
fn TestTheBuildResumesFromTheTableThatFailed() {
    let p = Lab::new();
    let db = p.core();
    unbuilt(&db);
    db.execute_batch("DROP TABLE sessions_fts; CREATE TABLE sessions_fts(x)")
        .unwrap();
    assert!(lexical(&db, true).is_err());
    for name in &INDEXES[..3] {
        assert_eq!(
            p.string(&format!(
                "SELECT value FROM search_state WHERE key='lexical_index:{name}'"
            )),
            "built"
        )
    }
    assert_eq!(
        num(
            &db,
            "SELECT count(*) FROM search_state WHERE key='lexical_index'"
        ),
        0
    );
    db.execute_batch("DROP TABLE sessions_fts").unwrap();
    assert!(lexical(&db, true).unwrap());
    assert_eq!(matches(&db, "sessions_fts", "roca"), 1)
}
#[test]
fn TestARecordedTableIsNotRebuiltAgain() {
    let p = Lab::new();
    let db = p.core();
    unbuilt(&db);
    db.execute_batch("DROP TABLE memories_fts;CREATE TABLE memories_fts(x);INSERT INTO search_state(key,value) VALUES('lexical_index:memories_fts','built')").unwrap();
    assert!(lexical(&db, true).unwrap());
    assert_eq!(
        p.string("SELECT value FROM search_state WHERE key='lexical_index'"),
        "built"
    );
    assert_eq!(
        p.string("SELECT name FROM pragma_table_info('memories_fts')"),
        "x"
    )
}
fn old_tokenizer(db: &Connection) {
    db.execute_batch(&SEARCH.replace("remove_diacritics 2", "remove_diacritics 0"))
        .unwrap();
    db.execute_batch(WORLD).unwrap();
    for table in INDEXES {
        db.execute_batch(&format!("INSERT INTO {table}({table}) VALUES('rebuild');INSERT INTO search_state(key,value) VALUES('lexical_index:{table}','built')")).unwrap()
    }
    db.execute_batch("INSERT INTO search_state(key,value) VALUES('lexical_index','built')")
        .unwrap()
}
#[test]
fn TestAnOldTokenizerIsRebuiltOnceWithoutTouchingSourceRows() {
    let p = Lab::new();
    let db = p.core();
    old_tokenizer(&db);
    let hits = || matches(&db, "memories_fts", "cafe AND jalapeno");
    assert_eq!(hits(), 0);
    assert!(lexical(&db, true).unwrap());
    assert_eq!(hits(), 1);
    assert_eq!(
        p.string("SELECT content FROM memories WHERE content LIKE '%jalapeño%'"),
        "the synthetic café serves a spicy jalapeño tasting"
    );
    assert!(!lexical(&db, true).unwrap())
}
#[test]
fn TestAnInterruptedRebuildLeavesThePreviousIndexAnswering() {
    let p = Lab::new();
    let db = p.core();
    old_tokenizer(&db);
    for key in INDEXES
        .map(|t| format!("lexical_index:{t}"))
        .into_iter()
        .chain(["lexical_tokenizer".into()])
    {
        db.execute_batch(&format!("CREATE TRIGGER stop BEFORE INSERT ON search_state WHEN new.key='{key}' BEGIN SELECT raise(ABORT,'interrupted'); END;")).unwrap();
        assert!(lexical(&db, true).unwrap_err().contains("interrupted"));
        db.execute_batch("DROP TRIGGER stop").unwrap();
        for (idx, word) in INDEXES
            .into_iter()
            .zip(["dashes", "yaml", "format", "roca"])
        {
            assert_eq!(matches(&db, idx, word), 1, "interrupted at {key}")
        }
        assert_eq!(matches(&db, "memories_fts", "cafe"), 0)
    }
    assert!(lexical(&db, true).unwrap());
    assert_eq!(matches(&db, "memories_fts", "cafe"), 1)
}
#[test]
fn TestIndexingTwiceRebuildsNothing() {
    let p = Lab::new();
    let db = p.core();
    db.execute_batch(WORLD).unwrap();
    assert!(lexical(&db, true).unwrap());
    let n = db.total_changes();
    assert!(!lexical(&db, true).unwrap());
    assert_eq!(db.total_changes(), n)
}
