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
    let path = dir(home).join(name);
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(path.parent().unwrap())
        .unwrap();
    path
}

pub fn remove(home: &Path) {
    let _ = fs::remove_dir_all(dir(home));
}
