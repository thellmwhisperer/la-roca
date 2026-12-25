//! Read declared text through the host's read-only protocol. Only the per-plugin
//! vector sidecar is opened for writing. vec0 owns both physical indices.
use super::{
    delta::{clean, escaped, wire},
    engine::{Native, Policy},
    setup::{self, Directories},
    status::{self, fingerprint, strings},
};
use roca::platform::fs::{MetadataExt, OpenOptionsExt};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    path::Path,
    time::Instant,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn s(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}
fn items(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn q(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
fn literal(name: &str) -> String {
    format!("'{}'", name.replace('\'', "''"))
}
fn register() {
    static INIT: std::sync::Once = std::sync::Once::new();
    // sqlite-vec's statically linked entry point has SQLite's extension ABI.
    INIT.call_once(|| unsafe {
        rusqlite::ffi::sqlite3_auto_extension(Some(std::mem::transmute::<
            *const (),
            unsafe extern "C" fn(
                *mut rusqlite::ffi::sqlite3,
                *mut *mut std::ffi::c_char,
                *const rusqlite::ffi::sqlite3_api_routines,
            ) -> std::ffi::c_int,
        >(
            sqlite_vec::sqlite3_vec_init as *const ()
        )));
    });
}
pub(super) trait Reader {
    fn pages(
        &self,
        sql: String,
        cursor: bool,
        visit: impl FnMut(Vec<V>) -> Result<()>,
    ) -> Result<()>;
}
fn rows(db: &(impl Reader + ?Sized), sql: String, cursor: bool) -> Result<Vec<V>> {
    let mut rows = vec![];
    db.pages(sql, cursor, |page| {
        rows.extend(page);
        Ok(())
    })?;
    Ok(rows)
}
impl Reader for str {
    fn pages(
        &self,
        sql: String,
        cursor: bool,
        mut visit: impl FnMut(Vec<V>) -> Result<()>,
    ) -> Result<()> {
        let mut reader = super::core::Core::open(self)?;
        let mut req = json!({"sql":sql});
        if cursor {
            req["cursor"] = "1".into()
        }
        loop {
            let page = reader.rows(req)?;
            let count = page.len();
            visit(page)?;
            if !cursor || count < 500 {
                break;
            }
            req = json!({"cursor":"1"});
        }
        reader.finish()?;
        Ok(())
    }
}
fn select(db: &V, t: &V, ids: Option<&Vec<String>>) -> String {
    let id = q(s(&t["id_column"]));
    let cols = strings(t, "text_columns");
    let fields = cols
        .iter()
        .map(|c| format!(", CAST(src.{} AS TEXT) AS {}", q(c), q(c)))
        .collect::<String>();
    let predicate = cols
        .iter()
        .map(|c| format!("trim(COALESCE(CAST(src.{} AS TEXT),'')) <> ''", q(c)))
        .collect::<Vec<_>>()
        .join(" OR ");
    let changed = ids
        .map(|rows| {
            format!(
                " AND src.{id} IN ({})",
                rows.iter()
                    .map(|v| literal(v))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        })
        .unwrap_or_default();
    let mut times = strings(t, "time_columns")
        .iter()
        .map(|c| format!("src.{}", q(c)))
        .collect::<Vec<_>>();
    let alias = q(s(&db["alias"]));
    let mut join = String::new();
    let timeline = &t["time_join"];
    if timeline.is_object() {
        let local = q(s(&timeline["local_column"]));
        let foreign = q(s(&timeline["foreign_column"]));
        let on = if db["plugin"] == "roca-corpus"
            && timeline["table"] == "sessions"
            && timeline["foreign_column"] == "session_id"
        {
            format!("CAST(src.{local} AS TEXT)=timeline.{foreign}")
        } else {
            format!("CAST(src.{local} AS TEXT)=CAST(timeline.{foreign} AS TEXT)")
        };
        join = format!(
            " LEFT JOIN {alias}.{} timeline ON {on}",
            q(s(&timeline["table"]))
        );
        times.extend(
            strings(timeline, "time_columns")
                .iter()
                .map(|c| format!("timeline.{}", q(c))),
        );
    }
    let time = if times.is_empty() {
        format!("CAST(src.{id} AS TEXT)")
    } else {
        format!("COALESCE({},'')", times.join(","))
    };
    let (mut title, mut project) = ("''".to_string(), "''".to_string());
    if matches!(s(&db["plugin"]), "roca-corpus" | "roca-ops") {
        let mut available = strings(t, "columns");
        available.extend(cols);
        let has = |c: &str| available.iter().any(|v| v == c);
        let name = s(&t["name"]);
        if name == "sessions" {
            if has("title") {
                title = "src.title".into()
            }
            if has("project") {
                project = "src.project".into()
            }
        }
        if name == "memories" && has("project") {
            title = "src.project".into()
        }
        let key = if name == "memories" {
            "source_session"
        } else {
            "session_id"
        };
        if matches!(name, "exchanges" | "thinking_blocks" | "memories")
            && has(key)
            && let Some(sess) = items(&db["tables"])
                .iter()
                .find(|v| v["name"] == "sessions")
        {
            join += &format!(
                " LEFT JOIN {alias}.\"sessions\" ctx ON ctx.{}=src.{}",
                q(s(&sess["id_column"])),
                q(key)
            );
            let columns = strings(sess, "columns");
            if columns.iter().any(|c| c == "title") {
                title = format!("COALESCE(ctx.title,{title})")
            }
            if columns.iter().any(|c| c == "project") {
                project = "ctx.project".into()
            }
        }
    }
    format!(
        "SELECT CAST(src.{id} AS TEXT) AS source_id{fields}, {title} AS context_title, {project} AS context_project, {time} AS context_time FROM {alias}.{} src{join}\n\t\tWHERE src.{id} IS NOT NULL AND CAST(src.{id} AS TEXT)<>'' AND ({predicate}){changed}\n\t\tORDER BY context_time DESC, source_id DESC",
        q(s(&t["name"]))
    )
}
fn windows<'a>(text: &'a str, t: &V) -> Vec<&'a str> {
    let hint = &t["chunking"];
    let chars = hint["max_chars"].is_number() || hint["overlap_chars"].is_number();
    let (size, overlap, spans) = if chars {
        (
            hint["max_chars"].as_u64().unwrap_or(4000) as usize,
            hint["overlap_chars"].as_u64().unwrap_or(400) as usize,
            text.char_indices()
                .map(|(i, c)| (i, i + c.len_utf8()))
                .collect::<Vec<_>>(),
        )
    } else {
        (
            250,
            100,
            text.split_whitespace()
                .map(|w| {
                    let i = w.as_ptr() as usize - text.as_ptr() as usize;
                    (i, i + w.len())
                })
                .collect(),
        )
    };
    split_windows(
        text,
        spans,
        size,
        if chars && overlap >= size { 0 } else { overlap },
    )
}
fn split_windows(text: &str, spans: Vec<(usize, usize)>, size: usize, overlap: usize) -> Vec<&str> {
    if spans.is_empty() || size == 0 || overlap >= size {
        return vec![];
    }
    if spans.len() <= size {
        return vec![text];
    }
    let mut out = vec![];
    let step = size - overlap;
    for start in (0..spans.len()).step_by(step) {
        let end = (start + size).min(spans.len());
        out.push(&text[spans[start].0..spans[end - 1].1]);
        if end == spans.len() {
            break;
        }
    }
    out
}
fn header(row: &V) -> String {
    let mut title = clean(s(&row["context_title"]));
    if title.is_empty() {
        title = clean(s(&row["context_project"]))
    }
    if title.chars().count() > 80 {
        title = title.chars().take(79).collect::<String>().trim().to_owned() + "…"
    }
    if let Some(month) = s(&row["context_time"]).trim().get(..7).filter(|v| {
        v.bytes().enumerate().all(|(i, b)| {
            if i == 4 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
    }) {
        if !title.is_empty() {
            title += " · "
        }
        title += month;
    }
    if title.is_empty() {
        title
    } else {
        format!("[{title}] ")
    }
}
fn generation(t: &V) -> String {
    let mut f = vec![
        "declared-surfaces-v2".to_owned(),
        "chunk-policy-v2".into(),
        s(&t["name"]).into(),
        s(&t["id_column"]).into(),
        "per-column".into(),
    ];
    f.extend(strings(t, "text_columns"));
    let h = &t["chunking"];
    if h["max_chars"].is_number() || h["overlap_chars"].is_number() {
        let size = h["max_chars"].as_u64().unwrap_or(4000);
        let overlap = h["overlap_chars"].as_u64().unwrap_or(400);
        f.extend([
            "chars".to_string(),
            size.to_string(),
            if overlap < size { overlap } else { 0 }.to_string(),
        ])
    } else {
        f.extend(["tokens", "250", "100"].map(str::to_string))
    }
    fingerprint(f)
}
fn stamp(p: &Path) -> Result<String> {
    let mut file = File::open(p)?;
    let m = file.metadata()?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash)?;
    Ok(format!(
        "{}:{}:{:x}",
        m.len(),
        m.mtime() * 1_000_000_000 + m.mtime_nsec(),
        hash.finalize()
    ))
}
pub(super) fn counts(
    [walked, added, updated, removed, unchanged, sources, chunks]: [usize; 7],
) -> V {
    json!({"sources_walked":walked,"added":added,"updated":updated,"removed":removed,"unchanged":unchanged,"sources":sources,"chunks":chunks})
}
// A closed WAL database has no -wal file, and ro_uri then opens it immutable,
// without locks. Hold one mode=ro connection for the whole pass: it brings the
// WAL into being and keeps a writer from removing it on close, so each later
// reader gets its own WAL snapshot. It holds no transaction, so checkpoints
// still run. None means that the source cannot be read while it is written.
fn hold_wal(path: &Path, row: &V) -> Option<Connection> {
    if row["plugin"] != "roca-corpus" {
        return None;
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    db.busy_timeout(std::time::Duration::from_secs(2)).ok()?;
    db.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))
        .ok()?;
    let mode: String = db.query_row("PRAGMA journal_mode", [], |r| r.get(0)).ok()?;
    (mode == "wal" && status::suffixed(path, "-wal").exists()).then_some(db)
}
fn metadata(conn: &Connection, key: &str) -> Result<String> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key=?", [key], |r| r.get(0))
        .optional()?
        .unwrap_or_default())
}
// Read both fields before comparing the configured model. A malformed
// dimensions value is a corrupt index, even when its model is also stale.
pub(super) fn index_meta(conn: &Connection) -> Result<(String, usize)> {
    let model = metadata(conn, "model").map_err(|e| format!("read index model: {e}"))?;
    let text = metadata(conn, "dimensions").map_err(|e| format!("read index dimensions: {e}"))?;
    let dimensions = if text.is_empty() {
        0
    } else {
        text.parse()
            .map_err(|e| format!("index dimensions {text:?} is not a number: {e}"))?
    };
    Ok((model, dimensions))
}
#[path = "legacy.rs"]
mod legacy;
#[path = "schedule.rs"]
mod schedule;
use schedule::{Batch, Vectors};
#[cfg(all(test, unix))]
fn index(
    dir: &Directories,
    db: &(impl Reader + ?Sized),
    row: &V,
    source: &str,
    embed: impl Fn(&str, &[String]) -> std::result::Result<Vec<Vec<f32>>, String>,
    model: &str,
    rebuild: bool,
    install: bool,
) -> Result<[usize; 7]> {
    scan(
        dir,
        db,
        row,
        source,
        model,
        rebuild,
        install,
        |b| Ok(embed(model, &b.texts)?),
        || Ok(()),
    )
}
fn scan(
    dir: &Directories,
    db: &(impl Reader + ?Sized),
    row: &V,
    source: &str,
    model: &str,
    rebuild: bool,
    install: bool,
    embed: impl Fn(Batch) -> Result<Vectors>,
    pulse: impl Fn() -> Result<()>,
) -> Result<[usize; 7]> {
    let path = status::source_path(dir, row);
    let side = status::sidecar(&path);
    let owner = status::owner(row);
    let lock_path = status::suffixed(&side, ".index.lock");
    let lock = roca::index_lock::open(&lock_path)?;
    lock.try_lock().map_err(|_| {
        format!(
            "vector index is busy; another ingest holds {}",
            lock_path.display()
        )
    })?;
    if side.is_symlink() {
        return Err("vector sidecar must be a regular file".into());
    }
    let held = hold_wal(&path, row);
    let before = status::marker(&path).ok_or("cannot stat vector source")?;
    let contract = status::contract(row);
    let mut conn = Connection::open(&side)?;
    if install {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
    }
    let tx = conn.transaction()?;
    tx.execute_batch("DROP TABLE IF EXISTS census; DROP TABLE IF EXISTS census_totals")?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY,value TEXT NOT NULL)")?;
    let saved = metadata(&tx, "owner")?;
    if saved != owner && (!saved.is_empty() || !metadata(&tx, "model")?.is_empty()) {
        return Err(format!("vector sidecar owner is {saved}, want {owner}").into());
    }
    let (configured, _) = index_meta(&tx)?;
    if !configured.is_empty() && configured != model && !rebuild {
        return Err("configured vector model does not match the index".into());
    }
    let schema = include_str!("schema.sql")
        .split("CREATE TABLE \"embeddings_info\"")
        .next()
        .unwrap()
        .replace("CREATE TABLE ", "CREATE TABLE IF NOT EXISTS ")
        .replace("CREATE INDEX ", "CREATE INDEX IF NOT EXISTS ");
    tx.execute_batch(&schema)?;
    tx.execute_batch("CREATE VIRTUAL TABLE IF NOT EXISTS embeddings USING vec0(embedding float[768] distance_metric=cosine);
    CREATE VIRTUAL TABLE IF NOT EXISTS ann_embeddings USING vec0(embedding bit[768]);")?;
    let frontier = if source.is_empty() {
        super::frontier::Frontier::read(&path, &tx, row, model, rebuild)?
    } else {
        super::frontier::Frontier::default()
    };
    frontier.prepare(&tx)?;
    let mut old = BTreeMap::new();
    let mut stmt=tx.prepare(if frontier.changed.is_some(){
        "SELECT c.source_kind,c.source_id,c.text_column,c.chunk_index,c.id,c.fingerprint FROM touched t CROSS JOIN chunks c WHERE c.source_kind=t.kind AND c.source_id=t.id AND ?1=''"
    }else{"SELECT source_kind,source_id,text_column,chunk_index,id,fingerprint FROM chunks WHERE ?1='' OR source_kind=?1"})?;
    for item in stmt.query_map([source], |r| {
        Ok((
            (
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ),
            (r.get::<_, i64>(4)?, r.get::<_, String>(5)?),
        ))
    })? {
        let (k, v) = item?;
        old.insert(k, v);
    }
    drop(stmt);
    let aliases = ops_aliases(&path, row, None)?
        .into_iter()
        .map(|(old, new)| (new, old))
        .collect::<BTreeMap<_, _>>();
    let mut stats = [0usize; 7];
    // Publish batches only for a fresh or interrupted installation. An
    // existing complete index must stay atomic on refresh or model change.
    let publish = install
        && metadata(&tx, "completed_generation")?.is_empty()
        && (configured.is_empty() || configured == model)
        && !rebuild;
    let beat = if install {
        File::options()
            .write(true)
            .custom_flags(roca::NOFOLLOW)
            .open(dir.state.join(".worker"))
            .ok()
    } else {
        None
    };
    let progress = || -> Result<()> {
        pulse()?;
        if let Some(f) = &beat {
            f.set_modified(std::time::SystemTime::now())?;
        }
        Ok(())
    };
    for (key, value) in [
        ("schema", "vector-v2"),
        ("model", model),
        ("owner", &owner),
        ("contract", &contract),
        ("dimensions", "768"),
        ("progress_identity", "source-v1"),
        ("version", crate::VERSION),
    ] {
        tx.execute("INSERT OR REPLACE INTO meta VALUES(?,?)", [key, value])?;
    }
    if frontier.changed.is_none() {
        tx.execute(
            "DELETE FROM sources WHERE ?1='' OR source_kind=?1",
            [source],
        )?;
    }
    for t in items(&row["tables"]) {
        let kind = s(&t["name"]);
        if !source.is_empty() && source != kind {
            continue;
        }
        let generation = generation(t);
        let cols = strings(t, "text_columns");
        let ids = frontier.changed.as_ref().and_then(|m| m.get(kind));
        if frontier.changed.is_some() && ids.is_none() {
            continue;
        }
        db.pages(select(row, t, ids), true, |page| {
            let mut todo = vec![];
            let mut records = vec![];
            for r in page {
                let raw = s(&r["source_id"]);
                if raw.is_empty() {
                    continue;
                }
                let time = s(&r["context_time"]);
                let stable = format!("{kind}/{}", escaped(raw));
                let identity = fingerprint(vec![format!("{kind}\0{raw}")]);
                let mut fields = vec![
                    generation.clone(),
                    raw.into(),
                    s(&r["context_title"]).into(),
                    s(&r["context_project"]).into(),
                    time.into(),
                ];
                fields.extend(cols.iter().map(|c| s(&r[c]).to_string()));
                let src_hash = fingerprint(fields);
                let header = header(&r);
                let mut total = 0;
                for col in &cols {
                    let mut loc = json!({"source_id":raw});
                    if !time.is_empty() {
                        loc["created_at"] = time.into()
                    }
                    loc["identity"] = identity.clone().into();
                    loc["text_column"] = col.clone().into();
                    for (pos, window) in windows(s(&r[col]).trim(), t).into_iter().enumerate() {
                        total += 1;
                        let text = format!("{header}{window}");
                        let hash = fingerprint(vec![generation.clone(), col.clone(), text.clone()]);
                        let key = (kind.to_owned(), stable.clone(), col.clone(), pos as i64);
                        let prev = old.remove(&key).or_else(|| {
                            if kind != "memories" {
                                return None;
                            }
                            let alias = aliases.get(raw)?;
                            old.remove(&(
                                kind.to_owned(),
                                format!("memories/{}", escaped(alias)),
                                col.clone(),
                                pos as i64,
                            ))
                        });
                        if kind == "memories" && aliases.contains_key(raw)
                            && let Some((id, _)) = &prev
                        {
                            tx.execute(
                                "UPDATE chunks SET source_id=? WHERE id=? AND source_id<>?",
                                params![stable, id, stable],
                            )?;
                        }
                        if prev.as_ref().is_some_and(|(_, v)| v == &hash) && !rebuild {
                            stats[4] += 1;
                            tx.execute(
                                "UPDATE chunks SET source_fingerprint=?,locator=? WHERE id=?",
                                params![src_hash, wire(&loc), prev.unwrap().0],
                            )?;
                        } else {
                            todo.push((
                                key,
                                hash,
                                src_hash.clone(),
                                wire(&loc),
                                text,
                                prev.map(|v| v.0),
                                time.to_owned(),
                                header.is_empty().then_some(pos as i64),
                            ))
                        }
                    }
                }
                if total > 0 {
                    stats[0] += 1;
                    stats[5] += 1;
                    stats[6] += total;
                    records.push((kind, stable, raw.to_owned(), src_hash, total))
                }
            }
            for batch in todo.chunks(64) {
                let texts = batch
                    .iter()
                    .map(|v| format!("search_document: {}", v.4))
                    .collect::<Vec<_>>();
                let vectors = embed(Batch{when:batch[0].6.clone(),kind:kind.to_owned(),texts,positions:batch.iter().map(|r|r.7).collect()})?;
                if vectors.len()!=batch.len(){return Err("wrong number of embeddings".into())}
                for (((kind, stable, col, pos), hash, src_hash, loc, _, prev, ..), vector) in
                    batch.iter().zip(vectors)
                {
                    let id = if let Some(id) = prev {
                        tx.execute("UPDATE chunks SET fingerprint=?,source_fingerprint=?,locator=?,updated_at=datetime('now') WHERE id=?",params![hash,src_hash,loc,id])?;
                        for name in ["embeddings", "ann_embeddings"] {
                            tx.execute(&format!("DELETE FROM {name} WHERE rowid=?"), [id])?;
                        }
                        stats[2] += 1;
                        *id
                    } else {
                        tx.execute("INSERT INTO chunks(source_kind,source_id,text_column,chunk_index,fingerprint,source_fingerprint,locator) VALUES(?,?,?,?,?,?,?)",params![kind,stable,col,pos,hash,src_hash,loc])?;
                        stats[1] += 1;
                        tx.last_insert_rowid()
                    };
                    let blob = vector
                        .iter()
                        .flat_map(|v| v.to_le_bytes())
                        .collect::<Vec<_>>();
                    tx.execute(
                        "INSERT INTO embeddings(rowid,embedding) VALUES(?,?)",
                        params![id, blob],
                    )?;
                    tx.execute(
                "INSERT INTO ann_embeddings(rowid,embedding) VALUES(?,vec_quantize_binary(?))",
                params![id, blob],
            )?;
                }

                if publish {
                    // End the write lock between batches. The outer transaction
                    // rolls back only the unfinished batch on interruption.
                    tx.execute_batch("COMMIT; BEGIN")?;
                }
                progress()?;
            }
            for (kind, stable, raw, hash, total) in records {
                tx.execute("INSERT INTO sources(source_kind,source_id,raw_source_id,source_fingerprint,chunk_count) VALUES(?,?,?,?,?)",params![kind,stable,raw,hash,total as i64])?;
            }

            progress()?;
            Ok(())
        })?;
    }
    for (id, _) in old.values() {
        for name in ["embeddings", "ann_embeddings"] {
            tx.execute(&format!("DELETE FROM {name} WHERE rowid=?"), [id])?;
        }
        tx.execute("DELETE FROM chunks WHERE id=?", [id])?;
        stats[3] += 1;
    }
    if frontier.changed.is_some() {
        (stats[5], stats[6]) = tx.query_row(
            "SELECT COUNT(*),COALESCE(SUM(chunk_count),0) FROM sources",
            [],
            |r| Ok((r.get::<_, u32>(0)? as usize, r.get::<_, u32>(1)? as usize)),
        )?;
    }
    frontier.save(&tx)?;
    // Stamp the WAL first. Closing the main file in stamp drops this process's
    // POSIX locks on it, and a closing writer may then remove the WAL.
    let wal = status::suffixed(&path, "-wal");
    let wal = if wal.exists() {
        stamp(&wal)?
    } else {
        "none".into()
    };
    let main = stamp(&path)?;
    let after = status::marker(&path).ok_or("cannot stat vector source")?;
    // Every read came after `before`, so sealing with it is always safe: a
    // write during the pass leaves the status outdated, and the frontier saved
    // above makes the next delta visit it.
    if before != after && held.is_none() {
        return Err("vector source changed during ingest".into());
    }
    let fp = format!("{main}:wal:{wal}:parser:declared-surfaces-v2:{contract}");
    for (key, value) in [
        ("source_marker", &before),
        ("completed_generation", &before),
        ("source_fingerprint", &fp),
        ("completed_sources", &stats[5].to_string()),
        ("completed_chunks", &stats[6].to_string()),
    ] {
        if source.is_empty() {
            tx.execute("INSERT OR REPLACE INTO meta VALUES(?,?)", [key, value])?;
        } else {
            tx.execute("DELETE FROM meta WHERE key=?", [key])?;
        }
    }
    tx.commit()?;
    Ok(stats)
}
pub fn ingest(
    dir: &Directories,
    db: &str,
    args: &mut Vec<String>,
    as_json: bool,
    install: bool,
) -> Result<[usize; 7]> {
    register();
    let start = Instant::now();
    let registry = status::registry(&dir.root.join("vector-registry.json"))?;
    if !install
        && !registry
            .iter()
            .any(|row| status::sidecar(&status::source_path(dir, row)).exists())
    {
        return Err("vector search is not initialized; run `roca vector install`".into());
    }
    let source = crate::option(args, "--source")?.unwrap_or_default();
    let model = crate::option(args, "--model")?
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| setup::MODEL.into());
    let rebuild = crate::flag(args, "--reembed");
    let engine = Native::new(db, Policy::writer(rebuild || install, args));
    let mut sum = [0; 7];
    let mut databases = vec![];
    let rows = registry
        .into_iter()
        .filter(|row| {
            source.is_empty() || items(&row["tables"]).iter().any(|t| t["name"] == source)
        })
        .collect::<Vec<_>>();
    let legacy = legacy::Legacy::open(dir, &model, install && source.is_empty(), rebuild)?;
    let attempt = schedule::run(
        &rows,
        |row, job| {
            scan(
                dir,
                db,
                row,
                &source,
                &model,
                rebuild,
                install,
                |b| job.send(b),
                || job.pulse(),
            )
        },
        |row, b| {
            legacy::embed(legacy.as_ref(), row, b, |texts| {
                Ok(engine.embed(&model, texts, "ingest")?)
            })
        },
        |owner| {
            if install {
                schedule::activity(&dir.state, owner, engine.accelerated())
            } else {
                Ok(())
            }
        },
    );
    #[cfg(unix)]
    if install
        && attempt.is_err()
        && let Some(trap) = engine.trap()
    {
        return Err(trap.into());
    }
    for (row, stats) in rows.iter().zip(attempt?) {
        for (i, n) in stats.iter().enumerate() {
            sum[i] += n;
        }
        databases.push(json!({"owner":status::owner(row),"counts":counts(stats)}));
    }
    if let Some(old) = legacy {
        old.retire(dir, &rows)?;
    }
    if !source.is_empty() && databases.is_empty() {
        return Err(format!("unknown vector source {source:?}").into());
    }
    let mode = if rebuild { "reembed" } else { "delta" };
    if as_json {
        println!(
            "{:#}",
            json!({"counts":counts(sum),"databases":databases,"elapsed_ms":start.elapsed().as_millis(),"mode":mode,"model":model,"source":source})
        );
    } else if !install {
        let label = if source.is_empty() {
            String::new()
        } else {
            format!(" ({source})")
        };
        println!(
            "vector {mode}{label}: {} added · {} updated · {} removed · {} unchanged\n  sources: {} · chunks: {} · model: {model}",
            sum[1], sum[2], sum[3], sum[4], sum[5], sum[6]
        );
    }
    Ok(sum)
}
// Read only identity mappings here. Content still comes from the host
// reader, including the current permission and column checks.
fn ops_aliases(
    path: &Path,
    row: &V,
    wanted: Option<&HashSet<&str>>,
) -> Result<BTreeMap<String, String>> {
    let mut aliases = BTreeMap::new();
    if row["plugin"] != "roca-ops"
        || !items(&row["tables"])
            .iter()
            .any(|t| t["name"] == "memories")
    {
        return Ok(aliases);
    }
    let db = status::open_reader(path)?;
    for (present, mapping) in [
        (
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('memories') WHERE name='legacy_id')",
            "SELECT legacy_id,id FROM memories WHERE legacy_id IS NOT NULL AND legacy_id<>id",
        ),
        (
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='memory_id_remaps')",
            "SELECT old_id,canonical_id FROM memory_id_remaps WHERE old_id<>canonical_id",
        ),
    ] {
        if !db.query_row(present, [], |r| r.get::<_, bool>(0))? {
            continue;
        }
        let mut sql = mapping.to_owned();
        if let Some(ids) = wanted {
            let digits = ids
                .iter()
                .filter_map(|id| id.parse::<i64>().ok())
                .map(|id| id.to_string())
                .collect::<Vec<_>>();
            if digits.is_empty() {
                break;
            }
            let col = if mapping.contains("legacy_id") {
                "legacy_id"
            } else {
                "old_id"
            };
            sql += &format!(" AND {col} IN ({})", digits.join(","));
        }
        let mut stmt = db.prepare(&sql)?;
        for pair in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?.to_string(),
                r.get::<_, i64>(1)?.to_string(),
            ))
        })? {
            let (old, new) = pair?;
            aliases.insert(old, new);
        }
    }
    Ok(aliases)
}
fn nearest(
    path: &Path,
    conn: &Connection,
    db: &(impl Reader + ?Sized),
    row: &V,
    vector: &[f32],
    limit: usize,
) -> Result<Vec<V>> {
    let blob = vector
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect::<Vec<_>>();
    let mut stmt=conn.prepare("WITH candidates AS (SELECT rowid FROM ann_embeddings WHERE embedding MATCH vec_quantize_binary(?) AND k = ?)
    SELECT c.source_kind,c.source_id,c.locator,vec_distance_cosine(e.embedding,?) AS distance
    FROM candidates a JOIN embeddings e ON e.rowid=a.rowid JOIN chunks c ON c.id=a.rowid ORDER BY distance")?;
    let mut candidates = vec![];
    let mut seen = HashSet::new();
    let tables = items(&row["tables"]);
    for k in [limit * 8, 800] {
        candidates.clear();
        seen.clear();
        let mut undeclared = false;
        let mut found = stmt.query(params![blob, k as i64, blob])?;
        while let Some(r) = found.next()? {
            let kind: String = r.get(0)?;
            let Some(t) = tables.iter().find(|t| t["name"] == kind) else {
                undeclared = true;
                continue;
            };
            let stable: String = r.get(1)?;
            if !seen.insert((kind.clone(), stable.clone())) {
                continue;
            }
            let loc: V = serde_json::from_str(&r.get::<_, String>(2)?)?;
            let id = s(&loc["source_id"]);
            if !s(&loc["identity"]).is_empty()
                && loc["identity"] != fingerprint(vec![format!("{kind}\0{id}")])
            {
                continue;
            }
            let score = 1. - r.get::<_, f64>(3)?;
            candidates.push(json!({"rank":0,"score":score,"database":row["database"],"table":kind,"id":id,"source":kind,"source_id":stable,"text":"","alias":row["alias"],"id_column":t["id_column"],"text_columns":t["text_columns"]}));
        }
        if !undeclared {
            break;
        }
    }
    if row["plugin"] == "roca-ops" {
        let ids = candidates
            .iter()
            .filter(|v| v["table"] == "memories")
            .map(|v| s(&v["id"]))
            .collect();
        let aliases = ops_aliases(path, row, Some(&ids))?;
        for hit in &mut candidates {
            if hit["table"] == "memories"
                && let Some(current) = aliases.get(s(&hit["id"]))
            {
                hit["id"] = current.clone().into();
            }
        }
    }
    let mut branches = vec![];
    for table in tables {
        let kind = s(&table["name"]);
        let ids = candidates
            .iter()
            .take(limit + 31)
            .filter(|r| r["table"] == kind)
            .map(|r| literal(s(&r["id"])))
            .collect::<Vec<_>>()
            .join(",");
        if ids.is_empty() {
            continue;
        }
        let id = q(s(&table["id_column"]));
        for col in strings(table, "text_columns") {
            branches.push(format!("SELECT {} AS source_kind,CAST({id} AS TEXT) AS source_id,{} AS column_name,CAST({} AS TEXT) AS column_text FROM {}.{} WHERE {id} IN ({ids})",literal(kind),literal(&col),q(&col),q(s(&row["alias"])),q(kind)));
        }
    }
    if branches.is_empty() {
        return Ok(vec![]);
    }
    let mut grouped = BTreeMap::new();
    for entry in rows(db, branches.join(" UNION ALL "), false)? {
        let key = (
            s(&entry["source_kind"]).to_owned(),
            s(&entry["source_id"]).to_owned(),
            s(&entry["column_name"]).to_owned(),
        );
        grouped.insert(key, s(&entry["column_text"]).trim().to_owned());
    }
    let mut hits = vec![];
    let mut misses = 0;
    for mut hit in candidates {
        let kind = s(&hit["table"]);
        let id = s(&hit["id"]);
        let sep = if kind == "sessions" { "\n" } else { "\n\n" };
        let text = strings(&hit, "text_columns")
            .into_iter()
            .filter_map(|col| grouped.get(&(kind.to_owned(), id.to_owned(), col)))
            .filter(|v| !v.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(sep);
        if text.is_empty() {
            misses += 1;
            if misses >= 32 {
                break;
            }
            continue;
        }
        hit["text"] = text.into();
        hits.push(hit);
        if hits.len() == limit {
            break;
        }
    }
    Ok(hits)
}
fn finish(hits: &mut Vec<V>, k: usize, expand: bool) {
    hits.sort_by(|a, b| {
        b["score"]
            .as_f64()
            .unwrap()
            .total_cmp(&a["score"].as_f64().unwrap())
            .then_with(|| {
                ["database", "table", "id"]
                    .map(|f| s(&a[f]))
                    .cmp(&["database", "table", "id"].map(|f| s(&b[f])))
            })
    });
    let mut seen = HashSet::new();
    hits.retain(|v| seen.insert(["database", "table", "id"].map(|key| s(&v[key]).to_owned())));
    if !expand {
        hits.truncate(k)
    }
    for (i, hit) in hits.iter_mut().enumerate() {
        hit["rank"] = (i + 1).into()
    }
}
pub fn query(
    dir: &Directories,
    db: &(impl Reader + ?Sized),
    req: &V,
    scope: V,
    embed: impl Fn(&str, &[String]) -> std::result::Result<Vec<Vec<f32>>, String>,
) -> Result<V> {
    register();
    let registry = status::registry(&dir.root.join("vector-registry.json"))?;
    let k = match req["k"].as_i64() {
        None | Some(0) => 10,
        Some(n @ 1..=100) => n as usize,
        _ => return Err("k must be between 1 and 100".into()),
    };
    let expand = req["expand_templates"] == true;
    let inputs = prompts(req)?;
    let mut notices = strings(&scope, "warnings");
    let mut groups = BTreeMap::new();
    let mut visited = HashSet::new();
    for selected in items(&scope["selected"]) {
        let name = s(&selected["database"]);
        let Some(row) = registry.iter().find(|r| {
            r["database"] == name
                && (selected["source"] == format!("plugin:{}", s(&r["plugin"]))
                    || selected["source"] == format!("plugin:{}", status::owner(r)))
        }) else {
            notices.push(format!(
                "database {name} has no vector declaration; continuing with FTS-only"
            ));
            continue;
        };
        let owner = status::owner(row);
        if !visited.insert(owner.clone()) {
            continue;
        }
        let side = status::sidecar(&status::source_path(dir, row));
        if side.is_file() {
            let conn = status::open_reader(&side)?;
            if let Ok(model) = metadata(&conn, "model")
                && !model.is_empty()
                && let Ok(dim) = metadata(&conn, "dimensions")?.parse::<usize>()
                && dim > 0
            {
                let stored = metadata(&conn, "owner")?;
                if stored != owner {
                    return Err(format!("vector sidecar owner is {stored}, want {owner}").into());
                }
                groups
                    .entry(model)
                    .or_insert_with(Vec::new)
                    .push((row, conn, dim));
                continue;
            }
        }
        notices.push(format!(
            "database {name} has no ready vector sidecar; continuing with FTS-only"
        ));
    }
    let mixed = groups.len() > 1;
    let mut out = json!({"databases":scope["databases"]});
    if mixed {
        notices.push("selected sidecars use mixed embedding models; scores are returned per database and are not merged".into())
    } else if let Some(model) = groups.keys().next() {
        out["model"] = model.clone().into()
    }
    out["mixed_models"] = mixed.into();
    let (mut executed, mut hits, mut results) = (false, vec![], vec![]);
    for (model, targets) in groups {
        let vectors = embed(&model, &inputs);
        for (row, conn, dim) in targets {
            let name = s(&row["database"]);
            let vectors = match &vectors {
                Ok(v) => v,
                Err(reason) => {
                    notices.push(format!("embedding model {model} is unavailable for database {name}; continuing with FTS-only: {reason}"));
                    continue;
                }
            };
            if dim != vectors[0].len() {
                notices.push(format!("database {name} expects {dim}-dimensional model {model}; continuing with FTS-only"));
                continue;
            }
            let mut list = vec![];
            for vector in vectors {
                let mut found = nearest(&status::source_path(dir, row), &conn, db, row, vector, k)?;
                let floor = req["min_score"].as_f64().unwrap_or_default();
                if expand && floor > 0. {
                    found.retain(|r| r["score"].as_f64().unwrap() >= floor)
                }
                list.extend(found);
                executed = true;
            }
            if mixed {
                finish(&mut list, k, expand);
                results.push(json!({"database":name,"model":model,"results":list}));
            } else {
                hits.extend(list)
            }
        }
    }
    finish(&mut hits, k, expand);
    out["vector_executed"] = executed.into();
    out["results"] = hits.into();
    if !results.is_empty() {
        out["database_results"] = results.into()
    }
    out["notices"] = notices.into();
    Ok(out)
}

fn prompts(req: &V) -> Result<Vec<String>> {
    let text = s(&req["query"]).trim();
    if text.is_empty() {
        return Err("semantic query is empty".into());
    }
    let mut inputs = vec![format!("search_query: {text}")];
    let expand = req["expand_templates"] == true;
    if expand {
        let mut templates = strings(req, "templates");
        if templates.is_empty() {
            templates = [
                "qué se habló sobre: %s",
                "cómo afectó %s",
                "what was discussed about %s",
            ]
            .map(str::to_string)
            .to_vec()
        }
        for t in templates {
            let v = format!("search_query: {}", t.replace("%s", text).trim());
            if !inputs.contains(&v) {
                inputs.push(v)
            }
        }
    }
    Ok(inputs)
}

#[cfg(test)]
#[path = "../../../tests/port/federation.rs"]
mod contract;
