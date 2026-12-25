//! Compare structure against SQLite itself. Preserve operator additions and
//! take a checked snapshot before any repair of an existing database.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const IDENTITY: [&str; 3] = ["sessions", "memories", "exchanges"];
const SEARCH: &str = include_str!("schema/search.sql");

fn names(db: &Connection) -> rusqlite::Result<BTreeSet<String>> {
    db.prepare("SELECT name FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%'")?
        .query_map([],|r|r.get(0))?.collect()
}
fn affinity(s: &str) -> &'static str {
    let v = s.to_uppercase();
    let has = |keys: &[&str]| keys.iter().any(|key| v.contains(key));
    if has(&["INT"]) {
        "INTEGER"
    } else if has(&["CHAR", "CLOB", "TEXT"]) {
        "TEXT"
    } else if v.is_empty() || has(&["BLOB"]) {
        "BLOB"
    } else if has(&["REAL", "FLOA", "DOUB"]) {
        "REAL"
    } else {
        "NUMERIC"
    }
}
type Column = (&'static str, bool, String, i64);
fn columns(db: &Connection, table: &str) -> rusqlite::Result<BTreeMap<String, Column>> {
    db.prepare(
        "SELECT name,type,\"notnull\",COALESCE(dflt_value,''),pk FROM pragma_table_info(?,'main')",
    )?
    .query_map([table], |r| {
        Ok((
            r.get(0)?,
            (
                affinity(&r.get::<_, String>(1)?),
                r.get(2)?,
                r.get::<_, String>(3)?
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
                r.get(4)?,
            ),
        ))
    })?
    .collect()
}
fn indexes(db: &Connection) -> rusqlite::Result<BTreeMap<String, (String, bool, String)>> {
    db.prepare("SELECT m.name, m.tbl_name, i.\"unique\", (SELECT group_concat(COALESCE(x.name,''),',') FROM pragma_index_xinfo(m.name,'main') x WHERE x.key=1)
                  FROM sqlite_master m JOIN pragma_index_list(m.tbl_name,'main') i ON m.name=i.name WHERE m.type='index' AND i.origin='c'")?
        .query_map([],|r|Ok((r.get(0)?,(r.get(1)?,r.get(2)?,r.get(3)?))))?.collect()
}
pub(super) fn inspect(db: &Connection) -> rusqlite::Result<Value> {
    let reference = Connection::open_in_memory()?;
    reference.execute_batch(include_str!("schema/schema.sql"))?;
    let tables = names(&reference)?;
    let wanted = indexes(&reference)?;
    reference.execute_batch(SEARCH)?;
    let all = names(&reference)?;
    let have = names(db)?;
    let orphans: Vec<_> = have.difference(&all).collect();
    let missing: Vec<_> = IDENTITY
        .iter()
        .copied()
        .filter(|t| !have.contains(*t))
        .collect();
    let mut changes = Vec::new();
    let fresh = have.is_empty();
    if missing.is_empty() || fresh {
        for t in &tables {
            if !have.contains(t) {
                changes.push(json!({"kind":"missing_table","table":t,"detail":format!("the table is missing: {t}"),"repairable":true}));
                continue;
            }
            let actual = columns(db, t)?;
            for (c, (ty, req, default, pk)) in columns(&reference, t)? {
                let (kind, detail, ok) = if let Some((typ, nn, def, key)) = actual.get(&c) {
                    let detail = if ty != *typ {
                        format!("has affinity {typ} and the v1 schema declares it {ty}")
                    } else if req != *nn {
                        format!("has NOT NULL={nn} and the v1 schema declares it {req}")
                    } else if &default != def {
                        format!("has default {def:?} and the v1 schema declares {default:?}")
                    } else if pk != *key {
                        format!(
                            "sits at position {key} of the primary key and the v1 schema puts it at {pk}"
                        )
                    } else {
                        continue;
                    };
                    ("column_mismatch", format!("{t}.{c} {detail}"), false)
                } else {
                    let block = if pk > 0 {
                        "it is a primary key and cannot be added in place"
                    } else if default.is_empty() && req {
                        "it is NOT NULL without a default value"
                    } else if default.contains('(') {
                        "its default value is not constant"
                    } else {
                        ""
                    };
                    let mut detail = format!("ALTER TABLE {t} ADD COLUMN {c} {ty}");
                    if req {
                        detail.push_str(" NOT NULL");
                    }
                    if !default.is_empty() {
                        detail.push_str(&format!(" DEFAULT {default}"));
                    }
                    if !block.is_empty() {
                        detail = format!("the column {t}.{c} is missing: {block}");
                    }
                    ("missing_column", detail, block.is_empty())
                };
                changes.push(
                    json!({"kind":kind,"table":t,"column":c,"detail":detail,"repairable":ok}),
                );
            }
        }
        let actual = indexes(db)?;
        for (name, entry) in &wanted {
            if actual.get(name) == Some(entry) {
                continue;
            }
            let absent = !actual.contains_key(name);
            let detail = if absent {
                format!("the index is missing: {name}")
            } else {
                format!("the index {name} covers different columns or loses its uniqueness")
            };
            changes.push(json!({"kind":if absent{"missing_index"}else{"index_mismatch"},"table":entry.0,"index":name,"detail":detail,"repairable":absent}));
        }
    }
    changes.sort_by(|a, b| a["detail"].as_str().cmp(&b["detail"].as_str()));
    let (verdict, reason) = if fresh {
        ("migratable", "new database: it has no tables yet".into())
    } else if !missing.is_empty() {
        (
            "foreign",
            format!(
                "not a Roca database: the identity tables are missing: {}",
                missing.join(", ")
            ),
        )
    } else if let Some(bad) = changes.iter().find(|d| d["repairable"] != true) {
        (
            "incompatible",
            format!(
                "no safe in-place repair: {}",
                bad["detail"].as_str().unwrap()
            ),
        )
    } else if changes.is_empty() {
        (
            "current",
            "the database is structurally identical to the v1 schema".into(),
        )
    } else {
        (
            "migratable",
            format!(
                "{} differences, all of them with a safe in-place repair",
                changes.len()
            ),
        )
    };
    let mut result =
        json!({"verdict":verdict,"reason":reason,"required_structures":tables.len()+wanted.len()});
    if !changes.is_empty() {
        result["differences"] = json!(changes);
    }
    if !orphans.is_empty() {
        result["orphans"] = json!(orphans);
    }
    result["fresh"] = json!(fresh);
    Ok(result)
}

pub fn schema_status(paths: &Paths, read_only: bool, json: bool) -> Res<()> {
    let c = open(paths, read_only, false)?;
    let v = inspect(&c).map_err(err)?;
    if json {
        crate::capture(&v);
        println!("{v:#}");
    } else {
        println!(
            "verdict: {}\nreason: {}",
            v["verdict"].as_str().unwrap(),
            v["reason"].as_str().unwrap()
        );
        for ch in v["differences"].as_array().into_iter().flatten() {
            println!("  difference: {}", ch["detail"].as_str().unwrap());
        }
        if let Some(a) = v["orphans"].as_array() {
            println!(
                "orphans (reported, not blocking): {}",
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    Ok(())
}

fn backup(db: &Connection, p: &Paths) -> Res<PathBuf> {
    let dir = p.data.join("backups");
    mkdir(&dir)?;
    let dest = dir.join(format!(
        "{}.{}.backup.db",
        p.db.file_stem().unwrap_or_default().to_string_lossy(),
        chrono::Utc::now().format("%Y%m%dT%H%M%SZ")
    ));
    copy_database(db, &dest)?;
    Ok(dest)
}

fn copy_database(db: &Connection, dest: &Path) -> Res<()> {
    if dest.exists() {
        return Err(format!("a backup already exists at {dest:?}"));
    }
    // Only a checked copy may carry the dated name. create_new makes this call
    // the owner of the partial file, so cleanup never removes another one's.
    let temp = dest.with_extension(format!("db.{}.partial", std::process::id()));
    create_new(&temp)?;
    let result = write_checked(db, &temp, dest).and_then(|_| publish(&temp, dest));
    if result.is_err() {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut path = temp.as_os_str().to_owned();
            path.push(suffix);
            let _ = fs::remove_file(path);
        }
    }
    result
}

fn create_new(path: &Path) -> Res<()> {
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .map(drop)
        .map_err(|e| format!("create the backup {path:?}: {e}"))
}

// A rename replaces its target, so claim the name first: a backup that
// appeared during the copy is refused. Hard links would need no claim, but
// not every filesystem has them.
fn publish(temp: &Path, dest: &Path) -> Res<()> {
    create_new(dest)?;
    fs::rename(temp, dest).map_err(|e| {
        let _ = fs::remove_file(dest);
        format!("publish the backup {dest:?}: {e}")
    })
}

fn write_checked(db: &Connection, temp: &Path, dest: &Path) -> Res<()> {
    db.execute("VACUUM INTO ?", [temp.to_string_lossy()])
        .map_err(err)?;
    let saved = connect(temp, false)?;
    if names(&saved).map_err(err)?.contains("sessions_fts") {
        saved
            .execute_batch("INSERT INTO sessions_fts(sessions_fts) VALUES ('rebuild')")
            .map_err(err)?;
    }
    let check = saved
        .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
        .map_err(err)?;
    if check != "ok" {
        return Err(format!("the backup {dest:?} is not whole: {check}"));
    }
    for t in IDENTITY {
        let n = |db: &Connection| {
            db.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .map_err(err)
        };
        if n(&saved)? != n(db)? {
            return Err(format!("verify the backup {dest:?}: changed {t} row count"));
        }
    }
    // The rename moves the main file alone: nothing may stay in the WAL.
    let busy = saved
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
            r.get::<_, i64>(0)
        })
        .map_err(err)?;
    if busy != 0 {
        return Err(format!("the backup {dest:?} is still in use"));
    }
    saved.close().map_err(|(_, e)| err(e))
}

pub(super) fn adopt(db: &Connection, p: &Paths) -> Res<Value> {
    adopt_inspected(db, p, inspect(db).map_err(err)?)
}

fn adopt_inspected(db: &Connection, p: &Paths, mut status: Value) -> Res<Value> {
    // Another connection can drop a required index after the initial inspection.
    if status["verdict"] == "current" {
        status = inspect(db).map_err(err)?;
    }
    if status["verdict"] == "current" {
        return Ok(status);
    }
    if status["verdict"] != "migratable" {
        return Err(format!(
            "the database {:?} is not adopted: {}",
            p.db,
            status["reason"].as_str().unwrap_or_default()
        ));
    }
    if status["fresh"] != true {
        let saved = backup(db, p).map_err(|e| format!("backup before the repair: {e}"))?;
        status["backup"] = json!(saved);
    }
    let reference = Connection::open_in_memory().map_err(err)?;
    reference
        .execute_batch(include_str!("schema/schema.sql"))
        .map_err(err)?;
    let tx = db.unchecked_transaction().map_err(err)?;
    let mut repairs = Vec::new();
    for kind in ["missing_table", "missing_column", "missing_index"] {
        for diff in status["differences"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|d| d["kind"] == kind)
        {
            let detail = diff["detail"].as_str().unwrap();
            let sql = if kind == "missing_column" {
                detail.to_owned()
            } else {
                let name = diff[if kind == "missing_table" {
                    "table"
                } else {
                    "index"
                }]
                .as_str()
                .unwrap();
                reference
                    .query_row("SELECT sql FROM sqlite_master WHERE name=?", [name], |r| {
                        r.get::<_, String>(0)
                    })
                    .map_err(err)?
            };
            tx.execute_batch(&sql)
                .map_err(|e| format!("reparar {detail}: {e}"))?;
            repairs.push(detail.to_owned());
        }
    }
    bundles::provenance(&tx).map_err(err)?;
    let current = inspect(&tx).map_err(err)?;
    if current["verdict"] != "current" {
        return Err(format!(
            "the database {:?} is still not up to date after repairing: {}",
            p.db, current["reason"]
        ));
    }
    tx.commit().map_err(err)?;
    // As in store.DB.Write, let any current reader release its WAL snapshot.
    // Maintenance is best effort once the repair has committed.
    let _ = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
        r.get::<_, i64>(0)
    });
    status["repairs"] = json!(repairs);
    status["verdict"] = json!("current");
    Ok(status)
}

