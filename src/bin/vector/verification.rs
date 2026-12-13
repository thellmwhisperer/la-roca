//! Cache a successful verification on the open inode. A filesystem without
//! extended attributes simply requires a full hash on the next open.
use sha2::{Digest, Sha256};
use std::fs::{File, Metadata};
use std::io;
use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
use std::path::Path;

const ATTRIBUTE: &std::ffi::CStr = c"user.la-roca.model-verification";

fn identity(meta: &Metadata, checksum: &str) -> String {
    let mtime = meta.mtime() as i128 * 1_000_000_000 + meta.mtime_nsec() as i128;
    format!(
        "{checksum}:{}:{}:{}:{mtime}",
        meta.dev(),
        meta.ino(),
        meta.len()
    )
}

fn cached(file: &File, expected: &[u8]) -> bool {
    let mut buffer = [0_u8; 256];
    let fd = file.as_raw_fd();
    // SAFETY: buffer is writable for its entire length and fd is borrowed.
    let n = unsafe {
        libc::fgetxattr(
            fd,
            ATTRIBUTE.as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            #[cfg(target_os = "macos")]
            0,
            #[cfg(target_os = "macos")]
            0,
        )
    };
    n >= 0 && &buffer[..n as usize] == expected
}

fn record(file: &File, receipt: &[u8]) {
    // SAFETY: the kernel copies the bytes before the borrowed receipt drops.
    unsafe {
        libc::fsetxattr(
            file.as_raw_fd(),
            ATTRIBUTE.as_ptr(),
            receipt.as_ptr().cast(),
            receipt.len(),
            #[cfg(target_os = "macos")]
            0,
            0,
        );
    }
}

pub fn verify(
    path: &Path,
    want_sha: &str,
    want_bytes: u64,
    reuse: bool,
    write_receipt: bool,
) -> Result<(), String> {
    let mut file = File::open(path).map_err(|e| format!("read the embedding model: {e}"))?;
    // The dedicated descriptor remains open until verification ends, then
    // its close releases the exclusive lock on all paths including errors.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    let info = file.metadata().map_err(|e| e.to_string())?;
    if !info.is_file() || info.len() != want_bytes {
        return Err(format!(
            "the embedding model is {} bytes, want {want_bytes}",
            info.len()
        ));
    }
    let key = identity(&info, want_sha);
    if reuse && cached(&file, key.as_bytes()) {
        return Ok(());
    }
    let mut digest = Sha256::new();
    io::copy(&mut file, &mut digest).map_err(|e| format!("hash the embedding model: {e}"))?;
    if format!("{:x}", digest.finalize()) != want_sha {
        return Err("the embedding model did not match its pinned checksum".into());
    }
    if !file
        .metadata()
        .is_ok_and(|after| identity(&after, want_sha) == key)
    {
        return Err("the embedding model changed during verification".into());
    }
    if write_receipt {
        record(&file, key.as_bytes());
    }
    Ok(())
}

/// Install bytes supplied by the caller, never fetching them on a cache hit.
/// The exclusive lock is shared with other installers of the same file.
pub fn ensure(
    path: &Path,
    checksum: &str,
    size: u64,
    mut fetch: impl FnMut(&Path) -> Result<(), String>,
) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if verify(path, checksum, size, true, true).is_ok() {
        return Ok(());
    }
    let parent = path.parent().ok_or("missing parent directory")?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .map_err(|e| e.to_string())?;
    let lock = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path.with_added_extension("lock"))
        .map_err(|e| e.to_string())?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    if verify(path, checksum, size, true, true).is_ok() {
        return Ok(());
    }
    let partial = path.with_added_extension("partial");
    let mut outcome = Ok(());
    for _ in 0..2 {
        if let Err(err) = fetch(&partial) {
            let _ = std::fs::remove_file(&partial);
            return Err(err);
        }
        outcome = verify(&partial, checksum, size, false, true);
        if outcome.is_ok() {
            break;
        }
        let _ = std::fs::remove_file(&partial);
    }
    outcome?;
    std::fs::rename(&partial, path).map_err(|err| {
        let _ = std::fs::remove_file(&partial);
        format!("install the embedding model: {err}")
    })
}

#[test]
fn detect_replacement() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".scratch")
        .join(format!("verify-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("model");
    let digest = format!("{:x}", Sha256::digest(b"abc"));
    ensure(&path, &digest, 3, |part| {
        std::fs::write(part, b"abc").map_err(|e| e.to_string())
    })
    .unwrap();
    ensure(&path, &digest, 3, |_| panic!("unexpected fetch")).unwrap();
    let other = root.join("other");
    std::fs::write(&other, "bad").unwrap();
    std::fs::rename(other, &path).unwrap();
    assert!(verify(&path, &digest, 3, true, false).is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(test)]
#[path = "../../../tests/port/verification.rs"]
mod contract;
