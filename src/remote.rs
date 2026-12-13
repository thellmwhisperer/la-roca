//! Remote commands. SSH receives a target and one fully quoted command.
//! A version probe is mandatory before accepting the second response.
use crate::{COMMIT, Invocation, VERSION, capture, db::Paths, print_json, sql, toon};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, process::Command, time::Instant};
type Failure = (i32, String);
type Result<T> = std::result::Result<T, Failure>;
fn lookup(p: &Paths, name: &str) -> Result<String> {
    let path = p.home.join(".roca/remotes.json");
    if path.exists() {
        let doc: Value = serde_json::from_slice(&fs::read(path).map_err(|e| (1, e.to_string()))?)
            .map_err(|e| (1, e.to_string()))?;
        for entry in doc["remotes"].as_array().into_iter().flatten() {
            if entry["name"] == name {
                let ssh = entry["ssh"].as_str().unwrap_or("");
                if ssh.is_empty() || ssh.starts_with('-') || ssh.contains(char::is_whitespace) {
                    return Err((
                        1,
                        "--ssh must be one ssh_config target without whitespace".into(),
                    ));
                }
                return Ok(ssh.to_string());
            }
        }
    }
    Err((
        1,
        format!("remote {name:?} is not registered; run `roca remote list`"),
    ))
}
fn request(name: &str, host: &str, argv: &[&str], readonly: bool, probe: bool) -> Result<Value> {
    let mut cmd = argv
        .iter()
        .map(|arg| format!("'{}'", arg.replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join(" ");
    if readonly {
        cmd.push_str(" '--read-only'")
    }
    let reply = Command::new("ssh")
        .args([host, &cmd])
        .output()
        .map_err(|e| (10, format!("remote {name} is unreachable: {e}")))?;
    let code = reply.status.code().unwrap_or(255);
    let diagnostic = String::from_utf8_lossy(&reply.stderr);
    let stderr = diagnostic.trim();
    if code == 255 {
        return Err((
            10,
            format!(
                "remote {name} is unreachable: {}",
                if stderr.is_empty() {
                    "ssh failed"
                } else {
                    stderr
                }
            ),
        ));
    }
    if code != 0 {
        let detail = stderr.strip_prefix("error: ").unwrap_or(stderr);
        if matches!(code, 126 | 127) || detail.to_lowercase().contains("command not found") {
            return Err((11, format!("remote {name} does not have roca on PATH")));
        }
        if probe {
            return Err((
                12,
                format!("remote {name} could not report a compatible roca version: {detail}"),
            ));
        }
        return Err((
            1,
            if detail.is_empty() {
                format!("remote command exited {code}")
            } else {
                detail.to_string()
            },
        ));
    }
    serde_json::from_slice(&reply.stdout).map_err(|_| {
        (
            12,
            format!(
                "remote {name} returned an incompatible {} envelope",
                if probe { "version" } else { argv[1] }
            ),
        )
    })
}
fn vector(raw: &Value, q: &str, k: i64) -> std::result::Result<(), String> {
    if raw["query"] != q {
        return Err("query does not match the request".into());
    }
    if raw["k"] != k {
        return Err("k does not match the request".into());
    }
    if !raw["elapsed_ms"].is_u64() {
        return Err("elapsed_ms must be a non-negative integer".into());
    }
    for (i, row) in raw["results"]
        .as_array()
        .ok_or("results must be an array")?
        .iter()
        .enumerate()
    {
        if !row.is_object() {
            return Err(format!("results[{i}] must be an object"));
        }
        if !row["rank"].is_u64() || !row["score"].is_number() || !row["text"].is_string() {
            return Err(format!("results[{i}] is missing rank, score or text"));
        }
    }
    Ok(())
}
fn envelope(raw: &Value) -> std::result::Result<Value, String> {
    let sql = raw["sql"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or("sql must be a non-empty string")?;
    let n = raw["row_count"]
        .as_u64()
        .ok_or("row_count must be a non-negative integer")?;
    if !raw["latency_ms"].is_u64() {
        return Err("latency_ms must be a non-negative integer".into());
    }
    for key in ["version", "source_sha"] {
        if raw[key].as_str().unwrap_or_default().is_empty() {
            return Err(format!("{key} must be a non-empty string"));
        }
    }
    let cols = raw["columns"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let rows = raw["rows"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if n as usize != rows.len() {
        return Err("row_count does not match rows".into());
    }
    let mut seen = BTreeSet::new();
    for col in cols {
        let c = col.as_str().unwrap_or_default();
        if c.is_empty() || !seen.insert(c) {
            return Err("columns contains an empty or duplicate name".into());
        }
    }
    for (i, r) in rows.iter().enumerate() {
        if r.as_object().is_none_or(|m| m.len() != cols.len()) {
            return Err(format!("row {i} does not match columns"));
        }
        for col in &seen {
            if r.get(*col).is_none() {
                return Err(format!("row {i} is missing column {col:?}"));
            }
        }
    }
    let mut out = json!({"sql":sql,"columns":cols});
    if !rows.is_empty() {
        out["rows"] = json!(rows);
        for row in out["rows"].as_array_mut().unwrap() {
            row.as_object_mut().unwrap().sort_keys()
        }
    }
    for k in [
        "row_count",
        "databases",
        "omitted_databases",
        "latency_ms",
        "version",
        "source_sha",
    ] {
        if let Some(x) = raw.get(k) {
            out[k] = x.clone()
        }
    }
    Ok(out)
}
fn fetch(name: &str, host: &str, q: &str, k: Option<&str>, read_only: bool) -> Result<Value> {
    let version = request(name, host, &["roca", "version", "--json"], read_only, true)?;
    if ["version", "source_sha"]
        .iter()
        .any(|k| version[k].as_str().unwrap_or_default().is_empty())
    {
        return Err((
            12,
            format!("remote {name} returned an incompatible version envelope"),
        ));
    }
    let check = |v: &Value| -> Result<()> {
        if v["version"] != VERSION {
            return Err((
                12,
                format!(
                    "remote {name} runs roca {}; local roca is {VERSION}",
                    v["version"].as_str().unwrap_or_default()
                ),
            ));
        }
        Ok(())
    };
    check(&version)?;
    if let Some(limit) = k {
        let mut argv = vec!["roca", "vector", "query", q];
        if !limit.is_empty() {
            argv.push(limit)
        }
        argv.push("--json");
        let mut raw = request(name, host, &argv, false, false)?;
        vector(&raw, q, limit.parse().unwrap_or(10)).map_err(|e| {
            (
                12,
                format!("remote {name} returned an incompatible vector envelope: {e}"),
            )
        })?;
        raw["source_sha"] = version["source_sha"].clone();
        raw["version"] = version["version"].clone();
        raw.sort_all_objects();
        return Ok(raw);
    }
    let raw = request(name, host, &["roca", "exec", q, "--json"], read_only, false)?;
    let out = envelope(&raw).map_err(|e| {
        (
            12,
            format!("remote {name} returned an incompatible exec envelope: {e}"),
        )
    })?;
    check(&out)?;
    if out["source_sha"] != version["source_sha"] {
        return Err((
            12,
            format!("remote {name} returned exec provenance that differs from its version probe"),
        ));
    }
    Ok(out)
}
fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
fn cross(c: &Invocation, p: &Paths) -> Result<(String, Value)> {
    let mut names = Vec::<String>::new();
    let mut hosts = vec![];
    let on = c
        .flag("on")
        .ok_or_else(|| (1, "required flag(s) \"on\" not set".into()))?;
    let valid = regex::Regex::new("^[A-Za-z_][A-Za-z0-9_]*$").unwrap();
    for name in on.split(',').map(str::trim) {
        if !valid.is_match(name) || name.eq_ignore_ascii_case("local") {
            return Err((1, format!("--on contains invalid remote name {name:?}")));
        }
        if let Some(old) = names.iter().find(|k| k.eq_ignore_ascii_case(name)) {
            if old != name {
                return Err((
                    1,
                    format!("--on contains case-colliding remote names {old:?} and {name:?}"),
                ));
            }
        } else {
            names.push(name.to_string())
        }
    }
    for name in &names {
        hosts.push(lookup(p, name)?)
    }
    let start = Instant::now();
    let q = c.args.join(" ");
    let sets = std::thread::scope(|scope| -> Result<Vec<Value>> {
        let threads = names
            .iter()
            .zip(&hosts)
            .map(|(name, host)| scope.spawn(|| fetch(name, host, &q, None, true)))
            .collect::<Vec<_>>();
        let mut sets = vec![sql::execute(p, true, &q, 500, -1).map_err(|s| (1, s))?];
        for t in threads {
            sets.push(
                t.join()
                    .map_err(|_| (1, "remote worker failed".to_string()))??,
            )
        }
        Ok(sets)
    })?;
    let mut result = gather(&names, &sets, || false)?;
    result["latency_ms"] = json!(start.elapsed().as_millis());
    result["version"] = json!(VERSION);
    result["source_sha"] = json!(COMMIT);
    Ok((names.join(","), result))
}
fn fields(set: &Value) -> Vec<&str> {
    let declared = set["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    if !declared.is_empty() {
        return declared;
    }
    set["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .flat_map(|row| row.keys().map(String::as_str))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}
fn gather(names: &[String], sets: &[Value], cancelled: impl Fn() -> bool) -> Result<Value> {
    if cancelled() {
        return Err((1, "context canceled".into()));
    }
    let mut columns = vec!["origin"];
    for set in sets {
        let mut seen = BTreeSet::from(["origin".to_owned()]);
        for field in fields(set) {
            if !seen.insert(field.to_ascii_lowercase()) {
                return Err((
                    1,
                    format!("cross SELECT returned duplicate or reserved column {field:?}"),
                ));
            }
            if !columns.contains(&field) {
                columns.push(field)
            }
        }
    }
    let mut rows = vec![];
    let mut selects = vec![];
    for (name, set) in std::iter::once("local")
        .chain(names.iter().map(String::as_str))
        .zip(sets)
    {
        let present = fields(set);
        let projection = columns
            .iter()
            .map(|k| {
                if *k == "origin" || present.contains(k) {
                    quote(k)
                } else {
                    format!("NULL AS {}", quote(k))
                }
            })
            .collect::<Vec<_>>()
            .join(",");
        selects.push(format!(
            "SELECT {projection} FROM {}",
            quote(&format!("r_{name}"))
        ));
        for row in set["rows"].as_array().into_iter().flatten() {
            if cancelled() {
                return Err((1, "context canceled".into()));
            }
            let mut v = json!({"origin":name});
            for key in columns.iter().skip(1) {
                let x = if present.contains(key) {
                    &row[*key]
                } else {
                    &Value::Null
                };
                v[*key] = if let Some(s) = x.as_str() {
                    json!(sql::clip(s, 500))
                } else {
                    x.clone()
                }
            }
            v.as_object_mut().unwrap().sort_keys();
            rows.push(v);
        }
    }
    let mut result = json!({"sql":selects.join(" UNION ALL "),"columns":columns});
    if !rows.is_empty() {
        result["rows"] = json!(rows)
    }
    result["row_count"] = json!(rows.len());
    Ok(result)
}
#[cfg(test)]
#[path = "../tests/native/cross.rs"]
mod cross_probes;
pub fn run(c: &mut Invocation, p: &Paths) -> std::result::Result<(), String> {
    let union = c.name == "remote cross";
    let vec = c.name == "remote vector query";
    let min = if union { 1 } else { 2 };
    if vec && !(2..=3).contains(&c.args.len()) {
        return Err(format!(
            "accepts between 2 and 3 arg(s), received {}",
            c.args.len()
        ));
    }
    if c.args.len() < min {
        return Err(format!(
            "requires at least {min} arg(s), only received {}",
            c.args.len()
        ));
    }
    let (name, v) = if union {
        cross(c, p)
    } else {
        let name = c.args[0].clone();
        let host = lookup(p, &name).map_err(|(_, s)| s)?;
        let k = c.args.get(2).map(String::as_str).unwrap_or("");
        if vec && c.args.len() == 3 && !k.parse::<u32>().is_ok_and(|x| (1..=100).contains(&x)) {
            return Err("k must be between 1 and 100".into());
        }
        let q = if vec {
            c.args[1].clone()
        } else {
            c.args[1..].join(" ")
        };
        fetch(&name, &host, &q, vec.then_some(k), false).map(|v| (name, v))
    }
    .map_err(|(code, e)| {
        c.exit_code = Some(code);
        e
    })?;
    capture(&v);
    if c.has("json") {
        print_json(&v)
    } else if vec {
        println!("query: {}", v["query"].as_str().unwrap_or_default());
        if let Some(model) = v["model"].as_str() {
            println!("model: {model}")
        }
        for n in v["notices"].as_array().into_iter().flatten() {
            println!("notice: {}", n.as_str().unwrap_or_default())
        }
        let rows = v["results"].as_array().unwrap();
        let cols = [
            "rank",
            "score",
            "database",
            "table",
            "id",
            "source",
            "source_id",
            "text",
        ]
        .iter()
        .filter(|k| rows.is_empty() || rows.iter().any(|r| r.get(**k).is_some()))
        .map(|s| s.to_string())
        .collect::<Vec<_>>();
        println!("{}", toon::rows(&cols, rows));
        println!("{} ms", v["elapsed_ms"]);
        print!(
            "{}",
            toon::help(&[
                &format!(
                    "Run `roca remote vector query {name} \"<phrase>\" 100 --json` for the complete result envelope"
                ),
                &format!("Run `roca remote exec {name} \"<SELECT>\"` to frame these hits with SQL")
            ])
        );
    } else {
        let help = if union {
            [
                format!(
                    "Run `roca remote cross \"<SELECT>\" --on {name} --json` for the complete result envelope"
                ),
                "Rerun `roca remote cross` with a narrower SELECT to compare fewer fields".into(),
            ]
        } else {
            [
                format!(
                    "Run `roca remote exec {name} \"<SELECT>\" --json` for the complete result envelope"
                ),
                format!(
                    "Run `roca remote exec {name} \"<SELECT>\"` with a narrower projection to reduce output"
                ),
            ]
        };
        let base = sql::text(&v, false);
        let content = base.split("help[").next().unwrap().trim_end();
        println!("{content}");
        print!("{}", toon::help(&[&help[0], &help[1]]))
    }
    Ok(())
}
#[cfg(test)]
#[path = "../tests/cli/cross.rs"]
mod cross_contract;
