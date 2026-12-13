use super::{Args, Paths, Result, db, err, print_json, writable};
use crate::toon;
use chrono::{DateTime, Duration, NaiveDateTime, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};

const OPS: &str = "plugin_roca_ops.memories";
const PILL_HELP: &[&str] = &[
    "Run `roca pill show <slug>` to load one pill",
    "Run `roca pill --json` for the complete envelope",
];
const HANDOFF_HELP: &[&str] = &["Run `roca handoff latest --json` for the complete envelope"];
pub(super) const MENU_HELP: &[&str] = &[
    "Run `roca vector query \"<topic>\" 20 --databases corpus,ops` to find the nearby rows",
    "Run `roca exec \"SELECT human_text, agent_text FROM plugin_roca_corpus.exchanges WHERE id = <id>\" --max-chars 2000` to read a cited row",
    "Run `roca query \"<topic>\"` only when you need the full-text leg and fusion as well",
];

fn project(input: &str) -> Result<String> {
    if !input.is_empty() {
        return Ok(input.to_owned());
    }
    let cwd = std::env::current_dir().map_err(|e| format!("resolve the working directory: {e}"))?;
    Ok(cwd
        .file_name()
        .ok_or("a project is required when the working directory has no basename")?
        .to_string_lossy()
        .into_owned())
}

fn open(paths: &Paths, ro: bool) -> Result<Connection> {
    let cfg = db::config_toml(paths)?;
    if cfg
        .get("features")
        .and_then(|v| v.get("roca_ops"))
        .and_then(|v| v.as_bool())
        != Some(true)
    {
        return Err(
            "session context requires features.roca_ops and an existing roca-ops database".into(),
        );
    }
    if paths.home.as_os_str().is_empty() {
        return Err("session context requires a HOME containing the roca-ops database".into());
    }
    if !paths.ops.is_file() {
        return Err(format!(
            "session context requires the existing roca-ops database at {}",
            paths.ops.display()
        ));
    }
    db::open(paths, ro, true)
}

fn parse_date(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s.trim())
        .map(|t| t.to_utc())
        .or_else(|_| {
            NaiveDateTime::parse_from_str(s.trim(), "%Y-%m-%d %H:%M:%S%.f").map(|t| t.and_utc())
        })
        .ok()
}

fn pill_slug(metadata: &str) -> String {
    serde_json::from_str::<Value>(metadata)
        .ok()
        .and_then(|v| v.get("pill_slug")?.as_str().map(|s| s.trim().to_owned()))
        .unwrap_or_default()
}

#[derive(Clone, Default)]
pub(super) struct Record {
    pub id: i64,
    pub supersedes: Option<i64>,
    layer: String,
    slug: String,
    project: String,
    created_at: String,
    timestamp: Option<DateTime<Utc>>,
    content: String,
}

impl Record {
    fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
        let created_at: String = r.get(3)?;
        let layer: String = r.get(1)?;
        let slug = if layer == "pill" {
            pill_slug(&r.get::<_, String>(5)?)
        } else {
            String::new()
        };
        Ok(Self {
            id: r.get(0)?,
            layer,
            project: r.get(2)?,
            timestamp: parse_date(&created_at),
            created_at,
            content: r.get(4)?,
            slug,
            supersedes: r.get(6)?,
        })
    }
    fn value(&self) -> Value {
        let mut v = json!({"id":self.id,"layer":self.layer});
        if !self.slug.is_empty() {
            v["slug"] = json!(self.slug)
        }
        if !self.project.is_empty() {
            v["project"] = json!(self.project)
        }
        v["status"] = json!("active");
        v["created_at"] = json!(self.created_at);
        v["content"] = json!(self.content);
        v
    }
}

fn records(name: &str, rows: &[Record]) -> String {
    if rows.is_empty() {
        return format!("{name}[0]:");
    }
    let slug = rows.iter().any(|r| !r.slug.is_empty());
    let project = rows.iter().any(|r| !r.project.is_empty());
    let mut text = format!(
        "{name}[{}]{{{}id,{}created_at,content}}:",
        rows.len(),
        if slug { "slug," } else { "" },
        if project { "project," } else { "" }
    );
    for r in rows {
        let mut values = vec![];
        if slug {
            values.push(toon::full(&r.slug));
        }
        values.push(format!("\"{}\"", r.id));
        if project {
            values.push(if r.project.is_empty() {
                "null".to_owned()
            } else {
                toon::full(&r.project)
            })
        }
        values.extend([toon::full(&r.created_at), toon::full(&r.content)]);
        text.push_str("\n  ");
        text.push_str(&values.join(","));
    }
    text
}

