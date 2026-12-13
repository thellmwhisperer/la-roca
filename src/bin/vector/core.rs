//! Keep one read-only host alive for a cursor. The deadline applies to each
//! round trip, never to embedding time between pages.
use roca::platform::process::CommandExt;
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};
type Reply = Result<Value, String>;
const PAGE: Duration = Duration::from_secs(120);
const COUNT: Duration = Duration::from_secs(30);
pub(super) struct Core {
    child: Option<Child>,
    input: Option<Sender<String>>,
    output: Receiver<Reply>,
    timeout: Duration,
}
impl Core {
    pub fn open(db: &str) -> Result<Self, String> {
        Self::start(Command::new(super::setup::host()), db, PAGE)
    }
    fn start(mut cmd: Command, db: &str, timeout: Duration) -> Result<Self, String> {
        cmd.arg("--json");
        if !db.is_empty() {
            cmd.args(["--db-path", db]);
        }
        let mut child = cmd
            .arg("_vector-reader")
            .env("ROCA_READ_ONLY", "1")
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (tx, rx) = mpsc::channel::<String>();
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            for body in rx {
                let mut io = || -> std::io::Result<String> {
                    writeln!(input, "{body}")?;
                    input.flush()?;
                    let mut raw = String::new();
                    output.read_line(&mut raw)?;
                    Ok(raw)
                };
                let reply = io()
                    .map_err(|e| e.to_string())
                    .and_then(|raw| serde_json::from_str::<Value>(&raw).map_err(|e| e.to_string()))
                    .and_then(|mut v| match v["error"].as_str() {
                        Some(e) => Err(e.into()),
                        None => Ok(v["result"].take()),
                    });
                if send.send(reply).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child: Some(child),
            input: Some(tx),
            output: receive,
            timeout,
        })
    }
    fn deadline(&self, req: &Value) -> Duration {
        if req["timeout_ms"] == 0 {
            COUNT.min(self.timeout)
        } else {
            self.timeout
        }
    }
    pub fn query(&mut self, req: Value) -> Reply {
        let limit = self.deadline(&req);
        self.input
            .as_ref()
            .ok_or("reader closed")?
            .send(super::delta::wire(&req))
            .map_err(|e| e.to_string())?;
        self.output
            .recv_timeout(limit)
            .map_err(|_| format!("core reader stopped responding (time limit {limit:?})"))?
    }
    pub fn rows(&mut self, req: Value) -> Result<Vec<Value>, String> {
        Ok(self.query(req)?["rows"]
            .as_array_mut()
            .map(std::mem::take)
            .unwrap_or_default())
    }
    pub fn finish(mut self) -> Result<(), String> {
        self.input.take();
        let now = Instant::now();
        while now.elapsed() < self.timeout.min(Duration::from_secs(5)) {
            if let Some(status) = self
                .child
                .as_mut()
                .unwrap()
                .try_wait()
                .map_err(|e| e.to_string())?
            {
                self.child.take();
                return if status.success() {
                    Ok(())
                } else {
                    Err(format!("roca reader: {status}"))
                };
            }
            thread::sleep(Duration::from_millis(2))
        }
        Err("core reader did not exit".into())
    }
}
impl Drop for Core {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            // SAFETY: the child heads a private process group and is still ours to reap.
            #[cfg(unix)]
            unsafe {
                libc::killpg(c.id() as i32, libc::SIGKILL);
            }
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
#[cfg(all(test, unix))]
#[path = "../../../tests/port/core.rs"]
mod contract;
