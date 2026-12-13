//! Read-only plugin inventory. A descriptor names the exact physical columns
//! it can serve. Unclaimed tables stay in place but never enter the SQL gate.
use super::*;
use crate::packages;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Discovery {
    pub(super) packages: Vec<(PathBuf, Value)>,
    pub(super) warnings: Vec<String>,
}

fn legacy(dir: &Path, name: &str) -> Res<Value> {
    let mut semantic = packages::legacy_semantics(dir)?;
    let mut files = fs::read_dir(dir).map_err(err)?.flatten().filter_map(|f| {
        let path = f.path();
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        (matches!(ext.as_str(), "db" | "sqlite" | "sqlite3") && f.file_type().ok()?.is_file())
            .then(|| f.file_name())
    });
    let file = files
        .next()
        .and_then(|s| s.into_string().ok())
        .ok_or("no SQLite database")?;
    if files.next().is_some() {
        return Err("expected one SQLite database".into());
    }
    let alias = format!("plugin_{}", name.replace(['-', '.'], "_"));
    semantic["database"] = json!(name);
    Ok(
        json!({"name":name,"databases":[{"name":name,"alias":alias,"path":file,"attachment":semantic["attachment"],"custody":semantic["custody"]==true}],"semantic":{"databases":[semantic]}}),
    )
}
fn document(dir: &Path, name: &str) -> Res<Option<Value>> {
    let installed = packages::read_meta(dir, ".roca-plugin.json").unwrap_or(Value::Null);
    if installed["schema"] == 1 && installed["kind"] == "executable" {
        return Ok(None);
    }
    if dir.join("plugin.json").symlink_metadata().is_ok() {
        let doc = packages::read_meta(dir, "plugin.json")?;
        if [
            "binary",
            "databases",
            "semantic",
            "vector",
            "verbs",
            "capabilities",
        ]
        .iter()
        .any(|k| doc.get(k).is_some())
        {
            if doc["name"] != name {
                return Err("plugin.json names another package".into());
            }
            packages::validate_manifest(&doc).map_err(|e| format!("plugin.json: {e}"))?;
            return Ok(Some(doc));
        }
        if doc["kind"] == "executable" {
            return Ok(None);
        }
    }
    if !dir.join("semantic.yaml").exists() {
        return Ok(None);
    }
    legacy(dir, name).map(Some)
}
fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn databases(v: &Value) -> impl Iterator<Item = &Value> {
    v["databases"].as_array().into_iter().flatten()
}
fn declarations<'a>(doc: &'a Value, db: &Value) -> &'a Value {
    databases(&doc["semantic"])
        .find(|s| s["database"] == db["name"])
        .unwrap_or(&Value::Null)
}
pub(super) fn discover(p: &Paths) -> Res<Discovery> {
    let mut found = Discovery::default();
    if !p.plugins.is_dir() {
        return Ok(found);
    }
    let mut dirs = fs::read_dir(&p.plugins)
        .map_err(err)?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect::<Vec<_>>();
    dirs.sort();
    let mut counts = BTreeMap::<String, usize>::new();
    let mut bundled = BTreeMap::<String, String>::new();
    for (alias, path) in [
        ("plugin_roca_ops", &p.ops),
        ("plugin_roca_corpus", &p.corpus),
        ("plugin_roca_cron", &p.cron),
    ] {
        if path.is_file() {
            counts.insert(alias.into(), 1);
            bundled.insert(alias.into(), String::new());
        }
    }
    for dir in dirs {
        let Some(name) = dir.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.starts_with('.')
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || "-_.".contains(c))
            || matches!(name, "roca-ops" | "roca-corpus" | "roca-cron")
        {
            continue;
        }
        let doc = match document(&dir, name) {
            Ok(Some(doc)) => doc,
            Ok(None) => continue,
            Err(e) => {
                found
                    .warnings
                    .push(format!("plugin {name} is unavailable: {e}"));
                continue;
            }
        };
        let built = packages::read_meta(&dir, ".roca-plugin.json")
            .is_ok_and(|m| m["source"] == "bundled:roca");
        for db in databases(&doc) {
            let alias = field(db, "alias");
            *counts.entry(alias.into()).or_default() += 1;
            if built {
                bundled.entry(alias.into()).or_insert_with(|| name.into());
            }
        }
        found.packages.push((dir, doc));
    }
    let mut claims = BTreeMap::<String, Vec<String>>::new();
    for (_, doc) in &mut found.packages {
        if doc["binary"].is_null() {
            let alias = field(&doc["databases"][0], "alias");
            if counts[alias] > 1 {
                let key = digest(field(doc, "name"));
                doc["databases"][0]["alias"] = json!(format!("{alias}_{}", &key[..8]));
            }
        }
        for db in databases(doc) {
            claims
                .entry(field(db, "alias").into())
                .or_default()
                .push(field(doc, "name").to_owned());
        }
    }
    let mut rejected = BTreeSet::new();
    for (alias, owners) in claims {
        if let Some(winner) = bundled.get(&alias) {
            for name in owners.into_iter().filter(|name| name != winner) {
                found.warnings.push(format!(
                    "plugin {name} is unavailable: alias {alias:?} belongs to a bundled plugin"
                ));
                rejected.insert((name, alias.clone()));
            }
        } else if owners.len() > 1 {
            found.warnings.push(format!(
                "database alias {alias:?} declared by {} is ambiguous",
                owners.join(", ")
            ));
            for name in owners {
                rejected.insert((name, alias.clone()));
            }
        }
    }
    for (_, doc) in &mut found.packages {
        let owner = field(doc, "name").to_owned();
        if let Some(dbs) = doc["databases"].as_array_mut() {
            dbs.retain(|db| !rejected.contains(&(owner.clone(), field(db, "alias").into())));
            dbs.sort_by(|a, b| field(a, "name").cmp(field(b, "name")));
        }
    }
    found
        .packages
        .retain(|(_, doc)| databases(doc).next().is_some());
    Ok(found)
}

