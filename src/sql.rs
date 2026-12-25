use crate::{
    COMMIT, Invocation, VERSION, capture,
    db::{self, Paths},
    print_json, toon,
};
use regex::Regex;
use rusqlite::{
    Connection,
    hooks::{AuthAction, AuthContext, Authorization},
    types::ValueRef,
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};
pub fn clip(s: &str, budget: usize) -> String {
    excerpt(s, budget, "")
}
fn match_span(text: &str, term: &str) -> Option<(usize, usize)> {
    let fold = |s: &str| {
        s.chars()
            .map(|c| c.to_lowercase().next().unwrap())
            .collect::<String>()
    };
    let lower = fold(text);
    for word in term.split('+').filter(|s| !s.is_empty()) {
        let word = fold(word);
        if let Some(i) = lower.find(&word) {
            let start = lower[..i].chars().count();
            return Some((start, start + word.chars().count()));
        }
    }
    None
}
pub(crate) fn excerpt(s: &str, budget: usize, term: &str) -> String {
    let n = if budget == 0 { 500 } else { budget };
    let len = s.chars().count();
    if len <= n {
        return s.into();
    }
    if n >= 4
        && !term.is_empty()
        && let Some((start, end)) = match_span(s, term)
        && end >= n
    {
        let head = (n - 2) / 2;
        let suffix = n - head - 1;
        let offset = start.min(len - suffix);
        if offset > head {
            let tail = offset + suffix < len;
            let prefix = s.chars().take(head).collect::<String>();
            let matched = s
                .chars()
                .skip(offset)
                .take(suffix - usize::from(tail))
                .collect::<String>();
            return format!("{prefix}…{matched}{}", if tail { "…" } else { "" });
        }
    }
    format!("{}…", s.chars().take(n - 1).collect::<String>())
}
pub fn schemas(db: &Connection) -> Result<Vec<String>, String> {
    let mut q = db.prepare("PRAGMA database_list").map_err(err)?;
    let rows = q.query_map([], |r| r.get::<_, String>(1)).map_err(err)?;
    Ok(rows
        .filter_map(Result::ok)
        .filter(|s| s != "temp")
        .collect())
}
pub fn source(s: &str) -> String {
    if s == "main" {
        "core".into()
    } else {
        format!(
            "plugin:{}",
            s.trim_start_matches("plugin_").replace('_', "-")
        )
    }
}
// An external package can declare arbitrary aliases. Recover its source
// from the attached file, so read-only sessions need no registry writes.
pub(crate) fn sources(conn: &Connection, names: &[String]) -> Vec<String> {
    let lookup = |schema: &str| -> Option<String> {
        if matches!(
            schema,
            "main" | "plugin_roca_ops" | "plugin_roca_corpus" | "plugin_roca_cron"
        ) {
            return None;
        }
        let file: String = conn
            .query_row(
                "SELECT file FROM pragma_database_list WHERE name=?1",
                [schema],
                |r| r.get(0),
            )
            .ok()?;
        let dir = std::path::Path::new(&file).parent()?;
        let name = dir.file_name()?.to_str()?;
        let mut label = format!("plugin:{name}");
        if let Ok(data) = std::fs::read(dir.join("plugin.json"))
            && let Ok(doc) = serde_json::from_slice::<Value>(&data)
            && let Some(dbs) = doc["databases"].as_array()
            && dbs.len() > 1
            && let Some(db) = dbs.iter().find(|db| db["alias"] == schema)
        {
            label.push('/');
            label.push_str(db["name"].as_str()?);
        }
        Some(label)
    };
    names
        .iter()
        .map(|s| lookup(s).unwrap_or_else(|| source(s)))
        .collect()
}
pub fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub fn hidden(name: &str) -> bool {
    let n = name.rsplit('.').next().unwrap_or(name).to_lowercase();
    n.starts_with("sqlite_")
        || n.starts_with("pragma_")
        || include_str!("../assets/hidden.txt").lines().any(|s| s == n)
}
fn tokens(code: &str) -> Vec<regex::Match<'_>> {
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r#"(?s)--[^\n]*|/\*.*?(?:\*/|$)|'(?:''|[^'])*'|"(?:""|[^"])*"|`[^`]*`|\[[^\]]*\]|[\w$]+|\S"#
    ).unwrap()
    });
    TOKEN
        .find_iter(code)
        .filter(|x| !x.as_str().starts_with("--") && !x.as_str().starts_with("/*"))
        .collect()
}
// The old numeric identifiers are still part of the SELECT interface. Resolve
// exact equality only in the SELECT scope whose FROM/JOIN owns the ops alias.
fn resolve_ids(db: &Connection, sql: &str, schemas: &[String]) -> String {
    if !schemas.iter().any(|s| s == "plugin_roca_ops")
        || !sql
            .to_ascii_lowercase()
            .contains("plugin_roca_ops.memories")
    {
        return sql.into();
    }
    let spans = tokens(sql);
    let words = spans
        .iter()
        .map(|token| {
            token
                .as_str()
                .trim_matches(['"', '`', '[', ']'])
                .to_ascii_lowercase()
        })
        .collect::<Vec<_>>();
    let mut level = 0usize;
    let depths = words
        .iter()
        .map(|s| {
            if s == ")" {
                level = level.saturating_sub(1);
            }
            let at = level;
            if s == "(" {
                level += 1;
            }
            at
        })
        .collect::<Vec<_>>();
    let mut scopes = vec![];
    let mut ctes = std::collections::BTreeSet::new();
    for (start, word) in words.iter().enumerate() {
        if word != "select" {
            continue;
        }
        let end = (start + 1..words.len())
            .find(|&j| depths[j] < depths[start])
            .unwrap_or(words.len());
        let mut aliases = vec![];
        for j in start + 1..end.saturating_sub(1) {
            if depths[j] != depths[start] || !matches!(words[j].as_str(), "from" | "join") {
                continue;
            }
            let mut at = j + 2;
            if words[j + 1] == "plugin_roca_ops"
                && at + 1 < end
                && words[at] == "."
                && words[at + 1] == "memories"
            {
                at += 2;
            } else if !ctes.contains(&words[j + 1]) {
                continue;
            }
            aliases.push("");
            if at < end && words[at] == "as" {
                at += 1;
            }
            if at < end
                && !matches!(
                    words[at].as_str(),
                    "where"
                        | "join"
                        | "left"
                        | "right"
                        | "inner"
                        | "outer"
                        | "cross"
                        | "on"
                        | "group"
                        | "order"
                        | "limit"
                        | "offset"
                        | "having"
                        | "union"
                        | "except"
                        | "intersect"
                        | "window"
                        | "returning"
                )
            {
                aliases.push(words[at].as_str());
            }
        }
        if start >= 3 && words[start - 1] == "(" && words[start - 2] == "as" && !aliases.is_empty()
        {
            ctes.insert(words[start - 3].clone());
        }
        scopes.push((start, end, aliases));
    }
    let mut output = String::new();
    let mut previous = 0;
    for (i, word) in words.iter().enumerate() {
        if word != "id" || i + 2 >= words.len() || words[i + 1] != "=" {
            continue;
        }
        let Some((_, _, aliases)) = scopes
            .iter()
            .rev()
            .find(|(start, end, _)| *start <= i && i < *end)
        else {
            continue;
        };
        let qualified = i >= 2 && words[i - 1] == ".";
        let alias = if qualified { words[i - 2].as_str() } else { "" };
        if !aliases.contains(&alias) {
            continue;
        }
        let raw = spans[i + 2].as_str();
        let digits = raw
            .strip_prefix('\'')
            .and_then(|s| s.strip_suffix('\''))
            .unwrap_or(raw);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let start = spans[if qualified { i - 2 } else { i }].start();
        if start < previous {
            continue;
        }
        let prefix = if qualified {
            format!("{alias}.")
        } else {
            String::new()
        };
        let predicate = |id: &str| format!("{prefix}id = {id} OR {prefix}legacy_id = {id}");
        output.push_str(&sql[previous..start]);
        output.push('(');
        output.push_str(&predicate(digits));
        if let Ok(canonical)=db.query_row("SELECT CAST(canonical_id AS TEXT) FROM plugin_roca_ops.memory_id_remaps WHERE old_id=?",[digits],|r|r.get::<_,String>(0))
            && canonical!=digits&&!canonical.is_empty()&&canonical.bytes().all(|b|b.is_ascii_digit()) {
            output.push_str(" OR ");
            output.push_str(&predicate(&canonical));
        }
        output.push(')');
        previous = spans[i + 2].end();
    }
    output.push_str(&sql[previous..]);
    output
}

