use super::*;
use std::collections::BTreeMap;

struct Row {
    id: i64,
    key: String,
    cells: Vec<Cell>,
    provenance: Cell,
    digest: String,
}
fn nullable(cell: &Cell) -> String {
    match cell {
        Cell::Integer(n) => format!("\x01{n}"),
        Cell::Text(s) => format!("\x01{s}"),
        _ => "\0".to_string(),
    }
}
fn pending(ops: &Connection, source: &Snapshot) -> Res<Vec<Row>> {
    let mut history = BTreeMap::new();
    let mut stmt=ops.prepare("SELECT source_key,canonical_digest FROM custody_memberships WHERE migration=? AND source_database=? ORDER BY length(source_key),source_key").map_err(err)?;
    for row in stmt
        .query_map((MEMORY, source.source), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(err)?
    {
        let (key, digest) = row.map_err(err)?;
        let (s, n) = key.split_once('#').unwrap_or((&key, "1"));
        history.insert(
            s.parse::<i64>().map_err(err)?,
            (n.parse::<usize>().map_err(err)?, digest),
        );
    }
    let expiry = if source.source == OPS {
        "expires_at"
    } else {
        "NULL"
    };
    let evidence = if source.source == CORPUS {
        "provenance"
    } else {
        "NULL"
    };
    let mut stmt=source.db.prepare(&format!("SELECT id,layer,content,metadata,origin,source_agent,source_model,source_surface,source_session,source_sequence,
                   project,status,supersedes,created_at,{expiry},{evidence} FROM memories ORDER BY id")).map_err(err)?;
    let mut out = Vec::new();
    let mut rows = stmt.query([]).map_err(err)?;
    while let Some(row) = rows.next().map_err(err)? {
        let id = row.get::<_, i64>(0).map_err(err)?;
        let cells = (1..=14)
            .map(|i| row.get::<_, Cell>(i))
            .collect::<Result<Vec<_>, _>>()
            .map_err(err)?;
        let mut h = Sha256::new();
        for (i, cell) in cells.iter().enumerate() {
            if matches!(i, 0 | 1 | 3)
                && let Cell::Text(text) = cell
            {
                field(&mut h, text);
            } else {
                field(&mut h, &nullable(cell));
            }
        }
        let digest = format!("{:x}", h.finalize());
        let mut key = id.to_string();
        if let Some((n, prior)) = history.get(&id) {
            if prior == &digest {
                continue;
            }
            key = format!("{id}#{}", n + 1);
        }
        out.push(Row {
            id,
            key,
            cells,
            provenance: row.get(15).map_err(err)?,
            digest,
        });
    }
    Ok(out)
}

const COLUMNS: &str = "canonical_digest,provenance,layer,content,metadata,origin,source_agent,source_model,source_surface,source_session,source_sequence,project,status,supersedes,created_at,expires_at";
const ORPHANS: &str = "memory_records r WHERE NOT EXISTS (SELECT 1 FROM custody_memberships m WHERE m.migration='data2-memory-custody' AND m.destination_key=CAST(r.id AS TEXT))";
const EXISTING:&str = "SELECT records.id FROM memory_records records JOIN custody_memberships m
                ON m.migration=? AND m.destination_key=CAST(records.id AS TEXT)
                WHERE records.canonical_digest=? AND m.source_database<>? AND NOT EXISTS (
                 SELECT 1 FROM custody_memberships c WHERE c.migration=? AND c.destination_key=CAST(records.id AS TEXT) AND c.source_database=?)
                ORDER BY records.id LIMIT 1";
fn store(ops: &Connection, source: &str, row: &Row) -> Res<i64> {
    let existing = ops
        .query_row(
            EXISTING,
            (MEMORY, &row.digest, source, MEMORY, source),
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(err)?;
    if let Some(id) = existing {
        return Ok(id);
    }
    let mut args = vec![Cell::Text(row.digest.clone()), Cell::Text(source.into())];
    args.extend_from_slice(&row.cells);
    let inserted=ops.execute(&format!("INSERT INTO memory_records ({COLUMNS}) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT DO NOTHING"),params_from_iter(&args)).map_err(err)?;
    if inserted > 0 {
        return Ok(ops.last_insert_rowid());
    }
    let guard=ops.query_row("SELECT sql FROM sqlite_master WHERE type='index' AND name='idx_memory_records_exact_payload'",[],|r|r.get::<_,String>(0)).map_err(err)?;
    let expr = guard
        .split_once('(')
        .and_then(|(_, s)| s.strip_suffix(')'))
        .ok_or("invalid exact-payload guard")?;
    if !expr.trim().starts_with("roca_payload_hash(") || expr.contains(';') {
        return Err("invalid exact-payload guard".into());
    }
    ops.query_row(&format!("WITH incoming({COLUMNS}) AS (VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)) SELECT id FROM memory_records WHERE {expr}=(SELECT {expr} FROM incoming) LIMIT 1"),params_from_iter(&args),|r|r.get(0)).map_err(err)
}

fn batch(ops: &Connection, source: &str, group: &[Row]) -> Res<()> {
    let mut keys = Sha256::new();
    for row in group {
        field(&mut keys, &row.key);
    }
    let last = group.last().unwrap().id;
    let id = format!(
        "data2-{}-memories-{:020}-{last:020}-{}",
        source.replace(':', "-"),
        group[0].id,
        &format!("{:x}", keys.finalize())[..16]
    );
    let batch = Batch {
        migration: MEMORY,
        id: &id,
        source,
        table: "memories",
        destination: "memory_records",
    };
    batch.atomic(ops, |tx| {
        let mut digest = Sha256::new();
        for row in group {
            let target = store(tx, source, row)?.to_string();
            tx.execute(
            "INSERT INTO memory_provenance(source_database,source_key,provenance) VALUES(?,?,?)",
            (source, &row.key, &row.provenance),
        )
        .map_err(err)?;
            batch.membership(tx, &row.key, &target, &row.digest)?;
            for s in [source, &row.key, &target, &row.digest] {
                field(&mut digest, s);
            }
        }
        batch.commit(
            tx,
            group.len(),
            &format!("{:x}", digest.finalize()),
            &last.to_string(),
        )?;
        Ok(true)
    })
}
pub(super) fn import(
    ops: &Connection,
    sources: &[Snapshot],
    log: &dyn Fn(String) -> Res<()>,
    batch_size: usize,
) -> Res<()> {
    for source in sources {
        let rows = pending(ops, source)?;
        let chunks = rows.chunks(batch_size);
        let n = chunks.len();
        let name = source.source;
        if n > 0 {
            log(format!(
                "stage=data2-import source={name} detail=importing {} pending memories in {n} batches",
                rows.len()
            ))?;
        }
        for (i, group) in chunks.enumerate() {
            batch(ops, name, group)?;
            log(format!(
                "stage=data2-import source={name} batch={}/{n} rows={}",
                i + 1,
                group.len()
            ))?;
        }
        if !pending(ops, source)?.is_empty() {
            return Err(format!("incomplete import of {name} memories"));
        }
    }
    log("stage=data2-fts-rebuild detail=rebuilding the ops memory FTS index".into())?;
    ops.execute_batch("INSERT INTO memory_records_fts(memory_records_fts) VALUES ('rebuild')")
        .map_err(err)?;
    log("stage=data2-verify detail=verifying ops memory custody".into())?;
    integrity(ops)?;
    let memberships = count(
        ops,
        "custody_memberships WHERE migration='data2-memory-custody'",
    )?;
    let physical = count(ops, "memory_records")?;
    let fts = count(ops, "memory_records_fts_docsize")?;
    let orphaned = count(ops, ORPHANS)?;
    let missing = count(
        ops,
        "custody_memberships m LEFT JOIN memory_records r ON r.id=CAST(m.destination_key AS INTEGER) AND m.destination_key=CAST(r.id AS TEXT) WHERE m.migration='data2-memory-custody' AND r.id IS NULL",
    )?;
    if fts != physical || orphaned + missing != 0 || count(ops, "pragma_foreign_key_check")? != 0 {
        return Err("ops memory verification failed".into());
    }
    ops.execute_batch(
        "INSERT INTO memory_records_fts(memory_records_fts,rank) VALUES ('integrity-check',1)",
    )
    .map_err(err)?;
    let mut h = Sha256::new();
    for n in [memberships, physical, fts] {
        field(&mut h, &n.to_string());
    }
    let mut stmt=ops.prepare("SELECT batch_id,source_database,source_table,CAST(row_count AS TEXT),canonical_digest,high_water_mark FROM migration_batches WHERE migration=? ORDER BY batch_id").map_err(err)?;
    let mut rows = stmt.query([MEMORY]).map_err(err)?;
    let mut total = 0;
    while let Some(r) = rows.next().map_err(err)? {
        for i in 0..6 {
            let val = r.get::<_, String>(i).map_err(err)?;
            field(&mut h, &val);
            if i == 3 {
                total += val.parse::<i64>().map_err(err)?;
            }
        }
    }
    if memberships != total {
        return Err("ops memory membership count differs from its batches".into());
    }
    seal(
        ops,
        MEMORY,
        &format!("{:x}", h.finalize()),
        memberships == 0,
    )
}

#[cfg(test)]
#[path = "../../../tests/service/custody.rs"]
mod custody_tests;
