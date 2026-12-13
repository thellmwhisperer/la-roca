//! Private SQL protocol used by the vector plugin. Each request goes through
//! the same read-only SQL validator as exec. A denied or interrupted query
//! has no connection state in common with the next one.
use crate::{
    Invocation,
    db::{self, Paths},
    sql,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{self, Write},
    sync::mpsc,
    thread,
};

fn txt(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

struct Database {
    name: String,
    source: String,
    schema: String,
    ids: Vec<(String, String)>,
}
struct Inventory {
    db: Connection,
    databases: Vec<Database>,
    warnings: Vec<String>,
}
impl Inventory {
    fn load(paths: &Paths, ro: bool) -> Result<Self, String> {
        let mut known = HashMap::new();
        let mut warnings = Vec::new();
        if ro && !paths.corpus.is_file() {
            warnings.push(MISSING_CORPUS.into());
        }
        for dir in fs::read_dir(&paths.plugins).into_iter().flatten().flatten() {
            let Ok(data) = fs::read(dir.path().join("plugin.json")) else {
                // A state directory created before its package is installed
                // is not yet a database. Keep the discovery warning in scope.
                let name = dir.file_name().to_string_lossy().into_owned();
                let schema = dir.path().join("semantic.yaml");
                if dir.file_type().is_ok_and(|t| t.is_dir())
                    && !name.starts_with('.')
                    && !schema.exists()
                    && !dir.path().join(".roca-plugin.json").exists()
                {
                    warnings.push(format!("plugin {name} is unavailable: read semantic.yaml: open {}: no such file or directory", schema.display()));
                }
                continue;
            };
            let Ok(plugin) = serde_json::from_slice::<Value>(&data) else {
                continue;
            };
            for db in plugin["databases"].as_array().into_iter().flatten() {
                let alias = txt(&db["alias"]);
                if alias.is_empty() || !alias.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    continue;
                }
                let name = txt(&db["name"]);
                let mut ids = vec![];
                for v in plugin["vector"]["databases"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|v| v["database"] == name)
                {
                    for t in v["tables"].as_array().into_iter().flatten() {
                        ids.push((txt(&t["name"]).into(), txt(&t["id_column"]).into()));
                    }
                }
                known.insert(alias.to_owned(), (name.to_owned(), ids));
            }
        }
        let db = db::open_search(paths, ro)?;
        let schemas = sql::schemas(&db)?;
        let databases = sql::sources(&db, &schemas)
            .into_iter()
            .zip(schemas)
            .map(|(source, schema)| {
                let (name, ids) = if schema == "plugin_roca_cron" {
                    ("roca-cron".to_owned(), vec![])
                } else {
                    known.remove(&schema).unwrap_or_else(|| {
                        (
                            schema
                                .strip_prefix("plugin_roca_")
                                .or_else(|| schema.strip_prefix("plugin_"))
                                .unwrap_or("core")
                                .into(),
                            vec![],
                        )
                    })
                };
                Database {
                    name,
                    source,
                    schema,
                    ids,
                }
            })
            .collect();
        warnings.sort();
        Ok(Self {
            db,
            databases,
            warnings,
        })
    }
    fn scope(&self, raw: &str) -> Result<Value, String> {
        let names = crate::search::parse_databases(raw)?;
        let mut selected = vec![];
        if names.is_empty() || names == ["all"] {
            selected.extend(self.databases.iter());
        } else {
            let mut unknown = vec![];
            for name in names {
                if let Some(found) = self.databases.iter().find(|db| {
                    db.name == name
                        || db.source == name
                        || db.source.strip_prefix("plugin:") == Some(name)
                        || (db.schema != "main" && db.schema == name)
                }) {
                    if !selected.iter().any(|db| db.schema == found.schema) {
                        if found.schema == "main" {
                            selected.insert(0, found)
                        } else {
                            selected.push(found)
                        }
                    }
                } else {
                    unknown.push(name);
                }
            }
            if !unknown.is_empty() {
                let all = self
                    .databases
                    .iter()
                    .map(|db| db.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(format!(
                    "unknown database {:?}; attached databases: {all}",
                    unknown.join(", ")
                ));
            }
        }
        let names = selected.iter().map(|d| &d.name).collect::<Vec<_>>();
        let choices = selected
            .iter()
            .map(|d| json!({"source":d.source,"database":d.name}))
            .collect::<Vec<_>>();
        let mut result = json!({"databases":names,"selected":choices});
        if !self.warnings.is_empty() {
            result["warnings"] = json!(self.warnings);
        }
        Ok(result)
    }
    fn column_type(&self, v: &Value) -> Result<Value, String> {
        let (schema, table, col) = (txt(&v["database"]), txt(&v["table"]), txt(&v["column"]));
        if !self
            .databases
            .iter()
            .any(|d| d.schema == schema && d.ids.iter().any(|(t, c)| t == table && c == col))
        {
            return Err(format!(
                "vector column {schema}.{table}.{col} is not declared"
            ));
        }
        let kind = self
            .db
            .query_row(
                "SELECT type FROM pragma_table_info(?,?) WHERE name=?",
                [table, schema, col],
                |r| r.get::<_, String>(0),
            )
            .map_err(|e| format!("read vector column {schema}.{table}.{col}: {e}"))?;
        Ok(json!({"type":kind}))
    }
}

const BUDGET: usize = 64 << 20;
pub(crate) const MISSING_CORPUS: &str = "the bundled roca-corpus plugin that owns ingest is unavailable: the bundled plugin is not installed or is not declared resident; the answer covers core only";
const PAGE: usize = 500;

// Each cursor owns a statement on a dedicated read-only connection. Keep the
// statement and its borrowed rows together on the worker's stack. Dropping
// the request sender releases both, including at EOF with a partial sweep.
struct Cursor {
    advance: mpsc::Sender<()>,
    pages: mpsc::Receiver<Result<Vec<Value>, String>>,
}
impl Cursor {
    fn open(p: &Paths, query: &str) -> Result<Self, String> {
        let db = db::open_sql(p, true, query)?;
        let (statement, source) = sql::prepare_cursor(&db, query)?;
        Self::start(db, statement, source)
    }
    fn start(db: Connection, statement: String, source: Option<String>) -> Result<Self, String> {
        let (advance, requests) = mpsc::channel();
        let (send, pages) = mpsc::channel();
        thread::Builder::new()
            .name("vector-reader".into())
            .spawn(move || {
                let read = || -> Result<(), String> {
                    let mut stmt = db.prepare(&statement).map_err(sql::err)?;
                    if !stmt.readonly() {
                        return Err("Only SELECT statements are allowed".into());
                    }
                    let names = stmt
                        .column_names()
                        .into_iter()
                        .map(String::from)
                        .collect::<Vec<_>>();
                    let mut rows = stmt.query([]).map_err(sql::err)?;
                    while requests.recv().is_ok() {
                        let mut page = vec![];
                        while page.len() < PAGE {
                            let Some(row) = rows.next().map_err(sql::err)? else {
                                break;
                            };
                            page.push(sql::row_value(row, &names, BUDGET, source.as_deref())?);
                        }
                        let done = page.len() < PAGE;
                        if send.send(Ok(page)).is_err() || done {
                            break;
                        }
                    }
                    Ok(())
                };
                if let Err(error) = read() {
                    let _ = send.send(Err(error));
                }
            })
            .map_err(sql::err)?;
        Ok(Self { advance, pages })
    }
    fn next(&self) -> Result<Vec<Value>, String> {
        // A failed prepare may already have closed the request channel.
        // Always receive the worker's explanation in that case.
        let _ = self.advance.send(());
        self.pages.recv().map_err(sql::err)?
    }
}

fn request(
    p: &Paths,
    db: &Inventory,
    cursors: &mut HashMap<String, Cursor>,
    v: Value,
) -> Result<Value, String> {
    if v["column_type"].is_object() {
        return db.column_type(&v["column_type"]);
    }
    if v["scope"] == true {
        return db.scope(txt(&v["databases"]));
    }
    let sql = txt(&v["sql"]);
    let id = txt(&v["cursor"]);
    let timeout = v["timeout_ms"].as_i64().unwrap_or(-1);
    if id.is_empty() {
        return sql::execute(p, true, sql, BUDGET, timeout);
    }
    let cursor = match cursors.remove(id) {
        Some(cursor) => cursor,
        None => Cursor::open(p, sql)?,
    };
    let rows = cursor.next()?;
    let count = rows.len();
    if count == PAGE {
        cursors.insert(id.into(), cursor);
    }
    let mut result = json!({"sql":""});
    if count > 0 {
        result["rows"] = Value::Array(rows);
    }
    result["row_count"] = json!(count);
    result["latency_ms"] = json!(0);
    result["version"] = json!("");
    result["source_sha"] = json!("");
    Ok(result)
}
pub fn run(c: &Invocation, p: &Paths, ro: bool) -> Result<(), String> {
    if c.name == "_database-scope" {
        let value = Inventory::load(p, ro)?.scope(c.flag("databases").unwrap_or_default())?;
        crate::print_json(&value);
        return Ok(());
    }
    let db = Inventory::load(p, true)?;
    let mut cursors = HashMap::new();
    let inputs = serde_json::Deserializer::from_reader(io::stdin().lock()).into_iter::<Value>();
    let mut output = io::stdout().lock();
    for item in inputs {
        let input = item.map_err(sql::err)?;
        let response = match request(p, &db, &mut cursors, input) {
            Ok(v) => json!({"result":v}),
            Err(e) => json!({"error":e}),
        };
        writeln!(output, "{}", crate::escape(response.to_string())).map_err(sql::err)?;
        output.flush().map_err(sql::err)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/service/reading.rs"]
pub(crate) mod reading_tests;
