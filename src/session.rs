//! Foreground session hooks only. No runtime registration is needed to render
//! the session context or to annotate a proposed store command.
pub(crate) mod hooks;
pub(crate) mod skills;
pub(crate) use skills::artifacts::refresh;
pub(crate) use skills::refresh_catalog;

use crate::{
    Invocation,
    db::{self, Paths},
    escape, memory,
};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, Read},
    sync::LazyLock,
};

type Result<T> = std::result::Result<T, String>;
const HOOK_RUNTIMES: &str = "antigravity, claude, codex, cursor, opencode, pi, zcode";

pub fn run(cli: &Invocation, paths: &Paths, _ro: bool) -> Result<()> {
    if cli.name == "skill" || cli.name == "skill install" {
        return skills::run(cli, paths);
    }
    if cli.args.len() != 1 {
        return Err(format!("accepts 1 arg(s), received {}", cli.args.len()));
    }
    match cli.args[0].as_str() {
        "claude" => sign(),
        "claude-pills" | "claude-handoff" => {
            memory::legacy_view(paths, cli.args[0] == "claude-pills", cli.has("json"))
        }
        "session" => session(cli, paths),
        "zcode" => {
            let text = memory::hook_view(paths, "zcode").unwrap_or_default();
            print!("{}", zcode_json(&text));
            Ok(())
        }
        name => Err(format!("unsupported hook {name:?}")),
    }
}
fn zcode_json(text: &str) -> String {
    if text.trim().is_empty() {
        return "{}\n".into();
    }
    format!(
        "{}\n",
        escape(json!({"additionalContext":text}).to_string())
    )
}
#[cfg(test)]
#[path = "../tests/native/session.rs"]
mod session_probes;
fn emit(v: Value) {
    println!("{}", escape(v.to_string()))
}

