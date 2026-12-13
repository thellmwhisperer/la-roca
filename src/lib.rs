//! Public primitives shared with consumers of the ingest format.
pub mod incrementality;
#[cfg(unix)]
pub use std::os::unix as platform;
#[cfg(windows)]
#[path = "windows.rs"]
pub mod platform;

#[cfg(unix)]
pub const NOFOLLOW: i32 = libc::O_NOFOLLOW | libc::O_NONBLOCK;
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