fn limit(statement: &str) -> Result<String, String> {
    if statement.contains('\0') {
        return Err("SQL parse error: embedded NUL byte".into());
    }
    let code = statement.trim();
    let tokens = tokens(code);
    let terms = tokens.iter().map(|m| m.as_str()).collect::<Vec<_>>();
    let n = terms
        .split(|s| *s == ";")
        .filter(|stmt| !stmt.is_empty())
        .count();
    if n > 1 {
        return Err(format!(
            "Only one statement is allowed, and this one has {n}"
        ));
    }
    let Some(first) = terms
        .first()
        .filter(|s| s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_'))
    else {
        return Err("Empty SQL".into());
    };
    if !first.eq_ignore_ascii_case("select") && !first.eq_ignore_ascii_case("with") {
        return Err("Only SELECT statements are allowed".into());
    }
    let mut depth = 0usize;
    let mut limit = None;
    for (i, t) in terms.iter().enumerate() {
        match *t {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            word if depth == 0 && word.eq_ignore_ascii_case("limit") => limit = Some(i),
            _ => {}
        }
    }
    let Some(i) = limit else {
        let end = tokens.last().unwrap().end();
        return Ok(format!(
            "{} LIMIT 1000{}",
            code[..end].trim_end_matches([';', ' ', '\t', '\n', '\r']),
            &code[end..]
        ));
    };
    let bad = "LIMIT must be a numeric literal";
    let number = |index: usize| {
        terms
            .get(index)
            .and_then(|word| word.parse::<i64>().ok())
            .ok_or(bad)
    };
    let mut count_index = i + 1;
    number(count_index)?;
    let mut end = i + 2;
    if let Some(next) = terms.get(end)
        && (*next == "," || next.eq_ignore_ascii_case("offset"))
    {
        if *next == "," {
            count_index = end + 1;
        }
        number(end + 1)?;
        end += 2;
    }
    if terms[end..].iter().any(|s| *s != ";") {
        return Err(bad.into());
    }
    let mut clean = code.to_owned();
    if number(count_index)? > 1000 {
        clean.replace_range(tokens[count_index].range(), "1000");
    }
    Ok(clean)
}

type Table = (String, String, Vec<String>, bool);
fn fts_shadows(name: &str) -> impl Iterator<Item = String> + '_ {
    ["data", "idx", "content", "docsize", "config"]
        .into_iter()
        .map(move |suffix| format!("{name}_{suffix}"))
}
fn ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

