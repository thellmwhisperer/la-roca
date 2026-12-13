//! The optional companion returns separate answer and audit documents.
//! Only the answer feeds the display. MCP metadata never includes rows.
use super::{Command, PHASES, Paths, Result, Value, json, resolve, text};
use crate::{sql, toon};
use std::sync::LazyLock;
pub(crate) static TOOLS: LazyLock<Vec<Value>> =
    LazyLock::new(|| serde_json::from_str(include_str!("tools.json")).expect("playground tools"));
pub(crate) fn available(p: &Paths) -> bool {
    resolve(p).is_some()
}
pub(crate) fn call(p: &Paths, ro: bool, name: &str, args: &Value) -> Result<Value> {
    let explore = name == "roca_explore";
    let mut cmd = Command::new(resolve(p).ok_or(crate::PLAYGROUND)?);
    cmd.args([
        "--transport",
        "--json",
        if explore { "explore" } else { "playground" },
        "--db-path",
    ])
    .arg(&p.db);
    if !explore {
        cmd.arg("--sql-only");
    }
    for key in ["layer", "databases"] {
        if !text(args, key).is_empty() {
            cmd.arg(format!("--{key}")).arg(text(args, key));
        }
    }
    let budget = args["max_chars"].as_u64().unwrap_or_default();
    if budget > 0 {
        cmd.arg("--max-chars").arg(budget.to_string());
    }
    if args["deep"] == true {
        cmd.arg("--deep");
    }
    if ro {
        cmd.arg("--read-only");
    }
    let out = cmd
        .arg("--")
        .arg(text(args, "query"))
        .output()
        .map_err(super::err)?;
    let audit = serde_json::from_slice::<Value>(&out.stderr);
    if !out.status.success() && out.stdout.is_empty() {
        let diagnostic = audit
            .as_ref()
            .ok()
            .and_then(|a| a["stderr"].as_str())
            .map(str::to_string)
            .unwrap_or_else(|| String::from_utf8_lossy(&out.stderr).to_string());
        return Err(format!("{}: {}", out.status, diagnostic.trim()));
    }
    let audit = audit.map_err(|e| format!("playground audit transport: {e}"))?;
    let mut v = serde_json::from_slice::<Value>(&out.stdout).map_err(super::err)?;
    if !v.is_object() {
        return Err("invalid playground response".into());
    }
    v["max_chars"] = budget.into();
    if audit["query"].is_object() {
        v["cleaned_sql"] = audit["cleaned_sql"].clone();
    }
    let mut answer =
        json!({"_meta":metadata(&v),"content":[{"type":"text","text":render(&v,explore,true)}]});
    if matches!(
        text(&v, "degraded"),
        "model_unavailable"
            | "model_error"
            | "invalid_sql"
            | "sql_execution_error"
            | "sql_execution_timeout"
    ) {
        answer["isError"] = true.into();
    }
    Ok(answer)
}
fn metadata(v: &Value) -> Value {
    let mut meta = json!({});
    for key in [
        "path",
        "question",
        "degraded",
        "model_sql",
        "first_model_sql",
        "sql_provider",
        "sql_model",
        "interpretation_provider",
        "interpretation_model",
        "retry_reason",
        "retry_type",
        "sql_provider_note",
    ] {
        meta[key] = text(v, key).into();
    }
    for key in ["retried", "retried_sql"] {
        meta[key] = (v[key] == true).into();
    }
    for key in PHASES.into_iter().chain(["row_count"]) {
        meta[key] = v[key].as_i64().unwrap_or_default().into();
    }
    for key in ["mode", "queryplan"] {
        if !v[key].is_null() && v[key] != "" {
            meta[key] = v[key].clone();
        }
    }
    let (cleaned, raw) = (text(v, "cleaned_sql"), text(v, "model_sql"));
    meta["sql"] = cleaned.into();
    if !raw.trim().is_empty() && raw.trim() != cleaned.trim() {
        meta["raw_sql"] = raw.into();
    }
    if v["clarification_required"] == true {
        meta["clarification_required"] = true.into();
        meta["missing_slot"] = v["missing_slot"].clone();
    }
    meta["fallback_reason"] = match text(v, "degraded") {
        "" if v["retried"] == true => "model_query_empty",
        s => s,
    }
    .into();
    if v["degraded"].as_str().is_some_and(|s| !s.is_empty()) {
        meta["error_type"] = v["degraded"].clone();
        meta["error"] = if text(v, "provider_error").is_empty() {
            v["message"].clone()
        } else {
            v["provider_error"].clone()
        };
    }
    meta.as_object_mut().unwrap().sort_keys();
    meta
}
fn excerpt(value: &str, question: &str, limit: usize) -> String {
    let width = if limit == 0 { 500 } else { limit };
    let line = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= width {
        return line;
    }
    let query = question.to_lowercase();
    let lower = line.to_lowercase();
    let mut tokens = query
        .split([' ', '+'])
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    tokens.sort_by_key(|s| std::cmp::Reverse(s.chars().count()));
    for term in tokens {
        if let Some(i) = lower.find(term) {
            let end = lower[..i + term.len()].chars().count();
            let head = width / 2;
            if end < width || head < term.chars().count() + 3 {
                break;
            }
            let tail = width - head - 2;
            let start = (end + tail / 4)
                .saturating_sub(tail)
                .min(end - term.chars().count());
            return format!(
                "{}…{}…",
                line.chars().take(head).collect::<String>(),
                line.chars().skip(start).take(tail).collect::<String>()
            );
        }
    }
    sql::clip(&line, width)
}

