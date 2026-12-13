//! The two links to a recovery proof distinguish an interrupted directory
//! swap from an unrelated directory which happens to have the same name.
use super::*;
const MARK: &str = ".roca-update-recovery";

fn exists(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(m) if m.is_symlink() => Err(format!("symbolic link at {}", path.display())),
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(err(e)),
    }
}
fn check(dir: &Path, name: &str) -> Result<Value> {
    let meta = read_meta(dir, RECEIPT)?;
    manifest::receipt(&meta)?;
    let (_, files, hash) = read_sums(dir)?;
    if meta["name"] != name || meta["checksum"] != hash || meta["files"] != json!(files) {
        return Err("mismatched recovery manifest".into());
    }
    let databases = manifest::databases(&meta);
    for (file, sum) in &files {
        if !databases.contains(file) {
            verify(dir, file, sum, io::sink())?;
        }
    }
    Ok(meta)
}

fn restore_files(from: &Path, to: &Path, meta: &Value) -> Result<()> {
    let state = text(meta, "state_directory");
    if !state.is_empty() {
        if !safe_name(state) {
            return Err("unsafe recovery state directory".into());
        }
        if exists(&from.join(state))? {
            if exists(&to.join(state))? {
                return Err("both packages have writable state".into());
            }
            fs::rename(from.join(state), to.join(state)).map_err(err)?;
        }
    }
    for base in manifest::databases(meta) {
        if !safe_file(&base) {
            return Err("unsafe recovery database".into());
        }
        for file in [manifest::sidecar(&base), base] {
            for suffix in ["", "-wal", "-shm", "-journal", ".index.lock"] {
                let file = format!("{file}{suffix}");
                let old = to.join(&file);
                let moved = from.join(&file);
                if !exists(&old)? && exists(&moved)? {
                    open(&moved)?;
                    fs::rename(moved, old).map_err(err)?;
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn recover(root: &Path, name: &str) -> Result<()> {
    if !safe_name(name) || root.is_symlink() {
        return Err("invalid plugin recovery path".into());
    }
    let target = root.join(name);
    let backup = root.join(format!(".{name}.previous"));
    let tomb = root.join(format!(".{name}.recovery"));
    let journal = tomb.with_added_extension("journal");
    if !exists(&backup)? && !exists(&tomb)? && !exists(&journal)? {
        return Ok(());
    }
    let lock = File::open(root).map_err(err)?;
    lock.lock().map_err(err)?;
    let pending = exists(&backup)?;
    if !pending && !exists(&tomb)? && !exists(&journal)? {
        return Ok(());
    }
    if exists(&tomb)? && !exists(&journal)? {
        return Err("recovery directory has no installer ownership journal".into());
    }
    let present = exists(&target)?;
    let meta = check(if pending { &backup } else { &target }, name)?;
    let proof = format!(
        "roca-plugin-update-recovery-v1\n{name}\n{}\n",
        text(&meta, "checksum")
    );
    if exists(&journal)? && read(&journal)? != proof.as_bytes() {
        return Err("unexpected recovery journal".into());
    }
    if pending && present {
        if exists(&tomb)? {
            return Err("ambiguous plugin update".into());
        }
        let active = check(&target, name)?;
        if manifest::databases(&active) != manifest::databases(&meta)
            || active["state_directory"] != meta["state_directory"]
        {
            return Err("different mutable files during recovery".into());
        }
        let mark = target.join(MARK);
        if !exists(&mark)? {
            OpenOptions::new()
                .create_new(true)
                .mode(0o600)
                .write(true)
                .open(&mark)
                .and_then(|mut f| f.write_all(proof.as_bytes()))
                .map_err(err)?;
        }
        if read(&mark)? != proof.as_bytes() {
            return Err("unexpected recovery proof".into());
        }
        if !exists(&journal)? {
            fs::hard_link(&mark, &journal).map_err(err)?;
        }
        if !roca::still_same(&open(&journal)?, &mark).map_err(err)? {
            return Err("unlinked recovery proof".into());
        }
        restore_files(&target, &backup, &meta)?;
        fs::rename(&target, &tomb).map_err(err)?;
    }
    if exists(&tomb)? {
        let mark = tomb.join(MARK);
        if fs::read_dir(&tomb).map_err(err)?.next().is_some()
            && !roca::still_same(&open(&journal)?, &mark).unwrap_or(false)
        {
            return Err("recovery directory has no linked ownership proof and is not empty".into());
        }
    }
    if pending {
        fs::rename(&backup, &target).map_err(err)?;
    }
    if exists(&tomb)? {
        // Remove the proof last, so that cleanup can resume after a crash.
        for entry in fs::read_dir(&tomb).map_err(err)? {
            let entry = entry.map_err(err)?;
            if entry.file_name() == MARK {
                continue;
            }
            if entry.file_type().map_err(err)?.is_dir() {
                fs::remove_dir_all(entry.path())
            } else {
                fs::remove_file(entry.path())
            }
            .map_err(err)?;
        }
        let mark = tomb.join(MARK);
        if exists(&mark)? {
            fs::remove_file(mark).map_err(err)?
        }
        fs::remove_dir(tomb).map_err(err)?;
    }
    if exists(&journal)? {
        fs::remove_file(journal).map_err(err)?
    }
    Ok(())
}
