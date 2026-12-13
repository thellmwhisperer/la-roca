//! Reuse input-identical vectors during a full install. Keep the old file
//! available for recovery until every declared index is complete.
use super::*;
use std::{fs, path::PathBuf};
type Key = (String, i64, String);
struct Cache {
    db: Connection,
    ids: BTreeMap<Key, i64>,
}
impl Cache {
    fn open(path: &Path, model: &str) -> Result<Self> {
        let db = status::open_reader(path)?;
        if metadata(&db, "model")? != model || metadata(&db, "dimensions")? != "768" {
            return Err("incompatible legacy model or dimensions".into());
        }
        let mut ids = BTreeMap::new();
        let mut stmt =
            db.prepare("SELECT id,source_kind,chunk_index,fingerprint FROM chunks ORDER BY id")?;
        let entries = stmt.query_map([], |r| Ok(((r.get(1)?, r.get(2)?, r.get(3)?), r.get(0)?)))?;
        for entry in entries {
            let (key, id) = entry?;
            ids.entry(key).or_insert(id);
        }
        drop(stmt);
        Ok(Self { db, ids })
    }
    fn vector(&self, kind: &str, text: &str, position: i64) -> Option<Vec<f32>> {
        let text = text.strip_prefix("search_document: ")?;
        let input = if kind == "sessions" {
            format!("sessions-human-v2\0{text}")
        } else {
            text.to_owned()
        };
        let id = self
            .ids
            .get(&(kind.into(), position, fingerprint(vec![input])))?;
        let bytes: Vec<u8> = self
            .db
            .query_row(
                "SELECT vec_f32(embedding) FROM embeddings WHERE rowid=?",
                [id],
                |r| r.get(0),
            )
            .ok()?;
        if bytes.len() != 768 * 4 {
            return None;
        }
        let vector = bytes
            .chunks_exact(4)
            .map(|v| f32::from_le_bytes(v.try_into().unwrap()))
            .collect::<Vec<_>>();
        vector.iter().all(|v| v.is_finite()).then_some(vector)
    }
}
pub(super) struct Legacy {
    path: PathBuf,
    file: File,
    _lock: File,
    cache: Option<Cache>,
}
impl Legacy {
    pub fn open(
        dir: &Directories,
        model: &str,
        enabled: bool,
        rebuild: bool,
    ) -> Result<Option<Self>> {
        let path = dir.state.join("vector.db");
        if !enabled || !path.try_exists()? {
            return Ok(None);
        }
        if !path.symlink_metadata()?.is_file() {
            return Err("expected a regular legacy index".into());
        }
        let lock = roca::index_lock::open(&status::suffixed(&path, ".index.lock"))?;
        lock.try_lock().map_err(|_| "legacy vector index is busy")?;
        let file = File::options()
            .read(true)
            .custom_flags(roca::NOFOLLOW)
            .open(&path)?;
        let cache = if rebuild {
            None
        } else {
            match Cache::open(&path, model) {
                Ok(c) => Some(c),
                Err(e) => {
                    eprintln!("skipping legacy vector reuse: {e}");
                    None
                }
            }
        };
        Ok(Some(Self {
            path,
            file,
            _lock: lock,
            cache,
        }))
    }
    pub fn retire(self, dir: &Directories, rows: &[V]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        for row in rows {
            let path = status::source_path(dir, row);
            let db = status::open_reader(&status::sidecar(&path))?;
            if metadata(&db, "owner")? != status::owner(row)
                || Some(metadata(&db, "completed_generation")?) != status::marker(&path)
            {
                return Err(format!("incomplete vector index for {}", status::owner(row)).into());
            }
        }
        drop(self.cache);
        // Never detach SQLite recovery data or replace an earlier backup.
        let retired = status::suffixed(&self.path, ".retired");
        for suffix in ["-wal", "-shm", "-journal"] {
            if status::suffixed(&self.path, suffix).try_exists()? {
                return Ok(());
            }
        }
        if retired.symlink_metadata().is_ok() || !roca::still_same(&self.file, &self.path)? {
            return Ok(());
        }
        fs::hard_link(&self.path, &retired)?;
        if roca::still_same(&self.file, &retired)? && roca::still_same(&self.file, &self.path)? {
            fs::remove_file(&self.path)?;
        }
        Ok(())
    }
}
pub(super) fn embed(
    legacy: Option<&Legacy>,
    row: &V,
    b: Batch,
    compute: impl FnOnce(&[String]) -> Result<Vectors>,
) -> Result<Vectors> {
    let Some(cache) = legacy
        .and_then(|l| l.cache.as_ref())
        .filter(|_| matches!(s(&row["plugin"]), "roca-ops" | "roca-corpus"))
    else {
        return compute(&b.texts);
    };
    let mut vectors = Vec::new();
    let mut missing = Vec::new();
    for (text, pos) in b.texts.into_iter().zip(b.positions) {
        let hit = pos.and_then(|i| cache.vector(&b.kind, &text, i));
        if hit.is_none() {
            missing.push(text)
        }
        vectors.push(hit);
    }
    let mut fresh = if missing.is_empty() {
        vec![]
    } else {
        compute(&missing)?
    }
    .into_iter();
    if fresh.len() != missing.len() {
        return Err("wrong number of new embeddings".into());
    }
    Ok(vectors
        .into_iter()
        .map(|v| v.unwrap_or_else(|| fresh.next().unwrap()))
        .collect())
}
