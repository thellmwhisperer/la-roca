//! Install the resident data manifests. Database checksums describe the
//! original payload only; the live store is deliberately mutable.
use super::*;
pub(crate) mod storage;
mod upgrade;
use std::collections::BTreeMap;
use std::sync::LazyLock;
pub(super) use upgrade::provenance;

#[derive(Clone, Copy)]
pub(super) struct Bundle {
    pub name: &'static str,
    ddl: &'static str,
    manifest: &'static str,
    schema: i64,
    index: i64,
}
pub(super) const OPS: Bundle = Bundle {
    name: "roca-ops",
    ddl: include_str!("schema/ops.sql"),
    manifest: include_str!("schema/ops.json"),
    schema: 6,
    index: 2,
};
pub(super) const CORPUS: Bundle = Bundle {
    name: "roca-corpus",
    ddl: include_str!("schema/corpus.sql"),
    manifest: include_str!("schema/corpus.json"),
    schema: 9,
    index: 3,
};
pub(super) const CRON: Bundle = Bundle {
    name: "roca-cron",
    ddl: include_str!("schema/cron.sql"),
    manifest: "",
    schema: 1,
    index: 0,
};
pub(super) fn digest(data: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(data.as_ref()))
}
pub(super) fn package_hash(files: &BTreeMap<String, String>) -> String {
    let mut hash = Sha256::new();
    for (name, sum) in files {
        hash.update(format!("{name}\0{sum}\n"));
    }
    format!("{:x}", hash.finalize())
}
fn manifest(bundle: Bundle) -> Res<Value> {
    if bundle.manifest.is_empty() {
        return Ok(json!({"name":bundle.name,"schema":1,"version":crate::VERSION}));
    }
    let mut v: Value = serde_json::from_str(bundle.manifest).map_err(err)?;
    v["version"] = json!(crate::VERSION);
    Ok(v)
}

pub fn declared_table(schema: &str, name: &str) -> bool {
    static RESIDENTS: LazyLock<[Value; 2]> = LazyLock::new(|| {
        [
            manifest(OPS).expect("bundled ops manifest"),
            manifest(CORPUS).expect("bundled corpus manifest"),
        ]
    });
    let doc = match schema {
        "plugin_roca_ops" => &RESIDENTS[0],
        "plugin_roca_corpus" => &RESIDENTS[1],
        "plugin_roca_cron" => {
            return include_str!("schema/cron.yaml")
                .lines()
                .filter_map(|line| line.strip_prefix("  - name: "))
                .any(|t| t == name);
        }
        _ => return true,
    };
    doc["semantic"]["databases"][0]["tables"]
        .as_array()
        .is_some_and(|declared| declared.iter().any(|t| t["name"] == name))
}