// Use SQLite itself to compile the SELECT against empty schemas. Neither
// stored data nor FTS5 maintenance reads participate in authorization.
fn validation_db(
    source: &Connection,
    names: &[String],
) -> Result<(Connection, Vec<Table>), String> {
    let db = Connection::open_in_memory().map_err(err)?;
    db.execute_batch(include_str!("db/schema/schema.sql"))
        .map_err(err)?;
    db.execute_batch(include_str!("db/schema/search.sql"))
        .map_err(err)?;
    for table in ["ingest_file_state", "search_state"] {
        db.execute_batch(&format!("DROP TABLE IF EXISTS {table}"))
            .map_err(err)?;
    }
    // Only the cutover hub opens an in-memory main schema. Before
    // cutover the custody copy is outside the public SELECT surface.
    let cutover = source.path().is_none_or(str::is_empty);
    let mut tables = Vec::new();
    for name in names {
        let schema = ident(name);
        let core = name == "main";
        if !core {
            db.execute("ATTACH DATABASE ':memory:' AS ?1", [name])
                .map_err(err)?;
        }
        let inspect = if core { &db } else { source };
        let declared = db::attached_tables(source, name)?;
        // Copy virtual tables only once. SQLite creates their own shadow
        // tables regardless of whether the index name ends in "_fts".
        let mut q=inspect.prepare(&format!("SELECT name, coalesce(sql,'') FROM {schema}.sqlite_schema WHERE type IN ('table','view')")).map_err(err)?;
        let mut columns = inspect
            .prepare("SELECT name FROM pragma_table_info(?1,?2) ORDER BY cid")
            .map_err(err)?;
        let names = q
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?
                        .to_ascii_lowercase()
                        .contains("using fts5"),
                ))
            })
            .map_err(err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(err)?;
        let shadows = names
            .iter()
            .filter(|(_, fts)| *fts)
            .flat_map(|(t, _)| fts_shadows(t))
            .collect::<std::collections::BTreeSet<_>>();
        for (table, fts) in names {
            if hidden(&table)
                || shadows.contains(&table)
                || !db::declared_table(name, &table)
                || declared
                    .as_ref()
                    .is_some_and(|tables| !tables.contains(&table))
                || (!cutover && name == "plugin_roca_ops" && table == "core_memories")
            {
                continue;
            }
            let cols = columns
                .query_map((&table, name), |r| r.get::<_, String>(0))
                .map_err(err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(err)?;
            if !core {
                let cols = cols.iter().map(|c| ident(c)).collect::<Vec<_>>().join(",");
                let qualified = format!("{schema}.{}", ident(&table));
                let create = if fts {
                    format!("CREATE VIRTUAL TABLE {qualified} USING fts5({cols})")
                } else {
                    format!("CREATE TABLE {qualified}({cols})")
                };
                db.execute_batch(&create).map_err(err)?;
            }
            tables.push((name.to_string(), table, cols, fts));
        }
    }
    Ok((db, tables))
}

