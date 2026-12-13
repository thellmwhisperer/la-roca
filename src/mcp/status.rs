//! Read-only inspection of runtime declarations. Nothing in this module starts
//! a configured binary or creates a configuration file.
use super::*;
use crate::{print_json, toon};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

pub(super) const RUNTIMES: &str = "claude, claude-desktop, codex, hermes, opencode, pi, zcode";
pub(super) fn path(runtime: &str, home: &Path) -> PathBuf {
    let expand = |key: &str, default: &str| match env::var(key).ok().filter(|s| !s.is_empty()) {
        Some(value) if value == "~" => home.to_owned(),
        Some(value) if value.starts_with("~/") => home.join(&value[2..]),
        Some(value) => PathBuf::from(value),
        None => home.join(default),
    };
    match runtime {
        "claude" => expand("CLAUDE_CONFIG_DIR", "").join(".claude.json"),
        "claude-desktop" => {
            let base = if cfg!(target_os = "macos") {
                home.join("Library/Application Support")
            } else if cfg!(windows) {
                expand("APPDATA", "AppData/Roaming")
            } else {
                expand("XDG_CONFIG_HOME", ".config")
            };
            base.join("Claude/claude_desktop_config.json")
        }
        "codex" => expand("CODEX_HOME", ".codex").join("config.toml"),
        "hermes" => expand("HERMES_HOME", ".hermes").join("config.yaml"),
        "opencode" => expand("OPENCODE_CONFIG", ".config/opencode/opencode.json"),
        "pi" => expand("PI_CODING_AGENT_DIR", ".pi/agent").join("mcp.json"),
        "zcode" => expand("ZCODE_HOME", ".zcode").join("cli/config.json"),
        _ => unreachable!(),
    }
}