/// Report unclaimed tables without modifying them or disabling the corpus.
pub fn orphan_warning(p: &Paths) -> Option<String> {
    let db = connect(&p.corpus, true).ok()?;
    let mut tables = db
        .prepare(
            "SELECT name FROM pragma_table_list WHERE schema='main'
         AND type IN ('table','view','virtual') AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .ok()?;
    let orphans = tables
        .query_map([], |r| r.get::<_, String>(0))
        .ok()?
        .filter_map(Result::ok)
        .filter(|name| !crate::sql::hidden(name) && !declared_table("plugin_roca_corpus", name))
        .collect::<Vec<_>>();
    (!orphans.is_empty()).then(|| format!(
        "plugin roca-corpus database carries {}, which its semantic layer does not declare; the table stays in place untouched and no answer reads it",
        orphans.join(", ")))
}

pub(crate) fn hash_indexes(db: &Connection) -> rusqlite::Result<()> {
    for table in ["sessions", "exchanges", "thinking_blocks", "memories"] {
        let mut stmt =
            db.prepare("SELECT name FROM pragma_table_info(?) WHERE pk=0 ORDER BY cid")?;
        let cols = stmt
            .query_map([table], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(col) = cols
            .iter()
            .find(|col| !col.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        {
            return Err(rusqlite::Error::InvalidColumnName(col.clone()));
        }
        let args=cols.iter().filter(|col|!(table=="memories" && col.as_str()=="created_at")).map(|col|{
            format!("typeof({col}),CASE WHEN typeof({col}) = 'text' THEN CAST({col} AS BLOB) ELSE {col} END")
        }).collect::<Vec<_>>().join(",");
        let name = format!("idx_{table}_exact_payload");
        let ddl = format!("CREATE UNIQUE INDEX {name} ON {table}(roca_payload_hash({args}))");
        let current = db
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='index' AND name=?",
                [&name],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        // Adding machine to an old table changes the payload identity.
        // Only replace a guard whose expression no longer matches the table.
        if current.as_deref() != Some(&ddl) {
            if current.is_some() {
                db.execute_batch(&format!("DROP INDEX {name}"))?;
            }
            db.execute_batch(&ddl)?;
        }
    }
    Ok(())
}

pub(super) fn schema(path: &Path, b: Bundle) -> Res<()> {
    let mut db = Connection::open(path).map_err(err)?;
    sqlite_functions(&db).map_err(err)?;
    db.busy_timeout(Duration::from_secs(15)).map_err(err)?;
    let mut remap = false;
    let tx = db.transaction().map_err(err)?;
    // Go backfills provenance before applying the schema. A new database
    // has no pre-existing sessions or update triggers to migrate.
    let has_sessions = b.name == CORPUS.name
        && tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='sessions')",
                [],
                |row| row.get::<_, bool>(0),
            )
            .map_err(err)?;
    if has_sessions {
        storage::thinking(&tx).map_err(err)?;
        storage::rewrite(&tx, false).map_err(err)?;
    }
    tx.execute_batch(b.ddl).map_err(err)?;
    if b.name == CORPUS.name {
        let installed = super::migration::installed_version(&tx)?;
        if has_sessions && installed.is_none_or(|version| version < b.schema) {
            upgrade::backfill(&tx).map_err(err)?;
        }
        tx.execute_batch(include_str!("schema/vector_changes.sql"))
            .map_err(err)?;
    }
    super::migration::prepare_schema(&tx, b.name, b.schema, b.index)?;
    if b.name == OPS.name {
        if !tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('memories') WHERE name='legacy_id')",
                [],
                |r| r.get::<_, bool>(0),
            )
            .map_err(err)?
        {
            tx.execute_batch("ALTER TABLE memories ADD COLUMN legacy_id INTEGER")
                .map_err(err)?;
        }
        tx.execute_batch("CREATE UNIQUE INDEX IF NOT EXISTS idx_memories_legacy_id\n\t\tON memories(legacy_id) WHERE legacy_id IS NOT NULL").map_err(err)?;
        remap = upgrade::compact(&tx).map_err(err)?;
    } else if b.name == CORPUS.name {
        // CREATE TRIGGER IF NOT EXISTS alone would leave old definitions
        // active after upgrading. Reinstall the three indexed UPDATE hooks.
        tx.execute_batch(
            "DROP TRIGGER IF EXISTS sessions_au;
             DROP TRIGGER IF EXISTS exchanges_au;
             DROP TRIGGER IF EXISTS thinking_au;",
        )
        .map_err(err)?;
        tx.execute_batch(b.ddl).map_err(err)?;
        tx.execute_batch("SAVEPOINT install_guards").map_err(err)?;
        if let Err(e) = hash_indexes(&tx) {
            tx.execute_batch("ROLLBACK TO install_guards")
                .map_err(err)?;
            let prior=tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name='idx_sessions_exact_payload')",[],|r|r.get::<_,bool>(0)).map_err(err)?;
            if !prior
                || e.sqlite_error_code() != Some(rusqlite::ErrorCode::ConstraintViolation)
                || !e.to_string().contains("idx_sessions_exact_payload")
            {
                return Err(err(e));
            }
        }
        tx.execute_batch("RELEASE install_guards").map_err(err)?;
    }
    tx.commit().map_err(err)?;
    if remap {
        upgrade::remap_sidecar(path, &db)
            .map_err(|e| format!("remap ops vector sidecar after memory id compact: {e}"))?;
    }
    #[cfg(windows)]
    return Ok(());
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(err)
}
fn materialize(dir: &Path, bundle: Bundle) -> Res<()> {
    let name = bundle.name;
    let file = format!("{name}.db");
    let meta = manifest(bundle)?;
    let text = if bundle.manifest.is_empty() {
        format!("{meta}\n")
    } else {
        format!("{meta:#}\n")
    };
    let mut files = BTreeMap::new();
    schema(&dir.join(&file), bundle)?;
    files.insert(
        file.clone(),
        digest(fs::read(dir.join(&file)).map_err(err)?),
    );
    files.insert("plugin.json".into(), digest(&text));
    save(&dir.join("plugin.json"), text)?;
    if name == CRON.name {
        let yaml = include_str!("schema/cron.yaml");
        save(&dir.join("semantic.yaml"), yaml)?;
        files.insert("semantic.yaml".into(), digest(yaml));
    }
    let sums = files
        .iter()
        .map(|(n, sum)| format!("{sum}  {n}\n"))
        .collect::<String>();
    let package = json!({"schema":1,"name":name,"source":"bundled:roca","version":crate::VERSION,
        "checksum":package_hash(&files),"kind":"data","risk":"data-only","custody":true,"database":file,"files":files});
    save(&dir.join("checksums.txt"), sums)?;
    save(&dir.join(".roca-plugin.json"), format!("{package:#}\n"))
}

