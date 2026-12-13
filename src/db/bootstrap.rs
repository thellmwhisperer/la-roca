use super::*;
use std::time::Instant;

const PROMPT: &str = include_str!("schema/prompt.md");
pub(super) const CONFIG: &str =
    "[features]\nplugins = true\nroca_ops = true\ncron = true\nvector = false\n";

fn prompt(paths: &Paths) -> Res<(PathBuf, Option<String>)> {
    let path = paths.data.join("prompt.md");
    let (mut user, mut warning) = (String::new(), None);
    let old = match fs::read_to_string(&path) {
        Ok(old) => Some(old),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(err(e)),
    };
    let zoned = old.as_ref().is_some_and(|s| {
        s.starts_with("<!-- ROCA SYSTEM BEGIN -->") && s.contains("<!-- ROCA USER END -->")
    });
    if !zoned {
        if let Some(prior) = old {
            let backup = crate::session::skills::backup(&path, &prior)?;
            warning = Some(format!(
                "the agent prompt was migrated to its SYSTEM and USER zones; a copy of the previous file is kept at {}",
                backup
            ));
            if !prior.starts_with("## La Roca — local semantic memory\n") {
                user = prior;
                if !user.ends_with('\n') {
                    user.push('\n');
                }
            }
        }
        save(
            &path,
            format!(
                "<!-- ROCA SYSTEM BEGIN -->\n{PROMPT}<!-- ROCA SYSTEM END -->\n<!-- ROCA USER BEGIN -->\n{user}<!-- ROCA USER END -->\n"
            ),
        )?;
    }
    let registry = paths.home.join(".roca/artifacts.json");
    let mut doc: Value = match fs::read(&registry) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(err)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => json!({"schema":1,"artifacts":[]}),
        Err(e) => return Err(err(e)),
    };
    let entries = doc["artifacts"]
        .as_array_mut()
        .ok_or("invalid artifact registry")?;
    let item = json!({"kind":"prompt","path":path,"installed_version":crate::VERSION,"available_version":crate::VERSION,"system_sha256":bundles::digest(PROMPT),"format":"zoned-v1"});
    if let Some(found) = entries.iter_mut().find(|e| e["path"] == item["path"]) {
        *found = item;
    } else {
        entries.push(item);
    }
    save(&registry, format!("{doc:#}\n"))?;
    Ok((path, warning))
}

