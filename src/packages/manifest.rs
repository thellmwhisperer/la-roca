//! Manifest checks for data and executable packages.
use super::*;
use roca::platform::fs::PermissionsExt;
use std::collections::HashSet;

fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn keys(v: &Value, allowed: &str) -> Result<()> {
    if let Some(k) = v.as_object().and_then(|o| {
        o.keys()
            .find(|k| !allowed.split_whitespace().any(|s| s == *k))
    }) {
        return Err(format!("json: unknown field {k:?}"));
    }
    Ok(())
}
fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .enumerate()
            .all(|(i, c)| c == '_' || c.is_alphabetic() || i > 0 && c.is_numeric())
}
fn sqlite(name: &str) -> bool {
    matches!(
        name.rsplit('.')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str(),
        "sqlite" | "sqlite3" | "db"
    ) && name.contains('.')
}
pub(super) fn sidecar(name: &str) -> String {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    format!("{stem}.vector.{ext}")
}
pub(super) fn databases(old: &Value) -> Vec<String> {
    if old["kind"] == "executable" {
        return vec![];
    }
    let dbs = array(&old["databases"]);
    if dbs.is_empty() {
        vec![text(old, "database").into()]
    } else {
        dbs.iter()
            .map(|s| s.as_str().unwrap_or_default().to_owned())
            .collect()
    }
}
pub(super) fn receipt(old: &Value) -> Result<()> {
    keys(old,"schema name source version checksum kind risk custody database databases executable executable_file state_directory files").map_err(|e|format!("parse {RECEIPT}: {e}"))?;
    let valid = match text(old, "kind") {
        "" | "data" => databases(old).iter().all(|s| safe_file(s)),
        "executable" => old["risk"] == "executable" && safe_file(text(old, "executable_file")),
        _ => false,
    };
    if !valid
        || old["schema"] != 1
        || !safe_name(text(old, "name"))
        || ["source", "version", "checksum"]
            .iter()
            .any(|k| text(old, k).is_empty())
        || old["files"]
            .as_object()
            .is_some_and(|o| o.keys().any(|n| !safe_file(n)))
    {
        return Err(format!("{RECEIPT} is incomplete or unsupported"));
    }
    Ok(())
}

pub(super) fn companion_args(m: &Value, program: &str) -> Result<Vec<String>> {
    let declaration = &m["companion"];
    keys(declaration, "executable args")?;
    let executable = text(declaration, "executable");
    if !safe_file(executable) || executable != program {
        return Err(format!(
            "{META} has invalid companion executable {executable:?}"
        ));
    }
    if !declaration["args"].is_null() && !declaration["args"].is_array() {
        return Err(format!("{META} has invalid companion arguments"));
    }
    array(&declaration["args"])
        .iter()
        .map(|v| {
            let arg = v.as_str().unwrap_or_default();
            if arg.trim().is_empty() || arg.contains('\0') {
                Err(format!("{META} has an empty companion argument"))
            } else {
                Ok(arg.to_owned())
            }
        })
        .collect()
}

pub(super) fn inspect(dir: &Path, m: &Value) -> Result<(Vec<String>, bool, bool)> {
    let name = text(m, "name");
    let legacy = ![
        "binary",
        "databases",
        "verbs",
        "capabilities",
        "semantic",
        "vector",
    ]
    .iter()
    .any(|k| m.get(k).is_some());
    if legacy {
        keys(
            m,
            "schema name version kind custody state_directory companion",
        )
        .map_err(|e| format!("parse {META}: {e}"))?;
    } else {
        validate(m).map_err(|e| format!("parse {META}: {e}"))?;
    }
    if m["schema"] != 1 || !safe_name(name) || text(m, "version").trim().is_empty() {
        return Err(format!("{META} needs schema 1, a safe name, and a version"));
    }
    let program = if name.starts_with("roca-") {
        name.to_owned()
    } else {
        format!("roca-{name}")
    };
    let rides = dir.join("rides.toml").symlink_metadata().is_ok();
    if let Ok(info) = dir.join(&program).symlink_metadata() {
        if info.is_file() && info.permissions().mode() & 0o111 == 0 {
            return Err(format!("plugin executable {program} is not executable"));
        }
        if legacy && m["kind"] == "executable" && info.is_file() {
            let state = text(m, "state_directory");
            if !state.is_empty() && (!safe_name(state) || state == program) {
                return Err("invalid executable state directory".into());
            }
            if rides {
                crate::cron::inspect_rides(dir, name)?;
            }
            if !m["companion"].is_null() {
                companion_args(m, &program)?;
            }
            return Ok((vec![], m["custody"] == true, false));
        }
        if !info.is_file() {
            return Err(
                "only local data plugins and standalone session companions are supported".into(),
            );
        }
        if !legacy && m["binary"] != "roca" && m["binary"] != program {
            return Err(format!(
                "{META} declares binary {} but the package supplies {program:?}",
                m["binary"]
            ));
        }
    }
    if !legacy && m["binary"] != "roca" && !dir.join(&program).is_file() {
        return Err(format!(
            "{META} declares binary {} but the package supplies \"\"",
            m["binary"]
        ));
    }
    if rides {
        crate::cron::inspect_rides(dir, name)?;
    }
    if !m["companion"].is_null() {
        if !dir.join(&program).is_file() {
            return Err("companion executable is missing".into());
        }
        companion_args(m, &program)?;
    }
    if legacy {
        match text(m, "kind") {
            "" | "data" => (),
            "executable" => {
                return Err(format!("executable plugin {name} has no {program} payload"));
            }
            other => {
                return Err(format!(
                    "{META} kind is {other:?}, want \"data\" or \"executable\""
                ));
            }
        }
        if m["custody"] == true || !text(m, "state_directory").is_empty() {
            return Err(format!(
                "{META} data packages declare custody and writable state in semantic.yaml"
            ));
        }
        let (db, custody) = legacy_data(dir).map_err(|e| format!("inspect plugin package: {e}"))?;
        return Ok((vec![db], custody, true));
    }
    let dbs = array(&m["databases"]);
    Ok((
        dbs.iter().map(|d| text(d, "path").into()).collect(),
        dbs.iter().any(|d| d["custody"] == true),
        false,
    ))
}

