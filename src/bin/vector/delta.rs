//! Targeted session indexing against the read-only core cursor protocol.
use super::{setup, status};
use regex::Regex;
use roca::platform::fs::OpenOptionsExt;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    env,
    fs::File,
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::{
        LazyLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const NOT_READY: &str = "vector search is not initialized; run `roca vector install`";
const PROJECT: &str = "CASE WHEN json_valid(COALESCE(metadata,'')) THEN CASE WHEN json_type(metadata,'$.project_name')='text' THEN COALESCE(json_extract(metadata,'$.project_name'),'') ELSE '' END ELSE '' END";
static CURSOR: AtomicU64 = AtomicU64::new(1);
static CLEANUP: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
    r#""(?:\\.|[^"\\])*"\s*:\s*(?:"(?:\\.|[^"\\])*"|true|false|null|-?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?)"#,
    r#""(?:\\.|[^"\\])*"\s*:"#,
    r"(?i)(?:\b[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}\b|\b(?:ses(?:sion)?[_:-])?[0-9A-HJKMNP-TV-Z]{26}\b|\bg-p-[a-z0-9_-]+\b|\b(?:md5|sha-?(?:1|224|256|384|512))[:=_-][0-9a-f]{7,}\b)"
].iter().map(|s|Regex::new(s).unwrap()).collect()
});

fn is_path(token: &str) -> bool {
    if token.contains('\\') {
        return true;
    }
    let Some((a, b)) = token.split_once('/') else {
        return false;
    };
    if matches!(
        token.to_ascii_lowercase().as_str(),
        "and/or"
            | "before/after"
            | "client/server"
            | "human/agent"
            | "input/output"
            | "left/right"
            | "on/off"
            | "parent/child"
            | "pass/fail"
            | "producer/consumer"
            | "read/write"
            | "request/response"
            | "source/target"
            | "up/down"
            | "yes/no"
    ) {
        return false;
    }
    !(1..=4).contains(&a.len())
        || !(1..=4).contains(&b.len())
        || !a.bytes().all(|ch| ch.is_ascii_uppercase())
        || !b
            .bytes()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit())
}