fn proof(db: &Connection, timeout: Duration) -> Res<Value> {
    let started = Instant::now();
    db.progress_handler(500, Some(move || started.elapsed() >= timeout))
        .map_err(err)?;
    let result = probe_words(db);
    db.progress_handler(0, None::<fn() -> bool>).map_err(err)?;
    if started.elapsed() >= timeout {
        return Err("word search could not be proven in time; the index was left as it was during the probe; retry with `roca init`".into());
    }
    result
}
fn probe_words(db: &Connection) -> Res<Value> {
    let mut first = None;
    let mut fault = None;
    let mut sources = Vec::new();
    if db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name='sessions')",
            [],
            |r| r.get(0),
        )
        .map_err(err)?
    {
        sources.push("main");
    }
    sources.push("plugin_roca_corpus");
    if db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name='plugin_roca_ops')",
            [],
            |r| r.get(0),
        )
        .map_err(err)?
    {
        sources.push("plugin_roca_ops");
    }
    for schema in sources {
        for (table, index, field) in [
            ("sessions", "sessions_fts", "title"),
            ("sessions", "sessions_fts", "project"),
            ("memories", "memories_fts", "content"),
            ("exchanges", "exchanges_fts", "human_text"),
            ("exchanges", "exchanges_fts", "agent_text"),
            ("thinking_blocks", "thinking_fts", "full_text"),
        ] {
            if schema == "plugin_roca_ops" && table != "memories" {
                continue;
            }
            let id = if table == "sessions" {
                "session_id"
            } else {
                "id"
            };
            let mut stmt=db.prepare(&format!("SELECT CAST({field} AS TEXT) FROM {schema}.{table} WHERE {field} IS NOT NULL ORDER BY {id} DESC")).map_err(err)?;
            for row in stmt.query_map([], |r| r.get::<_, String>(0)).map_err(err)? {
                let text = row.map_err(err)?.to_lowercase();
                let (mut best, mut score) = ("", (false, 0));
                for word in text.split(|c: char| !c.is_alphanumeric()) {
                    let len = word.chars().count();
                    let rank = (len >= 4 && word.chars().any(char::is_alphabetic), len);
                    if rank > score {
                        best = word;
                        score = rank;
                    }
                }
                if best.is_empty() {
                    continue;
                }
                let n=db.query_row(&format!("SELECT COUNT(*) FROM (SELECT rowid FROM {schema}.{index} WHERE {index} MATCH ? LIMIT 50)"),[format!("\"{best}\"")],|r|r.get::<_,i64>(0)).map_err(|e|format!("word search in {index} for {best:?}: {e}"))?;
                if n == 0 {
                    fault.get_or_insert_with(|| format!(
                        "the word index did not answer for {best:?}, a word {table} already holds"
                    ));
                    break;
                }
                if first.is_none() {
                    let mut result = json!({"ready":true,"word":best,"matches":n});
                    if n == 50 {
                        result["capped"] = json!(true);
                    }
                    first = Some(result);
                }
                break;
            }
        }
    }
    if let Some(message) = fault {
        return Err(message);
    }
    Ok(first.unwrap_or_else(||json!({"ready":false,"matches":0,"empty":true,"reason":"there is nothing searchable in this machine's agent history yet"})))
}
// A probe can time out on healthy data. Only attempt a rebuild on a
// failed lookup. Invalidate all per-table checkpoints, including those of
// an index which still claims to be complete after losing its contents.
fn rebuild(p: &Paths, cfg: &toml::Table) -> Res<()> {
    for (path, core) in [(&p.db, true), (&p.corpus, false)] {
        if core && layout(cfg) == "cutover" {
            continue;
        }
        let db = connect(path, false)?;
        db.execute(
            "DELETE FROM search_state WHERE key='lexical_index' OR key GLOB 'lexical_index:*'",
            [],
        )
        .map_err(err)?;
        adoption::lexical(&db, core)?;
    }
    if ops_served(p, cfg)? && p.ops.is_file() {
        connect(&p.ops, false)?
            .execute_batch("INSERT INTO memories_fts(memories_fts) VALUES('rebuild')")
            .map_err(err)?;
    }
    Ok(())
}