fn translated(e: rusqlite::Error, sql: &str, tables: &[Table]) -> String {
    let raw = match &e {
        rusqlite::Error::SqlInputError { msg, .. } => msg.to_owned(),
        _ => e.to_string(),
    };
    let msg = raw.as_str();
    if let Some(t) = msg.strip_prefix("no such table: ") {
        return unreadable(t);
    }
    if let Some(t) = msg.strip_prefix("no such column: ") {
        let column = t.trim_matches(['"', '\'']);
        if let Some((alias, table)) = column.rsplit_once('.')
            && (table.to_lowercase().ends_with("_fts")
                || table.eq_ignore_ascii_case("documents_search"))
        {
            return format!(
                "MATCH takes the bare FTS table name: FROM {alias}.{table} WHERE {table} MATCH '...'"
            );
        }
        let mut message =
            format!("no such column: {column:?} does not exist in the referenced tables");
        let lower = sql.to_lowercase();
        let referenced = tables
            .iter()
            .filter(|(schema, table, _, _)| {
                schema != "main" && lower.contains(&format!("{schema}.{table}").to_lowercase())
            })
            .map(|(schema, table, cols, _)| format!("{schema}.{table} ({})", cols.join(", ")))
            .collect::<Vec<_>>();
        if !referenced.is_empty() {
            message.push_str(&format!("; columns: {}", referenced.join("; ")))
        }
        return message;
    }
    if let Some(f) = msg.strip_prefix("no such function: ") {
        return format!("Function {f:?} is not allowed");
    }
    if msg.contains("ambiguous column name") {
        return raw;
    }
    if ["syntax error", "incomplete input", "unrecognized token"]
        .iter()
        .any(|word| msg.contains(word))
    {
        return format!("SQL parse error: {msg}");
    }
    format!("the database refused this statement: {msg}")
}

#[derive(Default)]
struct Decision {
    denial: Option<String>,
    pending_match: bool,
}
fn validate(conn: &Connection, names: &[String], sql: &str) -> Result<Vec<Table>, String> {
    let (gate, tables) = validation_db(conn, names)?;
    let mut internal = Vec::new();
    let mut candidates = std::collections::BTreeMap::<String, (Vec<String>, Vec<String>)>::new();
    let mut indexes = vec![];
    for (schema, table, columns, fts) in &tables {
        if *fts {
            indexes.push((schema.clone(), table.clone()));
            internal.extend(fts_shadows(table).map(|n| (schema.clone(), n)));
        }
        if schema == "main" {
            continue;
        }
        let (owners, cols) = candidates.entry(table.clone()).or_default();
        owners.push(format!("{schema}.{table}"));
        for col in columns {
            if !cols.contains(col) {
                cols.push(col.clone());
            }
        }
    }
    // An unqualified name shared with any plugin resolves to an inert view.
    // Its underlying table lets the authorizer explain the possible owners.
    let mut shadows = std::collections::BTreeMap::new();
    for (i, (name, (owners, cols))) in candidates.into_iter().enumerate() {
        let key = format!("_roca_unqualified_{i}");
        let fields = cols.iter().map(|c| ident(c)).collect::<Vec<_>>().join(",");
        gate.execute_batch(&format!(
            "CREATE TEMP TABLE {key} ({fields}); CREATE TEMP VIEW {} AS SELECT * FROM temp.{key}",
            ident(&name)
        ))
        .map_err(err)?;
        shadows.insert(
            key,
            format!(
                "unqualified table {name:?}; candidates: {}",
                owners.join(", ")
            ),
        );
    }
    let status = Arc::new(Mutex::new(Decision::default()));
    let pending = status.clone();
    gate.authorizer(Some(move|ctx:AuthContext<'_>|{
        let schema=ctx.database_name.unwrap_or_default();
        let mut state=pending.lock().unwrap();
        let why=match ctx.action{
            AuthAction::Select|AuthAction::Recursive=>return Authorization::Allow,
            AuthAction::Read{table_name:t,column_name:c}=>{
                if schema=="temp" && shadows.contains_key(t){shadows[t].clone()}
                else if std::mem::take(&mut state.pending_match) && (!t.eq_ignore_ascii_case(c)||!indexes.iter().any(|(s,n)|s==schema&&n==t)){
                    if c.contains('.') {format!("MATCH takes the bare FTS table name: FROM {schema}.{t} WHERE {t} MATCH '...'")}
                    else {"MATCH is allowed only on a declared FTS5 table".into()}
                } else if hidden(t) || internal.iter().any(|(s,n)|s==schema && n==t) {unreadable(t)}
                else{return Authorization::Allow}
            }
            AuthAction::Function{function_name:f} if include_str!("../assets/functions.txt").lines().any(|s|s.eq_ignore_ascii_case(f))=>{
                if f.eq_ignore_ascii_case("match"){state.pending_match=true;}
                return Authorization::Allow
            }
            AuthAction::Function{function_name:f}=>format!("Function {f:?} is not allowed"),
            _=>"Only SELECT statements are allowed".into(),
        };
        state.denial.get_or_insert(why);
        Authorization::Deny
    })).map_err(err)?;
    let prepared = gate.prepare(sql);
    let state = status.lock().unwrap();
    if let Some(reason) = &state.denial {
        return Err(reason.clone());
    }
    let stmt = prepared.map_err(|e| translated(e, sql, &tables))?;
    if state.pending_match {
        return Err("MATCH is allowed only on a declared FTS5 table".into());
    }
    if !stmt.readonly() {
        return Err("Only SELECT statements are allowed".into());
    }
    guard_views(conn, names, sql)?;
    Ok(tables)
}

