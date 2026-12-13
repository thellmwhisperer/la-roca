pub(crate) mod capabilities;
#[cfg(unix)]
pub(crate) mod ownership;
mod snapshots;
use crate::{
    COMMIT, Invocation, VERSION,
    db::{self, Paths},
    health, ingest, print_json,
    sql::{self, err},
    toon,
};
use chrono::Utc;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs};
const DUP: &str = "SELECT substr(session_id, 1, length(session_id) - 1) AS stem, started_at, title, COUNT(*) AS copies, group_concat(session_id, ' ') AS session_ids FROM plugin_roca_corpus.sessions WHERE length(session_id) > 0 GROUP BY stem, length(session_id), source_agent, started_at, title HAVING copies > 1";
fn count_memory(db: &rusqlite::Connection) -> i64 {
    let sources = sql::schemas(db).unwrap_or_default();
    let has = |name: &str| sources.iter().any(|s| s == name);
    let mut count = "SELECT COUNT(*) FROM memories".to_owned();
    if has("plugin_roca_ops") {
        let mut unique="SELECT content FROM plugin_roca_ops.core_memories UNION SELECT content FROM main.memories EXCEPT SELECT content FROM plugin_roca_ops.memories".to_owned();
        if db
            .query_row(
                "SELECT count(*) FROM main.sqlite_master WHERE name='memories'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
            == 0
        {
            unique = unique.replace(" UNION SELECT content FROM main.memories", "");
        }
        if has("plugin_roca_corpus") {
            unique.push_str(" EXCEPT SELECT content FROM plugin_roca_corpus.memories")
        }
        count = format!(
            "SELECT COUNT(*) FROM plugin_roca_ops.memories UNION ALL SELECT COUNT(*) FROM ({unique})"
        );
    }
    if has("plugin_roca_corpus") {
        count.push_str(" UNION ALL SELECT COUNT(*) FROM plugin_roca_corpus.memories")
    }
    db.query_row(
        &format!("SELECT sum(n) FROM (SELECT 0 AS n UNION ALL {count})"),
        [],
        |r| r.get(0),
    )
    .unwrap_or(0)
}
fn failures(p: &Paths) -> Value {
    let since = Utc::now() - chrono::Duration::hours(24);
    let mut recent = vec![];
    for entry in fs::read_dir(p.data.join("logs"))
        .into_iter()
        .flatten()
        .flatten()
    {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with("executions-")
        {
            continue;
        }
        for line in fs::read_to_string(entry.path()).unwrap_or_default().lines() {
            let Ok(row) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let is_mcp = row["source"] == "mcp" || row["command"].as_str().unwrap_or("").is_empty();
            let op = if is_mcp { "tool" } else { "command" };
            let operation = row[op].as_str().unwrap_or_default();
            let query = if is_mcp {
                matches!(operation, "roca_query" | "roca_sql" | "roca_explore")
            } else {
                matches!(operation, "query" | "explore")
            };
            if !query
                || row["ok"]
                    .as_bool()
                    .unwrap_or_else(|| row["exit_code"].as_i64().unwrap_or_default() == 0)
            {
                continue;
            }
            if row["timestamp"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .is_none_or(|t| t < since)
            {
                continue;
            }
            let result = &row["result"];
            let first = |values: &[&Value], default: &str| {
                values
                    .iter()
                    .find_map(|v| v.as_str().filter(|s| !s.is_empty()))
                    .unwrap_or(default)
                    .to_owned()
            };
            let mut item = json!({"timestamp":row["timestamp"],"source":first(&[&row["source"]],if is_mcp{"mcp"}else{"cli"}),"operation":operation});
            let q = first(&[&row["question"], &result["question"]], "");
            if !q.is_empty() {
                item["question"] = json!(q)
            }
            item["error"] = json!(first(
                &[
                    &row["error"],
                    &result["provider_error"],
                    &result["message"],
                    &row["fallback_reason"],
                    &row["degraded"],
                    &result["degraded"]
                ],
                "query failed"
            ));
            item["error_type"] = json!(first(
                &[
                    &row["error_type"],
                    &row["fallback_reason"],
                    &row["degraded"],
                    &result["degraded"]
                ],
                "query_error"
            ));
            if let Some(id) = row["correlation_id"].as_str().filter(|v| !v.is_empty()) {
                item["correlation_id"] = json!(id)
            }
            recent.push(item)
        }
    }
    recent.sort_by(|a, b| b["timestamp"].as_str().cmp(&a["timestamp"].as_str()));
    let total = recent.len();
    recent.truncate(5);
    json!({"since":since.to_rfc3339_opts(chrono::SecondsFormat::AutoSi,true),"count":total,"recent":if recent.is_empty(){Value::Null}else{json!(recent)}})
}
fn vector_report(c: &Invocation, p: &Paths) -> Option<Value> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let path = std::env::var_os("ROCA_VECTOR_RESIDENT_BINARY")
        .map(std::path::PathBuf::from)
        .or_else(|| crate::distribution::companion(p, "vector"))?;
    let mut cmd = Command::new(path);
    if let Some(path) = c.flag("db-path") {
        cmd.args(["--db-path", path]);
    }
    let mut child = cmd
        .args(["--json", "status"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        pipe.read_to_end(&mut out).ok()?;
        Some(out)
    });
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().ok()? {
            if !status.success() {
                return None;
            }
            break;
        }
        if start.elapsed() >= Duration::from_secs(8) {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let data: Value = serde_json::from_slice(&reader.join().ok()??).ok()?;
    let mut rows = vec![];
    for r in data["databases"].as_array()? {
        let mut row = json!({});
        for key in [
            "plugin",
            "database",
            "embedded_chunks",
            "candidate_chunks",
            "sidecar_bytes",
            "state",
            "index_lock",
            "compact_recommended",
        ] {
            if key == "index_lock" && r[key].as_str().unwrap_or("").is_empty() {
                continue;
            }
            row[key] = r[key].clone();
        }
        rows.push(row);
    }
    if rows.is_empty() {
        return None;
    }
    let mut report = json!({"databases":rows});
    let help: Vec<_> = data["help"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| {
            !s.is_empty()
                && *s != "Run `roca vector status --json` for the complete result envelope"
        })
        .collect();
    if !help.is_empty() {
        report["remedies"] = json!(help);
    }
    Some(report)
}
fn show_vector(report: &Value) {
    let Some(rows) = report["databases"].as_array() else {
        return;
    };
    println!("vector sidecars:");
    for row in rows {
        let number = |key: &str| {
            row[key]
                .as_i64()
                .map(|x| x.to_string())
                .unwrap_or_else(|| "unknown".into())
        };
        println!(
            "  {}/{} · {} chunks · {} bytes · state {} · lock {}{}",
            row["plugin"].as_str().unwrap_or(""),
            row["database"].as_str().unwrap_or(""),
            number("embedded_chunks"),
            number("sidecar_bytes"),
            row["state"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("-"),
            row["index_lock"].as_str().unwrap_or("unknown"),
            if row["compact_recommended"] == true {
                " · compact recommended"
            } else {
                ""
            }
        );
    }
    for line in report["remedies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        println!("      remedy: {line}");
    }
}
fn add_ownership(v: &mut Value, owners: &[Value], support: bool) {
    if owners.is_empty() {
        return;
    }
    if support {
        v["foreign_owned_count"] = json!(owners.len());
    } else {
        v["foreign_owned"] = json!(owners);
    }
}
fn ownership_details(owners: &[Value], support: bool) -> String {
    if owners.is_empty() {
        return String::new();
    }
    if support {
        return format!(
            "state ownership findings: {} (run \x60roca doctor\x60 locally for exact repair commands)\n",
            owners.len()
        );
    }
    let mut out = String::new();
    for owner in owners {
        let s = |field: &str| owner[field].as_str().unwrap_or_default();
        out.push_str(&format!(
            "state file owned by {}: {}\n      remedy: {}\n",
            s("owner"),
            s("path"),
            s("chown")
        ));
    }
    out
}
fn layer_repairs(p: &Paths, db: &rusqlite::Connection) -> Result<Vec<String>, String> {
    let ops = db::ops_enabled(p);
    let table = if ops {
        "plugin_roca_ops.memories"
    } else {
        "main.memories"
    };
    let Some(name) = p.ops.is_file().then_some(&p.ops) else {
        return Ok(vec![]);
    };
    let registry = db::connect(name, true)?;
    let mut known = registry
        .prepare("SELECT EXISTS(SELECT 1 FROM layers WHERE name=?)")
        .map_err(err)?;
    let mut stmt = db
        .prepare(&format!(
            "SELECT DISTINCT layer FROM {table} ORDER BY layer"
        ))
        .map_err(err)?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(err)?;
    let quoted = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let mut repairs = vec![];
    for layer in rows {
        let layer = layer.map_err(err)?;
        if !known
            .query_row([&layer], |r| r.get::<_, bool>(0))
            .map_err(err)?
        {
            repairs.push(format!(
                "roca layers add {} --db-path {}",
                quoted(&layer),
                quoted(&p.db.to_string_lossy())
            ));
        }
    }
    Ok(repairs)
}
fn describe(c: &Invocation, p: &Paths, ro: bool, owners: &[Value]) -> Result<(), String> {
    let db = db::open(p, ro, false)?;
    let floor = db::bedrock(&db).unwrap_or(Value::Null);
    let (cfg, mut warnings) = db::config::load(p)?;
    if !p.corpus.exists() {
        warnings.push("the bundled roca-corpus plugin that owns ingest is unavailable: the bundled plugin is not installed or is not declared resident; the answer covers core only".into())
    } else if let Some((groups, extra)) = crate::dedup::removable(&p.corpus) {
        let name = p.db.display().to_string().replace('\'', "'\"'\"'");
        let count = |n: i64, noun: &str| format!("{n} {noun}{}", if n == 1 { "" } else { "s" });
        warnings.push(format!("duplicate sessions: {} in {} share the id stem, id length, source_agent, started_at and title; nothing was changed. Repair: roca dedup sessions --db-path '{name}' (add --apply to write). List sibling candidates: roca exec \"{DUP}\" --db-path '{name}'",count(extra,"extra row"),count(groups,"group")));
    }
    if let Some(message) = db::orphan_warning(p) {
        warnings.push(message)
    }
    if crate::distribution::feature(p, "plugins") {
        warnings.extend(db::plugin_warnings(p));
    }
    let (mut agents, missing) = ingest::agents(p)?;
    // Doctor lists the sources exposed by DetectAgents, not every ingest adapter.
    agents.retain(|name| !matches!(name.as_str(), "qwen-code" | "antigravity" | "glm"));
    let prompt = p.data.join("prompt.md");
    let count = count_memory(&db);
    let mut v = json!({"version":VERSION,"source_sha":COMMIT,"config_path":p.config,"config_exists":p.config.exists(),"memories":count,"bedrock":floor,
        "detected_agents":agents,"detected_model_binaries":null,"missing_model_binaries":null,"factory_default":false,"providers":null});
    add_ownership(&mut v, owners, false);
    let repairs = layer_repairs(p, &db)?;
    if !repairs.is_empty() {
        v["layer_repairs"] = json!(repairs);
    }
    let plugin = p.plugins.join("roca-playground/roca-playground");
    if plugin.is_file() {
        let mut cmd = std::process::Command::new(plugin);
        cmd.args(["probe", "--db-path"]).arg(&p.db);
        if ro {
            cmd.arg("--read-only");
        }
        match cmd.output().map_err(|e| e.to_string()).and_then(|out| {
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            serde_json::from_slice::<Value>(&out.stdout).map_err(|e| e.to_string())
        }) {
            Ok(report) => {
                for field in [
                    "provider_narration",
                    "providers",
                    "titular_provider",
                    "interpreters",
                    "interpret_provider",
                    "explorers",
                    "explore_provider",
                    "model_disabled",
                    "factory_default",
                    "factory_default_provider",
                    "detected_model_binaries",
                    "missing_model_binaries",
                ] {
                    if let Some(value) = report.get(field) {
                        v[field] = value.clone()
                    }
                }
                if let Some(items) = report["warnings"].as_array() {
                    warnings.extend(items.iter().filter_map(Value::as_str).map(String::from))
                }
            }
            Err(e) => warnings.push(format!("playground provider probe: {e}")),
        }
    }
    if !warnings.is_empty() {
        v["warnings"] = json!(warnings)
    }
    let proposals = capabilities::proposals(p, c.flag("db-path"));
    if !proposals.is_empty() {
        v["capability_proposals"] = json!(
            proposals
                .iter()
                .map(|q| &q["Proposal"]["Alert"])
                .collect::<Vec<_>>()
        );
    }
    v["prompt_path"] = json!(prompt);
    v["prompt_exists"] = json!(prompt.is_file());
    let mut query = json!({"oversample":10,"expand_templates":false,"rrf_k":60,"min_vector_score":0.35,"max_rare_terms":5,"parallel_legs":true});
    if let Some(q) = cfg.get("query") {
        for (k, value) in query.as_object_mut().unwrap() {
            if let Some(x) = q.get(k) {
                *value = json!(x)
            }
        }
        if let Some(t) = q.get("templates").and_then(|t| t.as_array()) {
            query["expand_templates"] = json!(true);
            query["templates"] = json!(t)
        }
    }
    v["query"] = query.clone();
    let resident = crate::mcp::resident_status(p);
    if let Some(status) = resident.as_ref() {
        v["resident"] = status.clone()
    }
    let temp = std::env::temp_dir();
    v["query_failures"] = failures(p);
    if let Some(report) = vector_report(c, p) {
        v["vector"] = report;
    }
    let snapshots = snapshots::Snapshots::inspect(temp);
    v["read_only_snapshots"] = snapshots.json();
    let staging = db::plugin_staging(p, ro);
    v["plugin_staging"] = json!(staging);
    if c.has("json") {
        print_json(&v);
        return Ok(());
    }
    println!(
        "roca {VERSION} ({COMMIT})\ndatabase: {} · {count} memories",
        p.db.display()
    );
    if let Some(ts) = floor["timestamp"].as_str() {
        let date = chrono::NaiveDate::parse_from_str(ts.get(..10).unwrap_or_default(), "%Y-%m-%d")
            .map(|d| d.format("%d %b %Y").to_string())
            .unwrap_or(ts.into());
        println!(
            "bedrock: your memory reaches back to {date}{}",
            floor["project"]
                .as_str()
                .map(|s| format!(" (first session: {s})"))
                .unwrap_or_default()
        );
    } else {
        println!("bedrock: your memory has no history yet")
    }
    println!(
        "configuration: {}{}",
        p.config.display(),
        if p.config.exists() {
            ""
        } else {
            " (does not exist: defaults in use)"
        }
    );
    println!(
        "query: oversample {} · templates {} · rrf_k {} · min_vector_score {} · max_rare_terms {} · parallel_legs {}",
        query["oversample"],
        query["expand_templates"],
        query["rrf_k"],
        query["min_vector_score"],
        query["max_rare_terms"],
        query["parallel_legs"]
    );
    let join = |items: &[String]| {
        if items.is_empty() {
            "none".into()
        } else {
            items.join(", ")
        }
    };
    if let Some(status) = resident {
        let get = |k: &str| status[k].as_str().unwrap_or("");
        let ms = status["uptime_ms"].as_i64().unwrap_or_default();
        let duration = if ms < 1000 {
            format!("{ms}ms")
        } else {
            format!("{}s", ms as f64 / 1000.0)
        };
        println!(
            "resident: pid={} · uptime={duration} · attached clients={} · open connections={} · version {} ({}) · config {} · vector {} · roca_ops {} · serving {}",
            status["pid"],
            status["attached_clients"],
            status["open_connections"],
            get("version"),
            get("commit"),
            get("config_path"),
            status["vector"],
            status["roca_ops"],
            get("serving")
        );
        if let Some(wal) = status["wal_bytes"].as_object().filter(|w| !w.is_empty()) {
            println!("resident WALs:");
            for (path, len) in wal.iter().collect::<BTreeMap<_, _>>() {
                println!("  {path} · {len} bytes")
            }
        } else {
            println!("resident WALs: none")
        }
    } else {
        println!("resident: down")
    }
    println!(
        "agents detected: {}\nagents not found: {}\nauthentication: local agent models use their own CLI sessions; La Roca stores no secrets",
        join(&agents),
        join(&missing)
    );
    for w in warnings {
        println!("warning: {w}")
    }
    if !repairs.is_empty() {
        println!("runtime_layers_not_in_registry: failed");
        for command in repairs {
            println!("      remedy: run \x60{command}\x60");
        }
    }
    let narration = v["provider_narration"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("playground: optional plugin not installed or no provider declared");
    println!("{}", crate::style::diagnosis(&std::io::stdout(), narration));
    if prompt.exists() {
        println!(
            "agent prompt: {} (paste it into agent instructions)",
            prompt.display()
        )
    } else {
        println!(
            "agent prompt: missing at {}\n      remedy: run `roca init` to generate it",
            prompt.display()
        )
    }
    if !proposals.is_empty() {
        println!("open capability proposals:");
        for proposal in &proposals {
            println!(
                "  - {}",
                proposal["Proposal"]["Alert"].as_str().unwrap_or_default()
            );
        }
    }
    show_vector(&v["vector"]);
    println!("{}", snapshots.text());
    if staging.is_empty() {
        println!("plugin staging: none leftover")
    }
    for item in staging {
        println!(
            "plugin staging: {} · {} bytes · {}",
            item["path"].as_str().unwrap_or_default(),
            item["bytes"],
            item["cause"].as_str().unwrap_or_default()
        )
    }
    print!("{}", ownership_details(owners, false));
    println!(
        "query failures (last 24h): {}",
        v["query_failures"]["count"]
    );
    if let Some(entries) = v["query_failures"]["recent"].as_array() {
        let rows=entries.iter().map(|e|json!({"time":format!("{}Z",e["timestamp"].as_str().unwrap().get(..19).unwrap_or("")),"source":e["source"],"call":e["operation"],"type":e["error_type"],"error":sql::clip(e["error"].as_str().unwrap_or(""),160),"correlation_id":e["correlation_id"]})).collect::<Vec<_>>();
        println!(
            "{}",
            toon::rows(
                &["time", "source", "call", "type", "error", "correlation_id"].map(String::from),
                &rows
            )
        );
        if entries.iter().any(|e| {
            let msg = format!("{} {}", e["error_type"], e["error"]).to_ascii_lowercase();
            ["time limit", "timeout", "exceeded"]
                .iter()
                .any(|word| msg.contains(word))
        }) {
            println!(
                "Run roca vector query for the semantic leg alone; raise query.timeout_ms if the hybrid path is required"
            );
        }
    }
    if !ro {
        snapshots.offer()?;
        capabilities::offer(p, &proposals)?;
    }
    Ok(())
}
mod support;
use support::support;
fn text(v: &Value) {
    let t = support::escaped;
    let id = &v["identity"];
    let f = &v["federation"];
    println!(
        "```text\nroca support report  {}\n\nIDENTITY\nversion: {VERSION}\ncommit: {COMMIT}\nos/arch: {}/{}\ninstall_layout: {}\nbinary_shape: {}\n\nPLUGINS",
        t(&v["generated_at"]),
        t(&id["os"]),
        t(&id["arch"]),
        t(&id["install_layout"]),
        t(&id["binary_shape"])
    );
    if v["plugin_inventory"] == "unreadable" {
        println!("inventory: unreadable");
    }
    if v["plugins"].as_array().is_some_and(Vec::is_empty) && v["plugin_inventory"] != "unreadable" {
        println!("none");
    }
    for x in v["plugins"].as_array().unwrap() {
        println!(
            "{} {} origin={} source={} checksum={} state_dir={}",
            t(&x["name"]),
            t(&x["version"]),
            t(&x["origin"]),
            t(&x["source"]),
            t(&x["checksum"]),
            x["state_directory_present"]
        )
    }
    println!("\nFEATURE FLAGS");
    for name in [
        "strict_input",
        "ask_missing_referent",
        "plugins",
        "vector",
        "cron",
        "artifact_refresh",
        "roca_ops",
        "release_redirects",
    ] {
        println!(
            "{name}: {}",
            if v["features"][name] == true {
                "on"
            } else {
                "off"
            }
        )
    }
    println!(
        "\nFEDERATION\nmode: {}\nserving: {}\ncorpus_custody: {}\ncutover_eligible: {}\nstores:",
        t(&f["mode"]),
        t(&f["serving"]),
        t(&f["corpus_custody"]),
        f["cutover_eligible"]
    );
    for x in f["stores"].as_array().unwrap() {
        print!("  {}: ", t(&x["name"]));
        if let Some(items) = x["families"].as_object() {
            println!(
                "present  {}",
                items
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        } else if x["present"] == true {
            println!("unreadable")
        } else {
            println!("absent")
        }
    }
    if let Some(migrations) = f["migrations"].as_array().filter(|v| !v.is_empty()) {
        println!("migrations:");
        for m in migrations {
            println!(
                "  {} {}: {} eligible={}",
                t(&m["plugin"]),
                t(&m["name"]),
                t(&m["state"]),
                m["cutover_eligible"]
            );
        }
    } else if f["migrations_status"] == "unreadable" {
        println!("migrations: unreadable");
    } else {
        println!("migrations: none");
    }
    println!("\nHEALTH");
    let mut totals = BTreeMap::new();
    for x in v["health"].as_array().unwrap() {
        let s = t(&x["status"]);
        println!("{}: {s}", t(&x["name"]));
        *totals.entry(s).or_insert(0) += 1;
    }
    let counts = ["pass", "warn", "fail", "skipped"]
        .map(|s| format!("{s}={}", totals.get(s).unwrap_or(&0)))
        .join(" ");
    let agents = v["ingest"]["detected_agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(t)
        .collect::<Vec<_>>()
        .join(", ");
    println!("summary: {counts}\n\nVECTOR");
    let vector = &v["vector"];
    if vector.is_null() {
        println!("absent");
    } else {
        let chunks = vector["chunks"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, n)| format!("{}={n}", t(&json!(name))))
            .collect::<Vec<_>>()
            .join(" ");
        println!(
            "status: {}\nmodel: {}\ndimensions: {}\nstore_bytes: {}\nchunks: {chunks}",
            t(&vector["status"]),
            t(&vector["model"]),
            vector["dimensions"],
            vector["store_bytes"]
        );
        let d = &vector["last_delta"];
        if d.is_object() {
            print!(
                "last_delta: exit={} added={} updated={} removed={} unchanged={} chunks={}",
                d["exit_status"],
                d["added"],
                d["updated"],
                d["removed"],
                d["unchanged"],
                d["chunks"]
            );
            if d["finished_at"].is_string() {
                print!(" finished={}", t(&d["finished_at"]));
            }
            println!();
        }
    }
    println!(
        "\nINGEST\ndetected_agents: {}\nlast_ingest_at: {}\n```",
        if agents.is_empty() { "none" } else { &agents },
        if v["ingest"]["last_ingest_at"].is_string() {
            t(&v["ingest"]["last_ingest_at"])
        } else {
            "none".into()
        }
    );
}
pub fn run(c: &Invocation, p: &Paths, ro: bool) -> Result<(), String> {
    #[cfg(unix)]
    let owners = ownership::inspect(p);
    #[cfg(not(unix))]
    let owners: Vec<Value> = Vec::new();
    if c.has("report") {
        let mut v = support(p)?;
        add_ownership(&mut v, &owners, true);
        if c.has("json") {
            print_json(&v)
        } else {
            text(&v);
            print!("{}", ownership_details(&owners, true));
        };
        Ok(())
    } else {
        describe(c, p, ro, &owners)
            .inspect_err(|_| eprint!("{}", ownership_details(&owners, false)))
    }
}

#[cfg(test)]
#[path = "../tests/port/recent.rs"]
mod recent;
