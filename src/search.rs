use crate::{
    COMMIT, Invocation, VERSION, capture,
    db::{self, Paths},
    print_json,
    sql::{self, err},
    toon,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};
fn label(db: &Connection, s: &str) -> String {
    if s != "main"
        && let Ok(file) = db.query_row(
            "SELECT file FROM pragma_database_list WHERE name=?1",
            [s],
            |r| r.get::<_, String>(0),
        )
        && let Some(dir) = std::path::Path::new(&file).parent()
        && let Ok(bytes) = std::fs::read(dir.join("plugin.json"))
        && let Ok(doc) = serde_json::from_slice::<Value>(&bytes)
        && let Some(name) = doc["databases"]
            .as_array()
            .and_then(|a| a.iter().find(|r| r["alias"] == s))
            .and_then(|d| d["name"].as_str())
    {
        return name.into();
    }
    if s == "plugin_roca_cron" {
        return "roca-cron".to_owned();
    }
    s.strip_prefix("plugin_roca_")
        .or_else(|| s.strip_prefix("plugin_"))
        .unwrap_or("core")
        .to_string()
}
pub(crate) fn parse_databases(raw: &str) -> Result<Vec<&str>, String> {
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let names: Vec<_> = raw.split(',').map(str::trim).collect();
    if names.contains(&"") {
        return Err("empty database name in --databases".into());
    }
    if names.len() > 1 && names.contains(&"all") {
        return Err("all cannot be combined with other database names".into());
    }
    Ok(names)
}
pub(crate) fn explicit_databases(raw: &str) -> Result<(), String> {
    if parse_databases(raw)?.is_empty() {
        return Err("empty database name in --databases".into());
    }
    Ok(())
}
pub fn scope(db: &Connection, selection: Option<&str>) -> Result<Vec<String>, String> {
    let requested = parse_databases(selection.unwrap_or_default())?;
    let all = sql::schemas(db)?;
    if requested.is_empty() || requested == ["all"] {
        return Ok(all);
    }
    let names: Vec<_> = all.iter().map(|x| label(db, x)).collect();
    let sources = sql::sources(db, &all);
    let mut list = vec![];
    let mut unknown = vec![];
    for name in requested {
        if let Some(i) = (0..all.len()).find(|&i| {
            names[i] == name
                || (all[i] != "main" && all[i] == name)
                || sources[i] == name
                || sources[i].strip_prefix("plugin:") == Some(name)
        }) {
            if !list.contains(&all[i]) {
                if i == 0 {
                    list.insert(0, all[i].clone());
                } else {
                    list.push(all[i].clone());
                }
            }
        } else {
            unknown.push(name);
        }
    }
    if !unknown.is_empty() {
        let mut seen = BTreeSet::new();
        let attached = names
            .into_iter()
            .filter(|s| seen.insert(s.clone()))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "unknown database {:?}; attached databases: {attached}",
            unknown.join(", ")
        ));
    }
    Ok(list)
}
const SURFACES: [(&str, &str, &str, &str); 4] = [
    (
        "sessions",
        "sessions_fts",
        "session_id",
        "coalesce(s.title,'')||char(10,10)||coalesce(s.project,'')",
    ),
    ("memories", "memories_fts", "id", "s.content"),
    (
        "exchanges",
        "exchanges_fts",
        "id",
        "coalesce(s.human_text,'')||char(10,10)||coalesce(s.agent_text,'')",
    ),
    ("thinking_blocks", "thinking_fts", "id", "s.full_text"),
];
fn tokens(q: &str) -> BTreeSet<String> {
    q.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && !matches!(c,'\u{e000}'..='\u{f8ff}'|'\u{f0000}'..='\u{ffffd}'|'\u{100000}'..='\u{10fffd}'))
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.chars()
                .map(|x| match x {
                    'á' | 'à' | 'â' | 'ä' | 'ã' => 'a',
                    'é' | 'è' | 'ê' | 'ë' => 'e',
                    'í' | 'ì' | 'î' | 'ï' => 'i',
                    'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
                    'ú' | 'ù' | 'ü' | 'û' => 'u',
                    'ç' => 'c',
                    c => c,
                })
                .collect()
        })
        .collect()
}
#[derive(Default)]
struct Hit {
    database: String,
    table: String,
    id: String,
    snippet: String,
    score: f64,
    fts: Option<usize>,
    vector: Option<(usize, f64)>,
    project: String,
    date: String,
}
impl Hit {
    fn key(&self) -> String {
        format!("{}.{}.{}", self.database, self.table, self.id)
    }
    fn value(&self, n: usize, budget: usize, term: &str) -> Value {
        let mut legs = vec![];
        if self.vector.is_some() {
            legs.push("vector")
        }
        if self.fts.is_some() {
            legs.push("fts")
        }
        let mut v = json!({"rank":n,"source":self.key(),"database":self.database,"table":self.table,"id":self.id,"legs":legs,"consensus":legs.len()==2,"rrf":self.score});
        if let Some((rank, score)) = self.vector {
            v["vector_score"] = json!(score);
            v["vector_rank"] = json!(rank)
        }
        if let Some(rank) = self.fts {
            v["fts_rank"] = json!(rank)
        }
        v["snippet"] = json!(sql::excerpt(&self.snippet, budget, term));
        v
    }
}
pub fn query(c: &Invocation, p: &Paths, ro: bool) -> Result<Value, String> {
    if c.flag("since")
        .is_some_and(|v| chrono::NaiveDate::parse_from_str(v, "%Y-%m-%d").is_err())
    {
        return Err("--since must be a date in YYYY-MM-DD format".into());
    }
    if c.flag("project").is_some_and(|v| v.trim().is_empty()) {
        return Err("--project must not be empty or whitespace".into());
    }
    // Search spans on-demand databases as well as the default SQL scope.
    let con = db::open_search(p, ro)?;
    query_on(c, p, &con, ro)
}
pub(crate) fn query_on(
    c: &Invocation,
    p: &Paths,
    con: &Connection,
    ro: bool,
) -> Result<Value, String> {
    let q = c.args.join(" ");
    let start = Instant::now();
    validate_question(&q)?;
    let cfg = db::config_toml(p)?;
    let setting = |k: &str, default: i64| {
        cfg.get("query")
            .and_then(|s| s.get(k))
            .and_then(|v| v.as_integer())
            .unwrap_or(default)
    };
    let top = match c.int("top", 10) {
        0 => 10,
        x => x as usize,
    };
    let k = setting("rrf_k", 60) as f64;
    let oversample = c.int("oversample", setting("oversample", 10)).max(1) as usize;
    let schemas = scope(con, c.flag("databases"))?;
    let mut surfaces = vec![];
    let mut df = BTreeMap::<String, i64>::new();
    let mut total = 0;
    let tokens = tokens(&q);
    let cutover = con.path().is_none_or(str::is_empty) && schemas.iter().any(|s| s == "main");
    if cutover {
        db::hub::search_views(con)?;
    }
    let corpus = schemas.iter().any(|s| s == "plugin_roca_corpus");
    for schema in &schemas {
        let using_views = cutover && schema == "main";
        let alias = if using_views {
            "temp".to_owned()
        } else {
            schema.replace('"', "\"\"")
        };
        for (table, index, id, body) in SURFACES {
            if using_views && corpus && table != "memories" {
                continue;
            }
            let fts = format!("\"{alias}\".{index}");
            let source = format!("\"{alias}\".{table}");
            let Ok(count) = con.query_row(&format!("SELECT count(*) FROM {source}"), [], |r| {
                r.get::<_, i64>(0)
            }) else {
                continue;
            };
            if count == 0 {
                continue;
            }
            let Ok(mut freq) = con.prepare(&format!(
                "SELECT count(*) FROM {fts} WHERE {index} MATCH ?1"
            )) else {
                continue;
            };
            total += count;
            for term in &tokens {
                let n = freq
                    .query_row([format!("\"{term}\"")], |r| r.get::<_, i64>(0))
                    .map_err(err)?;
                if n > 0 {
                    *df.entry(term.clone()).or_default() += n
                }
            }
            surfaces.push((schema, alias.clone(), table, index, id, body, source, fts))
        }
    }
    let terms = rare_terms(df, total, setting("max_rare_terms", 5) as usize);
    let expr = terms
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(" AND ");
    let mut matches = vec![];
    if !terms.is_empty() {
        for (schema, alias, table, index, id, body, source, fts) in surfaces {
            let (project, date, join) = match table {
                "memories" => ("s.project", "s.created_at", String::new()),
                "sessions" => ("s.project", "s.started_at", String::new()),
                _ => (
                    "owner.project",
                    "owner.started_at",
                    format!(
                        " LEFT JOIN \"{}\".sessions owner ON owner.session_id=s.session_id",
                        alias
                    ),
                ),
            };
            let has = |column: &str| {
                con.prepare(&format!("SELECT s.{column} FROM {source} s LIMIT 0"))
                    .is_ok()
            };
            let body = if table == "sessions" && !has("title") {
                "coalesce(s.project,'')"
            } else {
                body
            };
            let project = if project == "s.project" && !has("project") {
                "''"
            } else {
                project
            };
            let date = if date.starts_with("s.") && !has(&date[2..]) {
                "''"
            } else {
                date
            };
            let mut sql = format!(
                "SELECT CAST(s.{id} AS TEXT),trim({body}),bm25({index}),coalesce({project},''),coalesce({date},'') FROM {fts} JOIN {source} s ON s.rowid={index}.rowid{join} WHERE {index} MATCH ?1"
            );
            if table == "memories" && has("supersedes") {
                sql.push_str(&format!(" AND s.id NOT IN (SELECT supersedes FROM {source} WHERE supersedes IS NOT NULL)"));
                if has("status") {
                    sql.push_str(" AND s.status IS NOT 'resolved'");
                }
                if con
                    .prepare(&format!("SELECT expires_at FROM {source} LIMIT 0"))
                    .is_ok()
                {
                    sql.push_str(
                        " AND (s.expires_at IS NULL OR julianday(s.expires_at)>julianday('now'))",
                    )
                }
            }
            sql.push_str(" ORDER BY 3 LIMIT ?2");
            let mut stmt = con.prepare(&sql).map_err(err)?;
            let rows = stmt
                .query_map((&expr, oversample as i64), |row| {
                    Ok((
                        row.get::<_, f64>(2)?,
                        Hit {
                            database: label(con, schema),
                            table: table.into(),
                            id: row.get(0)?,
                            snippet: row.get(1)?,
                            project: row.get(3)?,
                            date: row.get(4)?,
                            ..Hit::default()
                        },
                    ))
                })
                .map_err(err)?;
            for row in rows {
                matches.push(row.map_err(err)?)
            }
        }
    }
    matches.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut docs = BTreeMap::new();
    for (i, (_, mut hit)) in matches.into_iter().take(oversample).enumerate() {
        hit.fts = Some(i + 1);
        hit.score = 1.0 / (k + (i + 1) as f64);
        docs.entry(hit.key()).or_insert(hit);
    }
    let (vector, mut notices) = vectors(c, p, &q, oversample, k, &mut docs, ro)
        .unwrap_or_else(|e| (false, vec![format!("vector search unavailable: {e}")]));
    if let Some(warning) = db::orphan_warning(p) {
        notices.insert(0, warning);
    }
    if ro && !p.corpus.is_file() {
        notices.insert(0, crate::reader::MISSING_CORPUS.into());
    }
    let mut engines = vec![];
    if !terms.is_empty() || !vector {
        engines.push("fts")
    }
    if vector {
        engines.push("vector")
    }
    let mut fused: Vec<_> = docs
        .into_values()
        .filter(|h| {
            c.flag("project").is_none_or(|v| h.project == v)
                && c.flag("since").is_none_or(|v| h.date.as_str() >= v)
                && (!c.has("require-both") || h.fts.is_some() && h.vector.is_some())
        })
        .collect();
    fused.sort_by(|a, b| b.score.total_cmp(&a.score));
    let hits: Vec<_> = fused
        .iter()
        .take(top)
        .enumerate()
        .map(|(i, h)| h.value(i + 1, c.int("max-chars", 500) as usize, &q))
        .collect();
    let mut out = json!({"question":q,"engines":engines});
    if !terms.is_empty() {
        out["terms"] = json!(terms)
    }
    if !notices.is_empty() {
        out["notices"] = json!(notices);
    }
    if notices.iter().any(|message| {
        let lower = message.to_lowercase();
        ["time limit", "deadline exceeded", "exceeded the time"]
            .iter()
            .any(|needle| lower.contains(needle))
    }) {
        out["degraded"] = json!("vector_timeout");
    }
    let mut names = BTreeSet::new();
    out["databases"] = json!(
        schemas
            .iter()
            .map(|s| label(con, s))
            .filter(|name| names.insert(name.clone()))
            .collect::<Vec<_>>()
    );
    if c.has("require-both") {
        out["require_both"] = json!(true)
    }
    out["top"] = json!(top);
    out["hits"] = json!(hits);
    out["row_count"] = json!(hits.len());
    out["latency_ms"] = json!(start.elapsed().as_millis());
    out["version"] = json!(VERSION);
    out["source_sha"] = json!(COMMIT);
    Ok(out)
}
fn shell(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "\\$")
            .replace('`', "\\`")
    )
}
pub fn text(v: &Value, mcp: bool) -> String {
    let list = |key: &str, sep: &str| {
        v[key]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(sep)
            })
            .unwrap_or_default()
    };
    let databases = list("databases", ",");
    let engines = list("engines", ",");
    let mode = match engines.as_str() {
        "vector" => "vector",
        "fts,vector" => "hybrid",
        _ => "fts",
    };
    let mut lines = vec![format!(
        "search {mode} · engines {} · {}",
        if engines.is_empty() { "none" } else { &engines },
        toon::duration(v["latency_ms"].as_i64().unwrap_or_default())
    )];
    if let Some(why) = v["degraded"].as_str().filter(|s| !s.is_empty()) {
        lines.push(format!("degraded: {why}"));
    }
    if !databases.is_empty() {
        lines.push(format!("databases: {}", list("databases", ", ")));
    }
    let databases = if databases.is_empty() {
        "corpus,ops"
    } else {
        &databases
    };
    for notice in v["notices"].as_array().into_iter().flatten() {
        lines.push(format!("notice: {}", notice.as_str().unwrap()))
    }
    if let Some(terms) = v["terms"].as_array() {
        lines.push(format!("terms[{}]: {}", terms.len(), list("terms", ", ")))
    }
    let rows = v["hits"].as_array().unwrap();
    if rows.is_empty() {
        lines.push("no matches in memory for that search".into())
    } else {
        let mut rendered = rows.clone();
        for row in &mut rendered {
            row["legs"] = json!(
                row["legs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("+")
            )
        }
        let cols: Vec<String> = [
            "rank",
            "source",
            "legs",
            "consensus",
            "vector_score",
            "vector_rank",
            "fts_rank",
            "snippet",
        ]
        .iter()
        .filter(|&&s| rendered.iter().any(|h| !h[s].is_null() && h[s] != false))
        .map(|s| s.to_string())
        .collect();
        for row in &mut rendered {
            if row["consensus"] == false {
                row["consensus"] = Value::Null
            }
        }
        lines.push(toon::rows(&cols, &rendered));
    }
    let question = v["question"].as_str().unwrap_or_default();
    let q = shell(question);
    let mut help: Vec<String> = if mcp {
        vec![
            "Call roca_vector_query for the fast semantic leg alone".into(),
            "Call roca_query again with require_both to keep only dual-confirmed hits".into(),
            "Call roca_exec with a SELECT to frame a cited source".into(),
        ]
    } else {
        vec![
            format!(
                "Run `roca vector query {q} 20 --databases {databases}` for the fast semantic leg alone (this command adds the full-text leg and fusion)"
            ),
            format!("Run `roca query {q} --json` for the complete result envelope"),
            format!("Run `roca query {q} --require-both` to keep only dual-confirmed hits"),
        ]
    };
    if mcp
        && ["handoff", "handover", "inbox"]
            .iter()
            .any(|term| question.to_lowercase().contains(term))
    {
        help.splice(
            0..0,
            [
                "Call roca_handoff_latest for the current project handoff".into(),
                "Call roca_pill_show with a slug when the question is about an inbox or pill"
                    .into(),
            ],
        );
    }
    if !mcp
        && let Some(h) = rows
            .iter()
            .find(|h| h["database"] == "corpus" && h["table"] == "exchanges")
    {
        let id = h["id"].as_str().unwrap().replace('\'', "''");
        let sql = format!(
            "SELECT exchange_number, human_text, agent_text FROM plugin_roca_corpus.exchanges WHERE session_id = (SELECT session_id FROM plugin_roca_corpus.exchanges WHERE id = '{id}') ORDER BY exchange_number"
        );
        help.push(format!(
            "Run `roca exec {} --max-chars 2000` to read the whole session of hit {}",
            shell(&sql),
            h["rank"]
        ));
    }
    lines.push(
        toon::help(&help.iter().map(String::as_str).collect::<Vec<_>>())
            .trim_end()
            .into(),
    );
    lines.join("\n")
}
pub fn run(c: &Invocation, p: &Paths, ro: bool) -> Result<(), String> {
    let v = query(c, p, ro)?;
    capture(&v);
    if c.has("json") {
        print_json(&v)
    } else {
        println!("{}", text(&v, false))
    }
    Ok(())
}
pub(crate) fn plugin_vector(
    cmd: &mut std::process::Command,
    core: Option<&std::path::Path>,
) -> Result<Value, String> {
    if let Some(host) = core
        && std::env::var("ROCA_VECTOR_ROCA_BINARY")
            .unwrap_or_default()
            .trim()
            .is_empty()
    {
        cmd.env("ROCA_VECTOR_ROCA_BINARY", host);
    }
    let answer = cmd.output().map_err(err)?;
    if !answer.status.success() {
        let note = if answer.stderr.is_empty() {
            format!("exit status {}", answer.status.code().unwrap_or(1))
        } else {
            String::from_utf8_lossy(&answer.stderr).trim().to_owned()
        };
        return Ok(json!({"notices":[format!("vector search unavailable: {note}")]}));
    }
    serde_json::from_slice(&answer.stdout).map_err(|e| {
        if e.is_eof() {
            "decode vector query: unexpected end of JSON input".to_owned()
        } else {
            format!("decode vector query: {e}")
        }
    })
}
fn vectors(
    c: &Invocation,
    p: &Paths,
    q: &str,
    n: usize,
    k: f64,
    docs: &mut BTreeMap<String, Hit>,
    ro: bool,
) -> Result<(bool, Vec<String>), String> {
    use crate::distribution::{companion, feature};
    if !feature(p, "vector") {
        return Ok((
            false,
            vec!["vector index is not installed; continuing with FTS-only".into()],
        ));
    }
    let Some(path) = companion(p, "vector") else {
        return Ok((
            false,
            vec!["vector plugin is not installed; continuing with FTS-only".into()],
        ));
    };
    let cfg = db::config_toml(p)?;
    let query = cfg.get("query");
    let threshold = query
        .and_then(|s| s.get("min_vector_score"))
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
        .unwrap_or(0.35);
    let mut cmd = std::process::Command::new(path);
    if ro {
        cmd.env("ROCA_READ_ONLY", "1");
    }
    cmd.arg("--db-path").arg(&p.db).args(["--json", "query"]);
    if !c.has("no-templates")
        && let Some(templates) = query
            .and_then(|s| s.get("templates"))
            .and_then(|s| s.as_array())
    {
        cmd.arg("--expand-templates");
        for t in templates {
            if let Some(s) = t.as_str() {
                cmd.args(["--template", s]);
            }
        }
    }
    cmd.arg("--min-score").arg(threshold.to_string());
    if let Some(d) = c.flag("databases") {
        cmd.args(["--databases", d]);
    }
    cmd.arg(q).arg(n.to_string());
    let data = plugin_vector(&mut cmd, Some(&std::env::current_exe().map_err(err)?))?;
    let mut notes: Vec<String> = data["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    if data["mixed_models"] == true {
        notes.push("mixed-model vector results cannot be fused; continuing with FTS-only".into());
        return Ok((false, notes));
    }
    let ok = fuse_vectors(&data, threshold, k, docs);
    Ok((ok, notes))
}
#[cfg(test)]
#[allow(non_snake_case)]
mod render_contracts {
    use super::*;
    fn answer(q: &str) -> Value {
        json!({"engines":["fts"],"question":q,"hits":[{"rank":1,"source":"memory:1","legs":["fts"],"snippet":"one"}]})
    }
    #[test]
    fn TestSearchKeepsHelpForOneHit() {
        let s = text(&answer("one exact hit"), false);
        assert!(s.contains("help[3]:"));
        assert!(s.contains("rows[1]"));
    }
    #[test]
    fn TestSearchNamesAVectorTimeoutBeforeTheHits() {
        let mut v = answer("timed out vector");
        v["degraded"] = "vector_timeout".into();
        v["notices"] = json!([
            "vector search unavailable: the validated SQL exceeded the time limit after 5s"
        ]);
        let body = text(&v, false);
        let at = body.find("notice:").unwrap();
        assert!(
            body.find("degraded: vector_timeout").unwrap() < at && at < body.find("rows[").unwrap()
        );
    }
    #[test]
    fn TestSearchHelpLeadsWithVectorQuery() {
        let mut v = answer("harbor lantern");
        v["engines"] = json!(["fts", "vector"]);
        v["databases"] = json!(["corpus", "ops"]);
        v["hits"]
            .as_array_mut()
            .unwrap()
            .push(json!({"rank":2,"source":"memory:2","legs":["vector"],"snippet":"two"}));
        let body = text(&v, false);
        assert!(body.contains("20 --databases corpus,ops"));
        assert!(body.contains("full-text leg and fusion"));
        assert!(body.find("roca vector query").unwrap() < body.find("--json").unwrap());
    }
    #[test]
    fn TestMCPSearchHintsHandoffTools() {
        let s = text(&answer("latest handover for project"), true);
        for hint in ["roca_handoff_latest", "roca_pill_show", "roca_vector_query"] {
            assert!(s.contains(hint));
        }
    }
    #[test]
    fn TestSearchBudgetClipsSnippetsWithoutClippingCitations() {
        let hit = Hit {
            database: "roca_ops".into(),
            table: "memories".into(),
            id: "1152921504606846976".into(),
            snippet: "x".repeat(1000),
            fts: Some(1),
            ..Default::default()
        };
        for budget in [20, 900, 0] {
            let mut v = answer("test");
            let mut a = hit.value(1, budget, "test");
            a.as_object_mut().unwrap().remove("fts_rank");
            v["hits"][0] = a;
            let expected = format!(
                "\n  1,roca_ops.memories.1152921504606846976,fts,{}…",
                "x".repeat(if budget == 0 { 499 } else { budget - 1 })
            );
            for mcp in [true, false] {
                let out = text(&v, mcp);
                assert!(out.contains(&expected), "{out}");
            }
        }
    }
}

