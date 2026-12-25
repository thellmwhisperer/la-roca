use std::path::{Path, PathBuf};
/// Closed WAL databases need no auxiliary files. For an active WAL retain
/// visibility of committed frames while mapping the shared index read-only.
/// SQLite keeps both files next to the real database, not next to a link. An
/// empty WAL without its index holds no frame: that database is closed too.
pub(crate) fn ro_uri(path: &Path) -> String {
    let quoted = path
        .to_string_lossy()
        .replace('%', "%25")
        .replace('?', "%3F")
        .replace('#', "%23");
    let real = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let beside = |suffix: &str| PathBuf::from(format!("{}{suffix}", real.display()));
    let live = beside("-wal")
        .metadata()
        .is_ok_and(|wal| wal.len() > 0 || beside("-shm").exists());
    format!(
        "file:{quoted}?mode=ro{}",
        if live {
            "&readonly_shm=1"
        } else {
            "&immutable=1"
        }
    )
}