pub fn bedrock(db: &Connection) -> Res<Value> {
    // An unqualified core name also resolves the temporary compatibility
    // views when cutover has taken the old main database offline.
    let mut prefixes = vec![""];
    if crate::sql::schemas(db)?
        .iter()
        .any(|s| s == "plugin_roca_corpus")
    {
        prefixes.push("plugin_roca_corpus.");
    }
    let sources=prefixes.into_iter().map(|s|format!("
       SELECT started_at,project FROM {s}sessions
       UNION ALL SELECT human_timestamp,s.project FROM {s}exchanges e LEFT JOIN {s}sessions s USING(session_id)
       UNION ALL SELECT agent_timestamp,s.project FROM {s}exchanges e LEFT JOIN {s}sessions s USING(session_id)
       UNION ALL SELECT created_at,project FROM {s}memories")).collect::<Vec<_>>();
    db.query_row(&format!("WITH candidates(ts,project) AS ({}) SELECT ts,coalesce(project,'') FROM candidates WHERE julianday(ts) IS NOT NULL ORDER BY julianday(ts),project IS NULL,project LIMIT 1",sources.join(" UNION ALL ")),[],|r|{
        let project:String=r.get(1)?;
        let mut value=json!({"timestamp":r.get::<_,String>(0)?});
        if !project.is_empty(){value["project"]=json!(project);}
        Ok(value)
    }).optional().map(|v|v.unwrap_or(Value::Null)).map_err(err)
}

#[derive(Default, Clone)]
struct InitDisplay {
    setup: u128,
    total: u128,
    backup: Option<Value>,
    sources: Vec<String>,
}
thread_local! {
    static DISPLAY: std::cell::RefCell<InitDisplay> = std::cell::RefCell::default();
}
pub fn init(paths: &Paths, read_only: bool) -> Res<Value> {
    if read_only {
        return Err("init refuses to write in read-only mode".into());
    }
    let start = Instant::now();
    let mut p = paths.clone();
    p.config = p.data.join("config.toml");
    mkdir(&p.data)?;
    let cfg = config_toml(&p)?;
    prepare(&p, &cfg, false, false)?;
    let cutover = layout(&cfg) == "cutover";
    // Opening a corrupt file fails before residents are attached. A valid
    // SQLite file with a foreign schema reaches the layer sync first.
    let core = (!cutover).then(|| connect(&p.db, false)).transpose()?;
    let ops = connect(&p.ops, false)?;
    ops.execute_batch(include_str!("schema/layers.sql"))
        .map_err(err)?;
    drop(ops);
    let (status, built) = if let Some(db) = core {
        let status = adoption::adopt(&db, &p)?;
        let built = adoption::lexical(&db, true)?;
        (status, built)
    } else {
        (
            json!({"fresh":false,"verdict":"current","required_structures":0}),
            false,
        )
    };
    let setup_ms = start.elapsed().as_millis();
    let (mut ingest, sources) = crate::ingest::initialize(&p, built)?;
    // The first complete index is built over the entire initial batch.
    // Subsequent runs keep the incrementally updated FTS segments.
    if adoption::lexical(&connect(&p.corpus, false)?, false)? {
        ingest["index"]["lexical_built"] = json!(true);
    }
    let mut db = open(&p, true, false)?;
    let timeout = cfg
        .get("query")
        .and_then(|q| q.get("timeout_ms"))
        .and_then(toml::Value::as_integer)
        .filter(|n| *n > 0)
        .unwrap_or(5000);
    let budget = Duration::from_millis(timeout as u64);
    let mut search = proof(&db, budget);
    if search
        .as_ref()
        .is_err_and(|msg| !msg.starts_with("word search could not be proven in time"))
    {
        let start = Instant::now();
        // Immutable read handles cache the original pages, so close the
        // probe before rebuilding and prove the result with a fresh reader.
        drop(db);
        let rebuilt = rebuild(&p, &cfg);
        db = open(&p, true, false)?;
        search = rebuilt.and_then(|_| proof(&db, budget));
        ingest["index"]["lexical_built"] = true.into();
        let duration = ingest["index"]["elapsed_ms"].as_u64().unwrap_or_default();
        ingest["index"]["elapsed_ms"] = (duration + start.elapsed().as_millis() as u64).into();
    }
    let search = search.map_err(|msg| {
        if msg.starts_with("word search could not be proven in time") {
            msg
        } else {
            "word search is not working after one rebuild; next step: run `roca doctor`".to_owned()
        }
    })?;
    let floor = bedrock(&db)?;
    let (prompt_path, warning) = prompt(&p).unwrap_or_else(|e| {
        (
            PathBuf::new(),
            Some(format!(
                "write the agent prompt at {}: {e}",
                p.data.join("prompt.md").display()
            )),
        )
    });
    crate::ingest::seed_skills(&p, true)?;
    let mut result = json!({"config_path":p.config,"database":if status["fresh"]==true{"created"}else{"adopted"},
        "verdict":status["verdict"],"schema_structures":status["required_structures"]});
    for key in ["orphans", "repairs"] {
        if !status[key].is_null() {
            result[key] = status[key].clone();
        }
    }
    result["layers"] = json!(13);
    result["database_bytes"] = json!(fs::metadata(&p.db).map(|m| m.len()).unwrap_or_default());
    result["rows"] = ingest["counts_after"].clone();
    result["bedrock"] = floor;
    result["search_index"] = ingest["index"].clone();
    result["word_search"] = search;
    result["model"] = Value::Null;
    result["ingest"] = ingest;
    if !prompt_path.as_os_str().is_empty() {
        result["prompt_path"] = json!(prompt_path);
    }
    if let Some(s) = warning {
        result["warnings"] = json!([s]);
    }
    result["detected_model_binaries"] = Value::Null;
    result["missing_model_binaries"] = Value::Null;
    result["factory_default"] = json!(false);
    result["version"] = json!(crate::VERSION);
    result["source_sha"] = json!(crate::COMMIT);
    DISPLAY.with(|t| {
        *t.borrow_mut() = InitDisplay {
            setup: setup_ms,
            total: start.elapsed().as_millis(),
            backup: status.get("backup").cloned(),
            sources,
        }
    });
    Ok(result)
}

fn list(v: &Value) -> String {
    let s = v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if s.is_empty() { "none".into() } else { s }
}
fn count(n: &Value, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}
fn rows(v: &Value) -> String {
    [
        "memories",
        "sessions",
        "exchanges",
        "thinking_blocks",
        "tool_uses",
    ]
    .map(|n| format!("{n}={}", v[n]))
    .join(" ")
}

pub(super) fn render_init(p: &Paths, v: &Value, outcome: &str, elapsed: Duration) {
    let InitDisplay {
        mut setup,
        total,
        backup,
        sources,
    } = DISPLAY.with(|t| t.borrow().clone());
    setup += elapsed.as_millis().saturating_sub(total);
    let total = elapsed.as_millis().max(total);
    let text = |x: &str| v[x].as_str().unwrap_or_default();
    println!(
        "setup: {setup} ms\n  data directory: {}\n  configuration: {}\n  agents: checking known sources\n  database: inspecting {}",
        p.data.display(),
        text("config_path"),
        p.db.display()
    );
    let created = v["database"] == "created";
    println!("  database outcome: {outcome}");
    if let Some(Value::String(path)) = backup {
        println!("  backup verified beforehand at {path}");
    }
    let mut summary = if created {
        "created".into()
    } else {
        "verified".to_owned()
    };
    if !created && let Some(repairs) = v["repairs"].as_array() {
        summary.push_str(&format!(
            "; repairs applied ({}): {}",
            repairs.len(),
            repairs
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    println!(
        "  schema: {} required structures {summary}",
        v["schema_structures"]
    );
    if v.get("orphans").is_some() {
        println!("  tables outside v1, kept intact: {}", list(&v["orphans"]));
    }
    let i = &v["ingest"];
    println!(
        "  layers synced: {}\n  rows: {}",
        v["layers"],
        rows(&i["counts_before"])
    );
    for warning in v["warnings"].as_array().into_iter().flatten() {
        println!("warning: {}", warning.as_str().unwrap_or_default());
    }
    println!(
        "  agents detected: {}\n  agents not found: {}",
        list(&i["detected_agents"]),
        list(&i["agents_not_found"])
    );
    println!(
        "ingest: {} read · {} skipped · {} · {} ms",
        count(&i["files_read"], "file"),
        i["files_skipped"],
        count(&i["errors"], "error"),
        i["elapsed_ms"]
    );
    for source in sources {
        println!("{source}");
    }
    println!("delta: {}", rows(&i["delta"]));
    crate::ingest::render_outcome(i, false);
    println!(
        "index: full-text index ready · {} ms",
        v["search_index"]["elapsed_ms"]
    );
    let proof = &v["word_search"];
    if proof["ready"] == true {
        println!(
            "word search: ready · asked for {} and found it in {}{}",
            proof["word"],
            if proof["capped"] == true {
                "at least "
            } else {
                ""
            },
            count(&proof["matches"], "place")
        );
    } else {
        println!(
            "word search: nothing to search yet · {}",
            proof["reason"].as_str().unwrap_or_default()
        );
    }
    let floor = &v["bedrock"];
    if let Some(stamp) = floor["timestamp"].as_str() {
        let date =
            chrono::NaiveDate::parse_from_str(stamp.get(..10).unwrap_or_default(), "%Y-%m-%d")
                .map(|d| d.format("%d %b %Y").to_string())
                .unwrap_or(stamp.into());
        let suffix = floor["project"]
            .as_str()
            .map(|s| format!(" (first session: {s})"))
            .unwrap_or_default();
        println!("bedrock: your memory reaches back to {date}{suffix}");
    } else {
        println!("bedrock: your memory has no history yet");
    }
    println!(
        "total: {total} ms\nnext steps:\n  agent prompt: {}\n  Paste its contents into the agent instructions you choose.\n  skills: installed into every detected agent runtime\n  must-read: `roca` (what La Roca is) and `roca-operations` (how to search)\nsearch: ready; optional human answering: roca plugin install thellmwhisperer/roca-playground",
        text("prompt_path")
    );
}

pub fn index(paths: &Paths, read_only: bool, json: bool) -> Res<()> {
    let start = Instant::now();
    let db = open(paths, read_only, false)?;
    if read_only {
        return Err("La Roca is in read-only mode: this operation writes".into());
    }
    let mut built = false;
    if layout(&config_toml(paths)?) != "cutover" {
        adoption::adopt(&db, paths)?;
        built = adoption::lexical(&db, true)?;
    }
    drop(db);
    built |= adoption::lexical(&connect(&paths.corpus, false)?, false)?;
    let ms = start.elapsed().as_millis();
    if json {
        let result = json!({"lexical_built":built,"elapsed_ms":ms});
        crate::capture(&result);
        println!("{result:#}");
    } else {
        if built {
            println!("full-text index built");
        }
        println!("{ms} ms");
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/service/proof.rs"]
mod proof_tests;
