//! Only a newly created lock needs the state owner's identity. Apply
//! ownership on the open descriptor and never follow a replaced name.
use crate::platform::fs::OpenOptionsExt;
use std::{
    fs::{self, File},
    io,
    path::Path,
};

fn open_with(path: &Path, align: impl FnOnce(&File, &Path) -> io::Result<()>) -> io::Result<File> {
    let mut options = File::options();
    options
        .read(true)
        .write(true)
        .custom_flags(crate::NOFOLLOW)
        .mode(0o600);
    match options.create_new(true).open(path) {
        Ok(file) => {
            if let Err(e) = align(&file, path) {
                if crate::still_same(&file, path).unwrap_or(false) {
                    let _ = fs::remove_file(path);
                }
                return Err(e);
            }
            Ok(file)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => options.create_new(false).open(path),
        Err(e) => Err(e),
    }
}
pub fn open(path: &Path) -> io::Result<File> {
    open_with(path, |_file, _path| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, fchown};
            let parent = _path
                .parent()
                .ok_or(io::ErrorKind::InvalidInput)?
                .metadata()?;
            let meta = _file.metadata()?;
            if meta.uid() != parent.uid() || meta.gid() != parent.gid() {
                fchown(_file, Some(parent.uid()), Some(parent.gid()))?;
            }
        }
        Ok(())
    })
}

#[cfg(all(test, unix))]
#[path = "../tests/port/lock.rs"]
mod contract;