pub(super) fn lexical(db: &Connection, core: bool) -> Res<bool> {
    lexical_with_progress(db, core, &|_| {})
}
pub(super) fn lexical_with_progress(
    db: &Connection,
    core: bool,
    progress: &dyn Fn(&str),
) -> Res<bool> {
    if core {
        db.execute_batch(SEARCH).map_err(err)?;
    }
    const TABLES: [&str; 4] = [
        "memories_fts",
        "exchanges_fts",
        "thinking_fts",
        "sessions_fts",
    ];
    const TOKENIZER: &str = "unicode61-remove-diacritics-2";
    let state = |key: &str| -> Res<Option<String>> {
        db.query_row("SELECT value FROM search_state WHERE key=?", [key], |r| {
            r.get(0)
        })
        .optional()
        .map_err(err)
    };
    let generation = state("lexical_tokenizer")?;
    let complete = state("lexical_index")?.as_deref() == Some("built");
    let mut replace = false;
    if generation.as_deref() != Some(TOKENIZER) {
        for name in TABLES {
            let ddl: String = db
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE type='table' AND name=?",
                    [name],
                    |r| r.get(0),
                )
                .map_err(err)?;
            let ddl = ddl
                .to_lowercase()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !ddl.contains("using fts5") {
                return Err(format!(
                    "inspect the tokenizer of {name}: it is not an FTS5 table"
                ));
            }
            replace |= !ddl.contains("unicode61 remove_diacritics 2");
        }
    }
    if replace
        || generation
            .as_deref()
            .is_some_and(|v| v.starts_with("rebuilding-"))
    {
        progress(
            "index: rebuilding for accent-insensitive search; a large corpus can take a few minutes",
        );
    }
    // A tokenizer replacement is all-or-nothing. A failed replacement must
    // leave the previous index answering until a successful retry.
    let replacement = if replace {
        let tx = db.unchecked_transaction().map_err(err)?;
        for name in TABLES {
            tx.execute_batch(&format!("DROP TABLE {name}"))
                .map_err(err)?;
        }
        tx.execute_batch(SEARCH).map_err(err)?;
        Some(tx)
    } else {
        None
    };
    if !complete || replace {
        for name in TABLES {
            let key = format!("lexical_index:{name}");
            if !replace && state(&key)?.as_deref() == Some("built") {
                continue;
            }
            // On initial population persist each completed table, so the
            // next invocation can resume after a failed or interrupted build.
            let step = if replace {
                None
            } else {
                Some(db.unchecked_transaction().map_err(err)?)
            };
            db.execute_batch(&format!("INSERT INTO {name}({name}) VALUES ('rebuild')"))
                .map_err(err)?;
            db.execute(
                "INSERT OR REPLACE INTO search_state(key,value) VALUES(?,'built')",
                [key],
            )
            .map_err(err)?;
            if let Some(tx) = step {
                tx.commit().map_err(err)?
            }
        }
    }
    if !complete || replace || generation.as_deref() != Some(TOKENIZER) {
        db.execute("INSERT OR REPLACE INTO search_state(key,value) VALUES ('lexical_index','built'),('lexical_tokenizer',?)",[TOKENIZER]).map_err(err)?;
    }
    if let Some(tx) = replacement {
        tx.commit().map_err(err)?
    }
    Ok(!complete || replace)
}

#[cfg(test)]
#[path = "../../tests/service/adopt.rs"]
mod adopt_tests;
