//! Create by linking a complete file, replace by exchanging two names.
//! Keep the displaced file until its identity, permissions and bytes match
//! the operator's snapshot. If rollback is unsafe, leave both files visible.
use std::{
    ffi::CString,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
};
fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    let from = CString::new(a.as_os_str().as_bytes())?;
    let to = CString::new(b.as_os_str().as_bytes())?;
    // SAFETY: the path strings remain NUL terminated and live across this call.
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) };
    // SAFETY: both path pointers refer to valid C strings and the syscall
    // operates on the directory entries without following their symlinks.
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
fn matches(path: &Path, snapshot: &Metadata, old: &[u8]) -> bool {
    let Ok(mut f) = OpenOptions::new()
        .read(true)
        .custom_flags(roca::NOFOLLOW | roca::NONBLOCK)
        .open(path)
    else {
        return false;
    };
    let mut data = Vec::new();
    f.metadata().is_ok_and(|m| {
        m.is_file()
            && m.dev() == snapshot.dev()
            && m.ino() == snapshot.ino()
            && m.mode() == snapshot.mode()
            && m.uid() == snapshot.uid()
            && m.gid() == snapshot.gid()
    }) && f.read_to_end(&mut data).is_ok()
        && data == old
}

type Commit = fn(&Path, &Path) -> io::Result<()>;
pub(super) fn replace(path: &Path, old: Option<&[u8]>, new: &[u8]) -> Result<(), String> {
    let commit: Commit = if old.is_none() {
        |a, b| fs::hard_link(a, b)
    } else {
        exchange
    };
    publish(path, old, new, commit).map(drop)
}
fn publish(
    path: &Path,
    old: Option<&[u8]>,
    new: &[u8],
    commit: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Result<File, String> {
    let changed = || {
        format!(
            "{} changed while it was being edited: close the runtime that owns it and try again",
            path.display()
        )
    };
    let previous = if let Some(bytes) = old {
        let original = path.symlink_metadata().map_err(|_| changed())?;
        if !matches(path, &original, bytes) {
            return Err(changed());
        }
        Some((original, bytes))
    } else {
        None
    };
    let stage = path.with_file_name(format!("roca-edit-{}", crate::audit::id()));
    let mut candidate = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&stage)
        .map_err(|e| e.to_string())?;
    let mut remove = true;
    let result = (|| {
        candidate.write_all(new).map_err(|e| e.to_string())?;
        if let Some((original, _)) = &previous {
            candidate
                .set_permissions(fs::Permissions::from_mode(original.mode() & 0o777))
                .map_err(|e| e.to_string())?;
        }
        candidate.sync_all().map_err(|e| e.to_string())?;
        commit(&stage, path).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                format!("{}; existing file was preserved", changed())
            } else {
                format!("publish {}: {e}", path.display())
            }
        })?;
        if let Some((original, bytes)) = previous
            && !matches(&stage, &original, bytes)
        {
            if !roca::still_same(&candidate, path).unwrap_or(false)
                || exchange(&stage, path).is_err()
            {
                remove = false;
                return Err(format!(
                    "{}; recover the earlier edit from {}",
                    changed(),
                    stage.display()
                ));
            }
            return Err(changed());
        }
        Ok(candidate)
    })();
    if remove {
        let _ = fs::remove_file(stage);
    }
    result
}

#[cfg(test)]
#[path = "../../../tests/port/publication.rs"]
mod contract;
