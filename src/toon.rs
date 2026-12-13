use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

pub fn string(s: &str) -> String {
    full(&s.split_whitespace().collect::<Vec<_>>().join(" "))
}
pub fn full(s: &str) -> String {
    static NUMBER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[+-]?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?$").unwrap());
    if matches!(s, "" | "true" | "false" | "null")
        || s.trim_matches([' ', '\t']) != s
        || s.starts_with(['-', '#'])
        || s.chars().any(|x| x < ' ' || ",:\"\\[]{}".contains(x))
        || NUMBER.is_match(s)
    {
        quote(s)
    } else {
        s.to_owned()
    }
}
pub fn quote(s: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch < ' ' => write!(&mut out, "\\u{:04x}", ch as u32).unwrap(),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}
pub fn help(lines: &[&str]) -> String {
    let mut out = format!("help[{}]:\n", lines.len());
    for line in lines {
        out.push_str(&format!("  - {}\n", string(line)))
    }
    out
}
pub fn key(s: &str) -> String {
    if s.is_empty()
        || !s.chars().enumerate().all(|(i, c)| {
            c.is_ascii_alphabetic() || c == '_' || i > 0 && (c.is_ascii_digit() || c == '.')
        })
    {
        quote(s)
    } else {
        s.to_owned()
    }
}
pub fn rows(cols: &[String], rows: &[Value]) -> String {
    let mut out = format!(
        "rows[{}]{{{}}}:",
        rows.len(),
        cols.iter().map(|s| key(s)).collect::<Vec<_>>().join(",")
    );
    for row in rows {
        let fields: Vec<_> = cols
            .iter()
            .map(|c| match &row[c] {
                Value::String(s) => string(s),
                Value::Number(n) if n.as_i64().is_some_and(|n| n.unsigned_abs() >= 1 << 53) => {
                    quote(&n.to_string())
                }
                v => v.to_string(),
            })
            .collect();
        out.push_str("\n  ");
        out.push_str(&fields.join(","));
    }
    out
}
