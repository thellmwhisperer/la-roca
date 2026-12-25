//! Service boundary tests. Every command gets a private HOME and a private
//! executable directory, with no vector executable from the build directory.
#![allow(non_snake_case)]

use rusqlite::{Connection, params};
use serde_json::{Value as V, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};
#[path = "service/sessions.rs"]
mod sessions;
#[cfg(unix)]
#[path = "port/socket_dir.rs"]
mod socket_dir;

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Home(PathBuf);
impl Drop for Home {
    fn drop(&mut self) {
        #[cfg(unix)]
        socket_dir::remove(&self.0);
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn text(raw: &[u8]) -> String {
    String::from_utf8(raw.to_vec()).unwrap()
}
fn passed(out: Output) -> String {
    assert!(
        out.status.success(),
        "status: {}\nstderr: {}\nstdout: {}",
        out.status,
        text(&out.stderr),
        text(&out.stdout)
    );
    text(&out.stdout)
}
fn failed(out: Output) -> String {
    assert!(
        !out.status.success(),
        "unexpected success: {}",
        text(&out.stdout)
    );
    text(&out.stderr) + &text(&out.stdout)
}
fn has(s: &str, needles: &[&str]) {
    for needle in needles {
        assert!(s.contains(needle), "{needle:?} missing from {s}")
    }
}
impl Home {
    fn empty() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(".scratch");
        fs::create_dir_all(&root).unwrap();
        let h = loop {
            let dir = root.join(format!(
                "s{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&dir) {
                Ok(()) => break Self(dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                Err(e) => panic!("{e}"),
            }
        };
        for dir in ["bin", "tmp", "demo"] {
            fs::create_dir(h.path(dir)).unwrap();
        }
        // Created here so that concurrent clients never race to create it.
        #[cfg(unix)]
        h.socket("");
        let source = env!("CARGO_BIN_EXE_roca");
        if fs::hard_link(source, h.exe()).is_err() {
            fs::copy(source, h.exe()).unwrap();
        }
        h
    }
    fn new() -> Self {
        let h = Self::empty();
        h.init();
        h
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    /// A socket path short enough for any checkout depth.
    fn socket(&self, name: &str) -> PathBuf {
        #[cfg(unix)]
        return socket_dir::path(&self.0, name);
        #[cfg(not(unix))]
        self.path(name)
    }
    fn data(&self, name: &str) -> PathBuf {
        self.path(".roca").join(name)
    }
    fn db(&self) -> PathBuf {
        self.data("roca.db")
    }
    fn exe(&self) -> PathBuf {
        self.path(if cfg!(windows) {
            "bin/roca.exe"
        } else {
            "bin/roca"
        })
    }
    fn cmd(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(self.exe());
        cmd.current_dir(self.path("demo"))
            .env_clear()
            .envs(["HOME", "USERPROFILE"].map(|key| (key, &self.0)))
            .envs(["TMPDIR", "TEMP", "TMP"].map(|key| (key, self.path("tmp"))))
            .env("XDG_CONFIG_HOME", self.path(".config"))
            .env("XDG_CACHE_HOME", self.path(".cache"))
            .env("XDG_DATA_HOME", self.path(".local/share"))
            .env("ROCA_MODELS_ORDER", "none")
            .env("ROCA_RESIDENT_SOCKET", self.socket("resident/r.sock"))
            .env("ROCA_VECTOR_RESIDENT_SOCKET", self.socket("v.sock"))
            .env("NO_COLOR", "1")
            .env("CI", "1")
            .env("TZ", "UTC")
            .env("PATH", self.path("bin"))
            .stdin(Stdio::null())
            .args(args);
        #[cfg(windows)]
        if let Some(root) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", root);
        }
        cmd
    }
    fn output(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }
    fn ok(&self, args: &[&str]) -> String {
        passed(self.output(args))
    }
    fn bad(&self, args: &[&str]) -> String {
        failed(self.output(args))
    }
    fn json(&self, args: &[&str]) -> V {
        let s = passed(self.cmd(args).arg("--json").output().unwrap());
        serde_json::from_str(&s).unwrap_or_else(|_| panic!("{s}"))
    }
    fn init(&self) -> V {
        self.json(&["init", "--db-path", self.db().to_str().unwrap()])
    }
    fn write(&self, name: &str, body: impl AsRef<[u8]>) {
        let p = self.path(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }
    fn config(&self, s: &str) {
        self.write(".roca/config.toml", s)
    }
    #[cfg(unix)]
    fn script(&self, name: &str, s: &str) {
        use std::os::unix::fs::PermissionsExt;
        self.write(name, format!("#!/bin/sh\nset -eu\n{s}\n"));
        fs::set_permissions(self.path(name), fs::Permissions::from_mode(0o700)).unwrap();
    }
    fn open(&self, file: &str) -> Connection {
        let p = self.data(file);
        assert!(p.is_file(), "{p:?}");
        let db = Connection::open(p).unwrap();
        roca::payload::sqlite_functions(&db).unwrap();
        db
    }
    fn core(&self) -> Connection {
        self.open("roca.db")
    }
    fn ops(&self) -> Connection {
        self.open("plugins/roca-ops/roca-ops.db")
    }
    fn corpus(&self) -> Connection {
        self.open("plugins/roca-corpus/roca-corpus.db")
    }
}
fn scalar<T: rusqlite::types::FromSql>(db: &Connection, sql: &str) -> T {
    db.query_row(sql, [], |r| r.get(0))
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
}
fn count(db: &Connection, sql: &str) -> i64 {
    scalar(db, sql)
}
#[path = "service/domain.rs"]
mod domain;
#[path = "service/health.rs"]
mod health;
#[path = "service/hybrid.rs"]
mod hybrid;
#[path = "service/ingestion.rs"]
mod ingestion;
#[path = "service/launch.rs"]
mod launch;
#[cfg(unix)]
#[path = "service/mcp.rs"]
mod mcp;
#[path = "service/serving.rs"]
mod serving;
