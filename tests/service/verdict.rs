#![allow(non_snake_case)]
use super::*;
use crate::memory::service_tests::Lab;

use rusqlite::Connection;
use std::time::{Duration, Instant};
const MEMORY: &str = "CREATE TABLE memories(id INTEGER PRIMARY KEY,layer TEXT,supersedes INTEGER,metadata TEXT,source_agent TEXT,created_at TEXT)";
fn db(ddl: &str) -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(ddl).unwrap();
    c
}
fn status<'a>(v: &'a [Value], name: &str) -> &'a str {
    v.iter().find(|x| x["name"] == name).unwrap()["status"]
        .as_str()
        .unwrap()
}
#[test]
fn TestHealthVerdictsUseTheFirstReadableLayerRegistry() {
    let memory = db(MEMORY);
    memory
        .execute_batch(
            "INSERT INTO memories(id,layer,created_at) VALUES(1,'handoff','2026-08-18T12:00:00Z')",
        )
        .unwrap();
    let empty = db("CREATE TABLE layers(name TEXT,alias_of TEXT)");
    let fallback = db(
        "CREATE TABLE layers(name TEXT,alias_of TEXT);INSERT INTO layers(name) VALUES('handoff')",
    );
    let unavailable = db("CREATE TABLE unrelated(id INTEGER)");
    for (registries, runtime, physical) in [
        (vec![Some(&empty), Some(&fallback)], "fail", "pass"),
        (vec![Some(&unavailable), Some(&fallback)], "pass", "pass"),
        (vec![Some(&unavailable)], "skipped", "skipped"),
    ] {
        let result = verdicts(
            &registries,
            &[Some(&memory)],
            &[],
            Instant::now() + Duration::from_secs(1),
        );
        assert_eq!(status(&result, "runtime_layers_not_in_registry"), runtime);
        assert_eq!(status(&result, "physical_alias_layer_rows"), physical)
    }
}
#[test]
fn TestHealthVerdictsDoNotPassAfterIncompleteReader() {
    let p = Lab::empty();
    let good = db(MEMORY);
    let holder = Connection::open(&p.db).unwrap();
    holder.execute_batch(MEMORY).unwrap();
    let locked = Connection::open(&p.db).unwrap();
    holder.execute_batch("BEGIN EXCLUSIVE").unwrap();
    for (timeout, busy) in [(100, 125), (2000, 2)] {
        locked.busy_timeout(Duration::from_millis(busy)).unwrap();
        let deadline = Instant::now() + Duration::from_millis(timeout);
        let result = verdicts(&[], &[Some(&good), Some(&locked)], &[], deadline);
        assert_eq!(Instant::now() >= deadline, busy > timeout);
        for key in ["orphan_supersedes", "memory_created_at_formats"] {
            assert_eq!(status(&result, key), "skipped")
        }
    }
    holder.execute_batch("ROLLBACK").unwrap();
    let after = verdicts(
        &[],
        &[Some(&good), Some(&locked)],
        &[],
        Instant::now() + Duration::from_secs(1),
    );
    assert_eq!(status(&after, "orphan_supersedes"), "pass")
}