pub(super) fn rows(v: &Value, limit: usize) -> String {
    let items = v["rows"].as_array().cloned().unwrap_or_default();
    if items.is_empty() {
        return String::new();
    }
    let cols = v["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect::<Vec<_>>();
    if items.len() == 1 && cols.len() == 1 {
        let cell = &items[0][&cols[0]];
        if cell.as_i64().is_some_and(|i| i.unsigned_abs() >= 1 << 53) {
            return toon::quote(&cell.to_string());
        }
        if let Some(value) = cell.as_str() {
            return sql::clip(
                &value.split_whitespace().collect::<Vec<_>>().join(" "),
                limit,
            );
        }
        if !cell.is_null() {
            return cell.to_string();
        }
    }
    let mut display = items;
    for row in &mut display {
        for cell in row.as_object_mut().into_iter().flat_map(|m| m.values_mut()) {
            if let Some(value) = cell.as_str() {
                *cell = excerpt(value, text(v, "question"), limit).into();
            }
        }
    }
    toon::rows(&cols, &display)
}
pub(super) fn render(v: &Value, explore: bool, mcp: bool) -> String {
    let field = |key: &str| text(v, key);
    let list = |key: &str| {
        v[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let duration = |key: &str| toon::duration(v[key].as_i64().unwrap_or_default());
    let mut lines = Vec::<String>::new();
    let path = field("path");
    let message = field("message");
    if explore {
        lines.push(format!("mode: {}", field("mode")))
    }
    if matches!(path, "ask" | "unresolved") {
        lines.push(message.into());
        return lines.join("\n");
    }
    for warning in v["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        lines.push(format!("warning: {warning}"))
    }
    if !field("sql_provider_note").is_empty() {
        lines.push(field("sql_provider_note").into())
    }
    for (key, label) in [
        ("databases", "databases"),
        ("omitted_databases", "databases omitted"),
    ] {
        let db = list(key);
        if !db.is_empty() {
            lines.push(format!("{label}: {db}"));
        }
    }
    lines.push(format!("route {path}"));
    if !field("sql_provider").is_empty() {
        lines.push(format!(
            "SQL · provider {} · model {} · {}",
            field("sql_provider"),
            field("sql_model"),
            duration("sql_inference_ms")
        ))
    }
    if v["retried_sql"] == true {
        let reason = if field("retry_type") == "execution_error" {
            "execution error"
        } else {
            "gate rejection"
        };
        lines.push(format!(
            "SQL retry after {reason} · {}",
            duration("sql_retry_inference_ms")
        ))
    }
    if !field("match").is_empty() {
        lines.push(format!("search · {}", duration("execution_ms")))
    }
    if !field("interpretation_provider_note").is_empty() {
        lines.push(field("interpretation_provider_note").into())
    }
    if !field("interpretation_provider").is_empty() {
        lines.push(format!(
            "answer · provider {} · model {} · {}",
            field("interpretation_provider"),
            field("interpretation_model"),
            duration("interpretation_ms")
        ))
    }
    if !field("degraded").is_empty() {
        lines.push(format!("degraded: {}", field("degraded")))
    }
    let repaired = list("repaired");
    if !repaired.is_empty() {
        lines.push(format!("repaired: {repaired}"));
    }
    let count = v["row_count"].as_u64().unwrap_or_default();
    if !message.is_empty() && (count > 0 || path == "refused") {
        lines.push(message.into())
    }
    if path == "refused" {
        return lines.join("\n");
    }
    if explore {
        if let Some(sql) = ["sql", "cleaned_sql", "model_sql"]
            .iter()
            .map(|k| field(k))
            .find(|s| !s.is_empty())
        {
            lines.push(format!("generated SQL:\n{sql}"));
        }
    } else if field("match").is_empty() {
        if !field("sql").is_empty() {
            lines.push(field("sql").into());
        }
        return lines.join("\n");
    }
    if !field("interpretation").is_empty() && (explore || !mcp) {
        lines.push(field("interpretation").into());
        return lines.join("\n");
    }
    if count == 0 {
        if !message.is_empty() {
            lines.push(message.into());
        }
    } else {
        lines.push(rows(
            v,
            v["max_chars"].as_u64().unwrap_or_default() as usize,
        ));
    }
    let scalar = count == 1 && v["columns"].as_array().is_some_and(|c| c.len() == 1);
    if !explore && !scalar {
        let help = match (mcp, count == 0) {
            (true, true) => toon::help(&[
                "Call roca_query again with shorter keywords to broaden the search",
                "Call roca_sql with the same question to inspect the route and SQL",
            ]),
            (true, false) => toon::help(&[
                "Call roca_sql with the same question, then pass its SELECT to roca_exec with max_chars 2000",
            ]),
            (false, _) => {
                let topic = json!(field("question"));
                toon::help(&[
                    &format!(
                        "Run \x60roca playground {topic} --json\x60 for the complete result envelope"
                    ),
                    &format!(
                        "Run \x60roca playground {topic} --sql-only\x60, then \x60roca exec \"<SELECT>\" --max-chars 2000\x60 to inspect or expand rows"
                    ),
                ])
            }
        };
        lines.push(help.trim_end().into());
    }
    lines.join("\n")
}