pub(super) fn verified(dir: &Path, b: Bundle, allow_upgrade: bool) -> Res<bool> {
    let name = b.name;
    let meta: Value = fs::read(dir.join(".roca-plugin.json"))
        .ok()
        .and_then(|x| serde_json::from_slice(&x).ok())
        .ok_or_else(|| {
            format!(
                "the bundled {name} plugin cannot replace an unmanaged directory at {}",
                dir.display()
            )
        })?;
    if meta["name"] != name || meta["source"] != "bundled:roca" {
        return Err(format!(
            "the bundled {name} plugin collides with an installation from {}",
            meta["source"]
        ));
    }
    let files: BTreeMap<String, String> =
        serde_json::from_value(meta["files"].clone()).map_err(err)?;
    if meta["checksum"] != package_hash(&files) {
        return Err(format!(
            "verify bundled {name} plugin: invalid package checksum"
        ));
    }
    for (file, sum) in files {
        if file == format!("{name}.db") {
            continue;
        }
        if !matches!(file.as_str(), "plugin.json" | "semantic.yaml") {
            return Err(format!("unexpected bundled file {file}"));
        }
        let observed = digest(fs::read(dir.join(&file)).map_err(err)?);
        if observed != sum {
            return Err(format!(
                "verify bundled {name} plugin: checksum mismatch for {file}: source declares {sum}, file is {observed}"
            ));
        }
    }
    let file = dir.join(format!("{name}.db"));
    let db = connect(&file, true)?;
    let read = |db: &Connection| {
        db.query_row(
            "SELECT schema_version,index_version,plugin_name FROM plugin_schema WHERE singleton=1",
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()
    };
    let installed = match read(&db) {
        // A concurrent writer may remove or replace the WAL while the
        // verification reader is acquiring it. In this writable installation
        // path, let SQLite reopen its shared-memory handle normally.
        Err(e) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::CannotOpen) => {
            let reader = Connection::open_with_flags(&file, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(err)?;
            read(&reader)
        }
        other => other,
    }
    .map_err(|e| {
        format!(
            "read bundled {name} schema identity: {}",
            migration::ledger_error(e)
        )
    })?;
    let Some((old, index, plugin)) = installed else {
        return Ok(false);
    };
    if plugin != name {
        return Err(format!(
            "plugin database belongs to {plugin:?}, not {name:?}"
        ));
    }
    if old > b.schema || index > b.index {
        return Err(format!(
            "plugin database schema/index {old}/{index} is newer than supported {}/{}",
            b.schema, b.index
        ));
    }
    if old < b.schema {
        if !allow_upgrade && env::var("ROCA_ALLOW_HOME_MIGRATE").as_deref() != Ok("1") {
            return Err(format!(
                "refusing to migrate {name} from schema {old} to {}: this binary did not install this home (set ROCA_ALLOW_HOME_MIGRATE=1 to override)",
                b.schema
            ));
        }
        return Ok(false);
    }
    Ok(index == b.index && meta["version"] == crate::VERSION)
}
pub(super) fn ensure(paths: &Paths, b: Bundle) -> Res<()> {
    stage::sweep(&paths.plugins, b.name, true);
    ensure_for_install(paths, b, false)
}
pub(super) fn ensure_for_install(paths: &Paths, b: Bundle, allow_upgrade: bool) -> Res<()> {
    let dir = paths.plugins.join(b.name);
    if dir.exists() {
        if verified(&dir, b, allow_upgrade)? {
            return Ok(());
        }
        return materialize(&dir, b);
    }
    mkdir(&paths.plugins)?;
    staged(paths, b, "bundle", |staging| {
        materialize(staging, b)?;
        match fs::rename(staging, &dir) {
            Ok(()) => fs::remove_file(dir.join(".held")).map_err(err),
            Err(_) if dir.is_dir() && verified(&dir, b, allow_upgrade)? => Ok(()),
            Err(e) => Err(err(e)),
        }
    })
}

fn staged(paths: &Paths, b: Bundle, kind: &str, run: impl FnOnce(&Path) -> Res<()>) -> Res<()> {
    let staging = paths
        .plugins
        .join(format!(".{}-{kind}-{}", b.name, std::process::id()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&staging)
        .map_err(err)?;
    let result = stage::lock_file(&staging.join(".held"), "plugin staging is held")
        .and_then(|_guard| run(&staging));
    let _ = fs::remove_dir_all(&staging);
    result
}

// Snapshot the live database (including committed WAL frames) only when a
// release needs to change its schema. A later failure must leave earlier
// packages at their installed versions.
pub(super) fn preflight(paths: &Paths, data: &[Bundle]) -> Res<()> {
    for &b in data {
        let dir = paths.plugins.join(b.name);
        stage::sweep(&paths.plugins, b.name, true);
        if dir.is_symlink() {
            return Err(format!("unexpected symlink at {}", dir.display()));
        }
        let file = dir.join(format!("{}.db", b.name));
        if dir.exists() {
            if verified(&dir, b, true)? {
                continue;
            }
            if file.is_symlink() || file.metadata().map_err(err)?.permissions().readonly() {
                return Err(format!("cannot update {}", file.display()));
            }
            fs::OpenOptions::new()
                .write(true)
                .open(&file)
                .map_err(err)?;
        }
        staged(paths, b, "schema-preflight", |temp| {
            let copy = temp.join("candidate.db");
            if file.exists() {
                connect(&file, true)?
                    .backup("main", &copy, None)
                    .map_err(err)?;
            }
            schema(&copy, b)
        })?;
    }
    Ok(())
}

#[cfg(all(test, unix))]
#[path = "../../tests/port/bundles.rs"]
mod contract;

fn valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_')
}

// Older packages have a semantic.yaml and a single database, with no
// databases array. A malformed federated declaration must never fall back.
fn legacy_manifest(dir: &Path, name: &str) -> Option<Value> {
    let text = fs::read_to_string(dir.join("semantic.yaml")).ok()?;
    let field = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key))
            .map(str::trim)
    };
    if field("version:") != Some("1")
        || field("description:").is_none()
        || field("tables:").is_none()
    {
        return None;
    }
    let attachment = field("attachment:").unwrap_or("on-demand");
    if !matches!(attachment, "resident" | "on-demand") {
        return None;
    }
    let mut files = fs::read_dir(dir).ok()?.flatten().filter_map(|entry| {
        let p = entry.path();
        let ext = p.extension()?.to_str()?.to_ascii_lowercase();
        (matches!(ext.as_str(), "db" | "sqlite" | "sqlite3") && entry.file_type().ok()?.is_file())
            .then(|| entry.file_name())
    });
    let file = files.next()?.into_string().ok()?;
    if files.next().is_some() {
        return None;
    }
    let alias = format!("plugin_{}", name.replace(['-', '.'], "_"));
    Some(
        json!({"name":name, "databases":[{"name":name, "alias":alias, "path":file, "attachment":attachment}]}),
    )
}

