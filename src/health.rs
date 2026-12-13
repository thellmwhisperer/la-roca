use crate::{
    COMMIT, VERSION,
    db::{self, Paths},
    sql::err,
    toon,
};
use chrono::Utc;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn report(p: &Paths, ro: bool, max_rows: usize) -> Result<Value, String> {
    let con = db::open(p, ro, false)?;
    let mem = if db::ops_enabled(p) {
        "plugin_roca_ops.memories"
    } else {
        "main.memories"
    };
    let layers = if db::ops_enabled(p) {
        "plugin_roca_ops.layers"
    } else {
        "main.layers"
    };
    let specs: Value = serde_json::from_str(include_str!("../assets/health.json")).map_err(err)?;
    let mut checks = BTreeMap::new();
    let mut status = "pass";
    for (key, spec) in specs.as_object().unwrap() {
        let sql = |k: &str| {
            spec[k]
                .as_str()
                .unwrap()
                .replace("FROM memories", &format!("FROM {mem}"))
                .replace("JOIN layers", &format!("JOIN {layers}"))
        };
        let n = con
            .query_row(&sql("count"), [], |r| r.get::<_, i64>(0))
            .map_err(err)?;
        let mut check = json!({"status":"pass","count":n,"summary":spec["summary"]});
        if n > 0 {
            if key == "ghost_sessions" {
                status = "warn";
                check["status"] = json!("warn")
            } else {
                status = "fail";
                check["status"] = json!("fail");
                check["remedy"] = json!(format!(
                    "roca doctor repair {key} --db-path '{}'",
                    p.db.display().to_string().replace('\'', "'\"'\"'")
                ))
            }
            let mut stmt = con.prepare(&sql("sample")).map_err(err)?;
            let cols: Vec<String> = stmt.column_names().iter().map(|x| x.to_string()).collect();
            let mut results = stmt
                .query([if max_rows == 0 { 10 } else { max_rows as i64 }])
                .map_err(err)?;
            let mut rows = vec![];
            while let Some(row) = results.next().map_err(err)? {
                let mut v = BTreeMap::new();
                for (i, c) in cols.iter().enumerate() {
                    v.insert(
                        c,
                        match row.get_ref(i).map_err(err)? {
                            rusqlite::types::ValueRef::Integer(n) => json!(n),
                            rusqlite::types::ValueRef::Text(s) => json!(String::from_utf8_lossy(s)),
                            _ => Value::Null,
                        },
                    );
                }
                rows.push(json!(v))
            }
            check["rows"] = json!(rows)
        }
        checks.insert(key.clone(), check);
    }
    let mut formats = BTreeMap::<&str, i64>::new();
    let mut q = con
        .prepare(&format!(
            "SELECT created_at FROM {mem} WHERE created_at IS NOT NULL"
        ))
        .map_err(err)?;
    for date in q.query_map([], |r| r.get::<_, String>(0)).map_err(err)? {
        let date = date.map_err(err)?;
        let kind = if date.len() == 19 && date.as_bytes()[10] == b' ' {
            "sqlite_bare"
        } else if chrono::DateTime::parse_from_rfc3339(&date).is_ok() {
            "iso_offset"
        } else {
            "date_only_or_other"
        };
        *formats.entry(kind).or_default() += 1;
    }
    let warn = formats.len() > 1 || formats.contains_key("date_only_or_other");
    if warn && status == "pass" {
        status = "warn"
    }
    let mut check = json!({"status":if warn{"warn"}else{"pass"},"count":formats.values().sum::<i64>(),"summary":"Distribution of the spellings of memories.created_at."});
    if !formats.is_empty() {
        check["formats"] = json!(formats)
    }
    checks.insert("memory_created_at_formats".into(), check);
    Ok(
        json!({"status":status,"generated_at":Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),"checks":checks,"version":VERSION,"source_sha":COMMIT}),
    )
}
pub fn text(v: &Value) -> String {
    let mut rows = vec![];
    let mut tail = String::new();
    for (key, check) in v["checks"].as_object().unwrap() {
        let mut row = check.clone();
        row["check"] = json!(key);
        rows.push(row);
        if let Some(cmd) = check["remedy"].as_str() {
            tail.push_str(&format!("\n{key}: fail\n      remedy: {cmd}"))
        }
    }
    format!(
        "health: {}\n{}{tail}",
        v["status"].as_str().unwrap(),
        toon::rows(
            &["status", "check", "count", "summary"].map(String::from),
            &rows
        )
    )
}