pub(crate) fn validate(m: &Value) -> Result<()> {
    keys(
        m,
        "schema name version binary databases semantic vector verbs capabilities companion",
    )?;
    let name = text(m, "name");
    let binary = text(m, "binary");
    if m["schema"] != 1 {
        return Err(format!(
            "{META} schema is {}, want 1",
            m["schema"].as_i64().unwrap_or_default()
        ));
    }
    if name.is_empty()
        || name.starts_with('.')
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || "-_.".contains(c))
    {
        return Err(format!("{META} has invalid plugin name {name:?}"));
    }
    if text(m, "version").trim().is_empty() {
        return Err(format!("{META} has no version"));
    }
    if !safe_file(binary) {
        return Err(format!("{META} has invalid binary {binary:?}"));
    }
    if !m["companion"].is_null() {
        companion_args(m, binary)?;
    }
    let databases = array(&m["databases"]);
    if databases.is_empty() {
        return Err(format!("{META} declares no databases"));
    }
    let mut names = HashSet::new();
    let mut paths = BTreeMap::new();
    let mut aliases = HashSet::new();
    for d in databases {
        keys(d, "name path alias attachment custody retention")?;
        let name = text(d, "name");
        let path = text(d, "path");
        let alias = text(d, "alias");
        if !identifier(name) || !names.insert(name) {
            return Err(format!(
                "{META} has invalid or repeated database name {name:?}"
            ));
        }
        if !safe_file(path) || paths.insert(path, name).is_some() {
            return Err(format!(
                "{META} has invalid or repeated database path {path:?}"
            ));
        }
        if !sqlite(path) {
            return Err(format!(
                "database {name} path {path:?} is not a SQLite filename"
            ));
        }
        if !identifier(alias) || !aliases.insert(alias) {
            return Err(format!(
                "{META} has invalid or repeated database alias {alias:?}"
            ));
        }
        attachment(text(d, "attachment"), &format!("database {name}"))?;
        if text(d, "retention").trim().is_empty() {
            return Err(format!(
                "database {name} has no plugin-owned retention policy"
            ));
        }
        if !d["custody"].is_null() && !d["custody"].is_boolean() {
            return Err(format!("database {name} has invalid custody"));
        }
    }
    for d in databases {
        let sidecar = sidecar(text(d, "path"));
        if let Some(collision) = paths.get(sidecar.as_str()) {
            return Err(format!(
                "derived sidecar for database {} at {sidecar:?} collides with database {collision:?}",
                d["name"]
            ));
        }
    }
    keys(&m["semantic"], "databases")?;
    let mut seen = HashSet::new();
    for s in array(&m["semantic"]["databases"]) {
        keys(s, "database description questions tables")?;
        let db = text(s, "database");
        if !names.contains(db) {
            return Err(format!(
                "semantic database {db:?} has no database declaration"
            ));
        }
        if !seen.insert(db) {
            return Err(format!("semantic database {db:?} is repeated"));
        }
        semantic(s, META).map_err(|e| format!("database {db}: {e}"))?;
    }
    for d in databases {
        let db = text(d, "name");
        if !seen.contains(db) {
            return Err(format!("database {db:?} has no semantic declaration"));
        }
    }
    if !m["vector"].is_null() {
        vectors(m)?
    }
    let mut capabilities = HashSet::new();
    for cap in array(&m["capabilities"]) {
        keys(cap, "name command")?;
        let name = text(cap, "name");
        if !identifier(name) || !capabilities.insert(name) {
            return Err(format!(
                "{META} has invalid or repeated capability {name:?}"
            ));
        }
        let command = array(&cap["command"]);
        if command.is_empty() {
            return Err(format!("capability {name} has no command"));
        }
        if command
            .iter()
            .any(|a| a.as_str().unwrap_or_default().trim().is_empty())
        {
            return Err(format!("capability {name} has an empty command argument"));
        }
    }
    let mut verbs = HashSet::new();
    for v in array(&m["verbs"]) {
        keys(v, "name description capability")?;
        let name = text(v, "name");
        if !identifier(name) || !verbs.insert(name) {
            return Err(format!("{META} has invalid or repeated verb {name:?}"));
        }
        if text(v, "description").trim().is_empty() {
            return Err(format!("verb {name} has no description"));
        }
        let cap = text(v, "capability");
        if !capabilities.contains(cap) {
            return Err(format!("verb {name} names missing capability {cap:?}"));
        }
    }
    Ok(())
}
fn attachment(a: &str, label: &str) -> Result<()> {
    if !matches!(a, "resident" | "on-demand") {
        return Err(format!(
            "{label} attachment is {a:?}, want \"resident\" or \"on-demand\""
        ));
    }
    Ok(())
}
fn semantic(s: &Value, source: &str) -> Result<()> {
    if text(s, "description").trim().is_empty() {
        return Err(format!("{source} has no description"));
    }
    let tables = array(&s["tables"]);
    if tables.is_empty() {
        return Err(format!("{source} describes no tables"));
    }
    let mut questions = !array(&s["questions"]).is_empty();
    let mut seen = HashSet::new();
    for table in tables {
        keys(table, "name description questions columns")?;
        let name = text(table, "name");
        if !identifier(name) || !seen.insert(name) {
            return Err(format!(
                "{source} has an invalid or repeated table {name:?}"
            ));
        }
        let columns = array(&table["columns"]);
        if text(table, "description").trim().is_empty() || columns.is_empty() {
            return Err(format!("table {name} needs a description and columns"));
        }
        questions |= !array(&table["questions"]).is_empty();
        let mut used = HashSet::new();
        for c in columns {
            let col = c.as_str().unwrap_or_default();
            if !identifier(col) || !used.insert(col) {
                return Err(format!(
                    "table {name} has an invalid or repeated column {col:?}"
                ));
            }
            if col.eq_ignore_ascii_case("database") {
                return Err(format!(
                    "table {name} declares the reserved column {col:?}, which carries row provenance"
                ));
            }
        }
    }
    if !questions {
        return Err(format!("{source} declares no questions it serves"));
    }
    Ok(())
}
fn vectors(m: &Value) -> Result<()> {
    keys(&m["vector"], "databases")?;
    let vectors = array(&m["vector"]["databases"]);
    if vectors.is_empty() {
        return Err(format!("{META} vector fragment declares no databases"));
    }
    let mut seen = HashSet::new();
    for db in vectors {
        keys(db, "database tables")?;
        let key = text(db, "database");
        let Some(s) = array(&m["semantic"]["databases"])
            .iter()
            .find(|d| d["database"] == key)
        else {
            return Err(format!(
                "vector database {key:?} has no database declaration"
            ));
        };
        if !seen.insert(key) {
            return Err(format!("vector database {key:?} is repeated"));
        }
        let tables = array(&db["tables"]);
        if tables.is_empty() {
            return Err(format!("vector database {key:?} declares no tables"));
        }
        let mut used = HashSet::new();
        for t in tables {
            keys(
                t,
                "name id_column text_columns time_columns time_join chunking",
            )?;
            let name = text(t, "name");
            if !identifier(name) || !used.insert(name) {
                return Err(format!(
                    "vector database {key:?} has an invalid or repeated table {name:?}"
                ));
            }
            let prefix = format!("vector table {key}.{name}");
            let columns = |n: &str| {
                array(&s["tables"])
                    .iter()
                    .find(|t| t["name"] == n)
                    .map(|t| array(&t["columns"]))
            };
            let Some(cols) = columns(name) else {
                return Err(format!("{prefix} has no semantic table declaration"));
            };
            if !cols.contains(&t["id_column"]) {
                return Err(format!(
                    "{prefix} has invalid or missing id column {:?}",
                    text(t, "id_column")
                ));
            }
            let mut seen = HashSet::new();
            if array(&t["text_columns"]).is_empty() {
                return Err(format!("{prefix} declares no text columns"));
            }
            for col in array(&t["text_columns"]) {
                if !cols.contains(col) || !seen.insert(col) {
                    return Err(format!(
                        "{prefix} has invalid, missing, or repeated text column {col}"
                    ));
                }
            }
            for col in array(&t["time_columns"]) {
                if !cols.contains(col) {
                    return Err(format!("{prefix} has invalid or missing time column {col}"));
                }
            }
            let join = &t["time_join"];
            if !join.is_null() {
                keys(join, "table local_column foreign_column time_columns")?;
                let foreign = columns(text(join, "table")).unwrap_or_default();
                let times = array(&join["time_columns"]);
                if !foreign.contains(&join["foreign_column"])
                    || !cols.contains(&join["local_column"])
                    || times.is_empty()
                {
                    return Err(format!("{prefix} has an invalid chronological join"));
                }
                for col in times {
                    if !foreign.contains(col) {
                        return Err(format!("{prefix} has invalid joined time column {col}"));
                    }
                }
            }
            let hints = &t["chunking"];
            if !hints.is_null() {
                keys(hints, "max_chars overlap_chars")?;
                let max = hints["max_chars"].as_i64();
                let overlap = hints["overlap_chars"].as_i64();
                if max.is_none() && overlap.is_none() {
                    return Err(format!("{prefix} has empty chunking hints"));
                }
                if max.is_some_and(|n| n <= 0) {
                    return Err(format!("{prefix} max_chars must be positive"));
                }
                if overlap.is_some_and(|n| n < 0) {
                    return Err(format!("{prefix} overlap_chars must not be negative"));
                }
                if max.zip(overlap).is_some_and(|(a, b)| b >= a) {
                    return Err(format!(
                        "{prefix} overlap_chars must be smaller than max_chars"
                    ));
                }
            }
        }
    }
    Ok(())
}