fn aliases(paths: &Paths) -> String {
    if db::ops_enabled(paths) && !paths.ops.is_file() {
        return String::new();
    }
    // List all declared routes, including databases attached only on demand.
    // open_sql still enforces feature flags and resolves the actual database.
    let routes = fs::read(paths.plugins.join("vector-registry.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .unwrap_or_default();
    let references = routes["routes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|route| route["alias"].as_str())
        .map(|alias| format!("{alias}."))
        .collect::<Vec<_>>()
        .join(" ");
    let Ok(db) = db::open_sql(paths, true, &references) else {
        return String::new();
    };
    let Ok(mut stmt) =
        db.prepare("SELECT name,file FROM pragma_database_list WHERE seq>1 ORDER BY seq")
    else {
        return String::new();
    };
    let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
    else {
        return String::new();
    };
    let cutover = db::config_toml(paths).ok().is_some_and(|cfg| {
        cfg.get("layout")
            .and_then(|t| t.get("serving"))
            .and_then(|s| s.as_str())
            == Some("cutover")
    });
    let mut aliases = vec![];
    for (schema, file) in rows.flatten() {
        let Some(root) = std::path::Path::new(&file)
            .parent()
            .filter(|dir| dir.starts_with(&paths.plugins))
        else {
            continue;
        };
        let path = root.join("plugin.json");
        let Some(manifest) = fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        else {
            continue;
        };
        let Some(database) = manifest["databases"]
            .as_array()
            .and_then(|list| list.iter().find(|d| d["alias"] == schema))
        else {
            continue;
        };
        let Some(sem) = manifest["semantic"]["databases"]
            .as_array()
            .and_then(|list| list.iter().find(|d| d["database"] == database["name"]))
        else {
            continue;
        };
        let mut tables = vec![];
        for table in sem["tables"].as_array().into_iter().flat_map(|a| a.iter()) {
            let Some(name) = table["name"].as_str() else {
                continue;
            };
            if crate::sql::hidden(name)
                || (!cutover && manifest["name"] == "roca-ops" && name == "core_memories")
            {
                continue;
            }
            tables.push(name);
        }
        aliases.push(format!("{schema} ({})", tables.join(", ")));
    }
    aliases.join("; ")
}
fn session(c: &Invocation, p: &Paths) -> Result<()> {
    let runtime = c.flag("runtime").unwrap_or_default();
    if !HOOK_RUNTIMES.split(", ").any(|r| r == runtime) {
        return Err(format!(
            "unsupported hook runtime {runtime:?} (want {HOOK_RUNTIMES})"
        ));
    }
    let mut body = include_str!("session/craft.txt").trim_end().to_string();
    let aliases = aliases(p);
    if !aliases.is_empty() {
        body.push_str(&format!("\n- Attach aliases and their tables: {aliases}."));
    }
    for section in ["pills", "handoff"] {
        if c.has(section)
            && let Ok(text) = memory::hook_view(p, section)
        {
            body.push_str("\n\n");
            body.push_str(text.trim_end());
        }
    }
    print!("{}", session_output(runtime, &body));
    Ok(())
}
fn session_output(runtime: &str, body: &str) -> String {
    if matches!(runtime, "pi" | "opencode") {
        return format!("{body}\n");
    }
    if body.is_empty() {
        return "{}\n".into();
    }
    let v = match runtime {
        "antigravity" => json!({"injectSteps":[{"systemMessage":{"systemMessage":body}}]}),
        "cursor" => json!({"additional_context":body}),
        "zcode" => json!({"additionalContext":body}),
        _ => {
            json!({"hookSpecificOutput":{"additionalContext":body,"hookEventName":"SessionStart"}})
        }
    };
    format!("{}\n", escape(v.to_string()))
}
fn transcript(path: &str) -> String {
    let Ok(file) = fs::File::open(path) else {
        return "unknown".into();
    };
    let mut model = String::from("unknown");
    for line in io::BufReader::new(file)
        .lines()
        .map_while(std::result::Result::ok)
    {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(name) = v["message"]["model"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            model = name.into()
        }
    }
    model
}

// Visit only characters the shell sees outside a quoted/escaped argument.
fn unquoted(s: &str, predicate: impl Fn(usize, &str) -> bool) -> Option<usize> {
    let mut quoted = None;
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        if let Some(q) = quoted {
            if c == q {
                quoted = None
            } else if q == '"' && c == '\\' {
                chars.next();
            }
        } else if c == '\\' {
            chars.next();
        } else if c == '\'' || c == '"' {
            quoted = Some(c)
        } else if predicate(i, &s[i..]) {
            return Some(i);
        }
    }
    None
}
fn has_flag(s: &str, key: &str) -> bool {
    unquoted(s, |i, rest| {
        (i == 0 || s[..i].ends_with([' ', '\t']))
            && rest
                .strip_prefix(key)
                .is_some_and(|x| x.is_empty() || x.starts_with(['=', ' ', '\t']))
    })
    .is_some()
}
fn sign() -> Result<()> {
    let mut input = String::new();
    io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| format!("read Claude hook input: {e}"))?;
    let mut event: Value = serde_json::from_str(&input).map_err(|e| {
        let why = if e.is_eof() {
            "unexpected end of JSON input".to_owned()
        } else {
            memory::json_error(&input, e)
        };
        format!("decode Claude hook input: {why}")
    })?;
    if event["hook_event_name"] != "PreToolUse" || event["tool_name"] != "Bash" {
        return Ok(());
    }
    let Some(cmd) = event["tool_input"]["command"].as_str() else {
        return Ok(());
    };
    static STORE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^|(?:&&|\|\||;|\n|\|)[ \t]*)(?:[^ \t;&|\n]*/)?roca[ \t]+store\b").unwrap()
    });
    let Some(loc) = STORE.find(cmd) else {
        return Ok(());
    };
    let end = unquoted(cmd, |i, x| {
        i >= loc.end() && (x.starts_with("&&") || x.starts_with([';', '\n', '|']))
    })
    .unwrap_or(cmd.len());
    let segment = &cmd[loc.start()..end];
    let mut flags = String::new();
    if !has_flag(segment, "--agent") {
        flags.push_str(" --agent claude")
    }
    if !has_flag(segment, "--model") {
        let model = transcript(event["transcript_path"].as_str().unwrap_or_default());
        flags.push_str(&format!(" --model '{}'", model.replace('\'', "'\"'\"'")));
    }
    if !flags.is_empty() {
        event["tool_input"]["command"] = json!(format!(
            "{}{}{}",
            &cmd[..loc.end()],
            flags,
            &cmd[loc.end()..]
        ));
        event["tool_input"].sort_all_objects();
        emit(
            json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":event["tool_input"]}}),
        )
    }
    Ok(())
}
