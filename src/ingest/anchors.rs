use super::*;

struct Row {
    id: i64,
    number: Option<i64>,
    human: String,
    agent: String,
    claimed: bool,
}

fn conflicts(h: &str, a: &str, other_h: &str, other_a: &str) -> bool {
    [(h, other_h), (a, other_a)]
        .iter()
        .any(|(l, r)| !l.is_empty() && !r.is_empty() && l != r)
}

fn instant(x: &str) -> String {
    DateTime::parse_from_rfc3339(x)
        .map(|dt| dt.with_timezone(&Utc).to_rfc3339())
        .unwrap_or_else(|_| x.into())
}

#[derive(Default)]
pub(super) struct History {
    rows: Vec<Row>,
    times: HashMap<(String, String), Vec<usize>>,
    texts: HashMap<(String, String), Vec<usize>>,
    numbers: HashMap<i64, usize>,
}
pub(super) enum Match {
    Found(i64, Option<i64>),
    Conflict,
    New,
}

impl History {
    pub(super) fn read(db: &Connection, id: &str) -> rusqlite::Result<Self> {
        let mut h = Self::default();
        let mut q=db.prepare("SELECT id,exchange_number,coalesce(human_text,''),coalesce(agent_text,''),coalesce(human_timestamp,''),coalesce(agent_timestamp,'') FROM exchanges WHERE session_id=?")?;
        let mut rows = q.query([id])?;
        while let Some(r) = rows.next()? {
            let row = Row {
                id: r.get(0)?,
                number: r.get(1)?,
                human: r.get(2)?,
                agent: r.get(3)?,
                claimed: false,
            };
            let start: String = r.get(4)?;
            let end: String = r.get(5)?;
            let i = h.rows.len();
            if let Some(n) = row.number {
                h.numbers.insert(n, i);
            }
            if !start.is_empty() || !end.is_empty() {
                h.times
                    .entry((instant(&start), instant(&end)))
                    .or_default()
                    .push(i);
            }
            if !row.human.is_empty() || !row.agent.is_empty() {
                h.texts
                    .entry((row.human.clone(), row.agent.clone()))
                    .or_default()
                    .push(i);
            }
            h.rows.push(row);
        }
        Ok(h)
    }

    fn claim(&mut self, index: usize) -> Match {
        let row = &mut self.rows[index];
        row.claimed = true;
        Match::Found(row.id, row.number)
    }

    // A replay can claim each historical row once. Keep timestamps and text in
    // distinct pairs, including when a message itself contains a NUL.
    pub(super) fn find(&mut self, n: i64, e: &Exchange) -> Match {
        let available = |list: &Vec<usize>| {
            list.iter()
                .filter(|&&i| !self.rows[i].claimed)
                .copied()
                .collect::<Vec<_>>()
        };
        let mismatch =
            |i: usize| conflicts(&self.rows[i].human, &self.rows[i].agent, &e.human, &e.agent);
        let has_times = !e.start.is_empty() || !e.end.is_empty();
        let mut ambiguous = false;
        if has_times && let Some(ids) = self.times.get(&(instant(&e.start), instant(&e.end))) {
            let candidates = available(ids);
            match candidates.as_slice() {
                [] => return Match::New,
                &[i] => {
                    return if mismatch(i) {
                        Match::Conflict
                    } else {
                        self.claim(i)
                    };
                }
                _ => {
                    let mut numbered = candidates
                        .iter()
                        .filter(|&&i| self.rows[i].number.is_some());
                    if let Some(&i) = numbered.next()
                        && numbered.next().is_none()
                        && self.rows[i].number == Some(n)
                        && !mismatch(i)
                    {
                        let original = &self.rows[i];
                        if candidates.iter().all(|&j| {
                            !conflicts(
                                &original.human,
                                &original.agent,
                                &self.rows[j].human,
                                &self.rows[j].agent,
                            )
                        }) {
                            return self.claim(i);
                        }
                    }
                    ambiguous = true;
                }
            }
        }
        if let Some(ids) = self.texts.get(&(e.human.clone(), e.agent.clone())) {
            match available(ids).as_slice() {
                [] => (),
                &[i] => return self.claim(i),
                _ => return Match::Conflict,
            }
        }
        if !has_times
            && let Some(&i) = self.numbers.get(&n)
            && !self.rows[i].claimed
        {
            let r = &self.rows[i];
            if (!r.human.is_empty() && r.human == e.human)
                || (!r.agent.is_empty() && r.agent == e.agent)
            {
                return if mismatch(i) {
                    Match::Conflict
                } else {
                    self.claim(i)
                };
            }
        }
        if ambiguous {
            Match::Conflict
        } else {
            Match::New
        }
    }
}
