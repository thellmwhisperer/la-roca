//! Database selection and opening. The operator's selected DB and the
//! machine-wide plugin directory are intentionally different locations.
use roca::platform::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use rusqlite::{Connection, OpenFlags, OptionalExtension, types::ValueRef};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

mod adoption;
mod bootstrap;
mod bundles;
pub(crate) mod chooser;
#[cfg(test)]
pub(crate) use bundles::hash_indexes;
pub(crate) use bundles::storage;
pub(crate) mod hub;
mod migration;
mod stage;
pub use adoption::schema_status;
pub use bootstrap::{bedrock, index};
pub(crate) use bundles::{attached_tables, plugin_warnings};
pub use bundles::{declared_table, orphan_warning};
pub use migration::migrate;
pub use stage::{install_bundles, plugin_staging};

type Res<T> = Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone, Debug)]
pub struct Paths {
    pub home: PathBuf,
    pub data: PathBuf,
    pub db: PathBuf,
    pub config: PathBuf,
    pub plugins: PathBuf,
    pub ops: PathBuf,
    pub corpus: PathBuf,
    pub cron: PathBuf,
}

impl Paths {
    pub fn resolve(flag: Option<&str>) -> Res<Self> {
        Self::from_inputs(
            flag,
            roca::home(),
            env::var_os("ROCA_DB_PATH").map(PathBuf::from),
            env::var_os("ROCA_CONFIG").map(PathBuf::from),
        )
    }
    fn from_inputs(
        flag: Option<&str>,
        home: PathBuf,
        selected: Option<PathBuf>,
        config: Option<PathBuf>,
    ) -> Res<Self> {
        let mut state = home.join(".roca");
        let named = flag
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .or_else(|| selected.filter(|s| !s.as_os_str().is_empty()));
        let db=match named {
            Some(path)=> {
                let mut clean=PathBuf::new();
                for part in std::path::absolute(path).map_err(err)?.components() {
                    if part==std::path::Component::ParentDir { clean.pop(); } else { clean.push(part); }
                }
                clean
            }
            None if home.as_os_str().is_empty()=>return Err("I do not know where your HOME is: name the database with --db-path or with ROCA_DB_PATH".into()),
            None=>state.join("roca.db")
        };
        let data = db.parent().unwrap_or(&db).to_owned();
        if home.as_os_str().is_empty() {
            state = data.clone();
        }
        let config = config
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| data.join("config.toml"));
        let plugins = state.join("plugins");
        Ok(Self {
            home,
            data,
            db,
            config,
            ops: plugins.join("roca-ops/roca-ops.db"),
            corpus: plugins.join("roca-corpus/roca-corpus.db"),
            cron: plugins.join("roca-cron/roca-cron.db"),
            plugins,
        })
    }
}

pub fn read_only() -> bool {
    read_only_value(&env::var("ROCA_READ_ONLY").unwrap_or_default())
}
fn read_only_value(value: &str) -> bool {
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "" | "0" | "false" | "no" | "off"
    )
}

pub(crate) mod config;
pub use config::config_toml;

fn layout(cfg: &toml::Table) -> &str {
    cfg.get("layout")
        .and_then(|t| t.get("serving"))
        .and_then(|s| s.as_str())
        .map(str::trim)
        .filter(|s| matches!(*s, "cutover" | "shadow-equal"))
        .unwrap_or("legacy-serving")
}
fn feature(cfg: &toml::Table, key: &str) -> bool {
    cfg.get("features")
        .and_then(|v| v.get(key))
        .and_then(|v| v.as_bool())
        .unwrap_or(matches!(key, "strict_input" | "ask_missing_referent"))
}
pub fn ops_enabled(paths: &Paths) -> bool {
    let Ok(cfg) = config_toml(paths) else {
        return false;
    };
    feature(&cfg, "roca_ops")
        || layout(&cfg) != "legacy-serving"
        || migration::fenced(&paths.ops).unwrap_or_default()
}
fn ops_served(paths: &Paths, cfg: &toml::Table) -> Res<bool> {
    let fenced = migration::fenced(&paths.ops)
        .map_err(|e| format!("inspect the DATA SPLIT writer fence: {e}"))?;
    Ok(fenced || feature(cfg, "roca_ops") || layout(cfg) != "legacy-serving")
}