pub(super) fn clean(mut text: &str) -> String {
    let mut value = String::new();
    while let Some(start) = text.find(['{', '[']) {
        value.push_str(&text[..start]);
        text = &text[start..];
        let mut stream = serde_json::Deserializer::from_str(text).into_iter::<Value>();
        if matches!(stream.next(), Some(Ok(_))) {
            value.push(' ');
            text = &text[stream.byte_offset()..];
        } else {
            value.push(text.as_bytes()[0] as char);
            text = &text[1..];
        }
    }
    value.push_str(text);
    for regex in CLEANUP.iter() {
        value = regex.replace_all(&value, " ").to_string()
    }
    let mut words = Vec::new();
    for word in value.split_whitespace() {
        let candidate = word.trim_matches(|c| "\"'()[]{}<>,;:!?.".contains(c));
        if is_path(candidate) {
            break;
        }
        let raw = candidate
            .strip_prefix("0x")
            .or_else(|| candidate.strip_prefix("0X"))
            .unwrap_or(candidate);
        if candidate.is_empty()
            || (raw.len() >= 7
                && raw.bytes().all(|c| c.is_ascii_hexdigit())
                && (raw.len() >= 8 || raw.bytes().any(|c| c.is_ascii_digit())))
        {
            continue;
        }
        words.push(word);
    }
    words.join(" ")
}
pub(super) fn escaped(session: &str) -> String {
    session
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~$&+:=@".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}
pub(super) fn wire(value: &Value) -> String {
    value
        .to_string()
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}
fn field<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
fn read_sessions(db: &str, initial: bool) -> Result<Vec<Value>> {
    let exe = env::var_os("ROCA_VECTOR_ROCA_BINARY")
        .filter(|s| !s.is_empty())
        .ok_or("roca executable is required")?;
    let mut cmd = Command::new(exe);
    cmd.arg("--json");
    if !db.is_empty() {
        cmd.args(["--db-path", db]);
    }
    let mut child = cmd
        .arg("_vector-reader")
        .env("ROCA_READ_ONLY", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut query = |request: Value| -> Result<Vec<Value>> {
        writeln!(input, "{}", wire(&request))?;
        input.flush()?;
        let mut raw = String::new();
        output.read_line(&mut raw)?;
        let mut decoded: Value = serde_json::from_str(&raw)?;
        if let Some(message) = decoded["error"].as_str() {
            return Err(message.into());
        }
        Ok(decoded["result"]["rows"]
            .as_array_mut()
            .map(std::mem::take)
            .unwrap_or_default())
    };
    let result = (|| -> Result<Vec<Value>> {
        if initial {
            let body = format!(
                "trim(COALESCE(title,'') || CASE WHEN COALESCE(title,'')<>'' AND {PROJECT}<>'' THEN char(10) ELSE '' END || {PROJECT})"
            );
            let count = format!(
                "CASE WHEN {body}='' THEN 0 WHEN length({body})<=4000 THEN 1 ELSE 1+((length({body})-4000+3600-1)/3600) END"
            );
            let sql = format!(
                "SELECT COALESCE(SUM({count}),0) AS total FROM plugin_roca_corpus.sessions WHERE COALESCE(title,'')<>'' OR {PROJECT}<>''"
            );
            let rows = query(json!({"sql":sql,"timeout_ms":0}))?;
            if rows.len() != 1 || !rows[0]["total"].is_i64() {
                return Err("invalid session count".into());
            }
        }
        let sql = format!(
            "SELECT session_id,COALESCE(title,'') AS title,\n\t\t\t\t\t{PROJECT} AS project_name, COALESCE(started_at,'') AS occurred_at FROM plugin_roca_corpus.sessions\n\t\t\t\t\tWHERE (COALESCE(title,'') <> '' OR {PROJECT} <> '')\n\t\t\t\t\tORDER BY COALESCE(started_at,'') DESC, session_id DESC"
        );
        let cursor = CURSOR.fetch_add(1, Ordering::Relaxed).to_string();
        let mut request = json!({"cursor":cursor,"sql":sql});
        let mut rows = vec![];
        loop {
            let page = query(request)?;
            let count = page.len();
            rows.extend(page);
            if count < 500 {
                break;
            }
            request = json!({"cursor":cursor});
        }
        Ok(rows)
    })();
    drop(input);
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    if result.is_ok() && !status.success() {
        return Err(format!("roca reader: {status}").into());
    }
    result
}
type Key = (String, String, i64);
struct Chunk {
    key: Key,
    hash: String,
    locator: String,
    text: String,
}
fn expand(row: &Value) -> Result<Vec<Chunk>> {
    let session = field(row, "session_id");
    if session.is_empty() {
        return Err("decode core sessions: session_id is empty".into());
    }
    let title = clean(field(row, "title"));
    let project = clean(field(row, "project_name"));
    let text = [title.as_str(), project.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let identity = status::fingerprint(vec![format!("sessions\0\0\0\0{text}")]);
    let source = format!("sessions/{}/{identity}", escaped(session));
    let mut context = if title.is_empty() {
        project.clone()
    } else {
        title.clone()
    };
    if context.chars().count() > 80 {
        context = context
            .chars()
            .take(79)
            .collect::<String>()
            .trim()
            .to_string()
            + "…"
    }
    let date = field(row, "occurred_at").trim();
    if let Some(month) = date.get(..7).filter(|d| {
        d.as_bytes()[4] == b'-'
            && d.bytes()
                .enumerate()
                .all(|(i, v)| i == 4 || v.is_ascii_digit())
    }) {
        if !context.is_empty() {
            context.push_str(" · ")
        }
        context.push_str(month);
    }
    let header = if context.is_empty() {
        String::new()
    } else {
        format!("[{context}] ")
    };
    let mut result = vec![];
    for (column, body) in [("title", title), ("project", project)] {
        let tokens = body.split_whitespace().collect::<Vec<_>>();
        let locator = wire(&json!({"session_id":session,"identity":identity,"text_column":column}));
        for (index, start) in (0..tokens.len()).step_by(150).enumerate() {
            let end = (start + 250).min(tokens.len());
            let text = format!("{header}{}", tokens[start..end].join(" "));
            let hash = status::fingerprint(vec![
                "sessions-human-v2".into(),
                column.into(),
                text.clone(),
            ]);
            result.push(Chunk {
                key: (source.clone(), column.into(), index as i64),
                hash,
                locator: locator.clone(),
                text,
            });
            if end == tokens.len() {
                break;
            }
        }
    }
    Ok(result)
}

// Only an empty, newly allocated database receives the vec0 declarations.
// SQLite preserves them for clients which load the vec0 extension.
fn create(db: &Connection, model: &str, dims: usize) -> Result<()> {
    if db.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    })? != 0
    {
        return Err("vector schema is not empty".into());
    }
    db.execute_batch(include_str!("schema.sql"))?;
    db.execute(
        "INSERT INTO meta VALUES ('schema','vector-v2'),('model',?),('dimensions',?)",
        params![model, dims.to_string()],
    )?;
    for (name, shape) in [
        (
            "embeddings",
            format!("float[{dims}] distance_metric=cosine"),
        ),
        ("ann_embeddings", format!("bit[{dims}]")),
    ] {
        let sql = format!("CREATE VIRTUAL TABLE {name} USING vec0(embedding {shape})");
        db.execute_batch("PRAGMA writable_schema=ON")?;
        let inserted = db.execute(
            "INSERT INTO sqlite_master(type,name,tbl_name,rootpage,sql) VALUES('table',?1,?1,0,?2)",
            params![name, sql],
        );
        db.execute_batch("PRAGMA writable_schema=OFF")?;
        inserted?;
        db.execute_batch(&format!("INSERT INTO {name}_info VALUES ('CREATE_VERSION','v0.1.6'),('CREATE_VERSION_MAJOR',0),('CREATE_VERSION_MINOR',1),('CREATE_VERSION_PATCH',6)"))?;
    }
    Ok(())
}

fn amend(db: &Connection, id: i64, vector: Option<&[f32]>) -> Result<()> {
    for name in ["embeddings", "ann_embeddings"] {
        let (chunk, slot) = db.query_row(
            &format!("SELECT chunk_id,chunk_offset FROM {name}_rowids WHERE rowid=?"),
            [id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )?;
        if !(0..1024).contains(&slot) {
            return Err("invalid vector slot".into());
        }
        let slot = slot as usize;
        if let Some(vector) = vector {
            let data: Vec<u8> = if name == "embeddings" {
                vector.iter().flat_map(|x| x.to_le_bytes()).collect()
            } else {
                vector
                    .chunks_exact(8)
                    .map(|parts| {
                        parts
                            .iter()
                            .enumerate()
                            .fold(0u8, |b, (i, &x)| b | (((x > 0.0) as u8) << i))
                    })
                    .collect()
            };
            let mut blob = db.query_row(
                &format!("SELECT vectors FROM {name}_vector_chunks00 WHERE rowid=?"),
                [chunk],
                |r| r.get::<_, Vec<u8>>(0),
            )?;
            if blob.len() != data.len() * 1024 {
                return Err("invalid vector dimensions".into());
            }
            blob[slot * data.len()..(slot + 1) * data.len()].copy_from_slice(&data);
            db.execute(
                &format!("UPDATE {name}_vector_chunks00 SET vectors=? WHERE rowid=?"),
                params![blob, chunk],
            )?;
        } else {
            let mut bits = db.query_row(
                &format!("SELECT validity FROM {name}_chunks WHERE chunk_id=?"),
                [chunk],
                |r| r.get::<_, Vec<u8>>(0),
            )?;
            if bits.len() != 128 {
                return Err("invalid vector bitmap".into());
            }
            bits[slot / 8] &= !(1u8 << (slot % 8));
            db.execute(
                &format!("UPDATE {name}_chunks SET validity=? WHERE chunk_id=?"),
                params![bits, chunk],
            )?;
            db.execute(&format!("DELETE FROM {name}_rowids WHERE rowid=?"), [id])?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../../tests/native/targeted.rs"]
mod tests;
fn ingest(dir: &setup::Directories, db: &str, args: &mut Vec<String>, as_json: bool) -> Result<()> {
    setup::check_claim(&dir.state)?;
    if dir.root.join("vector-registry.json").exists() {
        return crate::federation::ingest(dir, db, args, as_json, false).map(|_| ());
    }
    let source = crate::option(args, "--source")?.unwrap_or_default();
    let reembed = crate::flag(args, "--reembed");
    let path = dir.state.join("vector.db");
    if source != "sessions" || !path.is_file() || dir.root.join("vector-registry.json").exists() {
        return Err(NOT_READY.into());
    }
    let lock_path = dir.state.join("vector.db.index.lock");
    let lock = File::options()
        .create(true)
        .truncate(false)
        .mode(0o600)
        .write(true)
        .open(&lock_path)?;
    if lock.try_lock().is_err() {
        return Err(format!(
            "vector index is busy; another ingest holds {}",
            lock_path.display()
        )
        .into());
    }
    let started = Instant::now();
    let mut conn = Connection::open(&path)?;
    let empty = conn.query_row("SELECT count(*) FROM sqlite_schema", [], |r| {
        r.get::<_, i64>(0)
    })? == 0;
    let mut old = BTreeMap::<Key, (i64, String)>::new();
    let mut dims = 0usize;
    let mut model = crate::option(args, "--model")?.unwrap_or_default();
    if !empty {
        let saved: String =
            conn.query_row("SELECT value FROM meta WHERE key='model'", [], |r| r.get(0))?;
        if !model.is_empty() && model != saved {
            return Err("configured vector model does not match the index".into());
        }
        model = saved;
        dims = conn
            .query_row("SELECT value FROM meta WHERE key='dimensions'", [], |r| {
                r.get::<_, String>(0)
            })?
            .parse()?;
        let mut existing=conn.prepare("SELECT source_id,text_column,chunk_index,id,fingerprint FROM chunks WHERE source_kind='sessions'")?;
        for item in existing.query_map([], |r| {
            Ok(((r.get(0)?, r.get(1)?, r.get(2)?), (r.get(3)?, r.get(4)?)))
        })? {
            let (key, value) = item?;
            old.insert(key, value);
        }
    }
    if model.is_empty() {
        model = setup::MODEL.to_string()
    }
    let initial = empty
        || conn.query_row("SELECT NOT EXISTS (SELECT 1 FROM chunks)", [], |r| {
            r.get::<_, bool>(0)
        })?;
    let mut changed = Vec::new();
    let mut sources = HashSet::new();
    let mut unchanged = 0;
    for row in read_sessions(db, initial)? {
        for chunk in expand(&row)? {
            sources.insert(chunk.key.0.clone());
            match old.remove(&chunk.key) {
                Some((_, ref hash)) if hash == &chunk.hash => unchanged += 1,
                other => changed.push((chunk, other.map(|v| v.0))),
            }
        }
    }
    let chunks = changed.len() + unchanged;
    let sources = sources.len();
    let (mut added, mut updated) = (0, 0);
    let began = Instant::now();
    let tx = conn.transaction()?;
    let native = crate::engine::Native::new(db, crate::engine::Policy::writer(reembed, args));
    let embed = |model: &str, texts: &[String]| native.embed(model, texts, "ingest");
    for batch in changed.chunks(64) {
        let texts = batch
            .iter()
            .map(|(ch, _)| format!("search_document: {}", ch.text))
            .collect::<Vec<_>>();
        let vectors = embed(&model, &texts)?;
        if vectors.len() != batch.len() {
            return Err("embedding count mismatch".into());
        }
        if dims == 0 {
            dims = vectors[0].len();
            if dims == 0 || dims > 8192 || dims % 8 != 0 {
                return Err("invalid embedding dimensions".into());
            }
            create(&tx, &model, dims)?;
        }
        let mut page = status::compact::Page::new(dims);
        for ((chunk, previous), vector) in batch.iter().zip(vectors) {
            if vector.len() != dims {
                return Err("embedding dimension mismatch".into());
            }
            let (key, column, index) = &chunk.key;
            if let Some(id) = previous {
                tx.execute("UPDATE chunks SET fingerprint=?,source_fingerprint='',locator=?,updated_at=datetime('now') WHERE id=?",params![chunk.hash,chunk.locator,id])?;
                amend(&tx, *id, Some(&vector))?;
                updated += 1;
            } else {
                tx.execute("INSERT INTO chunks(source_kind,source_id,text_column,chunk_index,fingerprint,locator) VALUES('sessions',?,?,?,?,?)",params![key,column,index,chunk.hash,chunk.locator])?;
                let bytes = vector
                    .iter()
                    .flat_map(|n| n.to_le_bytes())
                    .collect::<Vec<_>>();
                page.append(tx.last_insert_rowid(), &bytes, &tx)?;
                added += 1;
            }
        }
        page.flush(&tx)?;
        if !as_json {
            let total = added + updated + unchanged;
            eprint!(
                "\r{}",
                setup::progress(
                    sources as u64,
                    0,
                    total as u64,
                    total as f64 / began.elapsed().as_secs_f64(),
                    0,
                    ""
                )
            );
        }
    }
    let removed = old.len();
    for (id, _) in old.values() {
        amend(&tx, *id, None)?;
        tx.execute(
            "DELETE FROM chunks WHERE id=? AND source_kind='sessions'",
            [id],
        )?;
    }
    tx.commit()?;
    let mode = if reembed { "reembed" } else { "delta" };
    if as_json {
        println!(
            "{:#}",
            json!({"counts":{"sources_walked":0,"added":added,"updated":updated,"removed":removed,"unchanged":unchanged,"sources":sources,"chunks":chunks},
            "databases":null,"elapsed_ms":started.elapsed().as_millis() as u64,"mode":mode,"model":model,"source":source})
        );
    } else {
        if !changed.is_empty() {
            eprint!(
                "\r{}",
                setup::progress(
                    sources as u64,
                    0,
                    chunks as u64,
                    chunks as f64 / began.elapsed().as_secs_f64(),
                    0,
                    ""
                )
            )
        }
        eprintln!();
        println!(
            "vector {mode} ({source}): {added} added · {updated} updated · {removed} removed · {unchanged} unchanged\n  sources: {sources} · chunks: {chunks} · model: {model}"
        );
    }
    Ok(())
}
pub(super) fn run(
    dir: &setup::Directories,
    db: &str,
    args: &mut Vec<String>,
    as_json: bool,
) -> std::result::Result<(), String> {
    ingest(dir, db, args, as_json).map_err(|e| e.to_string())
}
