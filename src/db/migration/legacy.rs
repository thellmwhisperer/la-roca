//! Copy the explicitly assigned retired tables into their owners. Unknown
//! tables and message rows have no destination and cannot be discarded.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const TABLES: [&[&str]; 4] = [
    &[
        "garden_channels",
        "garden_memberships",
        "garden_messages",
        "garden_read_cursors",
        "garden_voice_leases",
        "proposals",
        "proposal_annotations",
        "queryplan_teach_examples",
    ],
    &["flow_patterns"],
    &["runs"],
    &["run_logs"],
];

struct LegacyRow {
    key: String,
    payload: String,
    digest: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn value(cell: ValueRef<'_>) -> Value {
    match cell {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(x) => json!(x),
        ValueRef::Real(x) => json!(x),
        ValueRef::Blob(x) => json!({"$blob":hex(x)}),
        ValueRef::Text(x) => std::str::from_utf8(x)
            .map(|s| json!(s))
            .unwrap_or_else(|_| json!({"$text_blob":hex(x)})),
    }
}
fn identity(table: &str) -> &'static [&'static str] {
    if matches!(table, "garden_memberships" | "garden_read_cursors") {
        &["channel_id", "nick"]
    } else {
        &["id"]
    }
}
fn read(source: &Connection, table: &str, typed: bool) -> Res<Vec<LegacyRow>> {
    let keys = identity(table);
    let mut stmt = source
        .prepare(&format!(
            "SELECT * FROM {table} ORDER BY {}",
            keys.join(",")
        ))
        .map_err(err)?;
    let names: Vec<_> = stmt
        .column_names()
        .into_iter()
        .map(str::to_string)
        .collect();
    let mut rows = stmt.query([]).map_err(err)?;
    let mut records = Vec::new();
    while let Some(row) = rows.next().map_err(err)? {
        let mut fields = BTreeMap::new();
        for (n, col) in names.iter().enumerate() {
            fields.insert(col.as_str(), value(row.get_ref(n).map_err(err)?));
        }
        let mut values = Vec::new();
        for &key in keys {
            let Some(v) = fields.get(key).filter(|v| !v.is_null()) else {
                return Err(format!(
                    "legacy source table {table} lacks identity column {key}"
                ));
            };
            values.push(v);
        }
        let key = match values.as_slice() {
            [Value::String(s)] => s.clone(),
            [Value::Number(n)] => n.to_string(),
            _ => crate::escape(json!(values).to_string()),
        };
        if key.trim().is_empty() {
            return Err(format!("source identity ({}) is blank", keys.join(", ")));
        }
        let payload = crate::escape(json!(fields).to_string());
        let digest = if typed {
            let mut h = Sha256::new();
            field(&mut h, table);
            field(&mut h, &payload);
            format!("{:x}", h.finalize())
        } else {
            bundles::digest(&payload)
        };
        records.push(LegacyRow {
            key,
            payload,
            digest,
        });
    }
    Ok(records)
}
fn hash(records: &[LegacyRow]) -> String {
    let mut h = Sha256::new();
    for r in records {
        field(&mut h, &r.key);
        field(&mut h, &r.digest);
    }
    format!("{:x}", h.finalize())
}
fn copy(
    db: &Connection,
    src: &Connection,
    table: &str,
    name: &str,
    dest: &str,
    batch_size: usize,
    after: &dyn Fn(&str, usize) -> Res<()>,
) -> Res<String> {
    let typed = dest == "legacy_records";
    let mut records = read(src, table, typed)?;
    for n in 0..records.len().div_ceil(batch_size).max(1) {
        let rows = &records[n * batch_size..records.len().min((n + 1) * batch_size)];
        let id = format!("data4-core-{}-{:06}", table.replace('_', "-"), n + 1);
        let digest = hash(rows);
        let prior = ledger::receipt(db, name, &id)?.map(|record| record.3);
        if let Some(prior) = prior {
            if prior != digest {
                return Err(format!(
                    "committed batch {id:?} does not match the frozen {table} source"
                ));
            }
            continue;
        }
        let batch = Batch {
            migration: name,
            id: &id,
            source: CORE,
            table,
            destination: dest,
        };
        batch.atomic(db,|db|{
        for r in rows {
            if typed {
                db.execute("INSERT INTO legacy_records(canonical_digest,record_type,payload) VALUES(?,?,?) ON CONFLICT(canonical_digest) DO NOTHING",(&r.digest,table,&r.payload)).map_err(err)?;
            } else {
                db.execute(&format!("INSERT INTO {dest}(canonical_digest,payload) VALUES(?,?) ON CONFLICT(canonical_digest) DO NOTHING"),(&r.digest,&r.payload)).map_err(err)?;
            }
            let found: String = db
                .query_row(
                    &format!("SELECT payload FROM {dest} WHERE canonical_digest=?"),
                    [&r.digest],
                    |r| r.get(0),
                )
                .map_err(err)?;
            if found != r.payload {
                return Err(format!("payload verification failed for {table}.{}", r.key));
            }
            batch.membership(db, &r.key, &r.digest, &r.digest)?;
        }
        batch.commit(
            db,
            rows.len(),
            &digest,
            rows.last().map_or("empty", |r| r.key.as_str()),
        )?;
        Ok(true)
        })?;
        after(table, n + 1)?;
    }
    records.sort_by(|a, b| a.key.cmp(&b.key));
    let mut stmt=db.prepare("SELECT source_key,canonical_digest FROM custody_memberships WHERE migration=? AND source_database='core' AND source_table=? ORDER BY source_key").map_err(err)?;
    let recorded = stmt
        .query_map((name, table), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(err)?;
    if !recorded
        .iter()
        .map(|(k, d)| (k, d))
        .eq(records.iter().map(|r| (&r.key, &r.digest)))
    {
        return Err(format!("legacy {table} membership verification failed"));
    }
    Ok(hash(&records))
}

pub(super) fn import(p: &Paths, src: &Connection) -> Res<()> {
    transfer(p, src, 500, &|_, _| Ok(()))
}
pub(super) fn transfer(
    p: &Paths,
    src: &Connection,
    batch_size: usize,
    after: &dyn Fn(&str, usize) -> Res<()>,
) -> Res<()> {
    let tables = src
        .prepare("SELECT name FROM sqlite_schema WHERE type='table'")
        .map_err(err)?
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(err)?
        .collect::<Result<BTreeSet<_>, _>>()
        .map_err(err)?;
    let unassigned = tables
        .iter()
        .map(String::as_str)
        .filter(|name| {
            !matches!(
                *name,
                "messages"
                    | "search_state"
                    | "sessions"
                    | "memories"
                    | "exchanges"
                    | "tool_uses"
                    | "thinking_blocks"
                    | "ingest_file_state"
                    | "layers"
                    | "sqlite_sequence"
            ) && ![
                "sessions_fts",
                "memories_fts",
                "exchanges_fts",
                "thinking_fts",
            ]
            .iter()
            .any(|prefix| {
                name.strip_prefix(prefix).is_some_and(|rest| {
                    matches!(rest, "" | "_config" | "_data" | "_docsize" | "_idx")
                })
            }) && !TABLES.iter().any(|group| group.contains(name))
        })
        .collect::<Vec<_>>();
    if !unassigned.is_empty() {
        return Err(format!(
            "the source clone has undisposed tables: {}",
            unassigned.join(", ")
        ));
    }
    if tables.contains("messages") {
        let n = count(src, "messages")?;
        if n != 0 {
            return Err(format!(
                "messages has {n} source rows but DATA-4 ratified no destination"
            ));
        }
    }
    // All source identities must be usable before creating any destination.
    for &table in TABLES
        .into_iter()
        .flatten()
        .filter(|t| tables.contains(**t))
    {
        let keys = identity(table);
        let invalid = keys
            .iter()
            .map(|k| format!("{k} IS NULL OR trim({k})=''"))
            .collect::<Vec<_>>()
            .join(" OR ");
        let n = count(src, &format!("{table} WHERE {invalid}"))?;
        if n > 0 {
            return Err(format!(
                "{table} has {n} rows whose identity ({}) is NULL or blank",
                keys.join(", ")
            ));
        }
    }
    // DATA-4 re-applies the destination schemas before opening the ledgers.
    // In particular, this rebuilds both ops FTS indexes over all rows.
    for (path, bundle, name) in [
        (&p.cron, bundles::CRON, "cron"),
        (&p.ops, bundles::OPS, "ops"),
        (&p.corpus, bundles::CORPUS, "corpus"),
    ] {
        bundles::schema(path, bundle)
            .map_err(|e| format!("prepare the DATA-4 {name} destination: {e}"))?;
    }
    for ((path, (name, dest)), group) in [&p.ops, &p.corpus, &p.cron, &p.cron]
        .into_iter()
        .zip(LEGACY)
        .zip(TABLES)
    {
        if matches!(
            state(path, name).as_deref(),
            Some("verified" | "verified-empty")
        ) {
            continue;
        }
        let db = connect(path, false)?;
        prepare_ledger(&db, name, dest)?;
        let mut hash = Sha256::new();
        let mut empty = true;
        for &table in group {
            if !tables.contains(table) {
                continue;
            }
            let digest = copy(&db, src, table, name, dest, batch_size, after)?;
            hash.update(format!("{table}:{digest}\n"));
            empty = false;
        }
        let tx = db.unchecked_transaction().map_err(err)?;
        integrity(&tx)?;
        seal(&tx, name, &format!("{:x}", hash.finalize()), empty)?;
        tx.commit().map_err(err)?;
    }
    Ok(())
}