fn inspect(path: &Path, semantic: &Value) -> Res<Vec<String>> {
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err("database is not a regular file".into());
    }
    let db = connect(path, true)?;
    let mut names=db.prepare("SELECT name FROM pragma_table_list WHERE schema='main' AND type IN ('table','view','virtual') AND name NOT LIKE 'sqlite_%' ORDER BY name").map_err(err)?;
    let mut all = names
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(err)?
        .collect::<Result<BTreeSet<_>, _>>()
        .map_err(err)?;
    let mut fields = db
        .prepare("SELECT name FROM pragma_table_info(?) ORDER BY cid")
        .map_err(err)?;
    for table in semantic["tables"].as_array().into_iter().flatten() {
        let name = field(table, "name");
        if crate::sql::hidden(name) {
            continue;
        }
        if !all.remove(name) {
            return Err(format!(
                "semantic layer describes missing database table {name}"
            ));
        }
        let columns = fields
            .query_map([name], |r| r.get::<_, String>(0))
            .map_err(err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(err)?;
        if json!(columns) != table["columns"] {
            return Err(format!(
                "semantic layer columns for {name} are {} but the database has {columns:?}",
                table["columns"]
            ));
        }
    }
    Ok(all.into_iter().filter(|n| !crate::sql::hidden(n)).collect())
}
pub(super) fn checked(p: &Paths) -> Res<Discovery> {
    let mut found = discover(p)?;
    for (dir, doc) in &mut found.packages {
        let name = field(doc, "name").to_owned();
        let selected=databases(doc).filter(|db|{
 let result=inspect(&dir.join(field(db,"path")),declarations(doc,db));
 match result{
 Ok(orphans)=>{
 if !orphans.is_empty(){found.warnings.push(format!("plugin {name} database carries {}, which its semantic layer does not declare; the table stays in place untouched and no answer reads it",orphans.join(", ")))}
 true
 }
 Err(e)=>{found.warnings.push(format!("plugin {name} is unavailable: {e}"));false}
 }
 }).cloned().collect::<Vec<_>>();
        doc["databases"] = Value::Array(selected)
    }
    found
        .packages
        .retain(|(_, doc)| databases(doc).next().is_some());
    Ok(found)
}
pub(crate) fn plugin_warnings(p: &Paths) -> Vec<String> {
    checked(p).map(|v| v.warnings).unwrap_or_else(|e| vec![e])
}
pub(crate) fn attached_tables(source: &Connection, schema: &str) -> Res<Option<BTreeSet<String>>> {
    if matches!(
        schema,
        "main" | "plugin_roca_ops" | "plugin_roca_corpus" | "plugin_roca_cron"
    ) {
        return Ok(None);
    }
    let file: String = source
        .query_row(
            "SELECT file FROM pragma_database_list WHERE name=?",
            [schema],
            |r| r.get(0),
        )
        .map_err(err)?;
    let Some(dir) = Path::new(&file).parent() else {
        return Ok(None);
    };
    let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
        return Ok(None);
    };
    let Some(doc) = document(dir, name)? else {
        return Ok(None);
    };
    let db = databases(&doc)
        .find(|d| d["alias"] == schema || doc["binary"].is_null())
        .ok_or("database alias no longer declared")?;
    Ok(Some(
        declarations(&doc, db)["tables"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| field(t, "name").to_owned())
            .collect(),
    ))
}

#[cfg(test)]
#[path = "../../../tests/service/plugins.rs"]
mod plugins_tests;
