use super::*;
pub(super) struct Family(&'static str, &'static str, &'static str);
pub(super) const TABLES: [Family; 5] = [
    Family("sessions", "session_versions", "session"),
    Family("exchanges", "exchange_versions", "exchange"),
    Family("tool_uses", "tool_use_versions", "tool-use"),
    Family(
        "thinking_blocks",
        "thinking_block_versions",
        "thinking-block",
    ),
    Family(
        "ingest_file_state",
        "ingest_file_state_versions",
        "ingest-file-state",
    ),
];
impl Family {
    pub(super) fn migration(&self) -> String {
        format!("corpus-archive-{}", self.0.replace('_', "-"))
    }
}
// Project immutable session and turn rows onto slim coordinate tables while
// retaining current payloads once. The version key omits only the machine.
use std::collections::{BTreeMap, BTreeSet};

fn canonical(label: &str, values: &[Cell]) -> String {
    let mut h = Sha256::new();
    h.update([1]);
    field(&mut h, label);
    for v in values {
        match v {
            Cell::Null => h.update([0]),
            Cell::Text(s) => {
                h.update([1]);
                field(&mut h, s);
            }
            Cell::Integer(n) => {
                h.update([2]);
                h.update(n.to_be_bytes());
            }
            Cell::Real(n) => {
                h.update([3]);
                h.update(n.to_be_bytes());
            }
            Cell::Blob(b) => {
                h.update([1]);
                h.update((b.len() as u64).to_be_bytes());
                h.update(b);
            }
        }
    }
    format!("{:x}", h.finalize())
}
fn text(s: &str) -> Cell {
    Cell::Text(s.into())
}
struct Item {
    key: String,
    digest: String,
    id: Cell,
    ordinal: Cell,
    values: Vec<Cell>,
}
struct Plan {
    columns: &'static str,
    retained: &'static [usize],
    check: &'static [usize],
}
impl Family {
    fn plan(&self) -> Plan {
        match self.0 {
            "sessions" => Plan {
                columns: "session_id,source_agent,source_surface,project,started_at,ended_at,duration_minutes,title,metadata,machine",
                retained: &[0, 1, 2, 3, 4, 5, 6],
                check: &[0],
            },
            "exchanges" => Plan {
                columns: "session_id,exchange_number,is_after_compaction,human_text,agent_text,human_timestamp,agent_timestamp,response_latency_ms,model,provider,tokens_in,tokens_out,tokens_reasoning,cost_usd,machine",
                retained: &[0, 1, 2, 5, 6, 7, 8, 9, 10, 11, 12, 13],
                check: &[0, 1],
            },
            "tool_uses" => Plan {
                columns: "session_id,exchange_number,tool_name,tool_params_summary,had_error,error_message,initiative_type,machine",
                retained: &[0, 1, 2, 4, 6],
                check: &[0, 1, 2, 3, 4, 5, 6, 7],
            },
            "thinking_blocks" => Plan {
                columns: "session_id,exchange_number,position_in_session,depth,caution_ratio,word_count,is_after_compaction,full_text,machine",
                retained: &[0, 1, 2, 3, 4, 5, 6],
                check: &[0, 1, 7],
            },
            "ingest_file_state" => Plan {
                columns: "path,source_kind,source_agent,project,fingerprint,last_synced_at,last_error,metadata",
                retained: &[0, 1, 2, 3, 4, 5, 6, 7],
                check: &[0],
            },
            _ => unreachable!(),
        }
    }
    fn read(&self, db: &Connection) -> Res<Vec<Item>> {
        let table = self.0;
        let (id, order) = match table {
            "sessions" => ("rowid", "session_id"),
            "ingest_file_state" => ("NULL", "path"),
            _ => ("id", "session_id,exchange_number,id"),
        };
        let mut columns = self.plan().columns.to_string();
        if columns.ends_with(",machine")
            && !db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name='machine')",
                    [table],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(err)?
        {
            columns = columns.replace(",machine", ",NULL");
        }
        let mut stmt = db
            .prepare(&format!(
                "SELECT {id},{columns} FROM {table} ORDER BY {order}"
            ))
            .map_err(err)?;
        let n = stmt.column_count();
        let mut rows = stmt.query([]).map_err(err)?;
        let mut out = Vec::new();
        let mut seen = BTreeMap::new();
        let machine = crate::ingest::hostname();
        let machine = if machine.trim().is_empty() {
            "local"
        } else {
            machine.trim()
        };
        while let Some(row) = rows.next().map_err(err)? {
            let id = row.get(0).map_err(err)?;
            let mut v = (1..n)
                .map(|i| row.get::<_, Cell>(i))
                .collect::<Result<Vec<_>, _>>()
                .map_err(err)?;
            let file = table == "ingest_file_state";
            if !file && !matches!(v.last(), Some(Cell::Text(name)) if !name.trim().is_empty()) {
                *v.last_mut().unwrap() = text(machine);
            }
            let digest = canonical(self.2, &v[..v.len() - usize::from(!file)]);
            let (key, ordinal) = match table {
                "sessions" | "ingest_file_state" => {
                    (canonical(&format!("{}-key", self.2), &v[..1]), Cell::Null)
                }
                _ => {
                    if v[0] == Cell::Null {
                        return Err(format!("{table} record has no deterministic parent turn"));
                    }
                    let tag = if table == "exchanges" {
                        "exchange-parent"
                    } else {
                        "child-parent"
                    };
                    let parent = canonical(tag, &v[..2]);
                    let n = seen.entry(digest.clone()).or_insert(0_i64);
                    let key = format!("{parent}:{digest}:{n}");
                    *n += 1;
                    (key, Cell::Integer(*n - 1))
                }
            };
            out.push(Item {
                key,
                digest,
                id,
                ordinal,
                values: v,
            });
        }
        Ok(out)
    }

    fn insert(&self, db: &Connection, src: &str, row: &Item) -> Res<()> {
        let schema = self.plan();
        let table = self.0;
        let dest = self.1;
        let columns = schema.columns.split(',').collect::<Vec<_>>();
        let retained = schema
            .retained
            .iter()
            .map(|&i| columns[i])
            .collect::<Vec<_>>()
            .join(",");
        let cells = schema
            .retained
            .iter()
            .map(|&i| &row.values[i])
            .collect::<Vec<_>>();
        let digest = text(&row.digest);
        let args = std::iter::once(&digest).chain(cells.iter().copied());
        let sql = format!(
            "INSERT OR IGNORE INTO {dest}(version_digest,{retained}) VALUES(?{})",
            ",?".repeat(cells.len())
        );
        db.execute(&sql, params_from_iter(args)).map_err(err)?;
        let file = table == "ingest_file_state";
        let session = if file { &Cell::Null } else { &row.values[0] };
        let turn = if file || table == "sessions" {
            &Cell::Null
        } else {
            &row.values[1]
        };
        db.execute("INSERT OR IGNORE INTO corpus_source_rows(source_database,source_table,source_key,destination_table,version_digest,source_row_id,session_id,exchange_number,occurrence_ordinal) VALUES(?,?,?,?,?,?,?,?,?)",
                       params![src,table,row.key,dest,row.digest,row.id,session,turn,row.ordinal]).map_err(err)?;
        if file {
            db.execute("INSERT INTO ingest_file_state_heads(path,version_digest,source_database,destination_priority) VALUES(?,?,?,?)
                        ON CONFLICT(path) DO UPDATE SET version_digest=excluded.version_digest, source_database=excluded.source_database,
                        destination_priority=excluded.destination_priority WHERE excluded.destination_priority>ingest_file_state_heads.destination_priority",
                       (&row.values[0],&row.digest,src,src==CORPUS)).map_err(err)?;
        }
        Ok(())
    }

    fn materialize(
        &self,
        db: &Connection,
        src: &str,
        row: &Item,
        aliases: &mut Aliases,
    ) -> Res<()> {
        let schema = self.plan();
        let mut v = row.values.clone();
        if let Cell::Text(id) = &v[0] {
            if self.0 == "sessions" {
                let digest = canonical("session-current", &v[1..]);
                let canonical = aliases.primary.entry(digest).or_insert_with(|| id.clone());
                if canonical != id {
                    aliases
                        .other
                        .insert((src.into(), id.clone()), canonical.clone());
                    return Ok(());
                }
            } else if self.0 != "ingest_file_state"
                && let Some(key) = aliases.other.get(&(src.into(), id.clone()))
            {
                v[0] = text(key);
            }
        }
        let columns = schema.columns.split(',').collect::<Vec<_>>();
        let conditions = schema
            .check
            .iter()
            .map(|&i| format!("{} IS ?{}", columns[i], i + 1))
            .collect::<Vec<_>>()
            .join(" AND ");
        let params = (1..=columns.len())
            .map(|n| format!("?{n}"))
            .collect::<Vec<_>>()
            .join(",");
        db.execute(&format!("INSERT OR IGNORE INTO {}({}) SELECT {params} WHERE NOT EXISTS(SELECT 1 FROM {} WHERE {conditions})",self.0,schema.columns,self.0),params_from_iter(&v)).map_err(err)?;
        Ok(())
    }
}
#[derive(Default)]
struct Aliases {
    primary: BTreeMap<String, String>,
    other: BTreeMap<(String, String), String>,
}

