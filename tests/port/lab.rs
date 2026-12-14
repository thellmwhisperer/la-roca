use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};
#[cfg(unix)]
#[path = "socket_dir.rs"]
mod socket_dir;
pub struct Lab(PathBuf);
impl Lab {
    pub fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(".scratch");
        fs::create_dir_all(&root).unwrap();
        let path = root.join(format!(
            "p{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    /// A socket path short enough for any checkout depth.
    #[cfg(unix)]
    #[allow(dead_code)]
    pub fn socket(&self, name: &str) -> PathBuf {
        socket_dir::path(&self.0, name)
    }
    pub fn put(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }
}
impl std::ops::Deref for Lab {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        #[cfg(unix)]
        socket_dir::remove(&self.0);
        fs::remove_dir_all(&self.0).unwrap();
    }
}
