//! Removed adjacent features stay removed: no `forbid` entry of a `removed`
//! record in `.slop/dragons/` may reappear in the Git-tracked product scope.
//! Dependency-free: the standard library and git.
use std::{fs, path::Path, process::Command};

const SCOPE: &[&str] = &[
    "src",
    "native",
    "assets",
    "scripts",
    "tests",
    "testdata",
    "features",
    ".github",
    ".cargo",
    "Makefile",
    "build.rs",
    "Cargo.toml",
    "Cargo.lock",
    "install.sh",
    "plugin.json",
    "mcp.json",
];

#[derive(Default)]
struct Record {
    id: String,
    status: String,
    paths: Vec<String>,
    needles: Vec<String>,
}

// YAML scalars as the registry writes them: plain, 'single' or "double".
fn scalar(raw: &str) -> String {
    let raw = raw.trim();
    if let Some(s) = raw.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return s.replace("''", "'");
    }
    let Some(s) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return raw.to_owned();
    };
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                out.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

// A flow list `[a, 'b', "c"]`, split on commas outside quotes.
fn flow(raw: &str) -> Result<Vec<String>, String> {
    let inner = raw
        .trim()
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .ok_or_else(|| format!("unsupported forbid list {raw}"))?;
    let (mut items, mut item, mut quote) = (Vec::new(), String::new(), None);
    for c in inner.chars() {
        match (quote, c) {
            (None, ',') => items.push(std::mem::take(&mut item)),
            (None, '\'' | '"') => {
                quote = Some(c);
                item.push(c)
            }
            (Some(q), _) if c == q => {
                quote = None;
                item.push(c)
            }
            _ => item.push(c),
        }
    }
    if !item.trim().is_empty() || !items.is_empty() {
        items.push(item);
    }
    Ok(items.iter().map(|i| scalar(i)).collect())
}

fn parse(text: &str) -> Result<Record, String> {
    let mut r = Record::default();
    let (mut in_forbid, mut section) = (false, "");
    for line in text.lines() {
        let body = line.trim();
        if body.is_empty() || body.starts_with('#') {
            continue;
        }
        if !line.starts_with(' ') {
            in_forbid = false;
            let (key, value) = line.split_once(':').unwrap_or((line, ""));
            match key {
                "id" => r.id = scalar(value),
                "status" => r.status = scalar(value),
                "forbid" if value.trim().is_empty() => in_forbid = true,
                "forbid" if value.trim() == "{}" => in_forbid = true,
                "forbid" => return Err(format!("{}: forbid must be a mapping", r.id)),
                _ => {}
            }
            continue;
        }
        if !in_forbid {
            continue;
        }
        if let Some(item) = body
            .strip_prefix("- ")
            .or(if body == "-" { Some("") } else { None })
        {
            let item = scalar(item);
            match section {
                "paths" => r.paths.push(item),
                "symbols" | "strings" => r.needles.push(item),
                _ => return Err(format!("{}: list item outside a forbid section", r.id)),
            }
            continue;
        }
        let (key, value) = body
            .split_once(':')
            .ok_or_else(|| format!("{}: unsupported forbid entry {body}", r.id))?;
        section = match key {
            "paths" | "symbols" | "strings" => key,
            _ => return Err(format!("{}: unknown forbid section {key}", r.id)),
        };
        if !value.trim().is_empty() {
            let items = flow(value)?;
            if section == "paths" {
                r.paths.extend(items)
            } else {
                r.needles.extend(items)
            }
        }
    }
    Ok(r)
}

// fnmatch with FNM_PATHNAME: `*` and `?` never cross `/`.
fn glob(pattern: &[u8], name: &[u8]) -> bool {
    match (pattern.first(), name.first()) {
        (None, None) => true,
        (Some(b'*'), _) => {
            glob(&pattern[1..], name)
                || (name.first().is_some_and(|&c| c != b'/') && glob(pattern, &name[1..]))
        }
        (Some(b'?'), Some(&c)) if c != b'/' => glob(&pattern[1..], &name[1..]),
        (Some(p), Some(c)) if p == c => glob(&pattern[1..], &name[1..]),
        _ => false,
    }
}

fn validate(r: &Record, files: &[(String, Vec<u8>)]) -> Result<(), String> {
    if r.status != "removed" {
        return Ok(());
    }
    let label = &r.id;
    if r.paths.is_empty() && r.needles.is_empty()
        || r.paths
            .iter()
            .chain(&r.needles)
            .any(|v| v.trim().is_empty())
    {
        return Err(format!("{label}: empty forbid"));
    }
    for (name, body) in files {
        for pattern in &r.paths {
            let hit = match pattern.strip_suffix("**") {
                Some(prefix) if pattern.ends_with("/**") => name.starts_with(prefix),
                _ => glob(pattern.as_bytes(), name.as_bytes()),
            };
            if hit {
                return Err(format!("{label}: forbidden path {name}"));
            }
        }
        for needle in &r.needles {
            let mut text = needle.as_str();
            if let Some((scope, literal)) = needle.split_once("::") {
                let (prefix, suffix) = scope
                    .split_once("**")
                    .filter(|_| !literal.is_empty())
                    .ok_or_else(|| format!("{label}: invalid scoped literal"))?;
                if !(name.starts_with(prefix) && name.ends_with(suffix)) {
                    continue;
                }
                text = literal;
            }
            if body.windows(text.len()).any(|w| w == text.as_bytes()) {
                return Err(format!("{label}: forbidden content in {name}"));
            }
        }
    }
    Ok(())
}

/// Check every record against `root`'s tracked files; returns how many
/// records were read.
pub(super) fn check(root: &Path) -> Result<usize, String> {
    let listing = Command::new("git")
        .current_dir(root)
        .args(["ls-files", "-z", "--"])
        .args(SCOPE)
        .output()
        .map_err(|e| format!("git ls-files: {e}"))?;
    if !listing.status.success() {
        return Err("git ls-files failed".into());
    }
    let mut files = Vec::new();
    for name in String::from_utf8_lossy(&listing.stdout).split('\0') {
        if name.is_empty() {
            continue;
        }
        let body = fs::read(root.join(name)).map_err(|e| format!("read {name}: {e}"))?;
        files.push((name.to_owned(), body));
    }
    let mut records: Vec<_> = fs::read_dir(root.join(".slop/dragons"))
        .map_err(|_| "missing registry".to_owned())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "yaml"))
        .collect();
    if records.is_empty() {
        return Err("missing registry".into());
    }
    records.sort();
    for path in &records {
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        validate(&parse(&text)?, &files)?;
    }
    Ok(records.len())
}
