//! Data and executable packages. Verify the payload before asking for consent and again
//! as it is staged. No source needs to be executed to describe the package.
use crate::{
    Invocation,
    db::{self, Paths},
    distribution, escape, print_json,
};
use roca::platform::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

mod companion;
mod manifest;
pub(crate) mod playground;
pub(crate) mod recovery;
mod source;
#[cfg(test)]
#[path = "../tests/native/package_source.rs"]
mod source_probe;
pub(crate) use companion::{companions, owned_executable};
pub(crate) use manifest::{legacy_semantics, validate as validate_manifest};

const RECEIPT: &str = ".roca-plugin.json";
const SUMS: &str = "checksums.txt";
const META: &str = "plugin.json";
const REGULAR: &str = "source is not a regular file";
type Result<T> = std::result::Result<T, String>;
type Sums = BTreeMap<String, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}
fn safe_file(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\\', '\0'])
}
fn open(path: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(roca::NOFOLLOW | roca::NONBLOCK)
        .open(path)
        .map_err(|e| {
            if path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                format!("open {}: {}", path.display(), e)
            } else {
                REGULAR.to_owned()
            }
        })?;
    if !f.metadata().map_err(err)?.is_file() {
        return Err(REGULAR.into());
    }
    Ok(f)
}
fn read(path: &Path) -> Result<Vec<u8>> {
    let mut raw = Vec::new();
    open(path)?.read_to_end(&mut raw).map_err(err)?;
    Ok(raw)
}
fn missing(path: &Path) -> String {
    format!("open {}: no such file or directory", path.display())
}
pub(crate) fn read_meta(dir: &Path, name: &str) -> Result<Value> {
    let file = dir.join(name);
    let raw = read(&file).map_err(|e| {
        let reason = if name == META && !file.exists() {
            missing(&file)
        } else {
            e
        };
        format!("read {name}: {reason}")
    })?;
    parse_meta(name, &raw)
}
fn parse_meta(name: &str, raw: &[u8]) -> Result<Value> {
    serde_json::from_slice(raw).map_err(|e| {
        format!(
            "parse {name}: {}",
            crate::memory::json_error(&String::from_utf8_lossy(raw), e)
        )
    })
}
fn sums(dir: &Path) -> Result<(Vec<u8>, Sums, String)> {
    let values = read_sums(dir)?;
    for (name, sum) in &values.1 {
        verify(dir, name, sum, io::sink())?;
    }
    Ok(values)
}
pub(crate) fn read_sums(dir: &Path) -> Result<(Vec<u8>, Sums, String)> {
    let path = dir.join(SUMS);
    if !path.exists() {
        return Err(format!("read {SUMS}: {}", missing(&path)));
    }
    let mut raw = Vec::new();
    open(&path)?
        .take((1 << 20) + 1)
        .read_to_end(&mut raw)
        .map_err(err)?;
    if raw.len() > 1 << 20 {
        return Err("read checksums.txt: too large".into());
    }
    let mut files = Sums::new();
    for line in String::from_utf8_lossy(&raw)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
    {
        if line.len() >= 65536 {
            return Err("read checksums.txt: bufio.Scanner: token too long".into());
        }
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() != 2 || fields[0].len() != 64 || !safe_file(fields[1]) {
            return Err(format!("{SUMS} has an invalid line {line:?}"));
        }
        let (hash, name) = (fields[0], fields[1]);
        if !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("{SUMS} has an invalid checksum for {name}"));
        }
        if files
            .insert(name.into(), hash.to_ascii_lowercase())
            .is_some()
        {
            return Err(format!("{SUMS} repeats {name}"));
        }
    }
    let mut hash = Sha256::new();
    for (name, sum) in &files {
        hash.update(format!("{name}\0{sum}\n"));
    }
    Ok((raw, files, format!("{:x}", hash.finalize())))
}
pub(crate) fn verify(dir: &Path, name: &str, sum: &str, mut output: impl Write) -> Result<()> {
    let mut file = open(&dir.join(name)).map_err(|e| {
        if e == REGULAR {
            format!("checksum source file {name} is not a regular file")
        } else {
            e
        }
    })?;
    let mut hash = Sha256::new();
    let mut block = [0u8; 65536];
    loop {
        let n = file.read(&mut block).map_err(err)?;
        if n == 0 {
            break;
        }
        hash.update(&block[..n]);
        output.write_all(&block[..n]).map_err(err)?;
    }
    let actual = format!("{:x}", hash.finalize());
    if actual != sum {
        return Err(format!(
            "checksum mismatch for {name}: source declares {sum}, file is {actual}"
        ));
    }
    Ok(())
}