type Entry = (String, String, String);
#[derive(Default)]
struct Session {
    records: Vec<Entry>,
    provenance: Vec<Entry>,
}
#[derive(Default)]
struct Report {
    sources: BTreeMap<String, (String, BTreeMap<String, usize>)>,
    custody: Vec<Value>,
    sessions: BTreeMap<(String, String), Session>,
    observed: BTreeMap<(String, String), Session>,
    total: usize,
}
fn inventory(label: &str, records: &mut [Entry]) -> String {
    records.sort();
    let mut args = vec![Cell::Integer(records.len() as i64)];
    for (t, k, d) in records {
        args.extend([text(t), text(k), text(d)]);
    }
    canonical(label, &args)
}
fn record(
    db: &Connection,
    src: &Snapshot,
    f: &Family,
    items: &[Item],
    report: &mut Report,
    batch_size: usize,
    verified: bool,
) -> Res<()> {
    let name = f.migration();
    let token = canonical("corpus-source", &[text(src.source), text(&src.hash)]);
    let table = f.0;
    if !verified {
        db.execute(
            "INSERT OR IGNORE INTO corpus_source_snapshots VALUES (?,?,?,?)",
            (
                src.source,
                &src.hash,
                src.source == CORPUS,
                batch_size as i64,
            ),
        )
        .map_err(err)?;
        db.execute(
            "INSERT OR IGNORE INTO corpus_source_tables VALUES (?,?,?)",
            (src.source, table, items.len() as i64),
        )
        .map_err(err)?;
    }
    let (previous,batch_size)= db
        .query_row(
            "SELECT snapshot_digest,batch_size FROM corpus_source_snapshots WHERE source_database=?",
            [src.source],
            |r| Ok((r.get::<_, String>(0)?,r.get::<_,i64>(1)? as usize)),
        ).optional()
        .map_err(err)?.ok_or_else(||format!("{} absent from the verified archive",src.source))?;
    if previous != src.hash {
        return Err(format!("source snapshot changed for {}", src.source));
    }
    let info = report
        .sources
        .entry(src.source.into())
        .or_insert_with(|| (src.hash.clone(), BTreeMap::new()));
    info.1.insert(table.into(), items.len());
    let mut expected = Vec::new();
    for i in 0..items.len().div_ceil(batch_size).max(1) {
        let group = &items[batch_size * i..items.len().min((i + 1) * batch_size)];
        let id = format!("corpus-archive-v2-{}-{table}-{i:06}", &token[..16]);
        let batch = Batch {
            migration: &name,
            id: &id,
            source: src.source,
            table,
            destination: f.1,
        };
        let prior = ledger::receipt(db, &name, &id)?.map(|record| record.3);
        if prior.is_none() {
            if verified {
                return Err(format!("missing committed batch {id}"));
            }
            batch.begin(db)?;
        }
        let mut args = vec![text(src.source), text(table), Cell::Integer(i as i64)];
        for row in group {
            if prior.is_none() {
                f.insert(db, src.source, row)?;
                batch.membership(db, &row.key, &row.digest, &row.digest)?;
            }
            // A pre-reconciliation schema did not retain the surface. Restore
            // only absent coordinates from their already committed version.
            if !verified && prior.is_some() && table == "sessions" {
                db.execute("UPDATE session_versions SET source_surface=? WHERE version_digest=? AND source_surface IS NULL", (&row.values[2],&row.digest)).map_err(err)?;
            }
            args.extend([text(&row.key), text(&row.digest)]);
            let key = (table.to_owned(), row.key.clone(), row.digest.clone());
            if table != "ingest_file_state"
                && let Cell::Text(session) = &row.values[0]
            {
                let s = report
                    .sessions
                    .entry((src.source.into(), session.clone()))
                    .or_default();
                s.records.push(key.clone());
                if table == "exchanges" {
                    s.provenance.push((
                        table.into(),
                        row.key.clone(),
                        canonical("exchange-provenance", &row.values[8..14]),
                    ));
                }
            }
            expected.push(key);
        }
        let digest = canonical("corpus-batch", &args);
        if let Some(held) = prior {
            if held != digest {
                return Err(format!("invalid digest for {id}"));
            }
        } else {
            batch.commit(
                db,
                group.len(),
                &digest,
                group.last().map_or("empty", |r| r.key.as_str()),
            )?;
        }
    }
    // Recover evidence from the destination, including batches committed
    // before this invocation. Compare every retained coordinate to the source.
    let plan = f.plan();
    let all = plan.columns.split(',').collect::<Vec<_>>();
    let selected = plan
        .retained
        .iter()
        .map(|&i| format!("v.{}", all[i]))
        .collect::<Vec<_>>()
        .join(",");
    let by_digest: BTreeMap<_, _> = items.iter().map(|row| (row.digest.as_str(), row)).collect();
    let mut stmt=db.prepare(&format!("SELECT m.source_key,m.canonical_digest,r.session_id,{selected} FROM custody_memberships m
         JOIN corpus_source_rows r USING(source_database,source_table,source_key)
         JOIN {} v ON m.destination_key=v.version_digest AND m.canonical_digest=v.version_digest AND r.version_digest=v.version_digest
         WHERE m.migration=? AND m.source_database=? AND m.source_table=?",f.1)).map_err(err)?;
    let mut observed = Vec::with_capacity(items.len());
    let mut rows = stmt.query((&name, src.source, table)).map_err(err)?;
    while let Some(row) = rows.next().map_err(err)? {
        let key: String = row.get(0).map_err(err)?;
        let digest: String = row.get(1).map_err(err)?;
        let session: Option<String> = row.get(2).map_err(err)?;
        let original = by_digest
            .get(digest.as_str())
            .ok_or_else(|| format!("custody mismatch: unknown {table} version {digest}"))?;
        let retained = plan
            .retained
            .iter()
            .enumerate()
            .map(|(i, _)| row.get::<_, Cell>(i + 3))
            .collect::<Result<Vec<_>, _>>()
            .map_err(err)?;
        if !retained
            .iter()
            .eq(plan.retained.iter().map(|&i| &original.values[i]))
        {
            if table != "exchanges"
                || retained[..6]
                    .iter()
                    .ne(plan.retained[..6].iter().map(|&i| &original.values[i]))
            {
                return Err(format!(
                    "custody mismatch: {table} version failed verification"
                ));
            }
        }
        let evidence = (table.to_string(), key.clone(), digest);
        if let Some(id) = session {
            let s = report.observed.entry((src.source.into(), id)).or_default();
            s.records.push(evidence.clone());
            if table == "exchanges" {
                s.provenance.push((
                    table.into(),
                    key,
                    canonical("exchange-provenance", &retained[6..12]),
                ));
            }
        }
        observed.push(evidence);
    }
    let before = inventory("custody-table", &mut expected);
    let after = inventory("custody-table", &mut observed);
    if before != after {
        return Err(format!(
            "DATA-3 custody mismatch for {}.{table}, duplicate_memberships={}",
            src.source,
            observed.len() - observed.iter().collect::<BTreeSet<_>>().len()
        ));
    }
    report.total += items.len();
    report.custody.push(json!({"database":src.source,"source_table":table,"expected_count":items.len(),"observed_count":observed.len(),"expected_hash":before,"observed_hash":after,"duplicate_memberships":0,"coverage_percent":100,"status":"green"}));
    Ok(())
}

fn seal_once(db: &Connection, name: &str, digest: &str) -> Res<()> {
    let held=db.query_row("SELECT verification_digest FROM plugin_migrations WHERE migration=? AND migration_state='verified'",[name],|r|r.get::<_,String>(0)).optional().map_err(err)?;
    match held {
        Some(h) if h == digest => Ok(()),
        Some(_) => Err(format!("{name} verification digest changed")),
        None => seal(db, name, digest, false),
    }
}
fn verify(db: &Connection, report: Report) -> Res<Value> {
    integrity(db)?;
    if count(db, "pragma_foreign_key_check")? != 0 {
        return Err("foreign key violation".into());
    }
    let mut families = BTreeMap::new();
    for Family(table, dest, _) in TABLES {
        let n = count(
            db,
            &format!("custody_memberships WHERE destination_table='{dest}'"),
        )?;
        let physical = count(db, dest)?;
        let unique=db.query_row("SELECT count(DISTINCT canonical_digest) FROM custody_memberships WHERE destination_table=?",[dest],|r|r.get::<_,i64>(0)).map_err(err)?;
        if physical > unique {
            return Err(format!(
                "{table} duplicate physical payload: duplicate_physical_rows={}",
                physical - unique
            ));
        }
        if physical != unique {
            return Err(format!("{table} physical membership mismatch"));
        }
        let divergent = if matches!(table, "sessions" | "exchanges") {
            let key = if table == "sessions" {
                "session_id"
            } else {
                "session_id,exchange_number"
            };
            count(
                db,
                &format!(
                    "(SELECT {key} FROM corpus_source_rows WHERE source_table='{table}' GROUP BY {key} HAVING count(DISTINCT source_database)>1 AND count(DISTINCT version_digest)>1)"
                ),
            )?
        } else {
            0
        };
        families.insert(table,json!({"identities":n,"physical_rows":physical,"exact_aliases":n-physical,"divergent_keys":divergent}));
    }
    let mut sources = vec![];
    for (name, (sha, map)) in report.sources {
        sources.push(json!({"database":name,"snapshot_digest":sha,"expected_rows":map}));
    }
    let legacy = json!({"sources":sources,"families":families,"verification_digest":""});
    let digest = canonical("corpus-archive-verification", &[text(&legacy.to_string())]);
    for family in TABLES {
        seal_once(db, &family.migration(), &digest)?;
    }
    let mut sessions = Value::Null;
    let mut observed = report.observed;
    if observed.len() != report.sessions.len() {
        return Err("DATA-3 session count mismatch".into());
    }
    for (key, mut s) in report.sessions {
        let mut got = observed
            .remove(&key)
            .ok_or_else(|| format!("DATA-3 missing session {}", key.1))?;
        let (database, id) = key;
        let observed_hash = inventory("session-custody", &mut got.records);
        let observed_provenance = inventory("session-provenance", &mut got.provenance);
        let hash = inventory("session-custody", &mut s.records);
        let provenance = inventory("session-provenance", &mut s.provenance);
        let n = s.records.len();
        let turns = s.provenance.len();
        if n != got.records.len()
            || turns != got.provenance.len()
            || hash != observed_hash
            || provenance != observed_provenance
        {
            return Err(format!(
                "DATA-3 session mismatch for {database}/{id:?}, model_provenance_preserved={}",
                provenance == observed_provenance
            ));
        }
        let unique = s
            .records
            .iter()
            .map(|(t, _, d)| (t, d))
            .collect::<BTreeSet<_>>()
            .len();
        if sessions.is_null() {
            sessions = json!([]);
        }
        sessions.as_array_mut().unwrap().push(json!({"database":database,"session_id":id,
           "expected_records":n,"observed_records":got.records.len(),"expected_exchanges":turns,"observed_exchanges":got.provenance.len(),
           "expected_hash":hash,"observed_hash":observed_hash,"expected_provenance_hash":provenance,"observed_provenance_hash":observed_provenance,
           "exact_payload_aliases":n-unique,"duplicate_memberships":0,"model_provenance_preserved":true,"status":"green"}));
    }
    let mut ordered = vec![];
    for database in [CORE, CORPUS] {
        ordered.extend(
            report
                .custody
                .iter()
                .filter(|row| row["database"] == database),
        );
    }
    let summary = json!({"contract_version":1,"reconciliation":{"status":"green","coverage_percent":100,"expected_records":report.total,
        "observed_records":report.total,"duplicate_physical_rows":0,"custody":ordered,"sessions":sessions}});
    let final_digest = canonical(
        "corpus-archive-reconciliation",
        &[text(&digest), text(&crate::escape(summary.to_string()))],
    );
    prepare_ledger(db, ARCHIVE, "session_versions")?;
    let batch = Batch {
        migration: ARCHIVE,
        id: ARCHIVE,
        source: CORPUS,
        table: "reconciliation",
        destination: "session_versions",
    };
    if ledger::receipt(db, ARCHIVE, ARCHIVE)?.is_none() {
        batch.begin(db)?;
        batch.commit(
            db,
            0,
            &canonical("corpus-archive-reconciliation-batch", &[Cell::Integer(1)]),
            "contract-v1",
        )?;
    }
    seal_once(db, ARCHIVE, &final_digest)?;
    Ok(
        json!({"families":legacy["families"], "verification_digest":final_digest,"ledger_digest":digest,"reconciliation":summary["reconciliation"]}),
    )
}

pub(super) fn import(db: &Connection, sources: [&Snapshot; 2]) -> Res<()> {
    merge(db, &sources, 1000).map(drop)
}

fn validate_source(db: &Connection, src: &Snapshot) -> Res<()> {
    use std::io::Read;
    let path = Path::new(src.db.path().ok_or("snapshot requires a file")?);
    if let Some(out) = db.path()
        && path.canonicalize().map_err(err)? == Path::new(out).canonicalize().map_err(err)?
    {
        return Err("source is the writable destination".into());
    }
    if fs::metadata(format!("{}-wal", path.display())).is_ok_and(|m| m.len() > 0) {
        return Err("source has a nonempty -wal sidecar".into());
    }
    let mut header = [0; 20];
    fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .map_err(err)?;
    if header[18..].contains(&2) {
        return Err("raw WAL snapshot: use VACUUM INTO".into());
    }
    let hash = hash_file(path)?;
    if hash != src.hash {
        return Err(format!(
            "{} digest is {hash}, expected {}",
            src.source, src.hash
        ));
    }
    Ok(())
}

/// A sealed archive is strictly read-only on replay. Reconcile the source
/// identities and retained coordinates against existing receipts again.
fn merge(db: &Connection, sources: &[&Snapshot], batch_size: usize) -> Res<Value> {
    for src in sources {
        validate_source(db, src)?;
    }
    let mut aliases = Aliases::default();
    let mut report = Report::default();
    let verified=db.query_row("SELECT EXISTS(SELECT 1 FROM plugin_migrations WHERE migration=? AND migration_state='verified')",[ARCHIVE],|r|r.get::<_,bool>(0)).map_err(err)?;
    if !verified {
        for row in TABLES[0].read(db)? {
            if let Cell::Text(id) = &row.values[0] {
                aliases
                    .primary
                    .insert(canonical("session-current", &row.values[1..]), id.clone());
            }
        }
    }
    for f in TABLES {
        // Commit the immutable records per family. A restart can reuse these
        // receipts, but publication of current rows remains all-or-nothing.
        let tx = db.unchecked_transaction().map_err(err)?;
        if !verified {
            prepare_ledger(&tx, &f.migration(), f.1)?;
        }
        for src in sources {
            let items = f.read(&src.db)?;
            record(&tx, src, &f, &items, &mut report, batch_size, verified)
                .map_err(|e| format!("status=red: {e}"))?;
        }
        tx.commit().map_err(err)?;
    }
    let tx = db.unchecked_transaction().map_err(err)?;
    if !verified {
        for f in TABLES {
            for src in sources {
                for row in f.read(&src.db)? {
                    f.materialize(&tx, src.source, &row, &mut aliases)?;
                }
            }
        }
    }
    let report = verify(&tx, report).map_err(|e| format!("status=red: {e}"))?;
    tx.commit().map_err(err)?;
    Ok(report)
}

#[cfg(test)]
#[allow(non_snake_case)]
#[path = "../../../tests/ingesta/archive.rs"]
mod tests;
