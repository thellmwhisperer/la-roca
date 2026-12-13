//! A purge is a list of named files. A directory may be removed only after
//! its last entry disappears. Never recurse through a symbolic link.
use crate::{Invocation, Paths, audit, capture, packages, print_json, session::skills};
use chrono::{NaiveDate, NaiveDateTime, Utc};
#[cfg(unix)]
use roca::platform::fs::PermissionsExt;
use roca::platform::fs::{MetadataExt, OpenOptionsExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    env, fs,
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
};

type Inventory = BTreeSet<PathBuf>;
#[derive(Default)]
struct Report {
    withdrawn: Vec<Value>,
    deleted: Vec<PathBuf>,
    kept: Vec<(PathBuf, String)>,
    errors: Vec<String>,
}
fn directory(p: &Path) -> bool {
    p.symlink_metadata().is_ok_and(|m| m.is_dir())
}
fn children(p: &Path) -> Vec<PathBuf> {
    if !directory(p) {
        return vec![];
    }
    let mut v = fs::read_dir(p)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect::<Vec<_>>();
    v.sort();
    v
}
fn walk(p: &Path, out: &mut Vec<PathBuf>) {
    for child in children(p) {
        out.push(child.clone());
        walk(&child, out)
    }
}
fn system_error(e: &io::Error) -> String {
    system_message(&e.to_string())
}
fn system_message(e: &str) -> String {
    e.split(" (os error").next().unwrap_or("").to_lowercase()
}

// Remove the named table as a byte range. Reparse the candidate to ensure
// this cannot consume an operator section or text inside a multiline string.
pub(crate) fn without_codex_entry(text: &str) -> Result<Option<String>, String> {
    let mut expected = text.parse::<toml::Table>().map_err(|e| e.to_string())?;
    if !expected.contains_key("mcp_servers") {
        return Ok(None);
    }
    let lines: Vec<_> = text.split_inclusive('\n').collect();
    if lines.iter().any(|s| {
        s.split_once('=')
            .is_some_and(|(k, _)| k.trim() == "mcp_servers")
    }) {
        return Err("mcp_servers is written as an inline table, and this version only edits `[mcp_servers.<name>]` tables: rewrite it as tables and run the command again".into());
    }
    let Some(servers) = expected
        .get_mut("mcp_servers")
        .and_then(toml::Value::as_table_mut)
    else {
        return Ok(None);
    };
    if servers.remove("roca").is_none() {
        return Ok(None);
    }
    let unsafe_edit = "the existing mcp_servers.roca table cannot be edited safely";
    let i = lines
        .iter()
        .position(|line| {
            line.trim_start().starts_with('[')
                && line.parse::<toml::Table>().ok().and_then(|table| {
                    table
                        .get("mcp_servers")?
                        .get("roca")?
                        .as_table()
                        .map(|t| t.is_empty())
                }) == Some(true)
        })
        .ok_or(unsafe_edit)?;
    let mut start = i;
    while start > 0 && lines[start - 1].trim_start().starts_with('#') {
        start -= 1;
    }
    while start > 0 && lines[start - 1].trim().is_empty() {
        start -= 1;
    }
    let mut end = i + 1;
    for (j, line) in lines.iter().enumerate().skip(i + 1) {
        if line.trim_start().starts_with('[') {
            break;
        }
        if !line.trim().is_empty() {
            end = j + 1;
        }
    }
    let next = lines[..start].concat() + &lines[end..].concat();
    let parsed = next.parse::<toml::Table>().map_err(|_| unsafe_edit)?;
    if servers.is_empty() && !parsed.contains_key("mcp_servers") {
        expected.remove("mcp_servers");
    }
    if parsed != expected {
        return Err(unsafe_edit.into());
    }
    Ok(Some(next))
}

