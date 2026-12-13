use super::lab::Home;
use roca::incrementality::*;
use rusqlite::Connection;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn state(path: &Path, fp: &str) -> State {
    State::from([(
        path.to_owned(),
        FileState {
            fingerprint: fp.into(),
            ..Default::default()
        },
    )])
}
fn file(path: PathBuf, version: &str) -> Target {
    Target {
        path,
        parser_version: version.into(),
        kind: "example",
        ..Default::default()
    }
}
#[test]
fn TestPublicPackageFingerprintsTargets() {
    let h = Home::new();
    let mut t = file(h.file("input.jsonl", "one\n"), "example-v2");
    let meta = metadata_fingerprint(&t.path).unwrap();
    let fp = target_fingerprint(&t).unwrap();
    assert!(fp.starts_with(&format!("{meta}:")));
    assert!(fp.ends_with(":parser:example-v2"));
    t.machine = "hub".into();
    let tagged = target_fingerprint(&t).unwrap();
    assert!(t.promotion(&fp, &tagged));
    let known = state(&t.path, &fp);
    assert!(!unchanged(&known, &t.path, &tagged));
    assert!(!unchanged_metadata(&known, &t.path, &meta, "hub"));
}
#[test]
fn TestMachinePromotionCases() {
    let h = Home::new();
    let mut t = file(h.file("session.jsonl", "same\n"), "claude-session-v6");
    let old = target_fingerprint(&t).unwrap();
    t.machine = "hub".into();
    let current = target_fingerprint(&t).unwrap();
    fs::write(&t.path, "changed\n").unwrap();
    let changed = target_fingerprint(&t).unwrap();
    for (before, after, machine, promoted, same) in [
        (&old, &current, "hub", true, false),
        (&current, &current, "hub", false, true),
        (&old, &changed, "hub", false, false),
        (&old, &current, "", false, false),
    ] {
        t.machine = machine.into();
        assert_eq!(t.promotion(before, after), promoted);
        assert_eq!(unchanged(&state(&t.path, before), &t.path, after), same);
    }
}
#[test]
fn TestContentFingerprintFramesOrderedFields() {
    let joined = content_fingerprint(&["ab", "c"]);
    assert_ne!(joined, content_fingerprint(&["a", "bc"]));
    assert_ne!(joined, content_fingerprint(&["c", "ab"]));
    assert_eq!(joined, content_fingerprint(&["ab", "c"]));
}
#[test]
fn TestPublicPackageRecordsLoadsAndChecksState() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../../src/db/schema/schema.sql"))
        .unwrap();
    let t = Target {
        path: "input.jsonl".into(),
        kind: "example",
        agent: "example-agent",
        project: "demo".into(),
        ..Default::default()
    };
    let tx = db.transaction().unwrap();
    record_state(&tx, &t, "5:10:digest", "", r#"{"records":2}"#).unwrap();
    tx.commit().unwrap();
    let state = load_state(&db).unwrap();
    assert!(unchanged(&state, &t.path, "5:10:digest"));
    assert!(unchanged_metadata(&state, &t.path, "5:10", ""));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&state[&t.path].metadata).unwrap()["records"],
        2
    );
    let tx = db.transaction().unwrap();
    assert!(record_state(&tx, &t, "changed", "", "{unsupported:}").is_err());
    tx.commit().unwrap();
    assert_eq!(load_state(&db).unwrap()[&t.path].fingerprint, "5:10:digest");
}
#[test]
fn TestStandaloneModuleCompiles() {
    // An integration target is compiled as an independent crate. Only the
    // public names and types available to an external caller can be used.
    let f: fn(&Path) -> std::io::Result<String> = fingerprint;
    let meta: fn(&Path) -> std::io::Result<String> = metadata_fingerprint;
    let target: fn(&Target) -> Result<String, String> = target_fingerprint;
    let h = Home::new();
    let t = file(h.file("external", "consumer"), "");
    let entry = FileState {
        fingerprint: f(&t.path).unwrap(),
        ..Default::default()
    };
    let state = State::from([(t.path.clone(), entry)]);
    assert!(unchanged(&state, &t.path, &target(&t).unwrap()));
    assert!(unchanged_metadata(
        &state,
        &t.path,
        &meta(&t.path).unwrap(),
        ""
    ));
    let _: fn(&Connection) -> rusqlite::Result<State> = load_state;
    let _: fn(&rusqlite::Transaction<'_>, &Target, &str, &str, &str) -> rusqlite::Result<()> =
        record_state;
}
#[test]
fn TestFingerprintDetectsSameSizeSameMtimeEdit() {
    let h = Home::new();
    let p = h.file("session.jsonl", "alpha");
    let m = fs::metadata(&p).unwrap().modified().unwrap();
    let before = fingerprint(&p).unwrap();
    fs::write(&p, "bravo").unwrap();
    fs::File::options()
        .write(true)
        .open(&p)
        .unwrap()
        .set_modified(m)
        .unwrap();
    let after = fingerprint(&p).unwrap();
    assert_eq!(
        before.rsplit_once(':').unwrap().0,
        after.rsplit_once(':').unwrap().0
    );
    assert_ne!(before, after);
}
#[test]
fn TestVersionedFingerprintsForceParserBackfills() {
    let h = Home::new();
    let mut t = file(h.file("source.jsonl", "{}\n"), "");
    for (kind, v) in [
        ("codex_history", "codex-history-v2"),
        ("pi_session", "pi-session-v8"),
    ] {
        t.kind = kind;
        assert!(
            t.fingerprint(&file_hash(&t.path).unwrap())
                .unwrap()
                .ends_with(&format!(":parser:{v}"))
        );
    }
}
#[test]
fn TestContributedParserVersionRidesInTheFingerprint() {
    let h = Home::new();
    let mut t = file(h.file("session.source", "{}\n"), "");
    t.kind = "nova";
    let before = target_fingerprint(&t).unwrap();
    t.parser_version = "nova-v2".into();
    let current = target_fingerprint(&t).unwrap();
    assert_ne!(current, before);
    assert!(current.ends_with(":parser:nova-v2"));
}
#[test]
fn TestKnownFingerprintCanMatchMetadataWhenContentCannotBeRead() {
    let p = Path::new("session");
    let known = state(p, "5:10:digest");
    assert!(unchanged_metadata(&known, p, "5:10", ""));
    assert!(!unchanged_metadata(&known, p, "5:11", ""));
}
#[test]
fn TestExportConversationFingerprintIncludesParserRevision() {
    let h = Home::new();
    let mut t = file(h.file("conversations.json", "[]"), "");
    let legacy = fingerprint(&t.path).unwrap();
    for kind in [
        "claude_web_conversations",
        "claude_web_memories",
        "claude_web_projects",
        "claude_web_design_chats",
        "chatgpt_web_conversations",
        "chatgpt_codex",
    ] {
        t.kind = kind;
        let fp = t.fingerprint(&file_hash(&t.path).unwrap()).unwrap();
        assert_ne!(fp, legacy);
        assert!(unchanged_metadata(
            &state(&t.path, &fp),
            &t.path,
            &t.stamp().unwrap(),
            ""
        ));
    }
}
#[test]
fn TestDatabaseFingerprintChangesWithWAL() {
    let h = Home::new();
    let p = h.0.join("source.db");
    let db = Connection::open(&p).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE events(value TEXT);",
    )
    .unwrap();
    let signature = |kind| {
        Target {
            kind,
            path: p.clone(),
            ..Default::default()
        }
        .fingerprint(&file_hash(&p).unwrap())
        .unwrap()
    };
    let fp = fingerprint(&p).unwrap();
    let before = ["opencode_database", "cursor_database"].map(signature);
    db.execute("INSERT INTO events VALUES('committed in the wal')", [])
        .unwrap();
    assert_eq!(fingerprint(&p).unwrap(), fp);
    for (old, kind) in before.iter().zip(["opencode_database", "cursor_database"]) {
        assert_ne!(*old, signature(kind));
    }
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn TestCachedTargetFingerprintInvalidatesState() {
    let h = Home::new();
    let mut t = file(h.file("memory.md", "alpha"), "v1");
    let fp = cached_target_fingerprint(&t, &FileState::default()).unwrap();
    let failed = FileState {
        last_error: "retry".into(),
        fingerprint: format!("stale:{fp}"),
        ..Default::default()
    };
    assert_eq!(cached_target_fingerprint(&t, &failed).unwrap(), fp);
    let known = FileState {
        fingerprint: fp.clone(),
        ..Default::default()
    };
    for (machine, rev, same) in [("", "v1", true), ("", "v2", false), ("hub", "v1", false)] {
        t.machine = machine.into();
        t.parser_version = rev.into();
        assert_eq!(cached_target_fingerprint(&t, &known).unwrap() == fp, same);
    }
}
