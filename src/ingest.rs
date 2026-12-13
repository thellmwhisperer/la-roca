//! Source discovery, incremental reads, and the CLI report use the same scan plan.
//! One transaction per artifact keeps its cursor and normalized records together.
use crate::db::{self, Paths};
use chrono::{DateTime, Utc};
use roca::incrementality::file_hash;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
    time::Instant,
};
mod anchors;
mod codex;
mod cursor;
mod display;
pub(crate) use display::outcome as render_outcome;
mod foreign;
mod legacy;
mod local;
mod progress;
mod reconcile;
mod scan;
#[cfg(test)]
#[path = "../tests/ingesta/lab.rs"]
pub(crate) mod test_home;
mod write;
pub(crate) use reconcile::record_remaps;
mod export;
mod skills;
pub(crate) use scan::hostname;
use scan::{Plan, Target};
pub(crate) use skills::catalog;
pub use skills::seed_skills;
pub fn agents(paths: &Paths) -> Result<(Vec<String>, Vec<String>), String> {
    let plan = Plan::new(paths, None)?;
    Ok((
        plan.detected.iter().map(|s| s.to_string()).collect(),
        plan.missing().iter().map(|s| s.to_string()).collect(),
    ))
}
use write::{Exchange, Memory, Records, Session, Tool};

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn n(v: &Value) -> i64 {
    v.as_i64().unwrap_or_default()
}
fn nullable(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}
fn inc(v: &mut Value, delta: i64) {
    *v = json!(n(v) + delta);
}
fn push(v: &mut Value, item: Value) {
    if !v.is_array() {
        *v = json!([]);
    }
    v.as_array_mut().unwrap().push(item);
}
fn hash(data: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(data))
}
fn go_json(v: &Value) -> String {
    v.to_string()
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}
fn sorted_json(v: &Value) -> String {
    let mut v = v.clone();
    v.sort_all_objects();
    go_json(&v)
}
fn millis(start: &str, end: &str) -> Option<i64> {
    let a = DateTime::parse_from_rfc3339(start).ok()?;
    let b = DateTime::parse_from_rfc3339(end).ok()?;
    Some((b - a).num_milliseconds())
}
fn from_epoch(v: &Value) -> String {
    v.as_f64()
        .filter(|x| *x != 0.0)
        .and_then(|x| DateTime::<Utc>::from_timestamp_millis((x * 1000.0) as i64))
        .map(|d| {
            format!(
                "{}Z",
                d.format("%Y-%m-%dT%H:%M:%S%.3f")
                    .to_string()
                    .trim_end_matches('0')
                    .trim_end_matches('.')
            )
        })
        .unwrap_or_default()
}
fn str_err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn counts(db: &Connection, ops: Option<&Connection>) -> rusqlite::Result<Value> {
    let mut v = json!({});
    for table in [
        "memories",
        "sessions",
        "exchanges",
        "thinking_blocks",
        "tool_uses",
    ] {
        let mut count: i64 =
            db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?;
        if table == "memories"
            && let Some(ops) = ops
        {
            count += ops.query_row("SELECT COUNT(*) FROM memories", [], |r| r.get::<_, i64>(0))?;
        }
        v[table] = json!(count);
    }
    Ok(v)
}