fn withdraw_codex(path: &Path, original: &fs::Metadata) -> Result<Option<PathBuf>, String> {
    let location = path.display();
    if !original.is_file() {
        return Err(format!(
            "refuse to edit non-regular configuration {location}"
        ));
    }
    let read = || -> io::Result<String> {
        let mut file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(roca::NOFOLLOW)
            .open(path)?;
        let now = file.metadata()?;
        if now.dev() != original.dev() || now.ino() != original.ino() {
            return Err(io::Error::other(
                "configuration changed while it was being read",
            ));
        }
        let mut body = String::new();
        file.read_to_string(&mut body)?;
        Ok(body)
    };
    let body =
        read().map_err(|e| format!("read {location}: open {location}: {}", system_error(&e)))?;
    let Some(next) = without_codex_entry(&body).map_err(|e| format!("{location}: {e}"))? else {
        return Ok(None);
    };
    // A failed backup stops the edit. The caller must include that failure
    // in the final purge verdict even if all data files were removed.
    let backup = skills::backup(path, &body).map_err(|e| {
        if let Some((file, reason)) = e
            .strip_prefix("inspect backup ")
            .and_then(|s| s.rsplit_once(": "))
        {
            format!(
                "inspect backup {file}: open {file}: {}",
                system_message(reason)
            )
        } else {
            e
        }
    })?;
    let staged = path.with_file_name(format!(".{}-{}", name(path), std::process::id()));
    let mut writer = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&staged)
        .map_err(|e| format!("open {}: {}", staged.display(), system_error(&e)))?;
    let mut publish = || -> io::Result<()> {
        writer.write_all(next.as_bytes())?;
        #[cfg(unix)]
        writer.set_permissions(fs::Permissions::from_mode(original.mode() & 0o777))?;
        writer.sync_all()?;
        if read()? != body {
            return Err(io::Error::other(
                "configuration changed while it was being edited",
            ));
        }
        fs::rename(&staged, path)
    };
    if let Err(e) = publish() {
        let _ = fs::remove_file(staged);
        return Err(format!("replace {location}: {}", system_error(&e)));
    }
    Ok(Some(backup.into()))
}
fn name(p: &Path) -> &str {
    p.file_name().and_then(|s| s.to_str()).unwrap_or("")
}
fn rotated(filename: &str) -> bool {
    let Some((prefix, tail)) = filename
        .strip_suffix(".jsonl")
        .and_then(|s| s.split_once('-'))
    else {
        return false;
    };
    if !matches!(prefix, "executions" | "ingest" | "migrations") {
        return false;
    }
    let Some(date) = tail.get(..10) else {
        return false;
    };
    if NaiveDate::parse_from_str(date, "%Y-%m-%d").is_err() {
        return false;
    }
    let seq = &tail[10..];
    seq.is_empty() || seq.strip_prefix('-').unwrap_or(seq).parse::<u64>().is_ok()
}
fn recovery(config: &Path) -> Vec<PathBuf> {
    let base = format!("{}.roca.bak", name(config));
    children(config.parent().unwrap())
        .into_iter()
        .filter(|p| {
            !directory(p)
                && (name(p) == base
                    || name(p)
                        .strip_prefix(&format!("{base}."))
                        .is_some_and(|n| n.parse::<u64>().is_ok()))
        })
        .collect()
}
fn database(db: &Path) -> [PathBuf; 4] {
    ["", "-wal", "-shm", "-journal"].map(|s| PathBuf::from(format!("{}{s}", db.display())))
}
fn add_plugins(p: &Paths, owned: &mut Inventory) {
    let root = &p.plugins;
    if !directory(root) {
        return;
    }
    owned.extend([
        root.clone(),
        root.join("vector-registry.json"),
        root.join(".roca-vector.relocation.lock"),
    ]);
    let downloads = root.with_file_name(".plugin-downloads");
    if directory(&downloads) {
        owned.insert(downloads);
    }
    for dir in children(root) {
        if !directory(&dir) {
            continue;
        }
        let path = dir.join(".roca-plugin.json");
        if path.is_symlink() {
            continue;
        }
        let Some(m) = fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        else {
            continue;
        };
        let Some(files) = m["files"].as_object() else {
            continue;
        };
        if m["name"] != name(&dir) || files.is_empty() {
            continue;
        }
        let mut hash = Sha256::new();
        let mut valid = true;
        for (file, sum) in files.iter().collect::<std::collections::BTreeMap<_, _>>() {
            if name(Path::new(file)) != file || file.is_empty() {
                valid = false;
                break;
            }
            hash.update(format!("{file}\0{}\n", sum.as_str().unwrap_or("")));
        }
        if !valid || m["checksum"] != format!("{:x}", hash.finalize()) {
            continue;
        }
        for file in files.keys() {
            let child = dir.join(file);
            if file.ends_with(".db") {
                owned.extend(database(&child));
                let side = child.with_extension("vector.db");
                owned.extend(database(&side));
                owned.insert(side.with_extension("db.index.lock"));
            } else {
                owned.insert(child);
            }
        }
        if m["state_directory"] == "state" && directory(&dir.join("state")) {
            let mut data = vec![dir.join("state")];
            walk(&dir.join("state"), &mut data);
            owned.extend(data);
        }
        if let Ok(Some(exe)) = packages::owned_executable(p, &m) {
            owned.insert(exe);
        }
        owned.extend([path, dir.join("checksums.txt"), dir]);
    }
}
fn inventory(p: &Paths) -> Inventory {
    let mut paths = Inventory::from(database(&p.db));
    let d = &p.data;
    paths.extend([
        p.config.clone(),
        d.join("reconciliation.json"),
        p.home.join(".roca/artifacts.json"),
    ]);
    let prompt = d.join("prompt.md");
    if !prompt.is_symlink()
        && let Ok(text) = fs::read_to_string(&prompt)
    {
        let (system, user) = skills::split_zones(&text).unwrap_or_else(|_| (text.clone(), ""));
        if user.is_empty() && system.starts_with("## La Roca — local semantic memory\n") {
            paths.insert(prompt.clone());
        }
    }
    paths.extend(recovery(&prompt));
    for (folder, files) in [
        ("cache", &["models.dev.json"][..]),
        (
            "credentials",
            &["codex.json", "deepseek.key", "zai.key", "xai.key"][..],
        ),
    ] {
        let root = d.join(folder);
        if directory(&root) {
            paths.extend(files.iter().map(|f| root.join(f)));
            paths.insert(root);
        }
    }
    for folder in ["logs", "backups"] {
        let root = d.join(folder);
        if !directory(&root) {
            continue;
        }
        let prefix = format!("{}.", name(&p.db).trim_end_matches(".db"));
        for f in children(&root) {
            if directory(&f) {
                continue;
            }
            let file = name(&f);
            if if folder == "logs" {
                file == ".roca.lock" || rotated(file)
            } else {
                file.strip_prefix(&prefix)
                    .and_then(|s| s.strip_suffix(".backup.db"))
                    .is_some_and(|s| NaiveDateTime::parse_from_str(s, "%Y%m%dT%H%M%SZ").is_ok())
            } {
                paths.insert(f);
            }
        }
        paths.insert(root);
    }
    add_plugins(p, &mut paths);
    paths
}
fn order(paths: &mut [PathBuf]) {
    paths.sort_by(|a, b| {
        b.components()
            .count()
            .cmp(&a.components().count())
            .then_with(|| b.cmp(a))
    });
}
fn scrub(errors: &[String], db: &Path) -> Vec<String> {
    errors
        .iter()
        .map(|e| e.replace(db.to_string_lossy().as_ref(), "the database"))
        .collect()
}
impl Report {
    fn reconcile(&mut self, lock: &Path) {
        if lock
            .symlink_metadata()
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        {
            let prefix = format!("delete {}:", lock.display());
            self.errors.retain(|e| !e.starts_with(&prefix));
        }
        let mut seen = BTreeSet::new();
        self.kept.retain(|(p, _)| {
            !p.symlink_metadata()
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
                && seen.insert(p.clone())
        });
    }

