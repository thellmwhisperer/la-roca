//! Temporary progress rows. Drop clears terminal state even on an early error.
use super::Stats;
use crate::toon;
use std::{
    collections::BTreeMap,
    io::Write,
    time::{Duration, Instant},
};
const CLEAR: &str = "\r\x1b[2K";

pub(super) fn label(agent: &str) -> &str {
    if agent == "claude" {
        "claude-code"
    } else {
        agent
    }
}
pub(super) struct Rows<W: Write + 'static> {
    output: W,
    active: bool,
    rows: BTreeMap<String, String>,
    drawn: usize,
    frame: usize,
    last: Option<Instant>,
}
impl<W: Write + 'static> Rows<W> {
    pub(super) fn new(output: W, active: bool) -> Self {
        Self {
            output,
            active,
            rows: BTreeMap::new(),
            drawn: 0,
            frame: 0,
            last: None,
        }
    }
    pub(super) fn track<'a>(&'a mut self, agent: &'a str, stats: &'a mut Stats) -> Step<'a, W> {
        Step {
            rows: self,
            agent,
            stats,
        }
    }
    fn update(&mut self, agent: &str, st: &Stats) {
        if !self.active {
            return;
        }
        let total = st.seen - st.excluded;
        let done = st.processed >= total;
        let symbol = if done {
            "✓"
        } else {
            ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"][self.frame % 10]
        };
        let symbol = crate::style::paint(&self.output, "\x1b[36m", symbol);
        let mut line = format!(
            "{symbol} {} · {}/{} files · {} discarded",
            label(agent),
            toon::number(st.processed),
            toon::number(total),
            toon::number(st.discarded)
        );
        if done {
            line.push_str(&format!(" · {}", toon::duration(st.ms as i64)));
        }
        self.rows.insert(agent.to_owned(), line);
        if done
            || self
                .last
                .is_none_or(|at| at.elapsed() >= Duration::from_millis(100))
        {
            self.draw();
        }
    }
    fn draw(&mut self) {
        if self.drawn > 0 {
            let _ = write!(self.output, "\x1b[{}A", self.drawn);
        }
        for line in self.rows.values() {
            let _ = writeln!(self.output, "{CLEAR}{line}");
        }
        self.drawn = self.rows.len();
        self.frame += 1;
        self.last = Some(Instant::now());
    }
    pub(super) fn finish(&mut self) {
        self.active = false;
        let lines = std::mem::take(&mut self.drawn);
        if lines == 0 {
            return;
        }
        let _ = write!(self.output, "\x1b[{lines}A{CLEAR}");
        for _ in 1..lines {
            let _ = write!(self.output, "\n{CLEAR}");
        }
        if lines > 1 {
            let _ = write!(self.output, "\x1b[{}A", lines - 1);
        }
        let _ = self.output.flush();
    }
}
impl<W: Write + 'static> Drop for Rows<W> {
    fn drop(&mut self) {
        self.finish()
    }
}
pub(super) struct Step<'a, W: Write + 'static> {
    rows: &'a mut Rows<W>,
    agent: &'a str,
    pub(super) stats: &'a mut Stats,
}
impl<W: Write + 'static> Drop for Step<'_, W> {
    fn drop(&mut self) {
        self.stats.processed += 1;
        self.rows.update(self.agent, self.stats);
    }
}

#[cfg(test)]
#[path = "../../tests/cli/progress.rs"]
mod tests;