#[derive(Default)]
struct Pills {
    rows: Vec<Record>,
    unslugged: Vec<i64>,
}

impl Pills {
    fn read(db: &Connection, project: &str) -> Result<Self> {
        let mut stmt=db.prepare("SELECT id,layer,ifnull(project,''),ifnull(created_at,''),content,ifnull(metadata,'{}'),supersedes
            FROM plugin_roca_ops.memories WHERE layer='pill' AND status='active' AND (project=? OR project IS NULL)").map_err(err)?;
        let mut result = Self::default();
        for record in stmt.query_map([project], Record::from_row).map_err(err)? {
            let record = record.map_err(err)?;
            if record.slug.is_empty() {
                result.unslugged.push(record.id)
            } else {
                result.rows.push(record)
            }
        }
        result.unslugged.sort_unstable();
        result.rows.sort_by(|a, b| {
            b.timestamp
                .cmp(&a.timestamp)
                .then(a.slug.cmp(&b.slug))
                .then(b.id.cmp(&a.id))
        });
        let mut seen = HashSet::new();
        result.rows.retain(|r| seen.insert(r.slug.clone()));
        Ok(result)
    }
    fn value(&self, project: &str) -> Value {
        let mut result = json!({"project":project,"pills":self.rows.iter().map(Record::value).collect::<Vec<_>>()});
        if !self.unslugged.is_empty() {
            result["unslugged"] = json!(self.unslugged)
        }
        result
    }
    fn text(&self, project: &str) -> String {
        let mut lines = vec![
            format!("project: {}", toon::full(project)),
            records("pills", &self.rows),
        ];
        if !self.unslugged.is_empty() {
            lines.push(format!(
                "unslugged[{}]: {}",
                self.unslugged.len(),
                self.unslugged
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if self.rows.is_empty() {
            lines.push("no active pills".into())
        }
        lines.push(toon::help(PILL_HELP).trim_end().to_owned());
        lines.join("\n")
    }
    fn select(self, project: &str, implicit: bool, slug: &str, mcp: bool) -> Result<Self> {
        let slug = slug.trim();
        if slug.is_empty() {
            return Err("a pill slug is required".into());
        }
        if let Some(pos) = self.rows.iter().position(|r| r.slug == slug) {
            let row = self.rows.into_iter().nth(pos).unwrap();
            return Ok(Self {
                rows: vec![row],
                unslugged: vec![],
            });
        }
        let mut message = format!("no active pill with slug {slug:?} for project {project:?}");
        let mut lines = vec![];
        if !self.rows.is_empty() {
            lines.push(format!(
                "known slugs: {}",
                self.rows
                    .iter()
                    .map(|r| r.slug.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        }
        if implicit {
            lines.push("project scope came from the working directory".to_owned())
        }
        if !lines.is_empty() {
            let help = toon::help(&lines.iter().map(String::as_str).collect::<Vec<_>>());
            if mcp {
                message.push('\n');
                message.push_str(help.trim_end());
            } else {
                println!("{help}");
            }
        }
        Err(message)
    }
}

pub(super) fn pills(paths: &Paths, input: &str, slug: Option<&str>, json: bool) -> Result<()> {
    let project = project(input)?;
    let db = open(paths, true)?;
    let all = Pills::read(&db, &project)?;
    if let Some(slug) = slug {
        let one = all.select(&project, input.is_empty(), slug, false)?;
        if json {
            print_json(&one.rows[0].value());
        } else {
            println!("{}", one.text(&one.rows[0].project))
        }
    } else if json {
        print_json(&all.value(&project));
    } else {
        println!("{}", all.text(&project))
    }
    Ok(())
}

fn server_db(paths: &Paths) -> Result<Connection> {
    if !db::ops_enabled(paths) {
        return Err("session context requires features.roca_ops and the roca-ops database".into());
    }
    db::open(paths, true, true)
}

pub fn resident_context(paths: &Paths, op: &str, input: &Value) -> Result<Value> {
    let db = server_db(paths)?;
    let project = input["project"].as_str().unwrap_or_default();
    match op {
        "pill_list" => Ok(Pills::read(&db, project)?.value(project)),
        "pill_show" => {
            let slug = input["slug"].as_str().unwrap_or_default().trim();
            if slug.is_empty() {
                return Err("a pill slug is required".into());
            }
            Pills::read(&db, project)?
                .rows
                .into_iter()
                .find(|r| r.slug == slug)
                .map(|r| r.value())
                .ok_or_else(|| format!("no active pill with slug {slug:?} for project {project:?}"))
        }
        "handoff_latest" => {
            let rows = handoffs(&db, project, 0)?;
            let list = if rows.is_empty() {
                Value::Null
            } else {
                Value::Array(rows.iter().map(Record::value).collect())
            };
            Ok(json!({"project":project,"handoffs":list}))
        }
        "handoff_all" => {
            let since = input["since"]
                .as_str()
                .filter(|s| !s.starts_with("0001-01-01T00:00:00"))
                .and_then(parse_date);
            let limit = input["head_chars"].as_u64().unwrap_or_default() as usize;
            Ok(lab_json(&roster(&db, since, 0)?, since, limit))
        }
        _ => Err(format!("unknown resident operation {op:?}")),
    }
}

pub fn pill_mcp(paths: &Paths, input: &str, slug: &str) -> Result<Value> {
    let project = project(input)?;
    let all = Pills::read(&server_db(paths)?, &project)?;
    let one = all.select(&project, input.is_empty(), slug, true)?;
    Ok(mcp_text(one.text(&one.rows[0].project)))
}

pub(super) fn delete(paths: &Paths, slug: &str, read_only: bool) -> Result<()> {
    let mut db = open(paths, read_only)?;
    writable(read_only, "delete pill")?;
    let slug = slug.trim();
    if slug.is_empty() {
        return Err("a pill slug is required".into());
    }
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    let mut known = BTreeSet::new();
    let mut ids = vec![];
    {
        let mut stmt = tx
            .prepare(
                "SELECT id,ifnull(metadata,'{}') FROM plugin_roca_ops.memories WHERE layer='pill'",
            )
            .map_err(err)?;
        let mut rows = stmt.query([]).map_err(err)?;
        while let Some(r) = rows.next().map_err(err)? {
            let name = pill_slug(&r.get::<_, String>(1).map_err(err)?);
            if name == slug {
                ids.push(r.get::<_, i64>(0).map_err(err)?)
            }
            if !name.is_empty() {
                known.insert(name);
            }
        }
    }
    if ids.is_empty() {
        if !known.is_empty() {
            println!(
                "{}",
                toon::help(&known.iter().map(String::as_str).collect::<Vec<_>>())
            )
        }
        return Err(format!("no pill with slug {slug:?}"));
    }
    let mut deleted = 0;
    for id in ids {
        deleted += tx
            .execute(
                "DELETE FROM plugin_roca_ops.memories WHERE layer='pill' AND id=?",
                [id],
            )
            .map_err(|e| format!("delete pill {slug:?}: {}", err(e)))?;
    }
    tx.commit().map_err(err)?;
    println!("deleted: {deleted}\n");
    Ok(())
}

// Only handoffs and retirement markers belonging to the same project
// supersede a handoff. Other layers may refer to it without retiring it.
pub(super) fn current(db: &Connection, table: &str, project: Option<&str>) -> Result<Vec<Record>> {
    let sql = format!(
        "SELECT c.id,c.layer,ifnull(c.project,''),ifnull(c.created_at,''),c.content,'',c.supersedes
        FROM {table} c WHERE c.layer='handoff' AND c.status='active'
        AND ((?1 IS NULL AND ifnull(c.project,'')<>'') OR ifnull(c.project,'')=?1)
        AND NOT EXISTS (SELECT 1 FROM {table} r WHERE r.supersedes=c.id
            AND r.layer IN ('handoff','handoff-retirement') AND r.project IS c.project)"
    );
    let mut stmt = db.prepare(&sql).map_err(err)?;
    let mut rows = stmt
        .query_map(params![project], Record::from_row)
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    rows.sort_by(|a, b| {
        b.timestamp
            .cmp(&a.timestamp)
            .then(a.project.cmp(&b.project))
            .then(b.id.cmp(&a.id))
    });
    Ok(rows)
}

fn handoffs(db: &Connection, project: &str, limit: usize) -> Result<Vec<Record>> {
    let mut rows = current(db, OPS, Some(project))?;
    if rows.is_empty() && !project.is_empty() {
        let known = current(db, OPS, None)
            .unwrap_or_default()
            .into_iter()
            .map(|r| r.project)
            .collect::<BTreeSet<_>>();
        let names = if known.is_empty() {
            "(none)".to_owned()
        } else {
            known.into_iter().collect::<Vec<_>>().join(", ")
        };
        return Err(format!(
            "no handoff for project {project}; projects with handoffs: {names}"
        ));
    }
    if limit > 0 {
        rows.truncate(limit)
    }
    Ok(rows)
}

fn handoff_text(project: &str, rows: &[Record]) -> String {
    format!(
        "project: {}\n{}\n{}",
        toon::full(project),
        records("handoffs", rows),
        toon::help(HANDOFF_HELP).trim_end()
    )
}

fn mcp_text(text: String) -> Value {
    json!({"_meta":{"degraded":"","row_count":0},"content":[{"type":"text","text":text}]})
}

pub fn handoff_mcp(paths: &Paths, input: &str) -> Result<Value> {
    let project = project(input)?;
    let rows = handoffs(&server_db(paths)?, &project, 0)?;
    Ok(mcp_text(handoff_text(&project, &rows)))
}

pub fn hook_view(paths: &Paths, kind: &str) -> Result<String> {
    let scope = project("")?;
    let db = open(paths, true)?;
    if kind == "pills" {
        return Ok(Pills::read(&db, &scope)?.text(&scope));
    }
    let rows = handoffs(&db, &scope, if kind == "zcode" { 0 } else { 1 })?;
    if kind == "zcode" {
        return Ok(rows
            .iter()
            .map(|r| r.content.as_str())
            .collect::<Vec<_>>()
            .join("\n"));
    }
    Ok(handoff_heads(&scope, &rows, 3000, false))
}
fn handoff_heads(scope: &str, rows: &[Record], limit: usize, global_fallback: bool) -> String {
    let mut limit = limit.max(1);
    loop {
        let mut clipped = rows.to_vec();
        for row in &mut clipped {
            row.content = head(&row.content, limit);
            row.project = head(&row.project, limit);
            row.slug = head(&row.slug, limit);
            row.created_at = head(&row.created_at, limit);
        }
        let mut output = handoff_text(&head(scope, limit), &clipped);
        if global_fallback {
            output.push_str("\nfallback: global");
        }
        if output.len() < 4000 || limit == 1 {
            return output;
        }
        limit = (limit / 2).max(1);
    }
}

pub fn legacy_view(paths: &Paths, pill: bool, json: bool) -> Result<()> {
    if pill {
        return pills(paths, "", None, json);
    }
    if json {
        return latest(
            paths,
            &Args {
                integer: 1,
                ..Default::default()
            },
            true,
            true,
        );
    }
    match hook_view(paths, "handoff") {
        Ok(s) => println!("{s}"),
        Err(s) if s.starts_with("no handoff for project") => println!("{s}"),
        Err(s) => return Err(s),
    }
    Ok(())
}

fn parse_since(s: &str) -> Result<Option<DateTime<Utc>>> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let days = s
        .strip_suffix('d')
        .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|n| n.parse::<i64>().ok())
        .filter(|&n| n <= 106_751)
        .ok_or("--since must be a nonnegative day count like 30d")?;
    Ok(Some(Utc::now() - Duration::days(days)))
}

fn head(content: &str, limit: usize) -> String {
    if limit == 0 || content.chars().count() <= limit {
        content.to_owned()
    } else if limit <= 3 {
        content.chars().take(limit).collect()
    } else {
        content
            .chars()
            .take(limit - 3)
            .chain("...".chars())
            .collect()
    }
}

fn roster(db: &Connection, since: Option<DateTime<Utc>>, limit: usize) -> Result<Vec<Record>> {
    let mut rows = current(db, OPS, None)?;
    let mut seen = HashSet::new();
    rows.retain(|r| r.timestamp >= since && seen.insert(r.project.clone()));
    if limit > 0 {
        rows.truncate(limit)
    }
    Ok(rows)
}

fn lab_json(rows: &[Record], since: Option<DateTime<Utc>>, limit: usize) -> Value {
    let mut out = json!({});
    if let Some(date) = since {
        out["since"] = json!(date.to_rfc3339_opts(SecondsFormat::Secs, true))
    }
    out["rows"] = if rows.is_empty() {
        Value::Null
    } else {
        Value::Array(rows.iter().map(|r|json!({"project":r.project,"last_handoff":r.created_at,"head":head(&r.content,limit)})).collect())
    };
    out
}
fn lab_text(rows: &[Record]) -> String {
    let mut result = format!("lab[{}]{{project,last_handoff,head}}:", rows.len());
    for r in rows {
        result.push_str(&format!(
            "\n  {},{},{}",
            toon::full(&r.project),
            toon::full(&r.created_at),
            toon::full(&head(&r.content, 3000))
        ));
    }
    result
}

fn resident_handoffs(result: Result<Value>, all: bool, limit: usize, as_json: bool) -> Result<()> {
    let mut value = match result {
        Err(message) if !all && message.starts_with("no handoff for project") => {
            println!("{message}");
            return Ok(());
        }
        other => other?,
    };
    let key = if all { "rows" } else { "handoffs" };
    if let Some(rows) = value[key].as_array_mut()
        && limit > 0
    {
        rows.truncate(limit)
    }
    if as_json {
        print_json(&value);
        return Ok(());
    }
    let rows = value[key]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| {
            let field = |name: &str| row[name].as_str().unwrap_or_default().to_owned();
            Record {
                id: row["id"].as_i64().unwrap_or_default(),
                project: field("project"),
                created_at: field(if all { "last_handoff" } else { "created_at" }),
                content: field(if all { "head" } else { "content" }),
                ..Default::default()
            }
        })
        .collect::<Vec<_>>();
    if all {
        println!("{}\n", lab_text(&rows))
    } else {
        println!(
            "{}",
            handoff_text(value["project"].as_str().unwrap_or_default(), &rows)
        )
    }
    Ok(())
}

pub(super) fn latest(paths: &Paths, a: &Args, json: bool, read_only: bool) -> Result<()> {
    let input = a.get("project");
    let limit = a.integer as usize;
    if a.all_projects {
        if !input.is_empty() {
            return Err("--project cannot be combined with --all-projects".into());
        }
        let since = parse_since(a.get("since"))?;
        if !read_only
            && let Some(result) = crate::mcp::call_resident(
                paths,
                "handoff_all",
                &json!({"since":since.map(|v|v.to_rfc3339()).unwrap_or_else(||"0001-01-01T00:00:00Z".into()),"head_chars":3000}),
            )
        {
            return resident_handoffs(result, true, limit, json);
        }
        let rows = roster(&open(paths, true)?, since, limit)?;
        if json {
            print_json(&lab_json(&rows, since, 3000));
        } else {
            println!("{}\n", lab_text(&rows))
        }
    } else {
        let project = project(input)?;
        if !read_only
            && let Some(result) =
                crate::mcp::call_resident(paths, "handoff_latest", &json!({"project":project}))
        {
            return resident_handoffs(result, false, limit, json);
        }
        let rows = match handoffs(&open(paths, true)?, &project, limit) {
            Ok(rows) => rows,
            Err(s) if s.starts_with("no handoff for project") => {
                println!("{s}");
                return Ok(());
            }
            Err(s) => return Err(s),
        };
        if json {
            print_json(
                &json!({"project":project,"handoffs":rows.iter().map(Record::value).collect::<Vec<_>>()}),
            );
        } else {
            println!("{}", handoff_text(&project, &rows))
        }
    }
    Ok(())
}

fn nightly_failure(paths: &Paths) -> Option<(i64, String, String)> {
    let db = db::connect(&paths.cron, true).ok()?;
    db.query_row(
        "SELECT id,ride,substr(started_at,1,10) FROM journeys
        WHERE train='nightly' AND exit_code <> 0 AND id >= (
            SELECT max(id) FROM journeys WHERE train='nightly' AND plugin='core' AND ride='ingest')
        ORDER BY id DESC LIMIT 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
    .ok()
    .flatten()
}

pub(super) fn menu(paths: &Paths, json: bool) -> Result<()> {
    let db = open(paths, true).ok();
    let rows = db
        .as_ref()
        .and_then(|db| roster(db, None, 0).ok())
        .unwrap_or_default();
    let project = project("").unwrap_or_default();
    let pills = db.as_ref().and_then(|db| Pills::read(db, &project).ok());
    if json {
        let p = pills.map_or_else(|| json!({"project":"","pills":null}), |p| p.value(&project));
        print_json(&json!({"lab":lab_json(&rows,None,3000),"pills":p}));
        return Ok(());
    }
    if let Some((id, ride, date)) = nightly_failure(paths) {
        println!(
            "warning: nightly ride {ride:?} failed on {date}. See `roca exec \"SELECT error, stdout, stderr FROM plugin_roca_cron.journeys WHERE id = {id}\"`"
        )
    }
    if rows.is_empty() {
        println!("lab[0]:")
    } else {
        println!("{}", lab_text(&rows))
    }
    if pills.is_some() && !project.is_empty() {
        println!("project: {}", toon::full(&project))
    }
    if let Some(p) = pills.filter(|p| !p.rows.is_empty()) {
        println!("{}", records("pills", &p.rows))
    } else {
        println!("no active pills")
    }
    print!("{}", toon::help(MENU_HELP));
    Ok(())
}

pub(super) fn empty_menu_json() {
    print_json(&json!({"lab":lab_json(&[],None,3000),"pills":{"project":"","pills":null}}));
}
#[cfg(test)]
#[path = "../../tests/cli/sessions_direct.rs"]
mod session_contracts;