fn external(paths: &Paths) -> Res<Vec<(PathBuf, Value)>> {
    let mut manifests = Vec::new();
    let mut legacy = Vec::new();
    if !paths.plugins.is_dir() {
        return Ok(manifests);
    }
    for entry in fs::read_dir(&paths.plugins).map_err(err)?.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let slug = name.to_string_lossy();
        if slug.starts_with('.')
            || !slug
                .chars()
                .all(|c| c.is_alphanumeric() || "-_.".contains(c))
            || matches!(slug.as_ref(), "roca-ops" | "roca-corpus" | "roca-cron")
            || !entry.file_type().is_ok_and(|t| t.is_dir())
        {
            continue;
        }
        let read = |file: &str| {
            fs::read(path.join(file))
                .ok()
                .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
        };
        if read(".roca-plugin.json").is_some_and(|v| v["schema"] == 1 && v["kind"] == "executable")
        {
            continue;
        }
        let Some(mut value) =
            read("plugin.json").or_else(|| (!path.join("plugin.json").exists()).then(|| json!({})))
        else {
            continue;
        };
        if ![
            "databases",
            "binary",
            "semantic",
            "vector",
            "verbs",
            "capabilities",
        ]
        .iter()
        .any(|key| value.get(key).is_some())
        {
            let Some(doc) = legacy_manifest(&path, &slug) else {
                continue;
            };
            value = doc;
            legacy.push(manifests.len());
        } else if value["name"] != slug.as_ref() || !value["databases"].is_array() {
            continue;
        }
        manifests.push((path, value));
    }
    // Derived names yield to explicit aliases. Two explicit declarations
    // with the same alias are both unavailable, unless one is bundled.
    let mut claims = BTreeMap::<String, usize>::new();
    for (name, path) in [
        ("plugin_roca_ops", &paths.ops),
        ("plugin_roca_corpus", &paths.corpus),
        ("plugin_roca_cron", &paths.cron),
    ] {
        if path.is_file() {
            claims.insert(name.to_owned(), 1);
        }
    }
    for (_, doc) in &manifests {
        for db in doc["databases"].as_array().into_iter().flatten() {
            if let Some(alias) = db["alias"].as_str() {
                *claims.entry(alias.into()).or_default() += 1;
            }
        }
    }
    let contested = claims
        .iter()
        .filter(|(_, n)| **n > 1)
        .map(|(a, _)| a.clone())
        .collect::<Vec<_>>();
    for index in legacy {
        let doc = &mut manifests[index].1;
        let alias = doc["databases"][0]["alias"].as_str().unwrap();
        if contested.iter().any(|key| key == alias) {
            let key = digest(doc["name"].as_str().unwrap());
            *claims.get_mut(alias).unwrap() -= 1;
            let alias = format!("{alias}_{}", &key[..8]);
            *claims.entry(alias.clone()).or_default() += 1;
            doc["databases"][0]["alias"] = json!(alias);
        }
    }
    for (_, doc) in &mut manifests {
        if let Some(dbs) = doc["databases"].as_array_mut() {
            dbs.retain(|db| {
                db["alias"]
                    .as_str()
                    .is_some_and(|a| valid_identifier(a) && claims[a] == 1)
            });
            dbs.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        }
    }
    manifests.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(manifests)
}
pub(super) fn additional(paths: &Paths, statement: Option<&str>) -> Res<Vec<(String, PathBuf)>> {
    let mut files = Vec::new();
    // On-demand databases follow the order of their first reference in the SELECT.
    let mut referenced = Vec::new();
    let mut on_demand = |alias: &str, path: PathBuf| {
        let Some(statement) = statement else {
            referenced.push((0, (alias.to_owned(), path)));
            return;
        };
        let pattern = format!(r#"(?i)(?:\b{alias}\b|"{alias}")\s*\."#);
        if let Some(hit) = regex::Regex::new(&pattern)
            .ok()
            .and_then(|re| re.find(statement))
        {
            referenced.push((hit.start(), (alias.to_string(), path)));
        }
    };
    let mut pending_cron = paths.cron.is_file();
    for (dir, manifest) in external(paths)? {
        // Inventory walks plugin directories in lexical order. The bundled
        // cron database is an on-demand peer, not always the first plugin.
        if pending_cron && dir > paths.plugins.join("roca-cron") {
            on_demand("plugin_roca_cron", paths.cron.clone());
            pending_cron = false;
        }
        // Compare two canonical paths, including when the *parent* of all
        // packages is a link. Never accept a file outside its own package.
        let dir = dir.canonicalize().map_err(err)?;
        for db in manifest["databases"].as_array().into_iter().flatten() {
            let (Some(alias), Some(file)) = (db["alias"].as_str(), db["path"].as_str()) else {
                continue;
            };
            let Ok(file) = dir.join(file).canonicalize() else {
                continue;
            };
            if file.starts_with(&dir) && file.is_file() {
                if db["attachment"] == "resident" {
                    files.push((alias.into(), file));
                } else {
                    on_demand(alias, file);
                }
            }
        }
    }
    if pending_cron {
        on_demand("plugin_roca_cron", paths.cron.clone());
    }
    referenced.sort_by_key(|(position, _)| *position);
    files.extend(referenced.into_iter().map(|(_, file)| file));
    Ok(files)
}
pub(super) fn registry(paths: &Paths, cfg: &toml::Table) -> Res<()> {
    let mut docs = vec![];
    if paths.corpus.is_file() {
        docs.push(manifest(CORPUS)?);
    }
    if ops_served(paths, cfg)? && paths.ops.is_file() {
        docs.push(manifest(OPS)?);
    }
    docs.extend(external(paths)?.into_iter().map(|(_, v)| v));
    let mut databases = vec![];
    let mut routes = vec![];
    if paths.cron.is_file() {
        routes.push(json!({"plugin":"roca-cron","database":"roca-cron","alias":"plugin_roca_cron","source":"plugin:roca-cron"}));
    }
    for doc in docs {
        let Some(plugin) = doc["name"].as_str() else {
            continue;
        };
        let Some(declarations) = doc["databases"].as_array() else {
            continue;
        };
        for db in declarations {
            let database = &db["name"];
            let source = if declarations.len() > 1 {
                format!("plugin:{plugin}/{}", database.as_str().unwrap_or_default())
            } else {
                format!("plugin:{plugin}")
            };
            routes.push(
                json!({"plugin":plugin,"database":database,"alias":db["alias"],"source":source}),
            );
            let get = |section: &str| {
                doc[section]["databases"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|d| &d["database"] == database)
                    .map(|d| &d["tables"])
                    .and_then(Value::as_array)
            };
            let Some(tables) = get("vector") else {
                continue;
            };
            let mut projection = Vec::new();
            for table in tables {
                if table["name"] == "core_memories" && layout(cfg) != "cutover" {
                    continue;
                }
                let mut entry = table.clone();
                if let Some(cols) = get("semantic")
                    .into_iter()
                    .flatten()
                    .find(|t| t["name"] == table["name"])
                {
                    entry["columns"] = cols["columns"].clone();
                }
                projection.push(entry);
            }
            databases.push(json!({"plugin":plugin,"database":database,"path":db["path"],"alias":db["alias"],"tables":projection}));
        }
    }
    for entries in [&mut databases, &mut routes] {
        entries.sort_by(|a, b| {
            a["plugin"]
                .as_str()
                .cmp(&b["plugin"].as_str())
                .then_with(|| a["database"].as_str().cmp(&b["database"].as_str()))
        });
    }
    let registry = json!({"schema":2,"databases":databases,"routes":routes});
    save(
        &paths.plugins.join("vector-registry.json"),
        format!("{registry:#}\n"),
    )
}

#[cfg(test)]
#[allow(non_snake_case)]
#[path = "../../tests/ingesta/exact.rs"]
mod exact_tests;
