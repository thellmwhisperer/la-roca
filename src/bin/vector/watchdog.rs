//! A separate process can interrupt an indexing worker even when a native
//! call blocks its runtime. It is allowed to signal only its original parent.
use super::status::process_start;
use roca::platform::{fs::OpenOptionsExt, process::CommandExt};
use std::{
    env, fs,
    io::Write,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};

const OP: &str = "_watchdog-sleep";

pub struct Watchdog(Child);
impl Drop for Watchdog {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Watchdog {
    pub fn arm(timeout: Duration, log: &Path, heartbeat: &Path) -> Result<Self, String> {
        let exe = env::current_exe().map_err(|e| e.to_string())?;
        Self::arm_at(&exe, timeout, log, heartbeat)
    }
    pub(super) fn arm_at(
        exe: &Path,
        timeout: Duration,
        log: &Path,
        heartbeat: &Path,
    ) -> Result<Self, String> {
        let pid = std::process::id();
        let start = process_start(pid as i32).ok_or("worker start time is unavailable")?;
        let mut child = Command::new(exe);
        child
            .arg(OP)
            .arg(timeout.as_secs().max(1).to_string())
            .arg(pid.to_string())
            .arg(start)
            .arg(log)
            .arg(heartbeat)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .process_group(0);
        child.spawn().map(Self).map_err(|e| e.to_string())
    }
}

fn parent(pid: i32) -> bool {
    // SAFETY: getppid has no arguments and returns our current parent.
    #[cfg(windows)]
    return roca::platform::parent(pid);
    #[cfg(unix)]
    {
        pid > 1 && unsafe { libc::getppid() } == pid
    }
}

pub fn handle(args: &[String]) -> bool {
    if args.len() < 4 || args[0] != OP {
        return false;
    }
    let (Ok(seconds), Ok(pid)) = (args[1].parse::<u64>(), args[2].parse::<i32>()) else {
        return true;
    };
    if seconds == 0 || !parent(pid) {
        return true;
    }
    let deadline = Duration::from_secs(seconds);
    if let Some(beat) = args.get(5).filter(|s| !s.is_empty()) {
        let interval = (deadline / 10).clamp(Duration::from_millis(200), Duration::from_secs(5));
        while fs::metadata(beat)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|v| v.elapsed().ok())
            .is_some_and(|age| age < deadline)
        {
            if !parent(pid) {
                return true;
            }
            thread::sleep(interval);
        }
    } else {
        thread::sleep(deadline);
    }
    if !parent(pid) || process_start(pid).as_deref() != Some(&args[3]) {
        return true;
    }
    let message = format!(
        "semantic search stalled: indexing worker pid {pid} made no progress for {seconds}s"
    );
    eprintln!("{message}");
    if let Some(path) = args.get(4).filter(|s| !s.is_empty())
        && let Ok(mut file) = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .custom_flags(roca::NOFOLLOW)
            .open(path)
    {
        let _ = writeln!(file, "{message}");
    }
    if parent(pid) {
        // SAFETY: the PID is positive, ours to monitor and has the same start identity.
        #[cfg(windows)]
        roca::platform::stop_parent(pid);
        #[cfg(unix)]
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
    true
}

#[cfg(all(test, unix))]
#[path = "../../../tests/port/watchdog.rs"]
mod contract;
