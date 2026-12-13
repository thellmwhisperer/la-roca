//! A session companion is always run from its own verified package. The
//! separately installed CLI copy is never a fallback for a missing child.
use super::*;
use std::process::Command;

pub(super) fn destination(p: &Paths, program: &str) -> Result<PathBuf> {
    let local = p.home.join(".local");
    let bin = local.join("bin");
    if !safe_file(program) || local.is_symlink() || bin.is_symlink() {
        return Err("unsafe plugin executable destination".into());
    }
    Ok(bin.join(program))
}

pub(super) fn install(path: &Path, root: &Path, name: &str, hash: &str) -> Result<()> {
    db::mkdir(path.parent().unwrap())?;
    let file = OpenOptions::new()
        .create_new(true)
        .mode(0o600)
        .write(true)
        .open(path)
        .map_err(err)?;
    // Do not grant execute permissions until every byte has been checked.
    let result = verify(root, name, hash, &file).and_then(|_| {
        #[cfg(windows)]
        return Ok(());
        #[cfg(unix)]
        file.set_permissions(fs::Permissions::from_mode(0o700))
            .map_err(err)
    });
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

pub(crate) fn owned_executable(p: &Paths, installed: &Value) -> Result<Option<PathBuf>> {
    let path = text(installed, "executable");
    if path.is_empty() {
        return Ok(None);
    }
    let name = text(installed, "executable_file");
    let plugin = text(installed, "name");
    let expected = destination(p, name)?;
    if Path::new(path) != expected
        || name != format!("roca-{}", plugin.strip_prefix("roca-").unwrap_or(plugin))
    {
        return Err(format!(
            "plugin executable path {path} is outside the configured executable directory"
        ));
    }
    if expected
        .symlink_metadata()
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    {
        return Ok(None);
    }
    verify(
        expected.parent().unwrap(),
        name,
        text(&installed["files"], name),
        io::sink(),
    )
    .map_err(|_| {
        format!(
            "plugin executable {path} changed since install; refusing to overwrite or delete it"
        )
    })?;
    Ok(Some(expected))
}

pub(crate) struct Companion {
    pub plugin: String,
    directory: PathBuf,
    receipt: Value,
}

impl Companion {
    pub(crate) fn command(&self) -> Result<Command> {
        let receipt = &self.receipt;
        let program = text(receipt, "executable_file");
        let dir = &self.directory;
        if dir.is_symlink() || !safe_file(program) {
            return Err("executable is missing".into());
        }
        let path = dir.join(program);
        let info = path
            .symlink_metadata()
            .map_err(|_| "executable is missing")?;
        if !info.is_file() {
            return Err("executable is missing".into());
        }
        if info.permissions().mode() & 0o111 == 0 {
            return Err("executable is not executable".into());
        }
        let (_, files, digest) = sums(dir)?;
        if receipt["checksum"] != digest
            || json!(files) != receipt["files"]
            || files.len() != 2
            || !files.contains_key(program)
        {
            return Err("plugin verification failed".into());
        }
        let mut raw = Vec::new();
        verify(
            dir,
            META,
            files.get(META).ok_or("missing plugin metadata")?,
            &mut raw,
        )?;
        let meta = parse_meta(META, &raw)?;
        if meta["name"] != self.plugin
            || meta["version"] != receipt["version"]
            || meta["kind"] != "executable"
        {
            return Err("plugin identity changed".into());
        }
        let args = manifest::companion_args(&meta, program)?;
        let mut command = Command::new(path);
        command.args(args).current_dir(dir);
        Ok(command)
    }
}

pub(crate) fn companions(p: &Paths) -> Vec<Companion> {
    if p.plugins.is_symlink() || !distribution::feature(p, "plugins") {
        return vec![];
    }
    let mut specs = Vec::new();
    for entry in fs::read_dir(&p.plugins).into_iter().flatten().flatten() {
        let Ok(plugin) = entry.file_name().into_string() else {
            continue;
        };
        if !safe_name(&plugin) || !entry.file_type().is_ok_and(|k| k.is_dir()) {
            continue;
        }
        let directory = entry.path();
        let Ok(receipt) = read_meta(&directory, RECEIPT) else {
            continue;
        };
        if receipt["name"] != plugin
            || receipt["kind"] != "executable"
            || manifest::receipt(&receipt).is_err()
        {
            continue;
        }
        if !read_meta(&directory, META).is_ok_and(|v| v["companion"].is_object()) {
            continue;
        }
        specs.push(Companion {
            plugin,
            directory,
            receipt,
        });
    }
    specs.sort_by(|a, b| a.plugin.cmp(&b.plugin));
    specs
}
