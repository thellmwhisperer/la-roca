//! Exercise the service on synthetic databases without process-global environment mutations.
#![allow(non_snake_case)]
use crate::{
    db::{self, Paths},
    memory::{canonical, store_mcp, store_resident},
};
use rusqlite::Connection;
use serde_json::{Value as V, json};
use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};
pub(crate) struct Lab(Paths);
impl Drop for Lab {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.home).unwrap()
    }
}
impl std::ops::Deref for Lab {
    type Target = Paths;
    fn deref(&self) -> &Paths {
        &self.0
    }
}
impl Lab {
    pub(crate) fn empty() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(".scratch");
        fs::create_dir_all(&root).unwrap();
        let home = loop {
            let h = root.join(format!(
                "svc{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&h) {
                Ok(()) => break h,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{e}"),
            }
        };
        let data = home.join(".roca");
        let plugins = data.join("plugins");
        fs::create_dir_all(&plugins).unwrap();
        Self(Paths {
            db: data.join("roca.db"),
            config: data.join("config.toml"),
            ops: plugins.join("roca-ops/roca-ops.db"),
            corpus: plugins.join("roca-corpus/roca-corpus.db"),
            cron: plugins.join("roca-cron/roca-cron.db"),
            home,
            data,
            plugins,
        })
    }
    pub(crate) fn new() -> Self {
        let p = Self::empty();
        let db = p.core();
        db.execute_batch(include_str!("../../src/db/schema/schema.sql"))
            .unwrap();
        db.execute_batch(include_str!("../../src/db/schema/layers.sql"))
            .unwrap();
        p
    }
    pub(crate) fn core(&self) -> Connection {
        db::connect(&self.db, false).unwrap()
    }
    fn store(&self, input: V) -> V {
        store_resident(self, &input).unwrap()
    }
    fn mcp(&self, input: V, agent: &str) -> V {
        store_mcp(self, &input, agent, "sonnet", false).unwrap()["_meta"].clone()
    }
    pub(crate) fn get<T: rusqlite::types::FromSql>(&self, sql: &str) -> T {
        self.core()
            .query_row(sql, [], |r| r.get(0))
            .unwrap_or_else(|e| panic!("{sql}: {e}"))
    }
    pub(crate) fn num(&self, sql: &str) -> i64 {
        self.get(sql)
    }
    pub(crate) fn string(&self, sql: &str) -> String {
        self.get(sql)
    }
}
fn has(s: &str, needles: &[&str]) {
    for needle in needles {
        assert!(s.contains(needle), "missing {needle:?} in {s}")
    }
}

#[path = "writing.rs"]
mod writing;
