//! Public primitives shared with consumers of the ingest format.
pub mod incrementality;
#[cfg(unix)]
pub use std::os::unix as platform;
#[cfg(windows)]
#[path = "windows.rs"]
pub mod platform;

#[cfg(unix)]
pub const NOFOLLOW: i32 = libc::O_NOFOLLOW;
#[cfg(windows)]
pub const NOFOLLOW: i32 = 0x00200000; // FILE_FLAG_OPEN_REPARSE_POINT
pub fn socket_file(metadata: &std::fs::Metadata) -> bool {
    use platform::fs::FileTypeExt;
    #[cfg(unix)]
    return metadata.file_type().is_socket();
    #[cfg(windows)]
    return metadata.is_socket();
}

pub mod payload;

#[cfg(unix)]
pub const NONBLOCK: i32 = libc::O_NONBLOCK;
#[cfg(windows)]
pub const NONBLOCK: i32 = 0;
pub const VECTOR_PROGRAM: &str = if cfg!(windows) {
    "roca-vector.exe"
} else {
    "roca-vector"
};
pub fn home() -> std::path::PathBuf {
    let home = std::env::var_os("HOME");
    #[cfg(windows)]
    let home = home.or_else(|| std::env::var_os("USERPROFILE"));
    home.unwrap_or_default().into()
}

/// Compare the open file with the directory entry after locking or linking.
/// Timestamps and file sizes alone cannot establish file identity.
pub fn still_same(file: &std::fs::File, path: &std::path::Path) -> std::io::Result<bool> {
    let entry = std::fs::symlink_metadata(path)?;
    if !entry.is_file() {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let held = file.metadata()?;
        Ok(held.dev() == entry.dev() && held.ino() == entry.ino())
    }
    #[cfg(windows)]
    {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::*;
        fn id(f: &std::fs::File) -> std::io::Result<(u32, u32, u32)> {
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            // SAFETY: the borrowed file stays open and info is writable.
            if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok((
                info.dwVolumeSerialNumber,
                info.nFileIndexHigh,
                info.nFileIndexLow,
            ))
        }
        let current = std::fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        Ok(id(file)? == id(&current)?)
    }
}
pub mod index_lock;
pub mod log_stream;

#[path = "ingest/registry.rs"]
pub mod parser_registry;
pub mod service;
