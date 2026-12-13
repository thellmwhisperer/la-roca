//! Configuration parsing and edits. Keep unrelated comments and bytes in place.
use super::*;

pub(crate) fn default_list(cfg: &toml::Value, key: &str) -> Vec<String> {
    let raw: Vec<_> = match cfg.get("defaults").and_then(|d| d.get(key)) {
        Some(toml::Value::Array(values)) => values
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string())
            })
            .collect(),
        Some(toml::Value::String(text)) => {
            if text.trim_start().starts_with('[') {
                serde_json::from_str::<Vec<String>>(text).unwrap_or_default()
            } else {
                vec![text.clone()]
            }
        }
        _ => return Vec::new(),
    };
    raw.into_iter()
        .map(|x| x.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}
pub fn config_toml(paths: &Paths) -> Res<toml::Table> {
    load(paths).map(|(cfg, _)| cfg)
}
pub(crate) fn load(paths: &Paths) -> Res<(toml::Table, Vec<String>)> {
    load_path(&paths.config)
}
pub(crate) fn load_path(file: &Path) -> Res<(toml::Table, Vec<String>)> {
    let path = file.display();
    let raw = match fs::read_to_string(file) {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((toml::Table::new(), vec![])),
        Err(e) => return Err(format!("read the configuration at {path}: {e}")),
    };
    let mut cfg: toml::Table = toml::from_str(&raw).map_err(|e| {
        let at = e.span().map(|s| s.start).unwrap_or_default();
        let detail = if e.message().contains("unclosed table")
            && raw.as_bytes().get(at) == Some(&b'\n')
        {
            let next = raw[..at].lines().count() + 1;
            format!(
                r"toml: line {next}: expected '.' or ']' to end table name, but got '\n' instead"
            )
        } else {
            e.to_string()
        };
        format!("the configuration at {path} is not valid TOML: {detail}")
    })?;
    if let Some(query) = cfg.get("query") {
        if let Some(k) = query.get("rrf_k") {
            let limit = 1_i64 << 52;
            if !k.as_integer().is_some_and(|n| (1..=limit).contains(&n)) {
                return Err(format!(
                    "the key query.rrf_k of {path} must be a whole number from 1 to {limit}"
                ));
            }
        }
        if let Some(templates) = query.get("templates") {
            if templates.as_bool() != Some(false)
                && !templates.as_array().is_some_and(|a| {
                    !a.is_empty()
                        && a.iter()
                            .all(|x| x.as_str().is_some_and(|s| s.contains("%s")))
                })
            {
                return Err(format!(
                    "the key query.templates of {path} must be false or a non-empty list of question wrappers that each contain %s"
                ));
            }
        }
    }
    let warnings = normalize(&mut cfg, &path.to_string())?;
    Ok((cfg, warnings))
}