    fn remove(&mut self, file: &Path) {
        let result = if directory(file) {
            fs::remove_dir(file)
        } else {
            fs::remove_file(file)
        };
        match result {
            Ok(()) => self.deleted.push(file.to_owned()),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                ) =>
            {
                ()
            }
            Err(e) => self.errors.push(
                format!("delete {file:?}: remove {file:?}: {}", system_error(&e)).replace('"', ""),
            ),
        }
    }
    fn purge(&mut self, p: &Paths, owned: &Inventory, archive: &Path) {
        let mut files = owned.iter().cloned().collect::<Vec<_>>();
        order(&mut files);
        for path in files {
            self.remove(&path)
        }
        self.remove(&p.data);
        if !p.data.exists() {
            return;
        }
        let mut remaining = vec![];
        walk(&p.data, &mut remaining);
        for path in remaining {
            if path.starts_with(archive) && self.kept.iter().any(|(k, _)| k.starts_with(archive)) {
                continue;
            }
            let reason = match (owned.contains(&path), directory(&path)) {
                (true, true) => {
                    "La Roca created the directory; it contains preserved paths named in this report"
                }
                (true, false) => {
                    self.errors.push(format!(
                        "delete {}: the product-owned artifact remains",
                        path.display()
                    ));
                    "La Roca created it and could not delete it: run the uninstall again"
                }
                _ => "La Roca did not create it: delete it yourself if you want to",
            };
            self.kept.push((path, reason.into()));
        }
        self.kept.push((
            p.data.clone(),
            "contains preserved paths named in this report".into(),
        ));
    }
    fn integrations(&mut self, p: &Paths, purge: bool) {
        let registry = p.home.join(".roca/artifacts.json");
        let entries = skills::load(&registry);
        if let Err(e) = &entries {
            self.errors
                .push(format!("read managed artifact registry: {e}"))
        }
        let mut entries = entries.unwrap_or_default();
        for (runtime, file, hook) in [
            ("claude", ".claude.json", false),
            ("codex", ".codex/config.toml", false),
            ("cursor", ".cursor/mcp.json", false),
            ("hermes", ".hermes/config.yaml", false),
            ("opencode", ".config/opencode/opencode.json", false),
            ("pi", ".pi/agent/mcp.json", false),
            ("zcode", ".zcode/cli/config.json", false),
            (
                "claude-desktop",
                "Library/Application Support/Claude/claude_desktop_config.json",
                false,
            ),
            ("claude", ".claude/settings.json", true),
            ("codex", ".codex/hooks.json", true),
            ("cursor", ".cursor/hooks.json", true),
        ] {
            let path = if runtime == "codex" {
                let mut root = skills::directory(p, runtime).expect("Codex skill root");
                root.pop();
                root.join(name(Path::new(file)))
            } else {
                p.home.join(file)
            };
            let metadata = path.symlink_metadata();
            if hook
                && metadata
                    .as_ref()
                    .is_ok_and(|m| m.is_file() || m.is_symlink())
            {
                match crate::session::hooks::withdraw(p, runtime, path.parent().unwrap()) {
                    Ok(row) if row["changed"] == true => self.withdrawn.push(row),
                    Ok(_) => (),
                    Err(e) => self.errors.push(format!(
                        "withdraw the {runtime} session hook from {}: {e}",
                        path.display()
                    )),
                }
            }
            if !hook
                && runtime != "cursor"
                && let Ok(info) = &metadata
            {
                match if runtime == "codex" {
                    withdraw_codex(&path, info)
                } else {
                    crate::mcp::config::withdraw(runtime, &path)
                } {
                    Ok(Some(backup)) => {
                        self.withdrawn.push(
                            json!({"runtime":runtime,"path":path,"changed":true,"backup":backup}),
                        );
                        if !purge {
                            let _ = fs::remove_file(backup);
                            for old in recovery(&path) {
                                self.kept.push((old,"La Roca's recovery backup of your configuration: delete it yourself if you no longer need it".into()));
                            }
                        }
                    }
                    Ok(None) => (),
                    Err(e) => self
                        .errors
                        .push(format!("withdraw roca from {runtime}: {e}")),
                }
            }
            if let Err(e) = metadata
                && e.kind() != io::ErrorKind::NotFound
            {
                let who = if hook {
                    format!("the {runtime} session hook from {}", path.display())
                } else {
                    format!("roca from {runtime}")
                };
                self.errors.push(format!(
                    "withdraw {who}: inspect {0}: lstat {0}: {1}",
                    path.display(),
                    system_error(&e)
                ));
            }
            if purge {
                if let Err(e) = fs::read_dir(path.parent().unwrap())
                    && e.kind() != io::ErrorKind::NotFound
                {
                    self.errors.push(format!(
                        "read recovery backups beside {}: open {}: {}",
                        path.display(),
                        path.parent().unwrap().display(),
                        system_error(&e)
                    ));
                }
                for backup in recovery(&path) {
                    self.remove(&backup)
                }
            }
        }
        for &(runtime, _, _) in skills::RUNTIMES {
            let Some(root) = skills::directory(p, runtime) else {
                continue;
            };
            for &(skill, body) in skills::SKILLS {
                let path = root.join(skill).join("SKILL.md");
                if path.is_symlink() || root.is_symlink() || root.join(skill).is_symlink() {
                    continue;
                }
                // Snapshot recovery copies before withdrawal. A new copy
                // contains operator-owned bytes and must never join this purge.
                let backups = recovery(&path);
                match fs::read_to_string(&path) {
                    Ok(raw) => {
                        let fallback = if body.is_empty() {
                            String::new()
                        } else {
                            skills::digest(body)
                        };
                        let sum = entries
                            .iter()
                            .find(|r| {
                                r["runtime"] == runtime
                                    && r["path"] == path.to_string_lossy().as_ref()
                            })
                            .and_then(|r| r["system_sha256"].as_str())
                            .unwrap_or(&fallback);
                        let recover = match skills::split_zones(&raw) {
                            Ok((system, user)) if skills::digest(&system) == sum => {
                                !user.is_empty()
                            }
                            Err(_) if skills::digest(&raw) == sum => false,
                            Err(_) if skill == "roca" && raw.starts_with("---\nname: roca\n") => {
                                true
                            }
                            _ => continue,
                        };
                        if recover {
                            match skills::backup(&path, &raw) {
                                Ok(file) => self.kept.push((
                                    file.into(),
                                    "Recovery copy of the previous skill".into(),
                                )),
                                Err(error) => {
                                    self.errors.push(error);
                                    continue;
                                }
                            }
                        }
                        self.remove(&path);
                        if !purge {
                            self.remove(&root.join(skill));
                            self.remove(&root);
                        }
                    }
                    Err(e) if e.kind() != io::ErrorKind::NotFound => {
                        self.errors.push(format!(
                            "withdraw skill from {runtime}: read {0}: open {0}: {1}",
                            path.display(),
                            system_error(&e)
                        ));
                        continue;
                    }
                    Err(_) => (),
                }
                if purge {
                    for backup in backups {
                        self.remove(&backup)
                    }
                    if directory(&root.join(skill)) {
                        self.remove(&root.join(skill));
                        if directory(&root) {
                            self.remove(&root)
                        }
                    }
                } else {
                    self.kept.extend(
                        backups
                            .into_iter()
                            .map(|file| (file, "Recovery copy of the previous skill".to_owned())),
                    );
                }
            }
        }
        if registry.is_file() && !registry.is_symlink() && self.errors.is_empty() {
            entries.retain(|r| {
                !matches!(r["kind"].as_str(), Some("skill" | "skill-catalog" | "hook"))
            });
            if let Err(e) = skills::save(&registry, &mut entries) {
                self.errors
                    .push(format!("update managed artifact registry: {e}"))
            }
        }
    }
    fn render(&self, p: &Paths, purge: bool, json: bool) {
        let ok = self.errors.is_empty() && purge;
        if json {
            let vault = database(&p.db);
            let deleted = self
                .deleted
                .iter()
                .filter(|f| !vault.contains(f))
                .collect::<Vec<_>>();
            let kept = self
                .kept
                .iter()
                .filter(|(f, _)| !vault.contains(f))
                .map(|(path, reason)| json!({"path":path,"reason":reason}))
                .collect::<Vec<_>>();
            let errors = scrub(&self.errors, &p.db);
            let runtimes = (!self.withdrawn.is_empty()).then_some(&self.withdrawn);
            print_json(
                &json!({"deleted":deleted,"errors":errors,"kept":kept,"kept_count":kept.len(),"purged":ok,"runtimes":runtimes,"stopped":true}),
            );
            return;
        }
        let _ = self.readable(purge, &mut std::io::stdout().lock());
    }
    fn readable(&self, purge: bool, out: &mut impl io::Write) -> io::Result<()> {
        let ok = self.errors.is_empty() && purge;
        for outcome in &self.withdrawn {
            writeln!(
                out,
                "withdrawn from {}: {}",
                outcome["runtime"].as_str().unwrap_or_default(),
                outcome["path"].as_str().unwrap_or_default()
            )?
        }
        for f in &self.deleted {
            writeln!(out, "deleted: {}", f.display())?
        }
        if purge {
            writeln!(out, "kept paths: {}", self.kept.len())?
        }
        for (f, why) in &self.kept {
            writeln!(out, "kept: {} ({why})", f.display())?
        }
        for err in &self.errors {
            writeln!(out, "error: {err}")?
        }
        writeln!(
            out,
            "purged: {}",
            if ok {
                "yes"
            } else if purge {
                "no (what is left is named above: run the uninstall again)"
            } else {
                "no (your data is still where it was)"
            }
        )
    }
}
fn answer(input: &mut impl BufRead, fallback: &str) -> String {
    let mut line = String::new();
    if input.read_line(&mut line).unwrap_or(0) == 0 {
        eprintln!("no answer: {fallback}")
    }
    line.trim().to_lowercase()
}
pub fn run(cli: &mut Invocation, p: &Paths) -> Result<(), String> {
    if cli.has("keep-data") && cli.has("purge") {
        return Err("--keep-data and --purge ask for opposite things".into());
    }
    let mut input = io::stdin().lock();
    let purge = cli.has("purge")
        || (!cli.has("keep-data") && {
            eprint!(
                "Keep the Roca database and data at {}? [Y/n]: ",
                p.data.display()
            );
            answer(&mut input, "your data stays where it is") == "n"
        });
    let mut report = Report::default();
    if p.home.as_os_str().is_empty() || p.home.join(".roca").is_symlink() || p.data.is_symlink() {
        return Err("refusing to remove data through a symlink or without a home".into());
    }
    report.integrations(p, purge);
    let offset = report.deleted.len();
    let mut apply = || {
        if let Ok(exe) = env::current_exe() {
            if matches!(name(&exe), "roca" | "roca.exe") {
                report.remove(&exe)
            } else {
                report.kept.push((
                    exe.clone(),
                    format!("this is not a roca binary: it is called {:?}", name(&exe)),
                ))
            }
        }
    };
    if purge {
        capture(&json!({"purge_requested":true}));
        cli.prelogged = true;
        let logs = p.data.join("logs");
        let mut error = None;
        let mut lock = None;
        if let Err(e) = audit::record(p, cli, Utc::now(), None) {
            error = Some(format!("record this run before the purge: {e}"))
        }
        if !logs.is_symlink() {
            let file = fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(false)
                .mode(0o600)
                .custom_flags(roca::NOFOLLOW)
                .open(logs.join(".roca.lock"))
                .map_err(|e| e.to_string())?;
            file.lock().map_err(|e| e.to_string())?;
            lock = Some(file);
        }
        apply();
        if let Some(e) = error {
            report.errors.push(e)
        }
        let mut owned = inventory(p);
        let archive = p.home.join(".roca/plugin-custody");
        let mut sizes = vec![];
        for folder in children(&archive) {
            let mut files = vec![folder.clone()];
            walk(&folder, &mut files);
            let size: u64 = files
                .iter()
                .filter_map(|f| f.symlink_metadata().ok())
                .filter(fs::Metadata::is_file)
                .map(|m| m.len())
                .sum();
            sizes.push((folder, size, files));
        }
        if !sizes.is_empty() {
            let consent = !cli.has("json") && {
                eprintln!("Archived plugin data a protected removal kept for you:");
                for (path, size, _) in &sizes {
                    eprintln!("  {} ({size} bytes)", path.display())
                }
                eprint!("Delete this archived plugin data too? [y/N]: ");
                matches!(
                    answer(&mut input, "your archived plugin data stays where it is").as_str(),
                    "y" | "yes"
                )
            };
            if consent {
                owned.insert(archive.clone());
            }
            for (path, size, files) in sizes {
                if consent {
                    owned.extend(files)
                } else {
                    report.kept.push((path,format!("archived plugin data ({size} bytes) you did not consent to delete: it stays here")))
                }
            }
        }
        report.purge(p, &owned, &archive);
        drop(lock);
        if !logs.is_symlink() {
            let last = logs.join(".roca.lock");
            if last.exists() {
                report.remove(&last);
                report.remove(&logs);
                report.remove(&p.data);
            }
            report.reconcile(&last);
        }
    } else {
        apply()
    }
    order(&mut report.deleted[offset..]);
    report.render(p, purge, cli.has("json"));
    if report.errors.is_empty() {
        Ok(())
    } else {
        cli.explained = true;
        cli.exit_code = Some(1);
        Err("command exited with code 1".into())
    }
}

#[test]
fn purge_reports_redact_paths() {
    let db = "fixture/operator/.roca/roca.db";
    let report = scrub(
        &[
            format!("delete {db}-wal: permission denied"),
            format!("delete {db}: permission denied"),
        ],
        Path::new(db),
    );
    assert!(!format!("{report:?}").contains("operator"));
}
#[cfg(test)]
#[path = "../tests/cli/uninstall_direct.rs"]
mod contracts;

#[cfg(all(test, unix))]
#[path = "../tests/port/purge.rs"]
mod lifecycle_contract;
