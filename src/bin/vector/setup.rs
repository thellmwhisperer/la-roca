use super::*;
use roca::platform::fs::OpenOptionsExt;
use std::process::{Command, Stdio};
pub const MODEL: &str = "nomic-embed-text-v2-moe";
pub struct Directories {
    pub root: PathBuf,
    pub state: PathBuf,
}
fn absolute(s: &str) -> Result<PathBuf, String> {
    std::path::absolute(s).map_err(|e| e.to_string())
}
impl Directories {
    pub fn resolve(db: &str, explicit: &str) -> Result<Self, String> {
        let home = roca::home();
        let root = env::var("ROCA_VECTOR_PLUGIN_ROOT").unwrap_or_default();
        let root = if !root.trim().is_empty() {
            absolute(root.trim())?
        } else if !explicit.is_empty() {
            Path::new(db)
                .parent()
                .unwrap_or(Path::new("."))
                .join("plugins")
        } else {
            home.join(".roca/plugins")
        };
        let state = env::var("ROCA_VECTOR_STATE_DIR").unwrap_or_default();
        let state = if !explicit.is_empty() {
            absolute(explicit)?
        } else if !state.trim().is_empty() {
            absolute(state.trim())?
        } else {
            home.join(".roca/plugins/roca-vector/state")
        };
        Ok(Self { root, state })
    }
    pub(super) fn request(&self, db: &str, model: &str) -> Result<Request, String> {
        let mut args = vec!["--state-dir".into(), self.state.display().to_string()];
        if !db.is_empty() {
            args.extend(["--db-path".into(), db.into()])
        }
        args.extend(["_worker".into(), "--model".into(), model.into()]);
        Ok(Request {
            exe: env::current_exe().map_err(|e| e.to_string())?,
            args,
            state: self.state.clone(),
            root: self.root.clone(),
        })
    }
}
pub struct Request {
    pub exe: PathBuf,
    pub args: Vec<String>,
    pub state: PathBuf,
    pub root: PathBuf,
}
pub fn spawn(r: Request) -> Result<bool, String> {
    spawn_worker(r, false, &[])
}
fn worker_command(exe: PathBuf, args: &[String]) -> Command {
    let mut cmd = Command::new(exe);
    for arg in args {
        match arg.as_str() {
            "--accelerate" | "--accelerate=true" => {
                cmd.env("ROCA_VECTOR_WRITER_GPU", "1");
            }
            "--accelerate=false" => {
                cmd.env("ROCA_VECTOR_WRITER_GPU", "0");
            }
            _ => (),
        }
    }
    cmd
}
pub fn spawn_worker(r: Request, progress: bool, args: &[String]) -> Result<bool, String> {
    launch(r, progress, args).map(|child| child.is_none())
}
fn launch(
    r: Request,
    progress: bool,
    args: &[String],
) -> Result<Option<std::process::Child>, String> {
    use roca::platform::process::CommandExt;
    if check_claim(&r.state).is_err() {
        return Ok(None);
    }
    let log = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(r.state.join("worker.log"))
        .map_err(|e| e.to_string())?;
    let mut command = worker_command(r.exe, args);
    #[cfg(unix)]
    if progress {
        // Keep the launcher's progress pipe open until the worker exits.
        // Use a separate descriptor so diagnostics still reach worker.log.
        use std::os::fd::AsRawFd;
        let output = std::io::stderr()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|e| e.to_string())?;
        use std::os::fd::AsFd;

        // SAFETY: the closure owns output, and only uses async-signal-safe
        // descriptor operations between fork and exec.
        unsafe {
            command.pre_exec(move || {
                if libc::dup2(output.as_raw_fd(), 3) < 0 || libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let child = command
        .process_group(0)
        .args(r.args)
        .args((cfg!(unix) && progress).then_some("--progress-fd=3"))
        .env("ROCA_VECTOR_PLUGIN_ROOT", r.root)
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(Some(child))
}
pub fn install(
    d: &Directories,
    db: &str,
    model: &str,
    json: bool,
    launch: impl FnOnce(Request) -> Result<bool, String>,
) -> Result<(), String> {
    let busy = launch(d.request(db, model)?)?;
    if json {
        println!(
            "{}",
            serde_json::json!({"already_running":busy,"background":true,"model":model})
        );
    } else {
        println!(
            "semantic search: setup {}",
            if busy {
                "is already running"
            } else {
                "continues in the background"
            }
        );
        println!("semantic search: word search keeps answering while history is read");
    }
    Ok(())
}
pub fn background(
    d: &Directories,
    db: &str,
    launch: impl FnOnce(Request) -> Result<bool, String>,
) -> Result<(), String> {
    if !read_only() && local_model(Path::new(db)).is_err() {
        launch(d.request(db, MODEL)?)?;
    }
    Ok(())
}
#[cfg(unix)]
const SHA: &str = "a5db3381f2e514d3490a3a31fe70eb1a65e95016c85c6c2c23223b810806594f";
#[cfg(unix)]
const MODEL_BYTES: u64 = 957680480;
#[cfg(unix)]
fn model_path(db: &Path) -> PathBuf {
    db.parent()
        .unwrap_or(Path::new("."))
        .join("models")
        .join(MODEL)
        .join(format!("{SHA}.gguf"))
}
#[cfg(windows)]
fn local_model(_: &Path) -> Result<(), String> {
    engine::available(MODEL)
}
#[cfg(windows)]
fn prepare_model(db: &Path) -> Result<(), String> {
    if read_only() || env::var_os("ROCA_VECTOR_OFFLINE").is_some() {
        return local_model(db);
    }
    engine::pull(MODEL)
}
#[cfg(unix)]
pub fn local_model(db: &Path) -> Result<PathBuf, String> {
    let path = model_path(db);
    verification::verify(
        &path,
        SHA,
        MODEL_BYTES,
        true,
        !read_only() && !path.is_symlink(),
    )
    .map_err(|_| "the embedding model is not downloaded".to_string())?;
    Ok(path)
}
#[cfg(unix)]
fn transfer(done: u64, total: u64) -> String {
    let bytes = |n: u64| match n {
        0..=1023 => format!("{n} B"),
        1024..=1048575 => format!("{} KB", n >> 10),
        1048576..=1073741823 => format!("{} MB", n >> 20),
        _ => format!("{:.1} GB", n as f64 / (1u64 << 30) as f64),
    };
    let pct = if total == 0 {
        0
    } else {
        u128::from(done.min(total)) * 100 / u128::from(total)
    };
    format!("{pct}% ({} of {})", bytes(done), bytes(total))
}
// Only the setup worker may acquire missing bytes. Queries never fetch.
#[cfg(unix)]
fn prepare_model(db: &Path) -> Result<(), String> {
    let path = model_path(db);
    if read_only() || path.is_symlink() || env::var_os("ROCA_VECTOR_OFFLINE").is_some() {
        return local_model(db).map(|_| ());
    }
    verification::ensure(&path, SHA, MODEL_BYTES, |partial| {
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(partial)
            .map_err(|e| e.to_string())?;
        struct Progress {
            file: fs::File,
            done: u64,
            seen: Option<String>,
        }
        impl std::io::Write for Progress {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                let n = self.file.write(buf)?;
                self.done += n as u64;
                let report = transfer(self.done, MODEL_BYTES);
                if self.seen.as_ref() != Some(&report) {
                    eprintln!("downloading model {report}");
                    self.seen = Some(report);
                }
                Ok(n)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.file.flush()
            }
        }
        let mut out = Progress {
            file,
            done: 0,
            seen: None,
        };
        let mut request = roca::http::Request::get(
            "https://github.com/thellmwhisperer/la-roca/releases/download/models-v1/nomic-embed-text-v2-moe.f16.gguf",
            Some(MODEL_BYTES),
        );
        request.timeout = None;
        let status = roca::http::fetch_to(&request, &mut out)
            .map_err(|e| format!("download the embedding model: {e}"))?;
        if status != 200 {
            return Err(format!(
                "download the embedding model: HTTP status {status}"
            ));
        }
        Ok(())
    })
}
pub fn check_claim(state: &Path) -> Result<(), String> {
    fs::create_dir_all(state).map_err(|e| e.to_string())?;
    let guard = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(state.join(".relocation.lock"))
        .map_err(|e| e.to_string())?;
    guard.lock_shared().map_err(|e| e.to_string())?;
    if let Ok(body) = fs::read_to_string(state.join(".worker")) {
        let Some(pid) = body
            .split_whitespace()
            .next()
            .and_then(|s| s.parse::<i32>().ok())
            .filter(|n| *n > 0)
        else {
            return Err("vector ingest is already running".into());
        };
        if super::status::process_start(pid).is_some() {
            return Err(format!("vector ingest is already running (pid {pid})"));
        }
    }
    Ok(())
}

pub fn progress(
    sources: u64,
    total: u64,
    chunks: u64,
    rate: f64,
    eta_ms: u64,
    range: &str,
) -> String {
    let count = if total > 0 {
        format!("{sources}/{total}")
    } else {
        sources.to_string()
    };
    let mut s = format!("vector ingest: {count} sources · {chunks} chunks");
    if rate > 0.0 {
        s.push_str(&format!(" · {rate:.1}/s"))
    }
    if eta_ms > 0 {
        let t = (eta_ms + 500) / 1000;
        s.push_str(" · ETA ");
        if t >= 3600 {
            s.push_str(&format!("{}h", t / 3600))
        }
        if t >= 60 {
            s.push_str(&format!("{}m", t / 60 % 60))
        }
        s.push_str(&format!("{}s", t % 60));
    }
    if !range.is_empty() {
        s.push_str(&format!(" · {range}"))
    }
    s
}

fn invalidate_activity(state: &Path) -> std::io::Result<()> {
    match fs::remove_file(state.join(".worker-status.json")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}
fn completion(
    dir: &Directories,
    run: &str,
    doc: &serde_json::Value,
    notify: impl FnOnce(),
) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = dir.state.join(format!(".completion.{run}"));
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    writeln!(f, "{doc:#}")?;
    fs::rename(tmp, dir.state.join("completion.json"))?;
    notify();
    Ok(())
}
pub fn worker(
    dir: &Directories,
    db: &str,
    args: &mut Vec<String>,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use super::{federation, status};
    use chrono::{SecondsFormat, Utc};
    use serde_json::json;
    use std::io::Write;
    let file = dir.state.join(".worker");
    let mut claim = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(roca::NOFOLLOW)
        .open(&file)?;
    claim
        .try_lock()
        .map_err(|_| "vector ingest is already running")?;
    invalidate_activity(&dir.state)?;
    let pid = std::process::id();
    let id = Utc::now().timestamp_nanos_opt().unwrap_or_default();
    let identity = status::process_start(pid as i32).ok_or("worker start time is unavailable")?;
    claim.set_len(0)?;
    writeln!(claim, "{pid} {id} {identity}")?;
    let run = (|| -> Result<(), Box<dyn std::error::Error>> {
        // Timeout measures inactivity, not the age of a healthy build.
        let _watch = super::watchdog::Watchdog::arm(
            std::time::Duration::from_secs(600),
            &dir.state.join("worker.log"),
            &file,
        )?;
        let now = || Utc::now().to_rfc3339_opts(SecondsFormat::AutoSi, true);
        let start = now();
        let model = crate::option(&mut args.clone(), "--model")?.unwrap_or_else(|| MODEL.into());
        let result = crate::calm::wait(db)
            .and_then(|_| prepare_model(Path::new(db)).map_err(Into::into))
            .and_then(|_| federation::ingest(dir, db, args, false, true));
        // The failed ingest has already unwound, reaped the reader and
        // released index locks. Cancel the independent watchdog before exec.
        #[cfg(unix)]
        let result = result.map_err(|error| -> Box<dyn std::error::Error> {
            let Some(stall) = error.downcast_ref::<super::engine::Stall>() else {
                return error;
            };
            use std::os::unix::process::CommandExt;
            let ledger = super::engine::LEDGER;
            stall
                .restart(
                    &env::var(ledger).unwrap_or_default(),
                    || drop(_watch),
                    |next| match env::current_exe() {
                        Ok(path) => Command::new(path)
                            .args(env::args_os().skip(1))
                            .env(ledger, next)
                            .exec(),
                        Err(e) => e,
                    },
                )
                .into()
        });
        let code = i32::from(result.is_err());
        let stats = result.as_ref().copied().unwrap_or_default();
        let mut doc = json!({"exit_status":code,"counts":federation::counts(stats),"model":model,"started_at":start,"finished_at":now()});
        if let Err(e) = &result {
            doc["error"] = e.to_string().into()
        }
        completion(dir, &format!("{pid}.{id}"), &doc, || {
            if json {
                println!("{doc:#}")
            } else {
                println!(
                    "vector worker: exit {code} · {} added · {} updated · {} removed · {} chunks",
                    stats[1], stats[2], stats[3], stats[6]
                );
                if let Err(e) = &result {
                    println!("  error: {e}")
                }
            }
        })?;
        result.map_err(|e| format!("vector worker failed: {e}"))?;
        Ok(())
    })();
    let _ = fs::remove_file(file);
    run
}

pub fn host() -> std::ffi::OsString {
    env::var_os("ROCA_VECTOR_ROCA_BINARY")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "roca".into())
}

#[cfg(all(test, unix))]
#[path = "../../../tests/port/worker.rs"]
mod contract;
