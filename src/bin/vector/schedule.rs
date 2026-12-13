//! A scanner holds at most one unanswered batch. The native model stays on
//! its original thread, independent of the number of SQLite transactions.
use super::*;
use std::{
    fs,
    io::Write,
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    time::Duration,
};

pub(super) type Vectors = Vec<Vec<f32>>;
pub(super) struct Batch {
    pub when: String,
    pub kind: String,
    pub texts: Vec<String>,
    pub positions: Vec<Option<i64>>,
}
type Stats = [usize; 7];
enum Event {
    Ready(usize, Batch, Sender<Vectors>),
    Progress,
    Done(usize, std::result::Result<Stats, String>),
}
pub(super) struct Job(usize, Sender<Event>);
impl Job {
    pub fn send(&self, b: Batch) -> Result<Vectors> {
        let (tx, rx) = channel();
        self.1
            .send(Event::Ready(self.0, b, tx))
            .map_err(|_| "indexing cancelled")?;
        Ok(rx.recv().map_err(|_| "indexing cancelled")?)
    }
    pub fn pulse(&self) -> Result<()> {
        self.1
            .send(Event::Progress)
            .map_err(|_| "indexing cancelled".into())
    }
    fn finish(self, out: Result<Stats>) {
        let _ = self
            .1
            .send(Event::Done(self.0, out.map_err(|e| e.to_string())));
    }
}

struct Queue {
    stall: Duration,
    gather: Duration,
}
impl Queue {
    fn run(
        &self,
        rx: Receiver<Event>,
        rows: &[V],
        mut embed: impl FnMut(&V, Batch) -> Result<Vectors>,
        mut active: impl FnMut(&str) -> Result<()>,
    ) -> Result<Vec<Stats>> {
        let mut pending = Vec::new();
        let mut remaining = rows.len();
        let mut results = vec![[0; 7]; remaining];
        let mut failure = None;
        while remaining > 0 {
            let start = Instant::now();
            while pending.len() < remaining {
                let timeout = if pending.is_empty() {
                    self.stall
                } else {
                    self.gather.saturating_sub(start.elapsed())
                };
                if timeout.is_zero() && !pending.is_empty() {
                    break;
                }
                match rx.recv_timeout(timeout) {
                    Ok(Event::Ready(id, b, tx)) => pending.push((id, b, tx)),
                    Ok(Event::Done(id, out)) => {
                        remaining -= 1;
                        match out {
                            Ok(stats) => results[id] = stats,
                            Err(e) => {
                                failure.get_or_insert_with(|| {
                                    format!("{}: {e}", status::owner(&rows[id]))
                                });
                            }
                        }
                    }
                    Ok(Event::Progress) => (),
                    Err(RecvTimeoutError::Timeout) if !pending.is_empty() => break,
                    Err(RecvTimeoutError::Timeout) => {
                        return Err("indexing stalled waiting for embedding work".into());
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err("indexing interrupted".into());
                    }
                }
            }
            if let Some((i, _)) = pending
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.1.when.cmp(&b.1.when).then(b.0.cmp(&a.0)))
            {
                let (id, b, reply) = pending.swap_remove(i);
                active(&status::owner(&rows[id]))?;
                let result = embed(&rows[id], b);
                active("").map_err(|e| format!("clear current vector database: {e}"))?;
                reply.send(result?).map_err(|_| "vector scanner stopped")?;
            }
        }
        if let Some(e) = failure {
            return Err(e.into());
        }
        Ok(results)
    }
}
pub(super) fn run(
    rows: &[V],
    scan: impl Fn(&V, &Job) -> Result<Stats> + Sync,
    embed: impl FnMut(&V, Batch) -> Result<Vectors>,
    active: impl FnMut(&str) -> Result<()>,
) -> Result<Vec<Stats>> {
    std::thread::scope(|scope| {
        let (tx, rx) = channel();
        let scan = &scan;
        for (i, row) in rows.iter().enumerate() {
            let job = Job(i, tx.clone());
            std::thread::Builder::new().spawn_scoped(scope, move || {
                let result = scan(row, &job);
                job.finish(result);
            })?;
        }
        drop(tx);
        Queue {
            stall: Duration::from_secs(1800),
            gather: Duration::from_secs(1),
        }
        .run(rx, rows, embed, active)
    })
}
pub(super) fn activity(state: &Path, owner: &str, accelerated: bool) -> Result<()> {
    let claim = fs::read_to_string(state.join(".worker"))?;
    let pid = std::process::id();
    let mut parts = claim.split_whitespace();
    if parts.next().and_then(|s| s.parse::<u32>().ok()) != Some(pid) {
        return Err("lost vector worker claim".into());
    }
    let run = parts.next().ok_or("missing vector run id")?;
    let path = state.join(".worker-status.json");
    let tmp = state.join(format!(".activity.{pid}"));
    let mut f = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| -> Result<()> {
        let doc = json!({"pid":pid,"run_id":run,"database":owner,"backend":if accelerated {"metal"}else{"cpu"}});
        writeln!(f, "{doc}")?;
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
#[cfg(all(test, unix))]
#[path = "../../../tests/port/schedule.rs"]
mod contract;