fn unreadable(table: &str) -> String {
    format!("no such table: {table:?} is not a table this query can read")
}

// The gate sees a declared view as a plain table. Only the live schema knows
// what the view reads, so compile the statement there too. The authorizer
// stays on the connection: SQLite asks again if the schema changes and it
// recompiles the statement before reading.
fn guard_views(conn: &Connection, names: &[String], sql: &str) -> Result<(), String> {
    let mut undeclared = std::collections::BTreeMap::new();
    for name in names {
        let Some(declared) = db::attached_tables(conn, name)? else {
            continue;
        };
        let mut objects = conn
            .prepare(&format!(
                "SELECT name FROM {}.sqlite_schema WHERE type IN ('table','view')",
                ident(name)
            ))
            .map_err(err)?;
        let hidden = objects
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(err)?
            .filter(|t| !t.as_ref().is_ok_and(|t| declared.contains(t)))
            .map(|t| t.map(|t| t.to_ascii_lowercase()))
            .collect::<Result<std::collections::BTreeSet<_>, _>>()
            .map_err(err)?;
        undeclared.insert(name.clone(), hidden);
    }
    if undeclared.is_empty() {
        return Ok(());
    }
    let denial = Arc::new(Mutex::new(None));
    let refused = denial.clone();
    conn.authorizer(Some(move |ctx: AuthContext<'_>| {
        // FTS5 reads its own shadow tables by column and outside any view. A
        // table read for its rows alone has no column, and SQLite may report
        // it without its view.
        if let AuthAction::Read {
            table_name: table,
            column_name: column,
        } = ctx.action
            && (ctx.accessor.is_some() || column.is_empty())
            && let Some(tables) = ctx.database_name.and_then(|s| undeclared.get(s))
        {
            let key = table.to_ascii_lowercase();
            if key.starts_with("sqlite_") || tables.contains(&key) {
                refused
                    .lock()
                    .unwrap()
                    .get_or_insert_with(|| unreadable(table));
                return Authorization::Deny;
            }
        }
        Authorization::Allow
    }))
    .map_err(err)?;
    // Any other failure to compile is reported by the stage that reads.
    let _ = conn.prepare(sql);
    let reason = denial.lock().unwrap().take();
    reason.map_or(Ok(()), Err)
}