pub fn registry(paths: &Paths) -> Res<()> {
    bundles::registry(paths, &config_toml(paths)?)
}

/// These length-prefixed, typed frames are part of the corpus's durable
/// uniqueness contract. A TEXT and a BLOB with identical bytes differ.
pub(crate) use roca::payload::sqlite_functions;
pub(crate) fn mkdir(path: &Path) -> Res<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(err)
}

pub(crate) fn save(path: &Path, bytes: impl AsRef<[u8]>) -> Res<()> {
    let bytes = bytes.as_ref();
    if fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    let name = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut out = fs::OpenOptions::new()
        .mode(0o600)
        .write(true)
        .create_new(true)
        .open(&name)
        .map_err(err)?;
    let result = out.write_all(bytes).and_then(|_| fs::rename(&name, path));
    if result.is_err() {
        let _ = fs::remove_file(&name);
    }
    result.map_err(err)
}

use crate::readonly::ro_uri;
// How long a reader waits for a writer that is closing its log.
const CLOSING: Duration = Duration::from_millis(150);
// SQLite removes the log when the last writer closes. A reader that chose its
// mode while the log existed then fails with one of these two codes.
fn log_closed(e: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode::{CannotOpen, ReadOnly};
    matches!(e.sqlite_error_code(), Some(CannotOpen | ReadOnly))
}
// Choose the open mode again on each attempt. An immutable open does not
// depend on the log, so its error is final.
fn reopen<T>(path: &Path, open: impl Fn(&str) -> rusqlite::Result<T>) -> rusqlite::Result<T> {
    let start = Instant::now();
    loop {
        let uri = ro_uri(path);
        match open(&uri) {
            Err(e)
                if log_closed(&e)
                    && !uri.ends_with("&immutable=1")
                    && start.elapsed() < CLOSING =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            result => return result,
        }
    }
}
/// Attach a database for reading. Only a command that may write next to the
/// databases lets SQLite create the shared index when the log needs it.
pub(crate) fn attach_reader(
    db: &Connection,
    path: &Path,
    name: &str,
    read_only: bool,
) -> rusqlite::Result<()> {
    let attach = |uri: &str| {
        db.execute("ATTACH DATABASE ?1 AS ?2", (uri, name))
            .map(|_| ())
    };
    match reopen(path, attach) {
        Err(e) if !read_only && log_closed(&e) => {
            let uri = ro_uri(path);
            attach(uri.strip_suffix("&readonly_shm=1").unwrap_or(&uri))
        }
        result => result,
    }
}
fn open_reader(path: &Path) -> rusqlite::Result<Connection> {
    let open = |uri: &str| {
        Connection::open_with_flags(
            uri,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
    };
    // SQLite opens the log at the first read, and keeps it from then on. Any
    // other error stays for the caller's own first read to report.
    reopen(path, |uri| {
        let db = open(uri)?;
        db.busy_timeout(CLOSING)?;
        match db.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(())) {
            Err(e) if log_closed(&e) => Err(e),
            _ => Ok(db),
        }
    })
    .or_else(|_| open(&ro_uri(path)))
}
pub fn connect(path: &Path, read_only: bool) -> Res<Connection> {
    let mut db = if read_only {
        open_reader(path)
    } else {
        Connection::open(path)
    }
    .map_err(|e| {
        if !read_only && e.sqlite_error_code()==Some(rusqlite::ErrorCode::CannotOpen) {
            let dir=path.parent().unwrap_or(Path::new("."));
            if fs::metadata(dir).is_err_and(|e|e.kind()==io::ErrorKind::NotFound) {
                return format!("the directory {} does not exist: create it, or name another database with --db-path",dir.display());
            }
            return format!("cannot open {} for writing: {e}. Check permissions or name another database with --db-path",path.display());
        }
        err(e)
    })?;
    sqlite_functions(&db).map_err(err)?;
    db.busy_timeout(Duration::from_secs(15)).map_err(err)?;
    if read_only {
        db.execute_batch("PRAGMA query_only=1").map_err(err)?;
    } else {
        // SQLite may silently fall back to a read-only handle. Do not
        // chmod the operator's file to writable in that case.
        if db.is_readonly("main").map_err(err)? {
            return Err(format!(
                "cannot write to {}: the database is read-only",
                path.display()
            ));
        }
        // Reserve the writer before the first SELECT. A WAL snapshot
        // cannot be promoted after another writer commits.
        db.set_transaction_behavior(rusqlite::TransactionBehavior::Immediate);
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")
            .map_err(|e| {
                if e.sqlite_error_code() == Some(rusqlite::ErrorCode::NotADatabase) {
                    format!("open the database {path:?}: file is not a database (26)")
                } else {
                    err(e)
                }
            })?;
        for p in [
            path.to_path_buf(),
            PathBuf::from(format!("{}-wal", path.display())),
            PathBuf::from(format!("{}-shm", path.display())),
        ] {
            if fs::metadata(&p).is_ok_and(|m| m.permissions().mode() & 0o777 != 0o600) {
                #[cfg(unix)]
                fs::set_permissions(p, fs::Permissions::from_mode(0o600)).map_err(err)?;
            }
        }
    }
    Ok(db)
}