fn source_counts() -> Value {
    json!({"sessions":0,"sessions_updated":0,"sessions_skipped":0,"exchanges":0,
        "thinking_blocks":0,"tool_uses":0,"memories_inserted":0,"memories_updated":0,
        "memories_unchanged":0,"exchanges_unchanged":0,"exchanges_changed":0,
        "exchanges_deleted":0,"anchor_conflicts":0,"thinking_blocks_discarded":0})
}
fn empty_report() -> Value {
    let zeros = json!({"memories":0,"sessions":0,"exchanges":0,"thinking_blocks":0,"tool_uses":0});
    json!({"dry_run":false,"errors":0,"error_details":null,"write_failed":null,
        "records_discarded":0,"records_excluded":0,"discard_details":null,"discard_summary":null,
        "message_coverage":null,"scanned":null,"sources":null,
        "files_read":0,"files_skipped":0,"files_excluded":0,"files_seen":0,"file_coverage":null,
        "exchanges_deferred":0,"seen":null,"counts_before":zeros,"counts_after":zeros,"delta":zeros,
        "workspace_roots":{"selected":null},"detected_agents":null,"agents_not_found":null,
        "roots":null,"warnings":null,"elapsed_ms":0,"coverage":{
            "files":{"seen":0,"claimed":0,"ingested":0,"skipped":0,"skip_reasons":null},
            "records":{"excluded":null},"opencode":{"store":null,"extracted":null}
        }
    })
}
fn omit_empty(report: &mut Value) {
    for field in [
        "error_details",
        "write_failed",
        "discard_details",
        "discard_summary",
        "message_coverage",
        "file_coverage",
        "warnings",
    ] {
        if report[field].is_null() {
            report.as_object_mut().unwrap().shift_remove(field);
        }
    }
}
#[derive(Default)]
struct Stats {
    processed: i64,
    writes_failed: i64,
    seen: i64,
    read: i64,
    excluded: i64,
    errors: i64,
    discarded: i64,
    ms: u128,
}
#[derive(Default)]
#[cfg_attr(test, derive(Debug, PartialEq))]
struct Discard {
    reason: String,
    category: String,
    record: usize,
    excluded: bool,
}
impl Discard {
    fn new(record: usize, reason: impl Into<String>, excluded: bool) -> Self {
        Self {
            record,
            reason: reason.into(),
            excluded,
            ..Self::default()
        }
    }
    fn category(mut self, category: impl Into<String>) -> Self {
        self.category = category.into();
        self
    }
}
fn category(values: &mut Value, mut item: Value) {
    if let Some(entries) = values.as_array_mut() {
        for entry in entries {
            if ["reason", "by_design", "status"]
                .iter()
                .all(|&k| item[k] == entry[k])
            {
                inc(&mut entry["count"], 1);
                return;
            }
        }
    }
    item["count"] = json!(1);
    push(values, item);
}
fn discard(out: &mut Value, t: &Target, discard: Discard) {
    inc(
        &mut out[if discard.excluded {
            "records_excluded"
        } else {
            "records_discarded"
        }],
        1,
    );
    let reason = if discard.category.is_empty() {
        &discard.reason
    } else {
        &discard.category
    };
    category(
        &mut out["discard_summary"],
        json!({"reason":reason,"count":0,"by_design":discard.excluded}),
    );
    if list(&out["discard_details"]).len() < 100 {
        push(
            &mut out["discard_details"],
            json!({"path":t.path,"parser":t.kind,"record":discard.record,"reason":discard.reason,"by_design":discard.excluded}),
        );
    }
}
fn skip(out: &mut Value, path: &Path, reason: &str) {
    let coverage = &mut out["coverage"];
    inc(&mut coverage["files"]["skipped"], 1);
    category(
        &mut coverage["files"]["skip_reasons"],
        json!({"reason":reason}),
    );
    if list(&coverage["details"]).len() < 100 {
        push(
            &mut coverage["details"],
            json!({"path":path,"reason":reason}),
        );
    }
}
fn fail(out: &mut Value, t: &Target, reason: &str) {
    inc(&mut out["errors"], 1);
    push(
        &mut out["error_details"],
        json!({"path":t.path,"parser":t.kind,"error":reason}),
    );
}
fn fingerprint_failure(
    out: &mut Value,
    target: &Target,
    stats: &mut Stats,
    error: &std::io::Error,
) {
    if error.kind() == std::io::ErrorKind::NotFound {
        inc(&mut out["files_skipped"], 1);
        file_status(out, "skipped", "disappeared after scan");
        skip(out, &target.path, "disappeared after scan");
    } else {
        fail(out, target, &format!("fingerprint: {error}"));
        stats.errors += 1;
        file_status(out, "error", "fingerprint failed");
        skip(out, &target.path, "fingerprint failed");
    }
}
fn file_status(out: &mut Value, status: &str, reason: &str) {
    category(
        &mut out["file_coverage"],
        json!({"status":status,"reason":reason}),
    );
}
struct Report {
    data: Value,
    stats: BTreeMap<String, Stats>,
    started: Instant,
}
struct Run<'a> {
    dry: bool,
    read_only: bool,
    interactive: bool,
    index: db::Index,
    progress: &'a dyn Fn(&str),
}
fn perform(paths: &Paths, export: Option<&str>, run: Run<'_>) -> Result<Report, String> {
    let started = Instant::now();
    let plan = match Plan::new(paths, export) {
        Ok(plan) => plan,
        Err(err) => {
            let mut result = empty_report();
            omit_empty(&mut result);
            crate::capture(&result);
            return Err(err);
        }
    };

    harvest(paths, plan, run, started)
}

