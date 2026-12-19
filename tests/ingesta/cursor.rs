use super::*;
use crate::ingest::test_home::Home;
const STORE: &[u8] =
    include_bytes!("../../tests/fixtures/parsers/testdata/conformance/cursor-store/store.db");
const SIDE: &[u8] =
    include_bytes!("../../tests/fixtures/parsers/testdata/conformance/cursor-store/meta.json");
const STATE: &[u8] =
    include_bytes!("../../tests/fixtures/parsers/testdata/conformance/cursor-database/state.vscdb");
fn target(h: &Home, store: bool, name: &str, data: &[u8]) -> Target {
    Target {
        path: h.file(name, data),
        agent: "cursor",
        kind: if store {
            "cursor_store"
        } else {
            "cursor_database"
        },
        ..Default::default()
    }
}
fn load(t: &Target) -> Records {
    foreign::parse(t, &mut json!({}), false).unwrap()
}
fn lost(r: &Records, category: &str) {
    assert!(
        r.discards
            .iter()
            .any(|d| d.category == category && !d.excluded),
        "{r:?}"
    );
}
#[test]
fn TestCursorDatabaseKeepsConversationStructureAndRecordedProvenance() {
    let h = Home::new();
    let r = load(&target(&h, false, "state.vscdb", STATE));
    assert_eq!(r.sessions.len(), 1);
    let s = &r.sessions[0];
    assert_eq!(s.id, "cursor:11111111-2222-3333-4444-555555555555");
    assert_eq!(s.agent, "cursor");
    assert_eq!(s.project, "synthetic-lighthouse");
    assert_eq!(s.title, "Synthetic lighthouse session");
    assert_eq!(s.ended, "2026-08-01T13:01:04Z");
    let [a, b] = s.exchanges.as_slice() else {
        panic!("{s:?}")
    };
    assert_eq!(a.source_id, "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee");
    assert_eq!(a.human, "map the synthetic lighthouse");
    assert_eq!(a.agent, "The synthetic lighthouse is mapped.");
    assert_eq!(a.thinking, ["First inspect the invented beacon map."]);
    assert_eq!(a.tools.len(), 1);
    assert_eq!(a.tools[0].name, "read_file");
    assert!(!a.tools[0].failed);
    assert_eq!(a.model, "fixture-cursor-model");
    assert_eq!((a.tokens_in, a.tokens_out), (Some(11), Some(9)));
    assert_eq!(b.human, "confirm the invented beacon color");
    assert_eq!(b.agent, "The invented beacon is amber.");
    assert!(b.model.is_empty());
    assert_eq!((b.tokens_in, b.tokens_out), (None, None));
    assert_eq!(r.discards.len(), 4);
    assert!(r.discards.iter().all(|d| d.excluded));
}
fn claimed(h: &Home, store: bool, file: &str, bytes: &[u8]) -> bool {
    let t = target(h, store, file, bytes);
    let db = Connection::open(&t.path).unwrap();
    detect(&db, &t)
}
#[test]
fn TestCursorDetectorRejectsSQLiteWithoutCursorState() {
    assert!(!claimed(
        &Home::new(),
        false,
        "state.vscdb",
        b"SQLite format 3\0not a database"
    ));
}
#[test]
fn TestCursorStoreKeepsConversationStructureAndSidecarProject() {
    let h = Home::new();
    h.file("meta.json", SIDE);
    let r = load(&target(&h, true, "store.db", STORE));
    assert_eq!(r.sessions.len(), 1);
    let x = &r.sessions[0];
    assert_eq!(
        x.id,
        format!("cursor:11111111-aaaa-4bbb-8ccc-{:012}", 222_222_222_222u64)
    );
    assert_eq!(x.agent, "cursor");
    assert_eq!(x.project, "harbor");
    assert_eq!(x.title, "Synthetic harbor session");
    assert_eq!(x.started, "2026-08-01T13:03:20Z");
    assert_eq!(x.exchanges.len(), 2);
    for (e, (human, answer)) in x.exchanges.iter().zip([
        (
            "map the synthetic harbor",
            "The synthetic harbor is mapped.",
        ),
        (
            "confirm the invented beacon color",
            "The invented beacon is amber.",
        ),
    ]) {
        assert_eq!(e.human, human);
        assert_eq!(e.agent, answer);
        assert!(e.model.is_empty());
    }
    let a = &x.exchanges[0];
    assert_eq!(a.thinking, ["First inspect the invented pier."]);
    assert_eq!(a.tools.len(), 1);
    assert_eq!(a.tools[0].name, "Read");
    assert!(!a.tools[0].failed);
    assert!(!r.discards.is_empty() && r.discards.iter().all(|d| d.excluded));
}
#[test]
fn TestCursorStoreReportsMalformedMetadataWithoutLosingConversation() {
    for (value, category) in [
        ("not-hex", "invalid Cursor store metadata hex"),
        ("7b", "invalid Cursor store metadata JSON"),
    ] {
        let h = Home::new();
        let t = target(&h, true, "store.db", STORE);
        Connection::open(&t.path)
            .unwrap()
            .execute(r##"UPDATE meta SET value = ? WHERE key = '0'"##, [value])
            .unwrap();
        let r = load(&t);
        assert_eq!(r.sessions.len(), 1);
        assert_eq!(r.sessions[0].exchanges.len(), 2);
        lost(&r, category);
    }
}
#[test]
fn TestCursorStoreReportsMalformedSidecarWithoutLosingConversation() {
    let h = Home::new();
    h.file("meta.json", "{");
    let r = load(&target(&h, true, "store.db", STORE));
    assert_eq!(r.sessions.len(), 1);
    assert_eq!(r.sessions[0].exchanges.len(), 2);
    lost(&r, "invalid Cursor sidecar JSON");
}
fn nodes(ids: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    for &x in ids {
        v.extend([10, 32]);
        v.extend([x; 32]);
    }
    v
}
#[test]
fn TestCursorStoreReportsUnreadableMerkleChildren() {
    let blobs = BTreeMap::from([
        ("list".into(), nodes(&[17, 34, 51])),
        (
            "11".repeat(32),
            r##"{"role":"user","content":[{"type":"text","text":"hello"}]}"##
                .as_bytes()
                .to_vec(),
        ),
        ("33".repeat(32), b"not JSON".to_vec()),
    ]);
    let mut r = Records::default();
    let items = ordered(&blobs, "", &mut r);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].3["content"][0]["text"], "hello");
    assert_eq!(r.discards.len(), 2);
    lost(&r, "Cursor Merkle child blob is missing");
    lost(&r, "Cursor Merkle child blob is not a valid message");
}
#[test]
fn TestCursorStoreReportsListsWithOnlyMissingChildren() {
    let blobs = BTreeMap::from([("list".into(), nodes(&[68, 85]))]);
    let mut r = Records::default();
    assert!(ordered(&blobs, "", &mut r).is_empty());
    assert_eq!(r.discards.len(), 2);
    assert!(
        r.discards
            .iter()
            .all(|d| !d.excluded && d.category == "Cursor Merkle child blob is missing")
    );
}
#[test]
fn TestCursorStoreReportsUnreadableLatestRoot() {
    let root = "66".repeat(32);
    for (blobs, want) in [
        (BTreeMap::new(), "Cursor latest Merkle root blob is missing"),
        (
            BTreeMap::from([(root.clone(), b"not a list".to_vec())]),
            "Cursor latest Merkle root blob is not a valid list",
        ),
    ] {
        let mut r = Records::default();
        assert!(ordered(&blobs, &root, &mut r).is_empty());
        assert_eq!(r.discards.len(), 1);
        lost(&r, want);
    }
}
#[test]
fn TestCursorStoreProtoRejectsLengthBeyondRemainingBytes() {
    assert!(children(&[10, 255, 255, 255, 255, 255, 255, 255, 255, 255, 1]).is_none());
}
#[test]
fn TestCursorStoreDetectorRejectsTheLegacyIDEDatabase() {
    let h = Home::new();
    assert!(!claimed(&h, true, "state.vscdb", STATE));
    assert!(!claimed(
        &h,
        true,
        "store.db",
        b"SQLite format 3\0not a database"
    ));
}
#[test]
fn TestCursorStoreSecondParseIsByteIdentical() {
    let h = Home::new();
    let t = target(&h, true, "store.db", STORE);
    let a = load(&t);
    let b = load(&t);
    assert_eq!(a.sessions.len(), 1);
    assert_eq!(a.sessions, b.sessions);
    assert!(
        a.sessions[0]
            .exchanges
            .iter()
            .all(|e| !e.fingerprint.is_empty())
    );
}
#[test]
fn TestCursorReaderSerializesAConsistentWALSnapshotWithoutChangingTheSource() {
    let h = Home::new();
    let t = target(&h, false, "state.vscdb", b"");
    let db = Connection::open(&t.path).unwrap();
    for sql in [
        r##"CREATE TABLE unrelated (id INTEGER PRIMARY KEY)"##,
        r##"PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0"##,
        r##"CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value TEXT)"##,
        r##"CREATE TABLE cursorDiskKV (key TEXT PRIMARY KEY, value TEXT)"##,
        r##"INSERT INTO cursorDiskKV VALUES (
		'composerData:33333333-4444-5555-6666-777777777777',
		'{"composerId":"33333333-4444-5555-6666-777777777777","createdAt":1785589400000,
		  "lastUpdatedAt":1785589402000,"name":"Second synthetic session","status":"completed",
		  "unifiedMode":"chat","fullConversationHeadersOnly":[
		  {"bubbleId":"12121212-3434-5656-7878-909090909090","type":1},
		  {"bubbleId":"98989898-7676-5454-3232-101010101010","type":2}]}')"##,
        r##"INSERT INTO cursorDiskKV VALUES (
		'bubbleId:33333333-4444-5555-6666-777777777777:12121212-3434-5656-7878-909090909090',
		'{"bubbleId":"12121212-3434-5656-7878-909090909090","type":1,
		  "text":"ask the second synthetic question","createdAt":"2026-08-01T14:00:01Z",
		  "tokenCount":{"inputTokens":0,"outputTokens":0}}')"##,
        r##"INSERT INTO cursorDiskKV VALUES (
		'bubbleId:33333333-4444-5555-6666-777777777777:98989898-7676-5454-3232-101010101010',
		'{"bubbleId":"98989898-7676-5454-3232-101010101010","type":2,
		  "text":"answer the second synthetic question","createdAt":"2026-08-01T14:00:02Z",
		  "modelInfo":{"modelName":"fixture-cursor-model"},
		  "tokenCount":{"inputTokens":3,"outputTokens":2}}')"##,
    ] {
        db.execute_batch(sql).unwrap();
    }
    let wal = h.0.join("state.vscdb-wal");
    let bytes = || (fs::read(&t.path).unwrap(), fs::read(&wal).unwrap());
    let before = bytes();
    assert!(!claimed(&Home::new(), false, "state.vscdb", &before.0));
    let r = load(&t);
    assert_eq!(r.sessions.len(), 1);
    assert!(r.discards.is_empty());
    assert_eq!(bytes(), before);
}
#[test]
fn TestCursorReaderRejectsForeignCandidatesByDesign() {
    for (name, data) in [
        ("workspace.json", "synthetic"),
        ("state.vscdb", "not a sqlite database"),
        ("state.vscdb", "SQLite format"),
    ] {
        let h = Home::new();
        let r = load(&target(&h, false, name, data.as_bytes()));
        assert!(r.sessions.is_empty());
        assert_eq!(r.discards.len(), 1);
        assert!(r.discards[0].excluded);
        assert_eq!(
            r.discards[0].reason,
            "file is not claimed by the registered parser"
        );
    }
}
