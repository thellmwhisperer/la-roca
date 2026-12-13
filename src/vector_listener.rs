//! Lifetime and ownership of the local vector socket. Startup and per-connection
//! work are supplied by the caller, independent of the selected embedding engine.
#[cfg(unix)]
use roca::platform::fs::PermissionsExt;
use roca::platform::{
    fs::{DirBuilderExt, MetadataExt},
    net::{UnixListener, UnixStream},
};
use std::{
    env, fs,
    io::{self, BufReader},
    path::Path,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn duration(value: &str) -> Option<Duration> {
    for (suffix, scale) in [("ms", 0.001), ("s", 1.), ("m", 60.), ("h", 3600.)] {
        if let Some(n) = value.strip_suffix(suffix) {
            let d = Duration::try_from_secs_f64(n.parse::<f64>().ok()? * scale).ok()?;
            return (!d.is_zero()).then_some(d);
        }
    }
    None
}
struct Socket<'a>(&'a Path, u64);
impl Drop for Socket<'_> {
    fn drop(&mut self) {
        if fs::symlink_metadata(self.0).is_ok_and(|m| m.ino() == self.1) {
            let _ = fs::remove_file(self.0);
        }
    }
}
pub(super) fn listen<S: Sync>(
    path: &Path,
    idle: Option<String>,
    private: impl FnOnce(&Path) -> bool,
    prepare: impl FnOnce() -> Result<S>,
    serve: impl Fn(&S, BufReader<UnixStream>, UnixStream) + Sync,
) -> Result<()> {
    let idle = idle
        .or_else(|| env::var("ROCA_VECTOR_RESIDENT_IDLE").ok())
        .and_then(|s| duration(&s))
        .unwrap_or(Duration::from_secs(300));
    if UnixStream::connect(path).is_ok() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(err)?;
    }
    if private(path) {
        fs::remove_file(path).map_err(err)?
    }
    let listener = UnixListener::bind(path).map_err(err)?;
    let _socket = Socket(path, fs::symlink_metadata(path).map_err(err)?.ino());
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(err)?;
    listener.set_nonblocking(true).map_err(err)?;
    let session = prepare()?;
    let activity = Mutex::new((0usize, Instant::now()));
    thread::scope(|scope| {
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    // Darwin can inherit O_NONBLOCK from the listener. A
                    // connection must wait for the next request between turns.
                    stream.set_nonblocking(false).map_err(err)?;
                    activity.lock().unwrap().0 += 1;
                    let (session, activity, serve) = (&session, &activity, &serve);
                    scope.spawn(move || {
                        if let Ok(reader) = stream.try_clone() {
                            serve(session, BufReader::new(reader), stream);
                        }
                        let mut a = activity.lock().unwrap();
                        a.0 -= 1;
                        a.1 = Instant::now();
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    let (active, last) = *activity.lock().unwrap();
                    if active == 0 && last.elapsed() >= idle {
                        break Ok(());
                    }
                    thread::sleep(Duration::from_millis(10))
                }
                Err(e) => break Err(err(e)),
            }
        }
    })
}