fn provenance(sql: &str, names: &[String], tables: &[Table], sources: &[String]) -> String {
    static REFERENCE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)\b(?:from|join)\s+(?:main\.)?(\w+)\b"#).unwrap());
    let lower = sql.to_ascii_lowercase().replace(['"', '`'], "");
    let mut labels = vec![];
    let mut plugins = names
        .iter()
        .zip(sources)
        .filter(|(s, _)| s.as_str() != "main")
        .filter_map(|(s, label)| {
            lower
                .find(&format!("{}.", s.to_ascii_lowercase()))
                .map(|pos| (pos, label.clone()))
        })
        .collect::<Vec<_>>();
    plugins.sort_by_key(|p| p.0);
    if plugins.is_empty()
        || REFERENCE.captures_iter(&lower).any(|c| {
            tables
                .iter()
                .any(|(schema, name, _, _)| schema == "main" && name == &c[1])
        })
    {
        labels.push("core".into());
    }
    labels.extend(plugins.into_iter().map(|p| p.1));
    labels.join("+")
}
// A LIKE scan gets a suggestion only after a timeout. Resolve the owner of
// the indexed column, then quote the term for FTS, SQL, and the shell.
fn wildcard_hint(sql: &str, tables: &[Table]) -> Option<String> {
    static SOURCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)\b(?:from|join)\s+"?(\w+)"?\s*\.\s*"?(\w+)"?(?:\s+(?:as\s+)?"?(\w+)"?)?"#)
            .unwrap()
    });
    static LIKE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)\b(?:(\w+)\.)?(?:(\w+)\.)?(\w+)\s*\)*\s+like\s*\(*\s*'(%(?:''|[^'])*)'\s*\)*(?:\s+escape\s*\(*\s*'([^']*)')?"#).unwrap()
    });
    for comparison in LIKE.captures_iter(sql) {
        if comparison.get(5).is_some_and(|m| m.as_str() == "%") {
            continue;
        }
        let prefix = sql[..comparison.get(0)?.start()].trim_end_matches('(');
        if prefix.ends_with(char::is_alphanumeric) {
            continue;
        }
        let left = comparison.get(1).map(|m| m.as_str());
        let right = comparison.get(2).map(|m| m.as_str());
        let field = &comparison[3];
        for owner in SOURCE.captures_iter(sql) {
            let schema = &owner[1];
            let table = &owner[2];
            if right.is_some() && left.is_some_and(|s| !s.eq_ignore_ascii_case(schema)) {
                continue;
            }
            if let Some(name) = right.or(left)
                && !name.eq_ignore_ascii_case(table)
                && !owner
                    .get(3)
                    .is_some_and(|a| a.as_str().eq_ignore_ascii_case(name))
            {
                continue;
            }
            let index = if table.eq_ignore_ascii_case("thinking_blocks") {
                "thinking_fts".into()
            } else {
                format!("{table}_fts")
            };
            let Some((_, fts, _, _)) = tables.iter().find(|(s, t, cols, enabled)| {
                *enabled
                    && s.eq_ignore_ascii_case(schema)
                    && t.eq_ignore_ascii_case(&index)
                    && cols.iter().any(|c| c.eq_ignore_ascii_case(field))
            }) else {
                continue;
            };
            let mut term = comparison[4].trim_matches('%').replace("''", "'");
            if term.is_empty()
                || matches!(term.as_str(), "OR" | "AND" | "NOT")
                || !term.chars().all(char::is_alphanumeric)
            {
                term = ident(&term);
            }
            let literal = term.replace('\'', "''");
            let suggestion = format!(
                "SELECT rowid AS id FROM {}.{fts} WHERE {fts} MATCH '{literal}' AND {fts} MATCH '{} : {literal}'",
                ident(schema),
                ident(field)
            );
            let shell = suggestion
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('$', "\\$")
                .replace('`', "\\`");
            return Some(format!(
                "leading-wildcard LIKE on {schema}.{table}.{field} scanned text with an FTS twin; use MATCH for token search (not substring matching), or set --timeout-ms explicitly:\nroca exec \"{shell}\"\n"
            ));
        }
    }
    None
}

