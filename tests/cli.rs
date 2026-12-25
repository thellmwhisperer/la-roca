//! Exercise the distribution binary with an empty environment and disposable
//! homes. The isolated bin directory contains no model or resident service.
#![allow(non_snake_case)]
#[path = "port/executable.rs"]
mod executable;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

#[path = "cli/agentcfg.rs"]
mod agentcfg;
#[cfg(unix)]
#[path = "port/socket_dir.rs"]
mod socket_dir;

struct Home(PathBuf);
impl Home {
    fn new() -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(".scratch");
        fs::create_dir_all(&root).unwrap();
        loop {
            let dir = root.join(format!(
                "cli-{}-{}",
                std::process::id(),
                COUNT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    continue;
                }
                Err(e) => panic!("create private home: {e}"),
            }
            let h = Self(dir);
            h.mkdir("bin");
            h.mkdir("tmp");
            executable::link_to(&h.exe());
            return h;
        }
    }
    fn path(&self, path: &str) -> PathBuf {
        assert!(!Path::new(path).is_absolute() && !path.split('/').any(|p| p == ".."));
        self.0.join(path)
    }
    fn mkdir(&self, name: &str) -> PathBuf {
        let p = self.path(name);
        fs::create_dir_all(&p).unwrap();
        p
    }
    fn exe(&self) -> PathBuf {
        self.path(&format!("bin/roca{}", std::env::consts::EXE_SUFFIX))
    }
    fn file(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let p = self.path(name);
        assert_ne!(p, self.exe());
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, content).unwrap();
        p
    }
    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }
    fn cmd(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(self.exe());
        let mut path = vec![self.path("bin")];
        #[cfg(unix)]
        path.extend([PathBuf::from("/usr/bin"), PathBuf::from("/bin")]);
        cmd.current_dir(&self.0)
            .env_clear()
            .env("PATH", std::env::join_paths(path).unwrap())
            .env("HOME", &self.0)
            .env("USERPROFILE", &self.0)
            .env("TMPDIR", self.path("tmp"))
            .env("TEMP", self.path("tmp"))
            .env("TMP", self.path("tmp"))
            .env("ROCA_MODELS_ORDER", "none")
            .args(args);
        cmd
    }
    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }
    fn ok(&self, args: &[&str]) -> String {
        success(&self.run(args))
    }
    fn err(&self, args: &[&str]) -> String {
        failure(&self.run(args))
    }
    fn json(&self, args: &[&str]) -> Value {
        parse(&success(&self.cmd(args).arg("--json").output().unwrap()))
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        #[cfg(unix)]
        socket_dir::remove(&self.0);
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn success(o: &Output) -> String {
    assert!(o.status.success(), "{o:?}");
    String::from_utf8(o.stdout.clone()).unwrap()
}
fn failure(o: &Output) -> String {
    assert!(!o.status.success(), "{o:?}");
    String::from_utf8(o.stderr.clone()).unwrap()
}
fn parse(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or_else(|e| panic!("{e}: {s}"))
}
fn has(s: &str, keys: &[&str]) {
    for k in keys {
        assert!(s.contains(k), "missing {k:?} in {s:?}");
    }
}
fn lacks(s: &str, keys: &[&str]) {
    for k in keys {
        assert!(!s.contains(k), "unexpected {k:?} in {s:?}");
    }
}
#[path = "cli/zcode.rs"]
mod zcode;
#[cfg(unix)]
impl Home {
    fn script(&self, name: &str, text: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = self.file(name, text);
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
        p
    }
}
#[path = "cli/hooks.rs"]
mod hooks;
fn stderr(o: &Output) -> String {
    String::from_utf8(o.stderr.clone()).unwrap()
}
impl Home {
    fn warning(&self, args: &[&str]) -> String {
        let o = self.run(args);
        success(&o);
        stderr(&o)
    }
    fn input(&self, args: &[&str], body: &str) -> Output {
        use std::{io::Write, process::Stdio};
        let mut child = self
            .cmd(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(body.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
}
#[path = "cli/skills.rs"]
mod skills;
impl Home {
    fn init(&self) -> String {
        self.ok(&[
            "init",
            "--db-path",
            self.path(".roca/roca.db").to_str().unwrap(),
        ])
    }
    fn db(&self, path: &str) -> rusqlite::Connection {
        let p = self.path(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let conn = rusqlite::Connection::open(p).unwrap();
        roca::payload::sqlite_functions(&conn).unwrap();
        conn
    }
    fn sql(&self, path: &str, sql: &str) {
        self.db(path).execute_batch(sql).unwrap()
    }
    fn checksums(&self, dir: &str, files: &[&str]) {
        let mut sums = String::new();
        for f in files {
            sums.push_str(&format!(
                "{}  {f}\n",
                digest(fs::read(self.path(dir).join(f)).unwrap())
            ));
        }
        self.file(&format!("{dir}/checksums.txt"), sums);
    }
}
fn digest(s: impl AsRef<[u8]>) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(s))
}
#[path = "cli/sessions.rs"]
mod sessions;
#[path = "cli/uninstall.rs"]
mod uninstall;
#[path = "cli/wording.rs"]
mod wording;
const OPS: &str = ".roca/plugins/roca-ops/roca-ops.db";
const CRON: &str = ".roca/plugins/roca-cron/roca-cron.db";
impl Home {
    fn ready() -> Self {
        let h = Self::new();
        h.init();
        h
    }
    fn memory(
        &self,
        layer: &str,
        project: &str,
        date: &str,
        body: &str,
        metadata: Value,
        previous: Option<i64>,
    ) -> i64 {
        let db = self.db(OPS);
        db.execute("INSERT INTO memories(layer,content,metadata,origin,project,status,supersedes,created_at) VALUES(?1,?2,?3,'agent',?4,'active',?5,?6)",rusqlite::params![layer,body,metadata.to_string(),(!project.is_empty()).then_some(project),previous,date]).unwrap();
        db.last_insert_rowid()
    }
    fn count(&self, file: &str, s: &str) -> i64 {
        self.db(file).query_row(s, [], |row| row.get(0)).unwrap()
    }
}
#[cfg(unix)]
#[path = "cli/playground.rs"]
mod playground;
const CORE: &str = ".roca/roca.db";
const CONFIG: &str = ".roca/config.toml";
const SCHEMA: &str = include_str!("../src/db/schema/schema.sql");
impl Home {
    fn logs(&self, stream: &str) -> Vec<Value> {
        let mut records = vec![];
        for file in fs::read_dir(self.path(".roca/logs")).unwrap() {
            let path = file.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap();
            if name.starts_with(&format!("{stream}-")) && name.ends_with(".jsonl") {
                records.extend(fs::read_to_string(path).unwrap().lines().map(parse));
            }
        }
        records
    }
}
#[path = "cli/layout.rs"]
mod layout;
#[path = "cli/mcp.rs"]
mod mcp;
const CORPUS: &str = ".roca/plugins/roca-corpus/roca-corpus.db";
impl Home {
    fn legacy(body: &str) -> Self {
        let h = Self::new();
        h.sql(CORE, SCHEMA);
        h.db(CORE)
            .execute(
                "INSERT INTO memories(id,layer,content,origin) VALUES(29,'project',?,'agent')",
                [body],
            )
            .unwrap();
        h
    }
    fn query(&self, q: &str) -> Value {
        self.json(&["exec", q])
    }
}
#[path = "cli/output.rs"]
mod output;
const CORE_FEATURES: &str = "[features]\nplugins=true\nroca_ops=false\ncron=true\nvector=false\n";
const VERSION: &str = match option_env!("ROCA_BUILD_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};
#[path = "cli/core.rs"]
mod core;
#[cfg(unix)]
#[path = "cli/distribution_acceptance.rs"]
mod distribution_acceptance;
#[path = "cli/doctor.rs"]
mod doctor;
#[path = "cli/execution.rs"]
mod execution;
#[cfg(unix)]
#[path = "port/https.rs"]
mod https;
#[path = "cli/hybrid.rs"]
mod hybrid;
#[path = "cli/ingest.rs"]
mod ingest;
#[path = "cli/init.rs"]
mod init;
#[path = "cli/plugins.rs"]
mod plugins;
#[path = "cli/reader.rs"]
mod reader;
#[path = "cli/reconcile.rs"]
mod reconcile;
#[cfg(unix)]
#[path = "cli/remote.rs"]
mod remote;
#[cfg(unix)]
#[path = "cli/resident.rs"]
mod resident;
#[cfg(unix)]
#[path = "cli/vector.rs"]
mod vector;

// Hundreds of homes run at once, so a home must not write its own copy of the
// binary, and a test that replaces the binary must not change it for the others.
#[cfg(target_os = "linux")]
#[test]
fn TestHomesShareTheBinaryUntilATestReplacesIt() {
    use std::os::unix::fs::MetadataExt;
    let state = |path: &Path| {
        let m = fs::metadata(path).unwrap();
        (m.ino(), m.size(), m.mtime(), m.mtime_nsec())
    };
    let cargo = Path::new(env!("CARGO_BIN_EXE_roca"));
    let original = state(cargo);
    let (changed, other) = (Home::new(), Home::new());
    assert_eq!(state(&changed.exe()), original);
    assert_eq!(state(&other.exe()), original);

    executable::copy_to(&changed.exe());
    has(&changed.ok(&["--version"]), &["roca "]);
    fs::write(changed.exe(), "replaced").unwrap();
    assert_eq!(state(&other.exe()), original);
    assert_eq!(state(cargo), original);
    has(&other.ok(&["--version"]), &["roca "]);
}
