use std::path::{Path, PathBuf};
/// Closed WAL databases need no auxiliary files. For an active WAL retain
/// visibility of committed frames while mapping the shared index read-only.
pub(crate) fn ro_uri(path: &Path) -> String {
    let quoted = path
        .to_string_lossy()
        .replace('%', "%25")
        .replace('?', "%3F")
        .replace('#', "%23");
    let live = PathBuf::from(format!("{}-wal", path.display())).exists();
    format!(
        "file:{quoted}?mode=ro{}",
        if live {
            "&readonly_shm=1"
        } else {
            "&immutable=1"
        }
    )
}
