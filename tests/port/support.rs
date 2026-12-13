#![allow(non_snake_case)]
use super::*;
use crate::{port_home::paths, port_lab::Lab};
use std::os::unix::fs::symlink;
#[test]
fn TestPluginOriginRedactsFilesystemSources() {
    for (source, expected) in [
        ("bundled:roca", "bundled:roca"),
        ("owner/repo", "remote"),
        (
            "https://user:secret@example.org/repo?private",
            "example.org",
        ),
        ("git@example.org:owner/repo.git", "example.org"),
        ("file:///private/repo", "local-directory"),
        ("C:\\Users\\example", "local-directory"),
        ("./folder", "local-directory"),
        ("/opt/sample", "local-directory"),
    ] {
        let (kind, reported) = origin(source);
        assert_eq!(reported, expected);
        assert_eq!(
            kind,
            if source == "bundled:roca" {
                "bundled"
            } else {
                "external"
            }
        );
    }
}

#[test]
fn TestListSupportPluginsPreservesBrokenManifestsWithoutContent() {
    let d = Lab::new();
    d.put("private-a/missing", "secret");
    let f = d.put("private-b/.roca-plugin.json", "secret");
    d.put(
        "private-c/.roca-plugin.json",
        json!({"schema":1,"name":"other"}).to_string(),
    );
    fs::create_dir(d.join("private-d")).unwrap();
    symlink(f, d.join("private-d/.roca-plugin.json")).unwrap();
    let (plugins, status) = inventory(&d);
    assert_eq!(status, "readable");
    assert_eq!(plugins.len(), 4);
    assert!(plugins.iter().all(|x| x["name"] == "unknown"));
    assert_eq!(
        plugins
            .iter()
            .filter(|x| x["manifest_status"] == "missing")
            .count(),
        1
    );
    assert!(!json!(plugins).to_string().contains("private"));
}

#[test]
fn TestListSupportPluginsPreservesUnreadableInventory() {
    let d = Lab::new();
    assert_eq!(inventory(&d.put("file", "")), (vec![], "unreadable"));
    assert_eq!(inventory(&d.join("missing")), (vec![], "absent"));
}

#[test]
fn TestOpenSupportStoreReportsDanglingSymlinkAsUnreadable() {
    let d = Lab::new();
    let p = paths(&d);
    fs::create_dir(&p.data).unwrap();
    symlink("missing", &p.db).unwrap();
    let doc = support(&p).unwrap();
    let stores = &doc["federation"]["stores"];
    assert_eq!(stores[0]["present"], true);
    assert_eq!(stores[0]["readable"], false);
    assert_eq!(stores[1]["present"], false);
}

#[test]
fn TestCollectDoesNotStallOnLockedStore() {
    let d = Lab::new();
    let p = paths(&d);
    fs::create_dir(&p.data).unwrap();
    let db = Connection::open(&p.db).unwrap();
    db.execute_batch("CREATE TABLE sessions(i);BEGIN EXCLUSIVE")
        .unwrap();
    let start = Instant::now();
    let doc = support(&p).unwrap();
    assert!(start.elapsed() < Duration::from_secs(3));
    let f = &doc["federation"];
    assert_eq!(f["stores"][0]["readable"], false);
    assert_eq!(f["mode"], "unknown");
    assert_eq!(f["cutover_eligible"], false);
    assert_eq!(doc["ingest"]["last_ingest_at"], "unreadable");
}

#[test]
fn TestObserverDeadlineReportsIncompleteSections() {
    let d = Lab::new();
    let p = paths(&d);
    d.put(".roca/plugins/roca-vector/state/vector.db", "");
    d.put(".roca/roca.db", "");
    let v = collect(&p, Instant::now()).unwrap();
    assert!(
        v["health"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["status"] == "skipped")
    );
    assert_eq!(v["vector"]["status"], "unreadable");
    assert_eq!(v["federation"]["migrations_status"], "unreadable");
    assert_eq!(v["ingest"]["last_ingest_at"], "unreadable");
}

#[test]
fn TestLastIngestAtCanonicalizesAndRedactsInvalidValues() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE ingest_file_state(last_synced_at TEXT); INSERT INTO ingest_file_state VALUES ('2026-08-18 11:00:00'),('2026-08-18T10:30:00-02:00')").unwrap();
    let mut stamp = String::new();
    last(&db, &mut stamp).unwrap();
    assert_eq!(stamp, "2026-08-18T12:30:00Z");
    db.execute_batch("INSERT INTO ingest_file_state VALUES('private')")
        .unwrap();
    last(&db, &mut stamp).unwrap();
    assert_eq!(stamp, "invalid");
}

#[test]
fn TestRenderEscapesDynamicText() {
    assert_eq!(
        escaped(&json!("value\n```\nprivate")),
        r"value\n\u0060\u0060\u0060\nprivate"
    );
}

#[test]
fn inspect_closed_wal_without_creating_control_files() {
    let d = Lab::new();
    let path = d.join("example.sqlite3");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE sessions(id INTEGER); INSERT INTO sessions VALUES (1)").unwrap();
    drop(db);
    let absent = || {
        for suffix in ["-shm", "-wal"] {
            assert!(!d.join(format!("example.sqlite3{suffix}")).exists())
        }
    };
    absent();
    let now = Instant::now();
    assert_eq!(
        observe(
            &path,
            "sessions",
            now + Duration::from_secs(2),
            &mut String::new()
        )
        .unwrap()["sessions"],
        1
    );
    absent();
}
