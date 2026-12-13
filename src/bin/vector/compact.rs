//! Repack the physical vec0 tables without loading the embedding engine.
//! Keep the original file until the replacement passes all integrity checks.
use super::*;
use roca::platform::fs::{DirBuilderExt, OpenOptionsExt};
use rusqlite::params;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const SLOTS: usize = 1024;
const EMPTY: &str = "vector search is not initialized; run `roca vector install`";

fn lock(path: &Path, exclusive: bool) -> Result<File> {
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    if let Err(err) = if exclusive {
        file.try_lock().map_err(std::io::Error::from)
    } else {
        file.lock_shared()
    } {
        if err.kind() == ErrorKind::WouldBlock {
            return Err(format!(
                "vector index is busy; another ingest holds {}",
                path.display()
            )
            .into());
        }
        return Err(err.into());
    }
    Ok(file)
}
struct Cleanup(PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        for ext in ["", "-journal", "-wal", "-shm"] {
            let _ = fs::remove_file(suffixed(&self.0, ext));
        }
    }
}
fn snapshot(conn: &Connection) -> Result<(i64, i64, usize)> {
    let meta = |key: &str| {
        conn.query_row("SELECT value FROM meta WHERE key=?", [key], |r| {
            r.get::<_, String>(0)
        })
    };
    let dims = meta("dimensions")?.parse::<usize>()?;
    if meta("model")?.is_empty() || dims == 0 || dims > 8192 || dims % 8 != 0 {
        return Err("vector index is not ready; run `roca vector install`".into());
    }
    let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0));
    for name in ["embeddings", "ann_embeddings"] {
        let missing = count(&format!(
            "SELECT COUNT(*) FROM (SELECT id FROM chunks EXCEPT SELECT rowid FROM {name}_rowids)"
        ))?;
        let orphans = count(&format!(
            "SELECT COUNT(*) FROM (SELECT rowid FROM {name}_rowids EXCEPT SELECT id FROM chunks)"
        ))?;
        if missing != 0 || orphans != 0 {
            return Err(
                format!("{name} has {missing} missing and {orphans} orphaned vectors").into(),
            );
        }
        let version: String = conn.query_row(
            &format!("SELECT value FROM {name}_info WHERE key='CREATE_VERSION'"),
            [],
            |r| r.get(0),
        )?;
        if version != "v0.1.6" {
            return Err(format!("unsupported vec0 storage version {version}").into());
        }
    }
    Ok((
        count("SELECT count(*) FROM chunks")?,
        count("SELECT count(*) FROM embeddings_vector_chunks00")?,
        dims,
    ))
}
pub(crate) struct Page {
    ids: Vec<i64>,
    vectors: Vec<u8>,
    dims: usize,
}
impl Page {
    pub(crate) fn new(dims: usize) -> Self {
        Self {
            ids: Vec::new(),
            vectors: Vec::new(),
            dims,
        }
    }
    pub(crate) fn append(&mut self, id: i64, values: &[u8], target: &Connection) -> Result<()> {
        if values.len() != self.dims * 4 {
            return Err("incorrect embedding vector size".into());
        }
        self.ids.push(id);
        self.vectors.extend_from_slice(values);
        if self.ids.len() == SLOTS {
            self.flush(target)?
        }
        Ok(())
    }
    pub(crate) fn flush(&mut self, target: &Connection) -> Result<()> {
        if self.ids.is_empty() {
            return Ok(());
        }
        let mut bitmap = [0u8; SLOTS / 8];
        let mut ids = [0u8; SLOTS * 8];
        for (slot, id) in self.ids.iter().enumerate() {
            bitmap[slot / 8] |= 1 << (slot % 8);
            ids[slot * 8..slot * 8 + 8].copy_from_slice(&id.to_le_bytes());
        }
        self.vectors.resize(SLOTS * self.dims * 4, 0);
        let mut binary = vec![0_u8; SLOTS * self.dims / 8];
        for (i, bytes) in self.vectors.chunks_exact(4).enumerate() {
            if f32::from_le_bytes(bytes.try_into()?) > 0.0 {
                binary[i / 8] |= 1 << (i % 8)
            }
        }
        for (name, values) in [("embeddings", &self.vectors), ("ann_embeddings", &binary)] {
            target.execute(
                &format!("INSERT INTO {name}_chunks(size,validity,rowids) VALUES(1024,?,?)"),
                params![bitmap.as_slice(), ids.as_slice()],
            )?;
            let chunk = target.last_insert_rowid();
            target.execute(
                &format!("INSERT INTO {name}_vector_chunks00(rowid,vectors) VALUES(?,?)"),
                params![chunk, values],
            )?;
            let mut map = target.prepare(&format!(
                "INSERT INTO {name}_rowids(rowid,chunk_id,chunk_offset) VALUES(?,?,?)"
            ))?;
            for (slot, id) in self.ids.iter().enumerate() {
                map.execute(params![id, chunk, slot as i64])?;
            }
        }
        self.ids.clear();
        self.vectors.clear();
        Ok(())
    }
}
fn repack(source: &Connection, target: &mut Connection, dims: usize) -> Result<()> {
    let tx = target.transaction()?;
    for name in ["embeddings", "ann_embeddings"] {
        tx.execute_batch(&format!("DELETE FROM {name}_chunks; DELETE FROM {name}_vector_chunks00;
            DELETE FROM {name}_rowids; DELETE FROM sqlite_sequence WHERE name IN ('{name}_chunks','{name}_rowids');"))?;
    }
    let mut page = Page::new(dims);
    let mut locations = source.prepare(
        "SELECT rowid,chunk_id,chunk_offset FROM embeddings_rowids ORDER BY chunk_id,chunk_offset",
    )?;
    let mut source_page=source.prepare("SELECT vectors,validity,rowids FROM embeddings_vector_chunks00 v JOIN embeddings_chunks c ON c.chunk_id=v.rowid WHERE v.rowid=?")?;
    let mut data = None;
    let mut rows = locations.query([])?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let chunk: i64 = row.get(1)?;
        let offset = usize::try_from(row.get::<_, i64>(2)?)?;
        if data.as_ref().is_none_or(|(n, _, _, _)| *n != chunk) {
            data = Some(source_page.query_row([chunk], |r| {
                Ok((
                    chunk,
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            })?);
        }
        let (_, vectors, bitmap, ids) = data.as_ref().unwrap();
        if offset >= SLOTS
            || vectors.len() != SLOTS * dims * 4
            || bitmap.len() != SLOTS / 8
            || ids.len() != SLOTS * 8
            || bitmap[offset / 8] & (1 << (offset % 8)) == 0
            || ids[offset * 8..offset * 8 + 8] != id.to_le_bytes()
        {
            return Err("inconsistent vector page".into());
        }
        page.append(
            id,
            &vectors[offset * dims * 4..(offset + 1) * dims * 4],
            &tx,
        )?;
    }
    page.flush(&tx)?;
    tx.commit()?;
    target.execute_batch("VACUUM")?;
    Ok(())
}
pub(crate) fn single(path: &Path) -> Result<[i64; 6]> {
    let _lock = lock(&suffixed(path, ".index.lock"), true)?;
    if !path.exists() {
        return Err(EMPTY.into());
    }
    let source = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    if source.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
        r.get::<_, i64>(0)
    })? != 0
    {
        return Err(
            "checkpoint vector database: active readers prevented a safe replacement".into(),
        );
    }
    let mode: String = source.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))?;
    if !mode.eq_ignore_ascii_case("delete") {
        return Err(
            format!("prepare vector database replacement: journal mode remained {mode}").into(),
        );
    }
    let info = fs::metadata(path)?;
    let (count, before, dims) =
        snapshot(&source).map_err(|e| format!("inspect vector index: {e}"))?;
    let name = suffixed(path, &format!(".compact-{}", std::process::id()));
    let file = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&name)?;
    let _cleanup = Cleanup(name.clone());
    file.set_permissions(info.permissions())?;
    source.backup("main", &name, None)?;
    let mut target = Connection::open(&name)?;
    repack(&source, &mut target, dims)?;
    let (live, after, newdims) = snapshot(&target)?;
    let valid: String = target.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if count != live || after > before || dims != newdims || valid != "ok" {
        return Err("verify compacted vector database: integrity check failed".into());
    }
    target.close().map_err(|(_, e)| e)?;
    source.close().map_err(|(_, e)| e)?;
    file.sync_all()?;
    let (from, to) = (info.len() as i64, file.metadata()?.len() as i64);
    fs::rename(&name, path)?;
    Ok([before, after, from, to, (from - to).max(0), live])
}
fn run(dir: &Directories, dbs: Option<Vec<V>>, as_json: bool) -> Result<()> {
    let state = &dir.state;
    let managed = state.file_name().is_some_and(|n| n == "state")
        && state
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n == "roca-vector" || n == "vector");
    let guard = if managed {
        state
            .parent()
            .and_then(Path::parent)
            .ok_or("invalid vector directory")?
            .join(".roca-vector.relocation.lock")
    } else {
        state.join(".relocation.lock")
    };
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(guard.parent().unwrap())?;
    let _lock = lock(&guard, false)?;
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(state)?;
    let mut totals = [0i64; 6];
    let mut report = json!({});
    let mut suffix = String::new();
    if let Some(entries) = dbs {
        let mut count = 0;
        for db in entries {
            let path = sidecar(&source_path(dir, &db));
            if !path.try_exists()? {
                continue;
            }
            let stats =
                single(&path).map_err(|e| format!("compact vector sidecar {}: {e}", owner(&db)))?;
            for (n, delta) in totals.iter_mut().zip(stats) {
                *n += delta
            }
            count += 1;
        }
        if count == 0 {
            return Err(EMPTY.into());
        }
        report["databases"] = json!(count);
        suffix = format!(" · {count} databases");
    } else {
        totals = single(&state.join("vector.db"))?;
    }
    let [before, after, from, to, saved, live] = totals;
    for (name, n) in [
        "pages_before",
        "pages_after",
        "bytes_before",
        "bytes_after",
        "bytes_reclaimed",
        "live_chunks",
    ]
    .iter()
    .zip(totals)
    {
        report[*name] = json!(n)
    }
    if as_json {
        println!("{report:#}")
    } else {
        println!(
            "vector compact: {before} -> {after} pages · {live} live chunks{suffix}\n  bytes: {from} -> {to} · {saved} reclaimed"
        )
    }
    Ok(())
}
pub(super) fn execute(
    dir: &Directories,
    dbs: Option<Vec<V>>,
    as_json: bool,
) -> std::result::Result<(), String> {
    run(dir, dbs, as_json).map_err(|e| e.to_string())
}
