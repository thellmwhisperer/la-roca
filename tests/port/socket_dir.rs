//! A Unix socket path must fit in about 104 bytes. Test homes live under the
//! checkout, which can already be that deep (ATM and no-mistakes clones), so
//! each home binds its sockets in a short private directory of its own.
#![allow(dead_code)]
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

fn dir(home: &Path) -> PathBuf {
    let name = home.file_name().unwrap().to_string_lossy();
    PathBuf::from(format!("/tmp/roca-{name}"))
}

/// The socket `name` for `home`, in a 0700 directory created on first use.
pub fn path(home: &Path, name: &str) -> PathBuf {
    let dir = dir(home);
    if !dir.is_dir() {
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    }
    let path = dir.join(name);
    // A name such as "resident/r" gets its own 0700 directory too: the resident
    // writes its log beside that directory, so it must not share the parent.
    if let Some(sub) = Path::new(name)
        .parent()
        .filter(|s| !s.as_os_str().is_empty())
    {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir.join(sub))
            .unwrap();
    }
    path
}

pub fn remove(home: &Path) {
    let _ = fs::remove_dir_all(dir(home));
}