pub fn status(c: &Invocation, p: &Paths) -> Result<()> {
    if c.args.len() > 1 {
        return Err(format!(
            "accepts at most 1 arg(s), received {}",
            c.args.len()
        ));
    }
    let declared = c.flag("config").filter(|v| !v.is_empty());
    if declared.is_some() && c.args.len() != 1 {
        return Err(format!(
            "--config names one runtime's file: name that one runtime ({RUNTIMES}) instead of all of them"
        ));
    }
    let runtimes = if let Some(name) = c.args.first() {
        if !RUNTIMES.split(", ").any(|r| r == name) {
            return Err(format!(
                "I do not know the runtime {name:?}. The supported ones are: {RUNTIMES}"
            ));
        }
        vec![name.as_str()]
    } else {
        RUNTIMES.split(", ").collect()
    };
    let mut reports = vec![];
    for runtime in runtimes {
        if declared.is_none() && p.home.as_os_str().is_empty() {
            return Err("I do not know where your HOME is: name the file with --config".into());
        }
        let config = declared.map_or_else(|| path(runtime, &p.home), PathBuf::from);
        let mut report = json!({"runtime":runtime,"path":config,"state":"missing"});
        match fs::read_to_string(&config) {
            Ok(s) => match instance(runtime, &s) {
                Ok(Some(command)) => {
                    report["state"] = json!("configured");
                    if !command.is_empty() {
                        report["instance"] = json!(command)
                    }
                }
                Ok(None) => report["state"] = json!("not-configured"),
                Err(e) => {
                    report["state"] = json!("invalid");
                    report["error"] = json!(e)
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => {
                report["state"] = json!("unreadable");
                let why = e
                    .to_string()
                    .split(" (os error")
                    .next()
                    .unwrap_or_default()
                    .to_lowercase();
                report["error"] = json!(format!("read {}: {why}", config.display()))
            }
        }
        if !c.has("json") {
            let detail = ["instance", "error", "path"]
                .iter()
                .map(|k| string(&report[k]))
                .find(|s| !s.trim().is_empty())
                .unwrap_or_default()
                .to_owned();
            report["detail"] = json!(detail);
        }
        reports.push(report);
    }
    if c.has("json") {
        print_json(&json!({"runtimes":reports}))
    } else {
        println!(
            "{}",
            toon::rows(&["runtime", "state", "detail"].map(String::from), &reports)
        );
        print!(
            "{}",
            toon::help(&[
                "Run \x60roca mcp install <runtime>\x60 to configure one runtime",
                "Run \x60roca mcp uninstall <runtime>\x60 to withdraw one declaration"
            ])
        );
    }
    Ok(())
}
pub(super) fn instance(runtime: &str, s: &str) -> Result<Option<String>> {
    if s.trim().is_empty() {
        return Ok(None);
    }
    let entry = match runtime {
        "codex" => {
            let doc = s.parse::<toml::Table>().map_err(|e| e.to_string())?;
            if doc.contains_key("mcp_servers")
                && s.lines().any(|line| {
                    line.split_once('=')
                        .is_some_and(|(k, _)| k.trim() == "mcp_servers")
                })
            {
                return Err("mcp_servers is written as an inline table, and this version only edits \x60[mcp_servers.<name>]\x60 tables: rewrite it as tables and run the command again".into());
            }
            json!(doc)["mcp_servers"]["roca"].clone()
        }
        "hermes" => {
            if s.trim_start().starts_with(['{', '[']) && serde_json::from_str::<Value>(s).is_err() {
                return Err("invalid YAML configuration".into());
            }
            if let Some(range) = flow_servers(s)? {
                let mapping = &s[range];
                if let Some(command) = mapping
                    .strip_prefix("{roca: {command: ")
                    .and_then(|v| v.strip_suffix(", args: [mcp, serve]}}"))
                {
                    let command = serde_json::from_str::<String>(command)
                        .unwrap_or_else(|_| command.to_owned());
                    return Ok(Some(format!("{command} mcp serve")));
                }
                return Ok(None);
            }
            yaml_entry(s)
        }
        _ => {
            let view = if matches!(runtime, "pi" | "opencode") {
                uncomment(s)
            } else {
                s.to_owned()
            };
            let mut stream = serde_json::Deserializer::from_str(&view).into_iter::<Value>();
            let doc = stream
                .next()
                .ok_or("EOF")?
                .map_err(|e| memory::json_error(&view, e))?;
            if doc.is_null() {
                return Err("the configuration is not a JSON object".into());
            }
            if !doc.is_object() {
                let ty = match doc {
                    Value::Array(_) => "array",
                    Value::Bool(_) => "bool",
                    Value::Number(_) => "number",
                    _ => "string",
                };
                return Err(format!(
                    "json: cannot unmarshal {ty} into Go value of type map[string]interface {{}}"
                ));
            }
            if let Some(next) = stream.next() {
                next.map_err(|e| memory::json_error(&view, e))?;
                return Err("there is more than one document in the file".into());
            }
            let servers = match runtime {
                "zcode" => {
                    if doc.get("mcp").is_some_and(|obj| !obj.is_object()) {
                        return Err("mcp must be an object".into());
                    }
                    if doc["mcp"]
                        .get("servers")
                        .is_some_and(|obj| !obj.is_object())
                    {
                        return Err("servers must be an object".into());
                    }
                    &doc["mcp"]["servers"]
                }
                "opencode" => &doc["mcp"],
                _ => &doc["mcpServers"],
            };
            servers["roca"].clone()
        }
    };
    if !entry.is_object() {
        return Ok(None);
    }
    let mut parts = vec![];
    for key in ["command", "args"] {
        let item = &entry[key];
        let values = match item {
            Value::Array(a) => a.as_slice(),
            v if key == "command" && !v.is_null() => std::slice::from_ref(v),
            _ => continue,
        };
        for value in values {
            parts.push(match value {
                Value::String(s) => s.clone(),
                Value::Null => "<nil>".into(),
                v => v.to_string(),
            })
        }
    }
    Ok(Some(parts.join(" ")))
}

pub(super) fn uncomment(s: &str) -> String {
    let mut input = s.chars().peekable();
    let mut output = String::new();
    let mut inside = false;
    while let Some(c) = input.next() {
        if c == '"' {
            inside = !inside
        }
        if inside && c == '\\' {
            output.push(c);
            output.extend(input.next());
        } else if !inside && c == '/' && input.peek() == Some(&'/') {
            for ch in input.by_ref() {
                if ch == '\n' {
                    output.push(ch);
                    break;
                }
            }
        } else if !inside && c == '/' && input.peek() == Some(&'*') {
            input.next();
            while let Some(ch) = input.next() {
                if ch == '*' && input.peek() == Some(&'/') {
                    input.next();
                    break;
                }
            }
            output.push(' ');
        } else {
            output.push(c)
        }
    }
    output
}

// Hermes uses a block mapping. Only read the command and argument sequence
// beneath mcp_servers.roca, keeping values in all other sections opaque.
fn yaml_entry(text: &str) -> Value {
    let scalar = |s: &str| {
        let s = s.trim();
        if s.starts_with('"')
            && let Ok(v) = serde_json::from_str::<String>(s)
        {
            return v;
        }
        s.trim_matches('\'').replace("''", "'")
    };
    let mut stack: Vec<(usize, String)> = vec![];
    let mut entry = Value::Null;
    for raw in text.lines() {
        let line = raw.split_once(" #").map_or(raw, |(a, _)| a).trim_end();
        let indent = line.len() - line.trim_start().len();
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        while stack.last().is_some_and(|(depth, _)| *depth >= indent) {
            stack.pop();
        }
        if let Some(item) = line.strip_prefix("- ") {
            if stack.len() == 3
                && stack[0].1 == "mcp_servers"
                && stack[1].1 == "roca"
                && stack[2].1 == "args"
                && let Some(args) = entry["args"].as_array_mut()
            {
                args.push(json!(scalar(item)))
            }
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = scalar(key);
        let value = value.trim();
        if stack.len() == 1 && stack[0].1 == "mcp_servers" && key == "roca" {
            if value.is_empty() || value == "{}" {
                entry = json!({})
            }
        } else if stack.len() == 2 && stack[0].1 == "mcp_servers" && stack[1].1 == "roca" {
            if value.starts_with('[') && value.ends_with(']') {
                entry[&key] = json!(
                    value[1..value.len() - 1]
                        .split(',')
                        .filter(|s| !s.trim().is_empty())
                        .map(scalar)
                        .collect::<Vec<_>>()
                )
            } else if key == "command" {
                entry["command"] = json!(scalar(value))
            } else if key == "args" {
                entry["args"] = json!([])
            }
        }
        if value.is_empty() {
            stack.push((indent, key))
        }
    }
    entry
}

// A flow mapping may span lines and contain literal braces in a quoted scalar.
// Stop before trailing comments so edits keep neighbouring bytes intact.
pub(super) fn flow_servers(s: &str) -> Result<Option<std::ops::Range<usize>>> {
    let mut offset = 0;
    for line in s.split_inclusive('\n') {
        if let Some(tail) = line.strip_prefix("mcp_servers:")
            && tail.trim_start().starts_with('{')
        {
            let first = offset + line.len() - tail.trim_start().len();
            let mut depth = 0;
            let mut quote = None;
            let mut chars = s[first..].char_indices().peekable();
            while let Some((i, c)) = chars.next() {
                if let Some(q) = quote {
                    if q == '"' && c == '\\'
                        || q == '\'' && c == q && chars.peek().is_some_and(|(_, n)| *n == q)
                    {
                        chars.next();
                    } else if c == q {
                        quote = None;
                    }
                } else {
                    match c {
                        '"' | '\'' => quote = Some(c),
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                return Ok(Some(first..first + i + 1));
                            }
                        }
                        '#' => {
                            for (_, c) in chars.by_ref() {
                                if c == '\n' {
                                    break;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            return Err("unterminated mcp_servers mapping".into());
        }
        offset += line.len();
    }
    Ok(None)
}
#[cfg(test)]
#[allow(non_snake_case)]
mod flow_tests {
    use super::flow_servers;
    #[test]
    fn TestYamlFlowSpanEndsAtTheClosingBrace() {
        for v in ["x", "'x}y'", r#""x}y""#, "'don''t'", r#""x\\""#] {
            let mapping = format!("{{a: {{command: {v}}}}}");
            let line = format!("mcp_servers: {mapping}  # keep me");
            let range = flow_servers(&line).unwrap().unwrap();
            assert_eq!(&line[range.end..], "  # keep me");
            assert_eq!(&line[range], mapping);
        }
    }
    #[test]
    fn TestYamlFlowSpanCoversMultilineMappings() {
        let s = "mcp_servers: {\n  roca: {command: old, args: [mcp, serve]}\n}\nafter: keep\n";
        let range = flow_servers(s).unwrap().unwrap();
        assert_eq!(&s[range.end..], "\nafter: keep\n");
        assert!(s[range].ends_with("\n}"));
    }
}
