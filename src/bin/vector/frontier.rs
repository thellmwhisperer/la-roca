//! Checkpoint for the corpus change journal. Only the journal is read here.
//! The core still supplies every document through its validated reader.
use super::{
    delta::escaped,
    status::{self, strings},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

const KEY: &str = "corpus_change_frontier";
type Changes = BTreeMap<String, Vec<String>>;
#[derive(Default)]
pub(super) struct Frontier {
    next: Option<Value>,
    pub changed: Option<Changes>,
}
fn supported(row: &Value) -> bool {
    if row["plugin"] != "roca-corpus" {
        return false;
    }
    for table in row["tables"].as_array().into_iter().flatten() {
        let allowed: &[&str] = match table["name"].as_str() {
            Some("sessions") => &["session_id", "title", "project", "started_at"],
            Some("memories") => &["id", "content", "created_at", "source_session", "project"],
            Some("exchanges") => &[
                "id",
                "human_text",
                "agent_text",
                "human_timestamp",
                "agent_timestamp",
                "session_id",
            ],
            Some("thinking_blocks") => &["id", "full_text", "session_id"],
            _ => return false,
        };
        if table["id_column"] != allowed[0]
            || ["text_columns", "time_columns"].iter().any(|key| {
                strings(table, key)
                    .iter()
                    .any(|v| !allowed.contains(&v.as_str()))
            })
        {
            return false;
        }
        let join = &table["time_join"];
        if !join.is_null() {
            let local = if table["name"] == "memories" {
                "source_session"
            } else {
                "session_id"
            };
            if join["table"] != "sessions"
                || join["foreign_column"] != "session_id"
                || join["local_column"] != local
                || strings(join, "time_columns")
                    .iter()
                    .any(|v| v != "started_at")
            {
                return false;
            }
        }
    }
    true
}
impl Frontier {
    pub fn read(
        path: &Path,
        side: &Connection,
        row: &Value,
        model: &str,
        rebuild: bool,
    ) -> rusqlite::Result<Self> {
        if !supported(row) {
            return Ok(Self::default());
        }
        Self::read_journal(&mut status::open_reader(path)?, side, row, model, rebuild)
    }

    fn read_journal(
        db: &mut Connection,
        side: &Connection,
        row: &Value,
        model: &str,
        rebuild: bool,
    ) -> rusqlite::Result<Self> {
        let snapshot = db.transaction()?;
        if !snapshot.table_exists(None, "vector_changes")? {
            return Ok(Self::default());
        }
        let (end, token): (i64, String) = snapshot.query_row(
            "SELECT sequence,token FROM vector_changes ORDER BY sequence DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let contract = status::contract(row);
        let next = json!({"sequence":end,"token":token,"contract":contract,"model":model});
        let mut result = Self {
            next: Some(next),
            changed: None,
        };
        let saved: Option<String> = side
            .query_row("SELECT value FROM meta WHERE key=?", [KEY], |r| r.get(0))
            .optional()?;
        let Some(prev) = saved.and_then(|s| serde_json::from_str::<Value>(&s).ok()) else {
            return Ok(result);
        };
        let Some(start) = prev["sequence"].as_i64() else {
            return Ok(result);
        };
        // A restored or replaced database can reuse sequence numbers.
        if rebuild
            || prev["contract"] != contract
            || prev["model"] != model
            || start > end
            || !snapshot.query_row(
                "SELECT EXISTS(SELECT 1 FROM vector_changes WHERE sequence=? AND token=?)",
                params![start, prev["token"].as_str()],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Ok(result);
        }
        let mut changes = Changes::new();
        let mut stmt=snapshot.prepare("SELECT DISTINCT source_kind,source_id FROM vector_changes WHERE sequence>? AND sequence<=? ORDER BY source_kind,source_id")?;
        let mut rows = stmt.query([start, end])?;
        while let Some(r) = rows.next()? {
            let id: String = r.get(1)?;
            if id.contains('\0') {
                return Ok(result);
            }
            changes.entry(r.get(0)?).or_default().push(id);
        }
        result.changed = Some(changes);
        Ok(result)
    }
    /// The source has a journal, and the saved position covers this pass.
    pub fn journaled(&self) -> bool {
        self.next.is_some()
    }
    pub fn prepare(&self, side: &Connection) -> rusqlite::Result<()> {
        if let Some(changes) = &self.changed {
            side.execute_batch(
                "CREATE TEMP TABLE touched(kind TEXT,id TEXT,PRIMARY KEY(kind,id)) WITHOUT ROWID",
            )?;
            let mut insert = side.prepare("INSERT INTO touched VALUES (?,?)")?;
            let mut delete =
                side.prepare("DELETE FROM sources WHERE source_kind=? AND source_id=?")?;
            for (kind, ids) in changes {
                for id in ids {
                    let stable = format!("{kind}/{}", escaped(id));
                    insert.execute(params![kind, stable])?;
                    delete.execute(params![kind, stable])?;
                }
            }
        }
        Ok(())
    }
    pub fn save(&self, side: &Connection) -> rusqlite::Result<()> {
        if let Some(value) = &self.next {
            side.execute(
                "INSERT OR REPLACE INTO meta VALUES(?,?)",
                params![KEY, value.to_string()],
            )?;
        } else {
            side.execute("DELETE FROM meta WHERE key=?", [KEY])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_scan_preserves_untouched_sources_and_checks_history() -> rusqlite::Result<()> {
        let mut db = Connection::open_in_memory()?;
        let side = Connection::open_in_memory()?;
        side.execute_batch(
            "CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT);
            CREATE TABLE sources(source_kind TEXT,source_id TEXT);
            INSERT INTO sources VALUES('sessions','sessions/old'),('sessions','sessions/a%2Fb');",
        )?;
        let row = json!({"plugin":"roca-corpus","tables":[{"name":"sessions","id_column":"session_id","text_columns":["title"]}]});
        assert!(supported(&row));
        let mut other = row.clone();
        other["tables"][0]["text_columns"] = json!(["custom_text"]);
        assert!(!supported(&other));
        let read = |db: &mut Connection| Frontier::read_journal(db, &side, &row, "model", false);
        assert!(read(&mut db)?.next.is_none());
        db.execute_batch("CREATE TABLE vector_changes(sequence INTEGER PRIMARY KEY,token TEXT,source_kind TEXT,source_id TEXT);
            INSERT INTO vector_changes VALUES(1,'one','sessions','old');")?;
        let initial = read(&mut db)?;
        assert!(initial.changed.is_none());
        initial.save(&side)?;
        assert!(read(&mut db)?.changed.unwrap().is_empty());
        db.execute_batch("INSERT INTO vector_changes VALUES(2,'two','sessions','a/b'),(3,'three','sessions','a/b');")?;
        let delta = read(&mut db)?;
        assert_eq!(delta.changed.as_ref().unwrap()["sessions"], ["a/b"]);
        delta.prepare(&side)?;
        assert_eq!(
            side.query_row("SELECT group_concat(source_id) FROM sources", [], |r| {
                r.get::<_, String>(0)
            })?,
            "sessions/old"
        );
        // An aborted scan must replay the same changes.
        assert_eq!(read(&mut db)?.changed, delta.changed);
        delta.save(&side)?;
        assert!(read(&mut db)?.changed.unwrap().is_empty());
        for (contract, model, rebuild) in [
            (&other, "model", false),
            (&row, "other", false),
            (&row, "model", true),
        ] {
            assert!(
                Frontier::read_journal(&mut db, &side, contract, model, rebuild)?
                    .changed
                    .is_none()
            );
        }
        db.execute(
            "UPDATE vector_changes SET token='restored' WHERE sequence=3",
            [],
        )?;
        assert!(read(&mut db)?.changed.is_none());
        Ok(())
    }
}