// Resolve quoted keys and dotted assignments through TOML itself. Check the
// edited document against the intended value before returning any bytes.
fn parse(text: &str) -> Res<toml::Table> {
    toml::from_str(text)
        .map_err(|e| format!("the configuration is not valid TOML: {}", e.message()))
}
fn path_of(mut table: &toml::Table) -> String {
    let mut path = Vec::new();
    while table.len() == 1 {
        let (key, value) = table.iter().next().unwrap();
        path.push(key.as_str());
        let Some(inner) = value.as_table() else { break };
        table = inner;
    }
    path.join(".")
}
fn section(line: &str) -> Option<String> {
    if !line.trim_start().starts_with('[') {
        return None;
    }
    Some(path_of(&parse(line).ok()?))
}
fn field(line: &str) -> Option<(&str, usize)> {
    let line = line.trim_end();
    for (i, _) in line.match_indices('=') {
        if parse(&format!("{}=false", &line[..i])).is_ok() {
            return Some((&line[..i], i));
        }
    }
    None
}
fn scope_key(scope: &str, key: &str) -> String {
    let key = path_of(&parse(&format!("{key}=false")).unwrap());
    if scope.is_empty() {
        key
    } else {
        format!("{scope}.{key}")
    }
}
fn literal(v: &toml::Value) -> String {
    match v {
        toml::Value::Array(a) => {
            format!("[{}]", a.iter().map(literal).collect::<Vec<_>>().join(", "))
        }
        toml::Value::String(s) => serde_json::to_string(s).unwrap(),
        _ => v.to_string(),
    }
}
pub(crate) fn set(text: &str, table: &str, key: &str, value: toml::Value) -> Res<String> {
    let mut document = parse(text)?;
    let mut node = &mut document;
    for part in table.split('.') {
        node = node
            .entry(part)
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()
            .ok_or_else(|| format!("{table} is not a table"))?;
    }
    let val = literal(&value);
    node.insert(key.to_string(), value);
    let target = format!("{table}.{key}");
    let mut scope = String::new();
    let (mut section_end, mut child, mut replacement, mut dotted) = (None, None, None, None);
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        let at = pos;
        pos += line.len();
        if let Some(header) = section(line) {
            scope = header;
            if scope == table {
                section_end = Some(pos)
            }
            if scope.starts_with(&format!("{table}.")) {
                child.get_or_insert(at);
            }
            continue;
        }
        let Some((key_text, eq)) = field(line) else {
            continue;
        };
        let path = scope_key(&scope, key_text);
        if scope.is_empty() && path.starts_with(&format!("{table}.")) {
            dotted = Some(at)
        }
        if path != target {
            continue;
        }
        let start = at + eq + 1;
        let start = start + (text[start..].len() - text[start..].trim_start().len());
        let mut end = pos;
        while end < text.len() && parse(&text[at..end]).is_err() {
            end += text[end..].split_inclusive('\n').next().unwrap().len()
        }
        let current = parse(&text[at..end])?;
        for (i, _) in text[start..end].match_indices('#') {
            if parse(&text[at..start + i]).as_ref() == Ok(&current) {
                end = start + i;
                break;
            }
        }
        end = start + text[start..end].trim_end().len();
        replacement = Some(format!("{}{}{}", &text[..start], val, &text[end..]));
        break;
    }
    let field = format!("{key} = {val}\n");
    let block = format!("[{table}]\n{field}");
    let updated = if let Some(new) = replacement {
        new
    } else if let Some(i) = section_end {
        let gap = if text[..i].ends_with('\n') { "" } else { "\n" };
        format!("{}{gap}{field}{}", &text[..i], &text[i..])
    } else if let Some(i) = dotted {
        format!("{}{table}.{field}{}", &text[..i], &text[i..])
    } else if let Some(i) = child {
        format!("{}{block}\n{}", &text[..i], &text[i..])
    } else {
        let gap = if text.is_empty() {
            ""
        } else if text.ends_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        format!("{text}{gap}{block}")
    };
    if parse(&updated)? != document {
        return Err(format!("could not safely edit {target}"));
    }
    Ok(updated)
}
pub(crate) fn redact_provider_secrets(text: &str) -> Res<String> {
    let mut document = parse(text)?;
    let Some(models) = document
        .get_mut("models")
        .and_then(toml::Value::as_table_mut)
    else {
        return Ok(text.to_owned());
    };
    let mut removed = Vec::new();
    for (name, v) in models {
        if let Some(p) = v.as_table_mut()
            && p.remove("api_key").is_some()
        {
            removed.push(format!("models.{name}.api_key"))
        }
    }
    if removed.is_empty() {
        return Ok(text.to_owned());
    }
    let mut scope = String::new();
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        if let Some(table) = section(line) {
            scope = table
        } else if let Some((key, _)) = field(line)
            && removed.contains(&scope_key(&scope, key))
        {
            continue;
        }
        out.push_str(line)
    }
    // Inline tables and multiline values may not have a dedicated line.
    if parse(&out).as_ref() != Ok(&document) {
        out = toml::to_string(&document).map_err(err)?;
    }
    if parse(&out)? != document {
        return Err("could not verify the redacted configuration".into());
    }
    Ok(out)
}

#[cfg(test)]
#[path = "../../tests/service/configuration.rs"]
mod configuration_tests;

