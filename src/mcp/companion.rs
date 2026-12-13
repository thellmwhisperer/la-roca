//! Session-owned companions. Give each child EOF first so it can release
//! locks and stop its own workers. Every started child is waited on.
use super::*;
use std::{
    process::{Child, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
    time::Duration,
};

pub(super) struct Set {
    workers: Vec<(Sender<()>, JoinHandle<()>)>,
}

fn shutdown(mut child: Child) {
    drop(child.stdin.take());
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn run(mut child: Child, stop: &Receiver<()>) -> Option<String> {
    loop {
        if stop.recv_timeout(Duration::from_millis(20)) != Err(RecvTimeoutError::Timeout) {
            shutdown(child);
            return None;
        }
        match child.try_wait() {
            Ok(Some(status)) => return Some(format!("exit {}", status.code().unwrap_or(-1))),
            Ok(None) => (),
            Err(_) => {
                shutdown(child);
                return Some("exited".into());
            }
        }
    }
}

impl Set {
    pub(super) fn start(paths: &Paths) -> Self {
        let mut workers = vec![];
        for spec in crate::packages::companions(paths) {
            let (tx, rx) = mpsc::channel();
            let p = paths.clone();
            let handle = thread::spawn(move || {
                let plugin = &spec.plugin;
                let log = |event: &str, reason: &str, attempt: usize| {
                    let mut v = json!({"timestamp":Utc::now().to_rfc3339_opts(chrono::SecondsFormat::AutoSi,true),"plugin":plugin,"event":event});
                    if !reason.is_empty() {
                        v["reason"] = json!(reason);
                    }
                    if attempt > 0 {
                        v["attempt"] = json!(attempt);
                    }
                    let _ = audit::append(&p, "companions", v);
                };
                for (attempt, delay) in [0, 250, 1000, 4000].into_iter().enumerate() {
                    if rx.recv_timeout(Duration::from_millis(delay))
                        != Err(RecvTimeoutError::Timeout)
                    {
                        return;
                    }
                    let mut cmd = match spec.command() {
                        Ok(v) => v,
                        Err(reason) => {
                            eprintln!("notice: plugin {plugin} companion did not start");
                            log("unavailable", &reason, 0);
                            return;
                        }
                    };
                    let reason = match cmd.stdin(Stdio::piped()).stdout(Stdio::null()).spawn() {
                        Ok(child) => match run(child, &rx) {
                            Some(reason) => reason,
                            None => return,
                        },
                        Err(_) => "exited".to_owned(),
                    };
                    log("exited", &reason, attempt + 1);
                    if reason == "exit 0" {
                        return;
                    }
                }
                eprintln!("notice: plugin {plugin} companion stopped");
                log("stopped", "", 4);
            });
            workers.push((tx, handle));
        }
        Self { workers }
    }
}
impl Drop for Set {
    fn drop(&mut self) {
        for (tx, _) in &self.workers {
            let _ = tx.send(());
        }
        for (_, handle) in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}