pub fn repair(c: &crate::Invocation, p: &Paths, ro: bool) -> Result<(), String> {
    if c.args.len() != 1 {
        return Err(format!("accepts 1 arg(s), received {}", c.args.len()));
    }
    let service = db::open(p, ro, false)?;
    if ro {
        return Err(
            "La Roca is in read-only mode: this operation writes (operation: repair health)".into(),
        );
    }
    let check = c.args[0].trim();
    let (action, select, predicate) = match check {
        "orphan_supersedes" => (
            "rewrote",
            "SELECT id,supersedes FROM memories WHERE supersedes IS NOT NULL AND supersedes NOT IN (SELECT id FROM memories) ORDER BY id",
            "",
        ),
        "physical_alias_layer_rows" => (
            "rewrote",
            "SELECT m.id,m.layer,l.alias_of FROM memories m JOIN layers l ON l.name=m.layer WHERE l.alias_of IS NOT NULL ORDER BY m.id",
            "",
        ),
        "runtime_layers_not_in_registry" => (
            "registered",
            "SELECT DISTINCT m.layer AS name FROM memories m LEFT JOIN layers l ON m.layer=l.name WHERE l.name IS NULL ORDER BY name",
            "",
        ),
        "test_metadata_rows" => (
            "deleted",
            "",
            "json_valid(m.metadata) AND json_extract(m.metadata, '$._test') IN (1, 'true', 'True')",
        ),
        "test_source_agent_rows" => ("deleted", "", "m.source_agent IN ('test-agent', 'test')"),
        _ => {
            return Err(format!(
                "unknown health repair {:?}; known: orphan_supersedes, physical_alias_layer_rows, runtime_layers_not_in_registry, test_metadata_rows, test_source_agent_rows",
                c.args[0]
            ));
        }
    };
    drop(service);
    let mut owner = db::connect(if db::ops_enabled(p) { &p.ops } else { &p.db }, false)?;
    let tx = owner.transaction().map_err(err)?;
    let statement = if predicate.is_empty() {
        select.to_string()
    } else {
        format!("SELECT m.id,m.layer,m.source_agent FROM memories m WHERE {predicate} ORDER BY id")
    };
    let mut rows = vec![];
    {
        let mut stmt = tx.prepare(&statement).map_err(err)?;
        let names = stmt
            .column_names()
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>();
        let mut found = stmt.query([]).map_err(err)?;
        while let Some(row) = found.next().map_err(err)? {
            let mut data = BTreeMap::new();
            for (i, k) in names.iter().enumerate() {
                data.insert(
                    k,
                    match row.get_ref(i).map_err(err)? {
                        rusqlite::types::ValueRef::Integer(n) => json!(n),
                        rusqlite::types::ValueRef::Text(b) => json!(String::from_utf8_lossy(b)),
                        _ => Value::Null,
                    },
                );
            }
            rows.push(json!(data))
        }
    }
    let remaps = tx.table_exists(None, "memory_id_remaps").map_err(err)?;
    for row in &mut rows {
        if action == "registered" {
            let name = row["name"].as_str().ok_or("a layer name is required")?;
            let changed=tx.execute("INSERT INTO layers(name,description,schema_file,ingest_allowed,added_by,lifecycle,since_version) VALUES (?, 'Operator-registered memory layer.', '', 1, 'operator', 'curated', ?) ON CONFLICT(name) DO NOTHING",(name,VERSION)).map_err(err)?;
            *row = json!({"added":changed!=0,"name":name});
            continue;
        }
        let id = row["id"]
            .as_i64()
            .ok_or_else(|| format!("a {check} row has no integer id"))?;
        if action == "deleted" {
            tx.execute(&format!("WITH RECURSIVE chain(id,candidate_id,depth,path) AS (
                SELECT id,supersedes,0,printf(',%lld,',id) FROM memories WHERE id=?1
                UNION ALL SELECT chain.id,m.supersedes,chain.depth+1,chain.path || printf('%lld,',m.id)
                FROM chain JOIN memories m ON m.id=chain.candidate_id
                WHERE ({predicate}) AND instr(chain.path,printf(',%lld,',m.id))=0)
                UPDATE memories SET supersedes=(SELECT CASE WHEN EXISTS(SELECT 1 FROM memories survivor WHERE survivor.id=chain.candidate_id) THEN chain.candidate_id END
                FROM chain WHERE chain.candidate_id IS NULL OR NOT EXISTS(SELECT 1 FROM memories m WHERE m.id=chain.candidate_id AND ({predicate}))
                ORDER BY chain.depth LIMIT 1) WHERE supersedes=?1"),[id]).map_err(err)?;
            if remaps {
                tx.execute("DELETE FROM memory_id_remaps WHERE canonical_id=?", [id])
                    .map_err(err)?;
            }
            tx.execute("DELETE FROM memories WHERE id=?", [id])
                .map_err(err)?;
        } else if check == "orphan_supersedes" {
            tx.execute("UPDATE memories SET supersedes=NULL WHERE id=?", [id])
                .map_err(err)?;
        } else {
            let dest = row["alias_of"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("physical alias row {id} names no destination"))?;
            tx.execute("UPDATE memories SET layer=? WHERE id=?", (dest, id))
                .map_err(err)?;
        }
    }
    tx.commit().map_err(err)?;
    let n = rows.len();
    if c.has("json") {
        let mut v = json!({"check":check,"action":action,"count":n});
        if n > 0 {
            v["rows"] = json!(rows)
        }
        crate::print_json(&v);
    } else {
        for row in rows {
            println!(
                "{action} {}",
                row.as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, v)| format!(
                        "{k}={}",
                        if v.is_null() {
                            "<nil>".to_string()
                        } else {
                            v.as_str()
                                .map(String::from)
                                .unwrap_or_else(|| v.to_string())
                        }
                    ))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        println!("repaired {check}: {n}");
    }
    Ok(())
}
