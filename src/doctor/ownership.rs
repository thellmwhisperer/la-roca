//! Ownership checks are read-only. Resolve a symlink at the root, then
//! inspect links within it without following them to unrelated trees.
use super::{Paths, Value, json};
use std::{fs, io, path::Path};

#[derive(Clone)]
pub struct Identity {
    pub uid: u32,
    pub name: String,
}
impl Identity {
    fn label(&self) -> String {
        if self.name.is_empty() {
            self.uid.to_string()
        } else {
            self.name.clone()
        }
    }
}

#[cfg(unix)]
fn identity(uid: u32) -> Identity {
    use std::ffi::CStr;
    let mut bytes = [0_u8; 16 * 1024];
    let mut record = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut found = std::ptr::null_mut();
    // SAFETY: getpwuid_r writes to the provided record and byte buffer.
    // Copy the account name before either storage location goes out of scope.
    let name = unsafe {
        let rc = libc::getpwuid_r(
            uid,
            record.as_mut_ptr(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
            &mut found,
        );
        if rc == 0 && !found.is_null() && !(*found).pw_name.is_null() {
            CStr::from_ptr((*found).pw_name)
                .to_string_lossy()
                .into_owned()
        } else {
            uid.to_string()
        }
    };
    Identity { uid, name }
}

#[cfg(unix)]
fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions and takes no arguments.
    unsafe { libc::geteuid() }
}
#[cfg(unix)]
fn lookup(file: &Path) -> io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let uid = fs::symlink_metadata(file)?.uid();
    Ok(if uid == euid() {
        Identity {
            uid,
            name: String::new(),
        }
    } else {
        identity(uid)
    })
}

fn root_path(root: &Path) -> io::Result<std::path::PathBuf> {
    if root.symlink_metadata()?.is_symlink() {
        root.canonicalize()
    } else {
        Ok(root.into())
    }
}

pub fn refuse(
    root: &Path,
    euid: u32,
    lookup: impl Fn(&Path) -> io::Result<Identity>,
) -> Result<(), String> {
    if euid != 0 || root.as_os_str().is_empty() {
        return Ok(());
    }
    let target = match root_path(root) {
        Ok(path) => path,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.to_string()),
    };
    if !target.metadata().map_err(|e| e.to_string())?.is_dir() {
        return Ok(());
    }
    let owner = lookup(&target).map_err(|e| e.to_string())?;
    if owner.uid != 0 {
        let name = owner.label();
        return Err(format!(
            "running as root over {} owned by {name} would leave root-owned state files; re-run as {name}",
            root.display()
        ));
    }
    Ok(())
}

pub fn scan(
    root: &Path,
    current: &Identity,
    lookup: impl Fn(&Path) -> io::Result<Identity>,
) -> Vec<Value> {
    let Ok(root) = root_path(root) else {
        return Vec::new();
    };
    let mut pending = vec![root];
    let mut results = Vec::new();
    let operator = current.label();
    let operator = if !operator.starts_with('-')
        && operator
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    {
        operator
    } else {
        current.uid.to_string()
    };
    while let Some(path) = pending.pop() {
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        if let Ok(owner) = lookup(&path)
            && owner.uid != current.uid
        {
            let option = if meta.is_dir() { "-R" } else { "-h" };
            let escaped = path.to_string_lossy().replace('\'', "'\\''");
            let command = format!("sudo chown {option} {operator} '{escaped}'");
            results.push(json!({"path":path,"owner":owner.label(),"chown":command}));
        } else if meta.is_dir()
            && let Ok(dir) = fs::read_dir(path)
        {
            let mut entries = dir.flatten().map(|e| e.path()).collect::<Vec<_>>();
            entries.sort();
            pending.extend(entries.into_iter().rev());
        }
    }
    results
}
fn exempt(args: &[String]) -> bool {
    let mut seen = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--help" | "-h" | "--version" => return true,
            "--db-path" => {
                if iter.next().is_none() {
                    return false;
                }
            }
            "--json" | "--read-only" => {}
            a if a.starts_with("--db-path=") => {}
            a if a.starts_with('-') => return false,
            "version" | "help" if !seen => return true,
            _ => seen = true,
        }
    }
    !seen
}
fn guard_with(
    paths: &Paths,
    args: &[String],
    uid: u32,
    lookup: impl Fn(&Path) -> io::Result<Identity>,
) -> Result<(), String> {
    if exempt(args) {
        return Ok(());
    }
    if !paths.home.as_os_str().is_empty() {
        refuse(&paths.home.join(".roca"), uid, &lookup)?;
    }
    if paths.data != Path::new(".") {
        refuse(&paths.data, uid, &lookup)?;
    }
    Ok(())
}
pub(crate) fn guard(paths: &Paths, args: &[String]) -> Result<(), String> {
    guard_with(paths, args, euid(), lookup)
}
pub(crate) fn inspect(paths: &Paths) -> Vec<Value> {
    if paths.home.as_os_str().is_empty() {
        return vec![];
    }
    scan(&paths.home.join(".roca"), &identity(euid()), lookup)
}
#[cfg(test)]
#[path = "../../tests/cli/ownership.rs"]
mod tests;