fn harvest(paths: &Paths, plan: Plan, run: Run<'_>, started: Instant) -> Result<Report, String> {
    let Run {
        dry,
        read_only,
        interactive,
        index,
        progress,
    } = run;
    let corpus = if paths.corpus.is_file() {
        &paths.corpus
    } else {
        &paths.db
    };
    let mut db = db::connect(corpus, read_only).map_err(str_err)?;
    let ops = if paths.ops.is_file() && db::ops_enabled(paths) {
        Some(
            db::connect(
                &paths.ops,
                read_only || dry || !plan.targets.iter().any(|t| t.agent == "legacy-store"),
            )
            .map_err(str_err)?,
        )
    } else {
        None
    };
    let mut out = empty_report();
    out["dry_run"] = json!(dry);
    out["scanned"] = json!(plan.scanned);
    out["seen"] = json!({});
    out["sources"] = json!({});
    out["workspace_roots"]["selected"] = json!(plan.workspace);
    out["detected_agents"] = json!(plan.detected);
    out["agents_not_found"] = json!(plan.missing());
    out["roots"] = json!(plan.roots);
    if !plan.warnings.is_empty() {
        out["warnings"] = json!(plan.warnings);
    }
    let seen = plan.targets.len() + plan.excluded.len();
    out["files_seen"] = json!(seen);
    out["coverage"] = json!({
        "files":{"seen":seen,"claimed":plan.targets.len(),"ingested":0,"skipped":0,"skip_reasons":[]},
        "records":{"excluded":[]},"details":[], "opencode":{"store":{},"extracted":{}}
    });
    let mut stats = BTreeMap::new();
    for t in plan.targets.iter().chain(&plan.excluded) {
        let st = stats
            .entry(t.agent.to_string())
            .or_insert_with(Stats::default);
        st.seen += 1;
        out["sources"][t.agent] = source_counts();
    }
    out["sources"].as_object_mut().unwrap().sort_keys();
    for t in &plan.excluded {
        stats.get_mut(t.agent).unwrap().excluded += 1;
        inc(&mut out["files_excluded"], 1);
        file_status(&mut out, "excluded", t.reason);
        skip(&mut out, &t.path, t.reason);
        let count = if t.kind == "grok_memtrace" {
            use std::io::BufRead;
            let lines = fs::File::open(&t.path).and_then(|f| {
                std::io::BufReader::new(f)
                    .split(b'\n')
                    .try_fold(0usize, |n, line| {
                        Ok(n + usize::from(!line?.trim_ascii().is_empty()))
                    })
            });
            lines.unwrap_or_else(|e| {
                push(
                    &mut out["warnings"],
                    json!(format!(
                        "Grok memtrace {:?} record count is unavailable: {e}",
                        t.path
                    )),
                );
                1
            })
        } else {
            1
        };
        for _ in 0..count {
            category(
                &mut out["coverage"]["records"]["excluded"],
                json!({"reason":t.reason}),
            );
            discard(&mut out, t, Discard::new(0, t.reason, true));
        }
    }
    let mut read_state = true;
    if dry
        && let Err(e) =
            db.prepare("SELECT path,fingerprint,last_error,metadata FROM ingest_file_state")
    {
        push(
            &mut out["warnings"],
            json!(format!(
                "the ingest state could not be read, so every file counts as pending: {e}"
            )),
        );
        read_state = false;
    }
    let before = match counts(&db, ops.as_ref()) {
        Ok(value) => value,
        Err(e) if dry => {
            push(
                &mut out["warnings"],
                json!(format!(
                    "the row counts could not be read, so counts_before, counts_after and delta are reported as zero: {e}"
                )),
            );
            out["counts_before"].clone()
        }
        Err(e) => return Err(str_err(e)),
    };
    out["counts_before"] = before.clone();
    if !dry {
        codex::reconcile(&mut db)?;
    }
    let mut live = HashSet::new();
    for t in &plan.targets {
        let id = if t.agent == "grok" {
            t.path.parent().and_then(Path::file_name)
        } else {
            t.path.file_stem()
        };
        if let Some(id) = id.and_then(|x| x.to_str()) {
            live.insert(id.into());
            live.insert(format!("{}/{}", t.machine, id));
        }
    }
    let mut rows = progress::Rows::new(std::io::stderr(), interactive);
    let mut announced = HashSet::new();
    for t in &plan.targets {
        if announced.insert(t.agent) {
            progress(&format!("ingest: reading {}", t.agent));
        }
        let step = rows.track(t.agent, stats.get_mut(t.agent).unwrap());
        let st = &mut *step.stats;
        let start = Instant::now();
        let last = if read_state {
            t.load_state(&db).map_err(str_err)?
        } else {
            None
        };
        let database = t.is_database();
        let cached = last.as_ref().filter(|(fp, err, _)| t.can_reuse(fp, err));
        let input = if cached.is_some() {
            Ok((Vec::new(), String::new()))
        } else if database {
            file_hash(&t.path).map(|digest| (vec![], digest))
        } else {
            fs::read(&t.path).map(|bytes| {
                let digest = hash(&bytes);
                (bytes, digest)
            })
        };
        let (bytes, digest) = match input {
            Ok(input) => input,
            Err(e) => {
                if t.unchanged_stat(last.as_ref()) {
                    inc(&mut out["files_skipped"], 1);
                    file_status(&mut out, "skipped", "unchanged fingerprint");
                    skip(
                        &mut out,
                        &t.path,
                        "unchanged metadata after fingerprint failure",
                    );
                } else {
                    fingerprint_failure(&mut out, t, st, &e);
                }
                continue;
            }
        };
        let fingerprint = match cached {
            Some((old, _, _)) => old.clone(),
            None => t.fingerprint(&digest)?,
        };
        if let Some((old, err, _)) = &last
            && (scan::Target::unchanged(old, err, &fingerprint)
                || (err.is_empty() && t.promotion(old, &fingerprint)))
        {
            if let Some((_, _, data)) = &last
                && let Ok(meta) = serde_json::from_str::<Value>(data)
                && !meta["message_coverage"].is_null()
            {
                out["message_coverage"][t.agent] = meta["message_coverage"].clone();
            }
            if t.agent == "opencode" {
                let _ = foreign::parse(t, &mut out, true);
            }
            inc(&mut out["files_skipped"], 1);
            file_status(&mut out, "skipped", "unchanged fingerprint");
            skip(
                &mut out,
                &t.path,
                if *old == fingerprint {
                    "unchanged fingerprint"
                } else {
                    "legacy machine watermark accepted"
                },
            );
            continue;
        }
        inc(&mut out["files_read"], 1);
        st.read += 1;
        file_status(
            &mut out,
            if dry { "pending" } else { "parsed" },
            "new or changed fingerprint",
        );
        if dry {
            if database {
                let _ = foreign::parse(t, &mut out, true);
            }
            if matches!(t.kind, "zcode_memory" | "grok_memory") {
                inc(&mut out["sources"][t.agent]["memories_inserted"], 1);
            }
            skip(&mut out, &t.path, "dry run pending");
            continue;
        }
        if t.agent == "legacy-store" {
            legacy::ingest(&db, ops.as_ref(), t, &fingerprint, &mut out, st)?;
            st.ms += start.elapsed().as_millis();
            continue;
        }
        let records = if t.kind.starts_with("claude_web_") || t.kind.starts_with("chatgpt_") {
            export::parse(t, &bytes)
        } else if database {
            foreign::parse(t, &mut out, false)
        } else {
            local::parse(t, &bytes)
        };
        let mut records = match records {
            Ok(r) => r,
            Err(e) => {
                fail(&mut out, t, &e);
                st.errors += 1;
                t.state(&db, &fingerprint, Some(&e), "{}")
                    .map_err(str_err)?;
                skip(&mut out, &t.path, "read or parse failed");
                continue;
            }
        };
        if let Some((_, error, state)) = &last
            && error.is_empty()
            && let Ok(meta) = serde_json::from_str::<Value>(state)
        {
            local::project_tail(&db, t, &bytes, &meta, &mut records);
        }
        if t.kind == "codex_history"
            && let Some(root) = t.path.parent()
        {
            codex::enrich_history(root, &mut records);
        }
        let len = if database {
            t.path.metadata().map_err(str_err)?.len() as usize
        } else {
            bytes.len()
        };
        let result = write::persist(
            &mut db,
            t,
            &mut records,
            &fingerprint,
            &digest,
            len,
            last.as_ref().map(|x| x.2.as_str()),
            &live,
            ops.as_ref(),
        );
        match result {
            Ok(counts) => {
                inc(&mut out["coverage"]["files"]["ingested"], 1);
                inc(&mut out["exchanges_deferred"], records.deferred as i64);
                for item in records.discards {
                    if !item.excluded {
                        st.discarded += 1;
                    }
                    discard(&mut out, t, item);
                }
                record_written(&mut out, t, &counts, st);
            }
            Err(e) => {
                let reason = e.to_string();
                t.state(&db, &fingerprint, Some(&reason), "{}")
                    .map_err(str_err)?;
                fail(&mut out, t, &reason);
                st.errors += 1;
                st.writes_failed += 1;
                inc(&mut out["write_failed"], 1);
                skip(&mut out, &t.path, "write failed");
            }
        }
        st.ms += start.elapsed().as_millis();
    }
    rows.finish();
    if !dry && plan.targets.iter().any(|t| t.agent == "claude-desktop") {
        reconcile::desktop(&mut db).map_err(str_err)?;
    }
    out["seen"].as_object_mut().unwrap().sort_keys();
    if out["coverage"]["opencode"]["extracted"]
        .get("sessions")
        .is_some()
    {
        for table in ["sessions", "exchanges", "thinking_blocks", "tool_uses"] {
            let query = if table == "sessions" {
                "SELECT count(*) FROM sessions WHERE source_agent='opencode'".to_string()
            } else {
                format!(
                    "SELECT count(*) FROM {table} WHERE session_id IN (SELECT session_id FROM sessions WHERE source_agent='opencode')"
                )
            };
            let count = match db.query_row(&query, [], |r| r.get::<_, i64>(0)) {
                Ok(n) => n,
                Err(_) if dry => 0,
                Err(e) => return Err(str_err(e)),
            };
            out["coverage"]["opencode"]["extracted"][table] = json!(count);
        }
    }
    let after = if dry {
        before.clone()
    } else {
        counts(&db, ops.as_ref()).map_err(str_err)?
    };
    for (k, v) in before.as_object().unwrap() {
        out["delta"][k] = json!(n(&after[k]) - n(v));
    }
    out["counts_after"] = after;
    for link in plan.links {
        let reason=if !link.is_file(){"Claude memory manifest link is absent from disk"}
        else if !dry && !db.query_row("SELECT EXISTS(SELECT 1 FROM memories WHERE json_extract(metadata,'$.file_path')=?)",[link.to_string_lossy()],|r|r.get::<_,bool>(0)).unwrap_or_default() {
            "Claude memory manifest link is absent from corpus"
        }else{continue};
        let coverage = &mut out["coverage"];
        category(&mut coverage["gaps"], json!({"reason":reason}));
        push(
            &mut coverage["details"],
            json!({"path":link,"reason":reason}),
        );
    }
    if list(&out["coverage"]["details"]).is_empty() {
        out["coverage"]
            .as_object_mut()
            .unwrap()
            .shift_remove("details");
    }
    omit_empty(&mut out);
    out["elapsed_ms"] = json!(started.elapsed().as_millis());
    if !dry {
        out["index"] = json!({"lexical_built":index.lexical_built,"elapsed_ms":index.elapsed_ms});
    }
    for source in stats.keys() {
        let counts = &out["sources"][source];
        let skipped = n(&counts["sessions_skipped"]);
        let extra = if skipped > 0 {
            format!(" · sessions_skipped={skipped} (session_id already present)")
        } else {
            String::new()
        };
        progress(&format!(
            "ingest: {source} complete · sessions={}{extra} · exchanges={} memories={}",
            n(&counts["sessions"]),
            n(&counts["exchanges"]),
            n(&counts["memories_inserted"]) + n(&counts["memories_updated"])
        ));
    }
    Ok(Report {
        data: out,
        stats,
        started,
    })
}
pub fn initialize(paths: &Paths, lexical_built: bool) -> Result<(Value, Vec<String>), String> {
    let report = perform(
        paths,
        None,
        Run {
            dry: false,
            read_only: false,
            interactive: false,
            index: db::Index {
                lexical_built,
                elapsed_ms: 0,
            },
            progress: &|_| {},
        },
    )?;
    let sources = display::sources(&report.data, &report.stats);
    Ok((report.data, sources))
}
pub fn run(args: &[String], paths: &Paths, json: bool, read_only: bool) -> Result<(), String> {
    let mut export = None;
    let mut dry = false;
    let mut verbose = false;
    for arg in args.iter().skip(1) {
        match arg.as_str() {
            "--dry-run" | "--dry-run=true" => dry = true,
            "--verbose" | "--verbose=true" => verbose = true,
            "--dry-run=false" => dry = false,
            "--verbose=false" => verbose = false,
            "--" => (),
            a if a.starts_with('-') => return Err(format!("unknown flag: {a}")),
            a => {
                if export.replace(a).is_some() {
                    return Err("accepts at most 1 arg(s), received 2".into());
                }
            }
        }
    }
    if let Some(path) = export {
        let meta = fs::metadata(path).map_err(|e| {
            format!(
                "cannot read export directory {path:?}: stat {path}: {}",
                e.to_string()
                    .split(" (os error")
                    .next()
                    .unwrap_or("")
                    .to_lowercase()
            )
        })?;
        if !meta.is_dir() {
            return Err(format!(
                "cannot read export directory {path:?}: not a directory"
            ));
        }
    }
    let progress = |line: &str| {
        if !json && line.starts_with("index: rebuilding") {
            eprintln!("{line}");
        }
    };
    let index = db::prepare_ingest(paths, read_only, &progress).map_err(str_err)?;
    if read_only && !dry {
        return Err("La Roca is in read-only mode: this operation writes".into());
    }
    use std::io::IsTerminal;
    let report = perform(
        paths,
        export,
        Run {
            dry,
            read_only,
            index,
            interactive: !json && std::io::stderr().is_terminal(),
            progress: &progress,
        },
    )?;
    crate::capture(&report.data);
    if !dry {
        seed_skills(paths, false)?;
    }
    if json {
        crate::print_json(&report.data);
    } else {
        display::render(
            &report.data,
            verbose,
            &report.stats,
            report.started.elapsed().as_millis(),
        );
    }
    status(&report.data)
}
fn status(data: &Value) -> Result<(), String> {
    if n(&data["write_failed"]) > 0 {
        return Err("ingest failed".to_owned());
    }
    Ok(())
}

fn record_written(out: &mut Value, t: &Target, counts: &Value, st: &mut Stats) {
    for (key, reason) in [
        ("anchor_conflicts", "exchange anchor conflict"),
        (
            "thinking_blocks_discarded",
            "thinking block has no exchange number",
        ),
    ] {
        for _ in 0..n(&counts[key]) {
            st.discarded += 1;
            discard(out, t, Discard::new(0, reason, false));
        }
    }
    for (key, v) in counts.as_object().unwrap() {
        inc(&mut out["sources"][t.agent][key], n(v));
        if t.agent == "opencode"
            && matches!(
                key.as_str(),
                "sessions" | "exchanges" | "thinking_blocks" | "tool_uses"
            )
        {
            inc(&mut out["coverage"]["opencode"]["extracted"][key], n(v));
        }
    }
}

#[cfg(test)]
#[path = "../tests/service/ordinary.rs"]
mod ordinary_tests;