fn validate_question(q: &str) -> Result<(), String> {
    if q.trim().is_empty() {
        return Err("question is empty; provide a natural-language question".into());
    }
    if q.chars().count() > 1000 {
        return Err(format!(
            "question must be at most 1000 characters (got {})",
            q.chars().count()
        ));
    }
    Ok(())
}

fn rare_terms(mut df: BTreeMap<String, i64>, total: i64, limit: usize) -> Vec<String> {
    df.retain(|_, n| *n > 0);
    let least = df.values().min().copied().unwrap_or(0);
    let mut rare: Vec<_> = df
        .into_iter()
        .filter(|(_, n)| *n == least || n * 50 <= total)
        .map(|(s, n)| (n, s))
        .collect();
    rare.sort();
    let terms: Vec<_> = rare.into_iter().take(limit).map(|(_, s)| s).collect();
    terms
}

fn fuse_vectors(data: &Value, threshold: f64, k: f64, docs: &mut BTreeMap<String, Hit>) -> bool {
    let mut candidates: Vec<_> = data["results"].as_array().into_iter().flatten().collect();
    let ok = data["vector_executed"] == true || !candidates.is_empty();
    candidates.sort_by_key(|v| v["rank"].as_i64());
    let mut seen = BTreeSet::new();
    for v in candidates {
        let score = v["score"].as_f64().unwrap_or_default();
        if score < threshold {
            continue;
        }
        let string = |key: &str| v[key].as_str().unwrap_or_default().to_owned();
        let mut h = Hit {
            database: string("database"),
            table: string("table"),
            id: string("id"),
            snippet: string("text"),
            ..Hit::default()
        };
        if h.table.is_empty() || !seen.insert(h.key()) {
            continue;
        }
        let rank = seen.len();
        let label = std::mem::take(&mut h.snippet);
        let hit = docs.entry(h.key()).or_insert(h);
        if !label.is_empty() {
            hit.snippet = label
        }
        hit.vector = Some((rank, score));
        hit.score += 1.0 / (k + rank as f64);
    }
    ok
}

#[cfg(test)]
#[path = "../tests/service/ranking.rs"]
mod ranking_tests;