// Copy a whole database in one backup step, inside one read transaction.
// A source opened read-only on a WAL database can look changed between
// steps, and an incremental backup then restarts forever.
pub(crate) fn copy_whole(source: &Connection, target: &Path) -> Res<()> {
    let mut dst = Connection::open(target).map_err(err)?;
    let backup = rusqlite::backup::Backup::new(source, &mut dst).map_err(err)?;
    match backup.step(-1).map_err(err)? {
        rusqlite::backup::StepResult::Done => Ok(()),
        other => Err(format!(
            "copy database to {}: backup stopped ({other:?})",
            target.display()
        )),
    }
}

pub fn open(paths: &Paths, read_only: bool, store_only: bool) -> Res<Connection> {
    open_for(paths, read_only, store_only, Some(""))
}

pub fn open_sql(paths: &Paths, read_only: bool, statement: &str) -> Res<Connection> {
    let db = open_for(paths, read_only, false, Some(statement))?;
    if statement.to_ascii_lowercase().contains("layers")
        && !ops_enabled(paths)
        && paths.ops.is_file()
    {
        // Only the registry belongs to ops in a legacy home. Snapshot it
        // per reader so the rest of ops stays outside the SQL inventory.
        attach_reader(&db, &paths.ops, "layer_owner", read_only).map_err(err)?;
        db.execute_batch(
            "PRAGMA query_only=OFF;
             CREATE TEMP TABLE layers AS SELECT * FROM layer_owner.layers;
             DETACH layer_owner;
             PRAGMA query_only=ON;",
        )
        .map_err(err)?;
    }
    Ok(db)
}

pub fn open_search(paths: &Paths, read_only: bool) -> Res<Connection> {
    open_for(paths, read_only, false, None)
}

/// Validate and refresh bundles while leaving the service unopened for the companion.
pub(crate) fn prepare_service(
    paths: &Paths,
    read_only: bool,
    store_only: bool,
) -> Res<toml::Table> {
    let cfg = config_toml(paths)?;
    if !paths.db.is_file() && layout(&cfg) != "cutover" {
        return Err(format!(
            "no Roca database exists at {}; run `roca init` before this command",
            paths.db.display()
        ));
    }
    prepare(paths, &cfg, read_only, store_only)?;
    Ok(cfg)
}

fn open_for(
    paths: &Paths,
    read_only: bool,
    store_only: bool,
    statement: Option<&str>,
) -> Res<Connection> {
    let cfg = prepare_service(paths, read_only, store_only)?;
    open_prepared(paths, read_only, store_only, statement, &cfg, &|_| {}).map(|(db, _)| db)
}

