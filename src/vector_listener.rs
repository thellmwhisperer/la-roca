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
    serve: impl Fn(&S, BufReader<UnixStream>, UnixStream) -> bool + Sync,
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
    // A terminal engine error must also wake idle clients blocked on reads.
    let activity = Mutex::new((
        std::collections::HashMap::<u64, UnixStream>::new(),
        Instant::now(),
        false,
    ));
    let mut id = 0u64;
    thread::scope(|scope| {
        loop {
            if activity.lock().unwrap().2 {
                break Err("resident is unusable".into());
            }
            match listener.accept() {
                Ok((stream, _)) => {
                    // Darwin can inherit O_NONBLOCK from the listener. A
                    // connection must wait for the next request between turns.
                    stream.set_nonblocking(false).map_err(err)?;
                    id += 1;
                    let mut a = activity.lock().unwrap();
                    if a.2 {
                        break Err("resident is unusable".into());
                    }
                    a.0.insert(id, stream.try_clone().map_err(err)?);
                    drop(a);
                    let (session, activity, serve) = (&session, &activity, &serve);
                    scope.spawn(move || {
                        let terminal = stream
                            .try_clone()
                            .is_ok_and(|reader| serve(session, BufReader::new(reader), stream));
                        let mut a = activity.lock().unwrap();
                        a.0.remove(&id);
                        if terminal {
                            a.2 = true;
                            for peer in a.0.values() {
                                let _ = peer.shutdown(std::net::Shutdown::Both);
                            }
                        }
                        a.1 = Instant::now();
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    let idle_now = {
                        let a = activity.lock().unwrap();
                        a.0.is_empty() && a.1.elapsed() >= idle
                    };
                    if idle_now {
                        break Ok(());
                    }
                    thread::sleep(Duration::from_millis(10))
                }
                Err(e) => break Err(err(e)),
            }
        }
    })
}