fn normalize(cfg: &mut toml::Table, path: &str) -> Res<Vec<String>> {
    let mut warnings = Vec::new();
    let unknown = |key: &str| {
        format!(
            "this version does not understand the key {key} of {path}: it is ignored. Remove that line, or check `roca doctor` for the keys this version does understand"
        )
    };
    let invalid = |key: &str, want: &str| {
        format!(
            "the key {key} of {path} is not {want}: it is ignored and the built-in default applies. Correct that line, or check `roca doctor` for the values this version accepts"
        )
    };
    if let Some(models) = cfg.get_mut("models").and_then(toml::Value::as_table_mut) {
        static TEMPLATE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"\{([A-Za-z_][A-Za-z0-9_-]*)\}").unwrap()
        });
        for (name, v) in models {
            let Some(provider) = v.as_table_mut() else {
                if !matches!(
                    name.as_str(),
                    "order" | "interpret_order" | "explore_order" | "timeout_ms" | "probe_ms"
                ) {
                    warnings.push(unknown(&format!("models.{name}")))
                }
                continue;
            };
            let command = provider
                .get("command")
                .and_then(toml::Value::as_array)
                .cloned()
                .unwrap_or_default();
            for key in ["api_key", "api_key_env", "preset", "base_url"] {
                if key == "preset" && !command.is_empty() || key == "base_url" && name == "ollama" {
                    continue;
                }
                if provider.remove(key).is_some() {
                    warnings.push(format!("models.{name}.{key} in {path} belongs to a retired HTTP/credential transport: it is ignored; models authenticate through their own local CLIs"))
                }
            }
            for part in command.iter().filter_map(toml::Value::as_str) {
                for capture in TEMPLATE.captures_iter(part) {
                    let key = &capture[1];
                    if key != "prompt"
                        && (matches!(key, "models" | "command" | "base_url")
                            || !provider.contains_key(key))
                    {
                        return Err(format!(
                            "provider {name:?} command in {path} uses unknown placeholder {{{key}}}; declare {key} under models.{name}"
                        ));
                    }
                }
            }
        }
    }
    for table in ["query", "features", "layout"] {
        let Some(values) = cfg.get_mut(table).and_then(toml::Value::as_table_mut) else {
            continue;
        };
        values.retain(|k, v| {
            let full = format!("{table}.{k}");
            let expected = match full.as_str() {
                "query.rrf_k" | "query.templates" => return true,
                "query.timeout_ms" => {
                    if v.as_integer().is_some_and(|n| n >= 0) {
                        return true;
                    } else {
                        "a whole number of 0 or more"
                    }
                }
                "query.oversample" => {
                    if v.as_integer().is_some_and(|n| (1..=100).contains(&n)) {
                        return true;
                    } else {
                        "a whole number from 1 to 100"
                    }
                }
                "query.min_vector_score" => {
                    if v.as_float()
                        .or_else(|| v.as_integer().map(|n| n as f64))
                        .is_some_and(|n| n.is_finite() && n >= 0.)
                    {
                        return true;
                    } else {
                        "a finite non-negative number"
                    }
                }
                "query.max_rare_terms" => {
                    if v.as_integer().is_some_and(|n| n > 0) {
                        return true;
                    } else {
                        "a whole number of 1 or more"
                    }
                }
                "layout.serving" => {
                    if matches!(
                        v.as_str().map(str::trim),
                        Some("cutover" | "shadow-equal" | "legacy-serving")
                    ) {
                        return true;
                    } else {
                        "legacy-serving, shadow-equal or cutover"
                    }
                }
                "query.parallel_legs"
                | "features.strict_input"
                | "features.ask_missing_referent"
                | "features.plugins"
                | "features.vector"
                | "features.vector_consent"
                | "features.cron"
                | "features.artifact_refresh"
                | "features.roca_ops"
                | "features.release_redirects" => {
                    if v.is_bool() {
                        return true;
                    } else {
                        "true or false"
                    }
                }
                _ => {
                    warnings.push(unknown(&full));
                    return true;
                }
            };
            warnings.push(invalid(&full, expected));
            false
        })
    }
    if let Some(sources) = cfg.get_mut("sources").and_then(toml::Value::as_table_mut) {
        for k in sources.keys().filter(|k| k.as_str() != "remote") {
            warnings.push(unknown(&format!("sources.{k}")))
        }
        if let Some(remotes) = sources.get_mut("remote") {
            let mut seen = std::collections::BTreeSet::new();
            if let Some(values) = remotes.as_array_mut() {
                values.retain(|entry| {
                    if let Some(t) = entry.as_table() {
                        for k in t
                            .keys()
                            .filter(|k| !matches!(k.as_str(), "machine" | "root"))
                        {
                            warnings.push(unknown(&format!("sources.remote.{k}")))
                        }
                    }
                    let field = |k: &str| {
                        entry
                            .get(k)
                            .and_then(toml::Value::as_str)
                            .unwrap_or_default()
                            .trim()
                    };
                    let machine = field("machine");
                    if machine.is_empty() || field("root").is_empty() {
                        warnings.push(invalid(
                            "sources.remote",
                            "a table with non-empty machine and root",
                        ));
                        return false;
                    }
                    if !seen.insert(machine.to_owned()) {
                        warnings.push(invalid(
                            "sources.remote.machine",
                            "a machine name used once",
                        ));
                        return false;
                    }
                    true
                });
            } else {
                warnings.push(invalid(
                    "sources.remote",
                    "an array of tables with machine and root",
                ));
                *remotes = toml::Value::Array(vec![])
            }
        }
    }
    Ok(warnings)
}