#[derive(Default, Debug)]
pub(crate) struct Index {
    pub lexical_built: bool,
    pub elapsed_ms: u128,
}
pub(crate) fn prepare_core(db: &Connection, paths: &Paths, progress: &dyn Fn(&str)) -> Res<Index> {
    adoption::adopt(db, paths)?;
    let start = std::time::Instant::now();
    let built = adoption::lexical_with_progress(db, true, progress)?;
    Ok(Index {
        lexical_built: built,
        elapsed_ms: if built {
            start.elapsed().as_millis()
        } else {
            0
        },
    })
}
pub(crate) fn prepare_ingest(
    paths: &Paths,
    read_only: bool,
    progress: &dyn Fn(&str),
) -> Res<Index> {
    let cfg = prepare_service(paths, read_only, false)?;
    open_prepared(paths, read_only, false, Some(""), &cfg, progress).map(|(_, index)| index)
}
fn open_prepared(
    paths: &Paths,
    read_only: bool,
    store_only: bool,
    statement: Option<&str>,
    cfg: &toml::Table,
    progress: &dyn Fn(&str),
) -> Res<(Connection, Index)> {
    let mut index = Index::default();
    let db = if layout(cfg) == "cutover" {
        let db = Connection::open_in_memory().map_err(err)?;
        sqlite_functions(&db).map_err(err)?;
        db
    } else {
        let db = connect(&paths.db, read_only)?;
        if !read_only {
            index = prepare_core(&db, paths, progress)?;
        }
        db
    };
    if !read_only {
        // The layer registry is always owned by ops, even when the core
        // still serves memory rows for a pre-cutover installation.
        connect(&paths.ops, false)?
            .execute_batch(include_str!("db/schema/layers.sql"))
            .map_err(err)?;
    }
    let attach = |path: &Path, name: &str, writable: bool| -> Res<()> {
        if writable && !read_only {
            db.execute(
                "ATTACH DATABASE ?1 AS ?2",
                (path.to_string_lossy().as_ref(), name),
            )
            .map_err(err)?;
            return Ok(());
        }
        attach_reader(&db, path, name, read_only).map_err(err)
    };
    if ops_served(paths, cfg)? && paths.ops.is_file() {
        attach(&paths.ops, "plugin_roca_ops", store_only)?;
    }
    if !store_only && paths.corpus.is_file() {
        attach(&paths.corpus, "plugin_roca_corpus", false)?;
    }
    if !store_only && feature(cfg, "plugins") {
        for (name, path) in bundles::additional(paths, statement)? {
            attach(&path, &name, false)?;
        }
    }
    if layout(cfg) == "cutover"
        && !store_only
        && let Err(reason) = hub::install(&db)
    {
        drop(db);
        if read_only || !paths.db.is_file() {
            return Err(reason);
        }
        hub::rollback(paths, &reason)?;
        let restored = config_toml(paths)?;
        if layout(&restored) != "legacy-serving" {
            return Err(reason);
        }
        return open_prepared(paths, read_only, store_only, statement, &restored, progress);
    }
    Ok((db, index))
}

fn prepare(paths: &Paths, cfg: &toml::Table, read_only: bool, store_only: bool) -> Res<()> {
    if !read_only {
        if paths.home.as_os_str().is_empty() {
            return Err("the bundled ops plugin needs a HOME for its database".into());
        }
        bundles::ensure(paths, bundles::OPS)
            .map_err(|e| format!("install bundled roca-ops plugin: {e}"))?;
        if !store_only {
            bundles::ensure(paths, bundles::CORPUS)
                .map_err(|e| format!("install bundled corpus plugin: {e}"))?;
            // Registry discovery resolves ROCA_CONFIG independently, even when
            // init writes its configuration next to a selected database.
            let paths = Paths::resolve(paths.db.to_str())?;
            if let Err(e) = registry(&paths) {
                eprintln!("warning: the vector declaration registry was not refreshed: {e}");
            }
        }
    }
    if layout(cfg) == "shadow-equal" {
        return Err("shadow-equal validation is retired; select legacy-serving or cutover in layout.serving (run roca migrate before cutover)".into());
    }
    if layout(cfg) == "cutover" && paths.db.is_file() {
        migration::require_ready(paths, store_only)?;
    }
    Ok(())
}

pub fn ensure_cron(p: &Paths) -> Res<()> {
    bundles::ensure(p, bundles::CRON)
}

#[test]
fn apply_id_schema() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".scratch")
        .join(format!("ops-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("ops.db");
    bundles::schema(&path, bundles::OPS).unwrap();
    bundles::schema(&path, bundles::OPS).unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[cfg(test)]
#[path = "../tests/service/connection.rs"]
mod connection_tests;