// encoding/json emits the shortest round-tripping decimal and switches to
// exponent notation at 1e-7 and 1e21. TOON uses six significant figures.
fn real(x: f64) -> Value {
    let literal = if x == 0.0 || (1e-6..1e21).contains(&x.abs()) {
        x.to_string()
    } else {
        format!("{x:e}")
    };
    serde_json::from_str(&literal).unwrap_or(Value::Null)
}
fn display_real(x: f64) -> String {
    let scientific = format!("{x:.5e}");
    let Some((mantissa, exponent)) = scientific.split_once('e') else {
        return scientific;
    };
    let exponent = exponent.parse::<i32>().unwrap_or_default();
    if !(-4..6).contains(&exponent) {
        let digits = mantissa.trim_end_matches('0').trim_end_matches('.');
        return format!("{digits}e{exponent:+03}");
    }
    let fixed = format!("{:.*}", (5 - exponent) as usize, x);
    if fixed.contains('.') {
        fixed.trim_end_matches('0').trim_end_matches('.').into()
    } else {
        fixed
    }
}
fn value(v: ValueRef<'_>, budget: usize) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => json!(n),
        ValueRef::Real(f) => real(f),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            json!(clip(&String::from_utf8_lossy(bytes), budget))
        }
    }
}
// A cursor validates LIMIT just like exec, but its consumer caps every page
// separately, so the unmodified statement may span more than 1,000 rows.
pub(crate) fn prepare_cursor(
    conn: &Connection,
    query: &str,
) -> Result<(String, Option<String>), String> {
    let all = schemas(conn)?;
    let sql = resolve_ids(conn, query.trim(), &all);
    limit(&sql)?;
    let tables = validate(conn, &all, &sql)?;
    conn.execute_batch("PRAGMA query_only=ON").map_err(err)?;
    let label = (all.len() > 1).then(|| provenance(&sql, &all, &tables, &sources(conn, &all)));
    Ok((sql, label))
}

pub(crate) fn row_value(
    row: &rusqlite::Row<'_>,
    cols: &[String],
    budget: usize,
    source: Option<&str>,
) -> Result<Value, String> {
    let mut obj = serde_json::Map::new();
    for (i, col) in cols.iter().enumerate() {
        obj.insert(col.clone(), value(row.get_ref(i).map_err(err)?, budget));
    }
    if let Some(source) = source
        && (!source.contains('+')
            || !obj
                .get("database")
                .and_then(Value::as_str)
                .is_some_and(|s| source.split('+').any(|label| label == s)))
    {
        obj.insert("database".into(), json!(source));
    }
    obj.sort_keys();
    Ok(Value::Object(obj))
}

fn execution_budget(configured: i64) -> Duration {
    Duration::from_millis(if configured > 0 {
        configured as u64
    } else {
        5000
    })
}

fn bind_deadline(conn: &Connection, duration: Duration) -> Result<Instant, String> {
    let executing = Instant::now();
    conn.progress_handler(500, Some(move || executing.elapsed() >= duration))
        .map_err(err)?;
    Ok(executing)
}