fn executable<'a>(m: &'a Value, files: &'a Sums) -> &'a str {
    let name = text(m, "name");
    let expected = format!("roca-{}", name.strip_prefix("roca-").unwrap_or(name));
    files
        .get_key_value(&expected)
        .map_or("", |(f, _)| f.as_str())
}

struct Package {
    source: PathBuf,
    // Keep a downloaded package private until apply has verified the staged bytes.
    scratch: Option<source::Scratch>,
    receipt: Value,
    databases: Vec<String>,
    files: Sums,
    checksums: Vec<u8>,
}
impl Package {
    fn inspect(reference: &str, paths: &Paths) -> Result<Self> {
        let reference = reference.trim();
        if reference.is_empty() {
            return Err("plugin source is empty".into());
        }
        let source = Path::new(reference);
        if !source.exists() {
            return Err(format!(
                "plugin source {reference:?} is neither a directory, URL, nor owner/repo"
            ));
        }
        if !source.is_dir() || source.is_symlink() {
            return Err(format!("plugin source {reference} is not a directory"));
        }
        let source = source.canonicalize().map_err(err)?;
        let (checksums, files, checksum) = sums(&source)?;
        let meta = if let Some(hash) = files.get(META) {
            let mut raw = Vec::new();
            verify(&source, META, hash, &mut raw)?;
            parse_meta(META, &raw)?
        } else {
            read_meta(&source, META)?
        };
        let name = text(&meta, "name");
        let version = text(&meta, "version");
        let (databases, custody, legacy) = manifest::inspect(&source, &meta)?;
        let program = executable(&meta, &files);
        let mut required = databases.clone();
        required.push(META.into());
        if !program.is_empty() {
            required.push(program.into());
        }
        if legacy {
            required.push("semantic.yaml".into())
        }
        if source.join("rides.toml").exists() {
            required.push("rides.toml".to_owned());
        }
        required.sort();
        if !required.iter().eq(files.keys()) {
            let declared = files.keys().cloned().collect::<Vec<_>>().join(" ");
            return Err(format!(
                "{SUMS} declares [{declared}], want exactly [{}]",
                required.join(" ")
            ));
        }
        let mut receipt = json!({"schema":1,"name":name,"source":source,"version":version,"checksum":checksum,"kind":"data","risk":"data-only","custody":custody});
        if !program.is_empty() && databases.is_empty() {
            receipt["kind"] = json!("executable");
            if meta["state_directory"].is_string() {
                receipt["state_directory"] = meta["state_directory"].clone();
            }
        }
        if databases.len() == 1 {
            receipt["database"] = json!(databases[0])
        } else if !databases.is_empty() {
            receipt["databases"] = json!(databases)
        }
        if !program.is_empty() {
            receipt["risk"] = json!("executable");
            receipt["executable"] = json!(companion::destination(paths, program)?);
            receipt["executable_file"] = json!(program);
        }
        if files.contains_key("rides.toml") {
            receipt["risk"] = json!("executable");
        }
        receipt["files"] = json!(files);
        Ok(Self {
            source,
            scratch: None,
            receipt,
            databases,
            files,
            checksums,
        })
    }
    fn check_update(&self, target: &Path, old: &Value) -> Result<()> {
        let name = text(&self.receipt, "name");
        if text(old, "name") != name {
            return Err(format!(
                "plugin manifest names {}, not {name:?}",
                old["name"]
            ));
        }
        if (old["kind"] == "executable") != (self.receipt["kind"] == "executable") {
            return Err(format!(
                "plugin {name} changed its package kind from {} to {}; update refused",
                text(old, "kind"),
                text(&self.receipt, "kind")
            ));
        }
        let previous = manifest::databases(old);
        let mut old_set = previous.clone();
        let mut new_set = self.databases.clone();
        old_set.sort();
        new_set.sort();
        if old_set != new_set {
            return Err(format!(
                "plugin {name} changed its database files from [{}] to [{}]; update refused to protect data",
                previous.join(" "),
                self.databases.join(" ")
            ));
        }
        let state = text(old, "state_directory");
        if state != text(&self.receipt, "state_directory") {
            return Err(format!(
                "plugin {name} changed its state directory from {state} to ; update refused to protect data"
            ));
        }
        let root = target.parent().unwrap();
        for (kind, path) in [
            ("directory", root.join(format!(".{name}.previous"))),
            ("tombstone", root.join(format!(".{name}.recovery"))),
            ("journal", root.join(format!(".{name}.recovery.journal"))),
            ("proof", target.join(".roca-update-recovery")),
        ] {
            match path.symlink_metadata() {
                Ok(_) => {
                    return Err(format!(
                        "update recovery {kind} already exists at {}",
                        path.display()
                    ));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(format!("inspect update recovery {kind}: {e}")),
            }
        }
        Ok(())
    }

    fn stage(&self, dir: &Path, previous: Option<&Path>) -> Result<()> {
        for (name, hash) in &self.files {
            let out = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(if self.receipt["executable_file"] == *name {
                    0o700
                } else {
                    0o600
                })
                .open(dir.join(name))
                .map_err(err)?;
            verify(&self.source, name, hash, out)?;
        }
        // Revalidate the exact staged declaration before retaining mutable data.
        let meta = read_meta(dir, META)?;
        let (databases, custody, _) = manifest::inspect(dir, &meta)?;
        if databases != self.databases
            || self.receipt["custody"] != custody
            || self.receipt["name"] != meta["name"]
            || self.receipt["version"] != meta["version"]
            || text(&self.receipt, "executable_file") != executable(&meta, &self.files)
        {
            return Err("plugin metadata changed during install".into());
        }
        db::save(&dir.join(SUMS), &self.checksums)?;
        if let Some(old) = previous {
            for db in &self.databases {
                fs::remove_file(dir.join(db)).map_err(err)?;
                preserve(old, dir, db, false)
                    .map_err(|e| format!("preserve plugin database {db}: {e}"))?;
                let sidecar = manifest::sidecar(db);
                for suffix in ["", "-wal", "-shm", "-journal", ".index.lock"] {
                    preserve(old, dir, &format!("{sidecar}{suffix}"), true)?;
                }
                for suffix in ["-wal", "-shm", "-journal"] {
                    preserve(old, dir, &format!("{db}{suffix}"), true)?;
                }
            }
        }
        db::save(&dir.join(RECEIPT), escape(format!("{:#}\n", self.receipt)))
    }

    fn apply(&self, paths: &Paths, target: &Path, old: Option<&Value>) -> Result<()> {
        let root = &paths.plugins;
        let name = text(&self.receipt, "name");
        db::mkdir(root)?;
        let lock = File::open(root).map_err(err)?;
        lock.lock().map_err(err)?;
        if let Some(manifest) = old {
            if target.is_symlink() || &read_meta(target, RECEIPT)? != manifest {
                return Err(format!(
                    "plugin {name} changed during update; update refused"
                ));
            }
            self.check_update(target, manifest)?;
        } else if target.symlink_metadata().is_ok() {
            return Err(format!(
                "plugin {name} is already installed; run `roca plugin update {name} {}`",
                text(&self.receipt, "source")
            ));
        }
        let executable = self.receipt["executable"].as_str().map(Path::new);
        let previous = if let Some(manifest) = old {
            companion::owned_executable(paths, manifest)?
        } else {
            None
        };
        if let Some(path) = executable
            && previous.as_deref() != Some(path)
            && path.symlink_metadata().is_ok()
        {
            return Err(format!(
                "refusing to overwrite existing executable {}",
                path.display()
            ));
        }
        let dir = root.join(format!(".install-{}", crate::audit::id()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(err)?;
        let result = self.stage(&dir, old.map(|_| target)).and_then(|_| {
            let state = text(&self.receipt, "state_directory");
            if old.is_none() {
                if !state.is_empty() {
                    db::mkdir(&dir.join(state))?;
                }
                fs::rename(&dir, target).map_err(|e| format!("install plugin directory: {e}"))?;
                if let Some(path) = executable {
                    let name = text(&self.receipt, "executable_file");
                    if let Err(e) = companion::install(path, target, name, &self.files[name]) {
                        let _ = fs::remove_dir_all(target);
                        return Err(e);
                    }
                }
                return Ok(());
            }
            let backup = root.join(format!(".{name}.previous"));
            fs::rename(target, &backup).map_err(|e| format!("preserve previous plugin: {e}"))?;
            let transfer = !state.is_empty() && backup.join(state).exists();
            if transfer {
                let from = backup.join(state);
                if !from.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                    fs::rename(&backup, target).map_err(err)?;
                    return Err("unsafe plugin state directory".into());
                }
                if let Err(e) = fs::rename(from, dir.join(state)) {
                    fs::rename(&backup, target).map_err(err)?;
                    return Err(err(e));
                }
            } else if !state.is_empty()
                && let Err(e) = db::mkdir(&dir.join(state))
            {
                fs::rename(&backup, target).map_err(err)?;
                return Err(e);
            }
            if let Err(e) = fs::rename(&dir, target) {
                if transfer {
                    fs::rename(dir.join(state), backup.join(state)).map_err(err)?;
                }
                fs::rename(&backup, target).map_err(|rollback| {
                    format!("activate plugin update: {e}; rollback: {rollback}")
                })?;
                return Err(format!("activate plugin update: {e}"));
            }
            let replace = || -> Result<()> {
                if let Some(path) = executable {
                    let file = text(&self.receipt, "executable_file");
                    let temporary =
                        path.with_added_extension(format!("install-{}", crate::audit::id()));
                    companion::install(&temporary, target, file, &self.files[file])?;
                    if let Err(e) = fs::rename(&temporary, path) {
                        let _ = fs::remove_file(&temporary);
                        return Err(format!("install plugin executable: {e}"));
                    }
                } else if let Some(path) = previous {
                    fs::remove_file(path).map_err(err)?;
                }
                Ok(())
            };
            if let Err(e) = replace() {
                fs::rename(target, &dir)
                    .map_err(|r| format!("{e}; preserve staged update: {r}"))?;
                if transfer {
                    fs::rename(dir.join(state), backup.join(state)).map_err(err)?;
                }
                fs::rename(&backup, target).map_err(|r| format!("{e}; rollback: {r}"))?;
                return Err(e);
            }
            fs::remove_dir_all(backup)
                .map_err(|e| format!("remove previous plugin after update: {e}"))
        });
        let state = text(&self.receipt, "state_directory");
        if result.is_err() && (state.is_empty() || !dir.join(state).exists()) {
            let _ = fs::remove_dir_all(dir);
        }
        result
    }
}

// Keep the same inode through the directory swap, including SQLite journals
// and the vector sidecar. This also preserves writes made by open connections.
fn preserve(old: &Path, stage: &Path, name: &str, optional: bool) -> Result<()> {
    let from = old.join(name);
    if optional
        && from
            .symlink_metadata()
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    {
        return Ok(());
    }
    let file = open(&from)?;
    let to = stage.join(name);
    fs::hard_link(&from, &to).map_err(err)?;
    if !roca::still_same(&file, &to).map_err(err)? {
        return Err(format!("source changed while preserving {name}"));
    }
    Ok(())
}

pub(crate) fn consent_text(action: &str, m: &Value, trusted: &str) -> String {
    let risk = if m["risk"] != "executable" {
        "DATA-ONLY: near-harmless; its worst case is lying content returned from its database."
    } else if text(m, "executable").is_empty() {
        "EXECUTABLE: FULL TRUST; its cron rides run commands with your user privileges."
    } else {
        "EXECUTABLE: FULL TRUST; it runs code with your user privileges."
    };
    let checksum = text(m, "checksum");
    let comparison = if trusted.is_empty() {
        String::new()
    } else if trusted == checksum {
        " (unchanged since the recorded install)".into()
    } else {
        format!(" (replaces the recorded sha256:{trusted})")
    };
    format!(
        "Plugin {action} consent\nsource: {}\nversion: {}\nchecksum: sha256:{checksum}{comparison}\nrisk: {risk}",
        text(m, "source"),
        text(m, "version")
    )
}
pub(crate) fn confirm(c: &Invocation, action: &str, m: &Value, trusted: &str) -> Result<bool> {
    if c.has("json") {
        if !c.has("yes") {
            return Err(format!(
                "plugin {action} needs consent; inspect it without --json or pass --yes"
            ));
        }
        return Ok(true);
    }
    eprintln!("{}", consent_text(action, m, trusted));
    if m["custody"] == true {
        eprintln!("custody: protected; uninstall archives this directory instead of deleting it")
    }
    if c.has("yes") {
        eprintln!("consent: accepted by --yes");
        return Ok(true);
    }
    eprint!("Proceed with plugin {action}? [y/N] ");
    let mut line = String::new();
    if io::stdin().read_line(&mut line).map_err(err)? == 0 {
        return Err("read plugin consent: EOF".into());
    }
    match line.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Ok(true),
        "" | "n" | "no" => {
            println!("plugin {action} canceled");
            Ok(false)
        }
        _ => Err(format!(
            "plugin consent {:?} is not valid; answer yes or no",
            line.trim()
        )),
    }
}

pub(crate) fn refresh(p: &Paths) {
    if let Err(e) = db::registry(p) {
        eprintln!("warning: the vector declaration registry was not refreshed: {e}")
    }
    if let Err(e) = crate::session::refresh_catalog(p) {
        eprintln!("warning: the semantic catalog skill was not refreshed: {e}")
    }
}

pub fn run(c: &Invocation, p: &Paths, ro: bool) -> Result<()> {
    let update = c.name == "plugin update";
    let count = c.args.len();
    if update && !(1..=2).contains(&count) {
        return Err(format!("accepts between 1 and 2 arg(s), received {count}"));
    }
    if !update && count != 1 {
        return Err(format!("accepts 1 arg(s), received {count}"));
    }
    db::config_toml(p)?;
    if !distribution::feature(p, "plugins") {
        return Err(format!(
            "the experimental plugin system is disabled; set features.plugins = true in {}",
            p.config.display()
        ));
    }
    if p.home.as_os_str().is_empty() {
        return Err(
            "I do not know where your HOME is; plugin installation requires ~/.roca/plugins".into(),
        );
    }
    if p.plugins.is_symlink() || p.plugins.parent().is_some_and(Path::is_symlink) {
        return Err("refusing symbolic link in plugin directory".into());
    }
    let first = &c.args[0];
    let old = if update {
        if !safe_name(first) || p.plugins.join(first).is_symlink() {
            return Err(format!("read {RECEIPT}: {REGULAR}"));
        }
        let old = read_meta(&p.plugins.join(first), RECEIPT)?;
        manifest::receipt(&old)?;
        Some(old)
    } else {
        None
    };
    let source = match old.as_ref() {
        None => first.as_str(),
        Some(doc) => c
            .args
            .get(1)
            .map(String::as_str)
            .unwrap_or_else(|| text(doc, "source")),
    };
    let package = source::inspect(source, p)?;
    let meta = &package.receipt;
    let name = text(meta, "name");
    if update && name != first {
        return Err(format!(
            "recorded source now names plugin {name:?}, not {first:?}; update refused"
        ));
    }
    let action = if update { "update" } else { "install" };
    let trusted = old
        .as_ref()
        .map(|m| text(m, "checksum"))
        .unwrap_or_default();
    if !confirm(c, action, meta, trusted)? {
        return Ok(());
    }
    if ro {
        return Err(format!(
            "plugin {action} refuses to write in read-only mode"
        ));
    }
    let target = p.plugins.join(name);
    package.apply(p, &target, old.as_ref())?;
    refresh(p);
    let result = if update { "updated" } else { "installed" };
    if c.has("json") {
        let mut output = json!({"action":result,"checksum":meta["checksum"],"directory":target,"name":name,"risk":meta["risk"],"version":meta["version"]});
        if !meta["executable"].is_null() {
            output["executable"] = meta["executable"].clone();
            output.as_object_mut().unwrap().sort_keys();
        }
        print_json(&output)
    } else {
        println!("plugin {name} {result} at {}", target.display());
    }
    Ok(())
}

#[cfg(all(test, unix))]
#[path = "../tests/port/packages.rs"]
mod contract;