// Legacy data packages use the original semantic.yaml layout. Accept plain
// mappings and string lists only. Other YAML constructs are not evaluated.
pub(crate) fn legacy_semantics(dir: &Path) -> Result<Value> {
    let file = dir.join("semantic.yaml");
    if !file.exists() {
        return Err(format!("read semantic.yaml: {}", missing(&file)));
    }
    let raw = String::from_utf8(read(&file)?).map_err(err)?;
    let mut doc = json!({"tables":[]});
    let mut current = None;
    let mut list = "";
    let scalar = |v: &str| json!(v.trim().trim_matches(['\'', '"']));
    for raw_line in raw.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if !raw_line.starts_with(' ') {
            current = None
        }
        if let Some(name) = line.strip_prefix("- name:") {
            let tables = doc["tables"].as_array_mut().ok_or("invalid tables")?;
            current = Some(tables.len());
            tables.push(json!({"name":scalar(name)}));
            continue;
        }
        let item = if let Some(i) = current {
            &mut doc["tables"][i]
        } else {
            &mut doc
        };
        if let Some(value) = line.strip_prefix("- ") {
            item[list]
                .as_array_mut()
                .ok_or("invalid semantic list")?
                .push(scalar(value));
            continue;
        }
        let (key, v) = line.split_once(':').ok_or("invalid semantic.yaml")?;
        let v = v.trim();
        match key {
            "version" => item[key] = json!(v.parse::<i64>().map_err(err)?),
            "custody" => item[key] = json!(v.parse::<bool>().map_err(err)?),
            "questions" | "columns" => {
                list = key;
                item[key] = json!(
                    v.trim_matches(['[', ']'])
                        .split(',')
                        .filter(|x| !x.is_empty())
                        .map(scalar)
                        .collect::<Vec<_>>()
                )
            }
            "description" | "attachment" => item[key] = scalar(v),
            "tables" if v.is_empty() => (),
            _ => return Err(format!("unsupported semantic.yaml field {key:?}")),
        }
    }
    if doc["version"] != 1 {
        return Err(format!(
            "semantic.yaml semantic version is {}, want 1",
            doc["version"].as_i64().unwrap_or_default()
        ));
    }
    if let Some(a) = doc["attachment"].as_str() {
        attachment(a, "semantic.yaml")?
    } else {
        doc["attachment"] = json!("on-demand");
    }
    semantic(&doc, "semantic.yaml")?;
    Ok(doc)
}

fn legacy_data(dir: &Path) -> Result<(String, bool)> {
    let doc = legacy_semantics(dir)?;
    let mut dbs = fs::read_dir(dir)
        .map_err(err)?
        .flatten()
        .filter(|e| !e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|s| sqlite(s))
        .collect::<Vec<_>>();
    if dbs.len() != 1 {
        return Err(format!(
            "expected one .db or .sqlite database, found {}",
            dbs.len()
        ));
    }
    Ok((dbs.remove(0), doc["custody"] == true))
}

#[cfg(test)]
#[path = "../../tests/service/declarations.rs"]
mod declarations_tests;
