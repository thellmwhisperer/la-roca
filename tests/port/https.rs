//! The loopback HTTPS server of tests/release_server.py, trusted through the
//! certificate authority it writes in `dir`.
use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};
pub struct Server {
    child: Child,
    pub base: String,
    pub ca: PathBuf,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
pub fn command(dir: &Path, program: &Path) -> Command {
    std::fs::create_dir_all(dir.join("tmp")).unwrap();
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("HOME", dir)
        .env("TMPDIR", dir.join("tmp"))
        .current_dir(dir);
    command
}
pub fn serve(dir: &Path, tag: &str, asset: Option<&Path>) -> Server {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/release_server.py");
    let mut child = command(dir, Path::new("/usr/bin/python3"))
        .args(["-I", "-B"])
        .arg(script)
        .arg(tag)
        .args(asset)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut base = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut base)
        .unwrap();
    assert!(base.starts_with("https://127.0.0.1:"), "{base}");
    Server {
        child,
        base: base.trim().to_owned(),
        ca: dir.join("tls-ca.pem"),
    }
}