fn without(text: &str, target: &str) -> Res<String> {
    let mut expected = parse(text)?;
    let mut keys = target.split('.').peekable();
    let mut scope = &mut expected;
    while let Some(k) = keys.next() {
        if keys.peek().is_none() {
            if scope.remove(k).is_none() {
                return Ok(text.to_owned());
            }
            break;
        }
        let Some(table) = scope.get_mut(k).and_then(toml::Value::as_table_mut) else {
            return Ok(text.to_owned());
        };
        scope = table
    }
    let mut scope = String::new();
    let mut out = String::new();
    let nested = |path: &str| {
        path == target
            || path
                .strip_prefix(target)
                .is_some_and(|rest| rest.starts_with('.'))
    };
    for line in text.split_inclusive('\n') {
        if let Some(header) = section(line) {
            scope = header
        } else if let Some((key, _)) = field(line)
            && nested(&scope_key(&scope, key))
        {
            continue;
        }
        if !nested(&scope) {
            out.push_str(line)
        }
    }
    if parse(&out)? != expected {
        return Err(format!("could not safely remove {target}"));
    }
    Ok(out)
}

fn argument(v: &Value) -> Res<toml::Value> {
    match v {
        Value::String(s) => Ok(s.as_str().into()),
        Value::Bool(b) => Ok((*b).into()),
        Value::Number(n) => n
            .as_i64()
            .map(toml::Value::Integer)
            .or_else(|| n.as_f64().map(toml::Value::Float))
            .ok_or_else(|| "invalid setting".into()),
        Value::Array(list) => list
            .iter()
            .map(argument)
            .collect::<Result<Vec<_>, _>>()
            .map(toml::Value::Array),
        _ => Err("invalid configuration value".into()),
    }
}

pub(crate) fn change(text: &str, change: &Value) -> Res<String> {
    let setting = |k: &str| change[k].as_str().unwrap_or_default();
    let (kind, table, key) = (setting("Kind"), setting("Table"), setting("Key"));
    if table.is_empty() || table.split('.').any(str::is_empty) {
        return Err("a configuration change requires a table".into());
    }
    let document = toml::Value::Table(parse(text)?);
    let lookup = |path: &str| path.split('.').try_fold(&document, |item, k| item.get(k));
    let target = format!("{table}.{key}");
    match kind {
        "delete-table" => without(text, table),
        "delete-value" => without(text, &target),
        "set" => set(text, table, key, argument(&change["Value"])?),
        "replace-table" => {
            let fields = change["Fields"].as_array().ok_or("missing table fields")?;
            let mut s = without(text, table)?;
            for f in fields {
                let value = if let Some(source) = f["ValueFrom"].as_str().filter(|s| !s.is_empty())
                {
                    if let Some(v) =
                        lookup(source).filter(|v| v.as_str().is_none_or(|s| !s.trim().is_empty()))
                    {
                        v.clone()
                    } else {
                        argument(&f["Fallback"])?
                    }
                } else {
                    argument(&f["Value"])?
                };
                s = set(
                    &s,
                    table,
                    f["Key"].as_str().ok_or("missing field name")?,
                    value,
                )?;
            }
            Ok(s)
        }
        "replace-list-value" | "remove-list-value" | "prepend-unique" => {
            let mut values: Vec<_> =
                if let Some(existing) = lookup(&target).and_then(toml::Value::as_array) {
                    existing.iter().filter_map(toml::Value::as_str).collect()
                } else if kind == "prepend-unique" {
                    change["Default"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect()
                } else {
                    return Ok(text.to_owned());
                };
            let normalized = |s: &str| s.trim().to_lowercase().replace('_', "-");
            let old = normalized(setting("Old"));
            let value = setting("Value").trim();
            if kind == "prepend-unique" {
                values.insert(0, value)
            }
            let mut seen = std::collections::BTreeSet::new();
            let mut kept = vec![];
            for item in values {
                let name = if kind != "prepend-unique" && normalized(item) == old {
                    if kind == "remove-list-value" {
                        continue;
                    }
                    value
                } else {
                    item
                };
                if !name.trim().is_empty() && seen.insert(normalized(name)) {
                    kept.push(toml::Value::from(name))
                }
            }
            if kept.is_empty() {
                without(text, &target)
            } else {
                set(text, table, key, toml::Value::Array(kept))
            }
        }
        _ => Err(format!("unknown configuration change {kind:?}")),
    }
}