pub fn execute(
    p: &Paths,
    read_only: bool,
    sql: &str,
    budget: usize,
    timeout: i64,
) -> Result<Value, String> {
    let conn = db::open_sql(p, read_only, sql)?;
    execute_on(&conn, p, sql, budget, timeout)
}
fn execute_on(
    conn: &Connection,
    p: &Paths,
    sql: &str,
    budget: usize,
    timeout: i64,
) -> Result<Value, String> {
    let start = Instant::now();
    let all = schemas(conn)?;
    let sql = limit(&resolve_ids(conn, sql, &all))?;
    let tables = validate(conn, &all, &sql)?;
    conn.execute_batch("PRAGMA query_only=ON").map_err(err)?;
    let configured = if timeout < 0 {
        db::config_toml(p)?
            .get("query")
            .and_then(|q| q.get("timeout_ms"))
            .and_then(toml::Value::as_integer)
            .unwrap_or(0)
    } else {
        timeout
    };
    read_validated(
        conn,
        &sql,
        &tables,
        &all,
        budget,
        (timeout, configured),
        start,
    )
}
/// The select has passed schema validation. Only this stage has access to
/// the live connection and the query's execution budget.
fn read_validated(
    conn: &Connection,
    sql: &str,
    tables: &[Table],
    all: &[String],
    budget: usize,
    (timeout, configured): (i64, i64),
    start: Instant,
) -> Result<Value, String> {
    let duration = execution_budget(configured);
    let executing = bind_deadline(conn, duration)?;
    let deadline = || {
        let mut reason = format!("the validated SQL exceeded the time limit after {duration:?}");
        if timeout < 0
            && let Some(hint) = wildcard_hint(sql, tables)
        {
            reason.push_str("; ");
            reason.push_str(&hint);
        }
        reason
    };
    let report = |e: rusqlite::Error| {
        if e.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) {
            return deadline();
        }
        format!("run the validated query: {e}")
    };
    let mut stmt = conn.prepare(sql).map_err(report)?;
    if !stmt.readonly() {
        return Err("Only SELECT statements are allowed".into());
    }
    let mut cols: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let count = cols.len();
    let tagged = all.len() > 1;
    if tagged && !cols.iter().any(|x| x == "database") {
        cols.push("database".into())
    }
    let sources = sources(conn, all);
    let provenance = provenance(sql, all, tables, &sources);
    let mut rows = Vec::new();
    let mut iter = stmt.query([]).map_err(report)?;
    while let Some(row) = iter.next().map_err(report)? {
        rows.push(row_value(
            row,
            &cols[..count],
            budget,
            tagged.then_some(&provenance),
        )?);
    }
    if executing.elapsed() >= duration {
        return Err(deadline());
    }
    let mut result = json!({"sql":sql,"columns":cols});
    if !rows.is_empty() {
        result["rows"] = json!(rows)
    }
    result["row_count"] = json!(rows.len());
    if tagged {
        result["databases"] = json!(sources)
    }
    result["latency_ms"] = json!(start.elapsed().as_millis());
    result["version"] = json!(VERSION);
    result["source_sha"] = json!(COMMIT);
    Ok(result)
}
pub(crate) fn row_output(cols: &[String], rows: &[Value], budget: usize) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let clean = |text: &str| {
        clip(
            &text.split_whitespace().collect::<Vec<_>>().join(" "),
            budget,
        )
    };
    if let ([column], [row]) = (cols, rows)
        && row.as_object().is_some_and(|r| r.len() == 1)
        && let Some(cell) = row.get(column).filter(|v| !v.is_null())
    {
        return match cell {
            Value::String(s) => clean(s),
            Value::Number(n) if n.is_f64() => display_real(n.as_f64().unwrap()),
            Value::Number(n) if n.as_i64().is_some_and(|n| n.unsigned_abs() >= 1 << 53) => {
                toon::quote(&n.to_string())
            }
            _ => cell.to_string(),
        };
    }
    let mut present = rows
        .iter()
        .filter_map(Value::as_object)
        .flat_map(|r| r.keys())
        .collect::<std::collections::BTreeSet<_>>();
    let mut order = cols
        .iter()
        .filter(|name| present.remove(*name))
        .cloned()
        .collect::<Vec<_>>();
    order.extend(present.into_iter().cloned());
    let mut printed = rows.to_vec();
    for row in &mut printed {
        for cell in row.as_object_mut().into_iter().flat_map(|m| m.values_mut()) {
            match cell {
                Value::Number(n) if n.is_f64() => {
                    *cell = serde_json::from_str(&display_real(n.as_f64().unwrap()))
                        .unwrap_or(Value::Null)
                }
                Value::String(s) if budget < usize::MAX => *s = clean(s),
                _ => {}
            }
        }
    }
    toon::rows(&order, &printed)
}
pub fn text(v: &Value, mcp: bool) -> String {
    let mut lines = vec![v["sql"].as_str().unwrap_or_default().to_owned()];
    if let Some(dbs) = v["databases"].as_array() {
        lines.push(format!(
            "databases: {}",
            dbs.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }
    let cols = v["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    let rows = v["rows"].as_array().map_or(&[][..], Vec::as_slice);
    let n = rows.len();
    let scalar = n == 1 && cols.len() == 1 && rows[0].as_object().is_some_and(|r| r.len() == 1);
    if n > 0 {
        // The SQL executor already clipped every text cell to --max-chars.
        lines.push(row_output(&cols, rows, usize::MAX));
    }
    let count = v["row_count"].as_i64().unwrap_or(n as i64);
    lines.push(format!(
        "{} · {}",
        toon::quantity(count, "row", None),
        toon::duration(v["latency_ms"].as_i64().unwrap_or_default())
    ));
    if n > 0 && !scalar {
        lines.push(
            toon::help(if mcp {
                &["Call roca_exec again with max_chars 2000 to expand text fields"]
            } else {
                &[
                    "Run `roca exec \"<SELECT>\" --json` for the complete result envelope",
                    "Run `roca exec \"<SELECT>\" --max-chars 2000` to expand text fields",
                ]
            })
            .trim_end()
            .to_owned(),
        )
    }
    lines.join("\n")
}
pub fn run(c: &Invocation, p: &Paths, ro: bool) -> Result<(), String> {
    let result = execute(
        p,
        ro,
        &c.args.join(" "),
        c.int("max-chars", 500) as usize,
        c.int("timeout-ms", -1),
    )?;
    capture(&result);
    if c.has("json") {
        print_json(&result)
    } else {
        println!("{}", text(&result, false))
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/service/sqlgate.rs"]
mod gate_tests;

#[cfg(test)]
#[path = "../tests/service/hub.rs"]
mod hub_tests;
