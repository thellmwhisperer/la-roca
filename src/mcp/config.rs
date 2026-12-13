//! Install one stdio server and preserve the rest of the operator's file.
use super::{
    status::{RUNTIMES, instance, path},
    *,
};
use crate::session::hooks::zcode::{Ownership, hash};
use crate::{print_json, runtime as edit};
use std::path::{Path, PathBuf};

fn hermes(s: &str, exe: Option<&str>) -> Result<String> {
    if let Some(range) = super::status::flow_servers(s)? {
        let mapping = &s[range.clone()];
        let body = mapping[1..mapping.len() - 1].trim();
        if !body.is_empty() && !body.starts_with("roca: {command: ") {
            return Err("mcp_servers is a flow mapping with other servers; use a block mapping before editing".into());
        }
        if !body.is_empty() && !body.ends_with(", args: [mcp, serve]}") {
            return Err("cannot safely edit this mcp_servers mapping".into());
        }
        let replacement = match exe {
            None => "{}".to_owned(),
            Some(command) => {
                let value = if command
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "/_.-".contains(c))
                {
                    command.to_owned()
                } else {
                    json!(command).to_string()
                };
                format!("{{roca: {{command: {value}, args: [mcp, serve]}}}}")
            }
        };
        let mut updated = s.to_owned();
        updated.replace_range(range, &replacement);
        return Ok(updated);
    }
    let mut out = String::new();
    let mut section = false;
    let mut skip = false;
    let mut wrote = false;
    let mut block = String::new();
    if let Some(exe) = exe {
        let exe = if exe.contains(['#', '\n', ':', '"', '\'']) {
            json!(exe).to_string()
        } else {
            exe.into()
        };
        block =
            format!("  roca:\n      command: {exe}\n      args:\n        - mcp\n        - serve\n");
    }
    if s.lines().any(|l| l.trim() == "mcp_servers:") {
        block = block.replace("\n      ", "\n    ");
    }
    for line in s.split_inclusive('\n') {
        if !line.trim().is_empty() && !line.trim_start().starts_with('#') {
            if !line.starts_with(' ') {
                if section && !wrote {
                    out.push_str(&block);
                    wrote = true
                }
                section = line.trim() == "mcp_servers:";
                skip = false;
            } else if section && !line.starts_with("   ") {
                skip = line.trim() == "roca:";
            }
        }
        if !skip {
            out.push_str(line)
        }
    }
    if !wrote && !block.is_empty() {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n')
        }
        if !section {
            out.push_str("mcp_servers:\n")
        }
        out.push_str(&block)
    }
    Ok(out)
}

// A digest protects the exact value installed by core. Older installations
// only tracked the containers, so accept their exact server shape with the
// original binary name. Never adopt an entry just because it matches ours.
fn operator_entry(owner: Option<&Ownership>, old: &str) -> Result<bool> {
    let Some(owner) = owner else { return Ok(false) };
    if old.trim().is_empty() {
        return Ok(false);
    }
    let doc: Value = serde_json::from_str(old).map_err(|e| e.to_string())?;
    let Some(entry) = doc["mcp"]["servers"].get("roca") else {
        return Ok(false);
    };
    let mut entry = entry.clone();
    let Some(server) = entry.as_object_mut() else {
        return Ok(true);
    };
    if let Some(digest) = owner.doc["claims"].get("mcp.servers.roca") {
        server.sort_keys();
        return Ok(digest != &hash(&entry.to_string()));
    }
    if owner.doc["mcp"].as_array().is_none_or(Vec::is_empty) {
        return Ok(true);
    }
    let command = entry["command"].as_str().unwrap_or_default();
    entry["command"] = json!(Path::new(command).file_name().and_then(|p| p.to_str()));
    Ok(entry != json!({"command":"roca","type":"stdio","args":["mcp","serve"]}))
}

fn change(
    runtime: &str,
    old: &str,
    exe: Option<&str>,
    mut owner: Option<&mut Ownership>,
) -> Result<String> {
    let active = instance(runtime, old)?;
    if active.is_none()
        && let Some(o) = owner.as_mut()
    {
        // The operator may have replaced a configuration we previously owned.
        o.doc.as_object_mut().unwrap().shift_remove("mcp");
        if let Some(claims) = o.doc.get_mut("claims").and_then(Value::as_object_mut) {
            claims.shift_remove("mcp.servers.roca");
        }
    }
    if (runtime != "hermes" || exe.is_none())
        && active.as_deref() == exe.map(|e| format!("{e} mcp serve")).as_deref()
    {
        return Ok(old.into());
    }
    match runtime {
        "codex" => {
            let mut text =
                crate::uninstall::without_codex_entry(old)?.unwrap_or_else(|| old.into());
            if let Some(exe) = exe {
                if !text.is_empty() {
                    if !text.ends_with('\n') {
                        text.push('\n')
                    }
                    text.push('\n')
                }
                text.push_str(&format!(
                    "[mcp_servers.roca]\ncommand = {}\nargs = [\"mcp\",\"serve\"]\n",
                    json!(exe)
                ));
            }
            Ok(text)
        }
        "hermes" => hermes(old, exe),
        _ => {
            let keys: &[&str] = match runtime {
                "opencode" => &["mcp", "roca"],
                "zcode" => &["mcp", "servers", "roca"],
                _ => &["mcpServers", "roca"],
            };
            let text = if old.trim().is_empty() { "{}\n" } else { old };
            let entry=exe.map(|exe|{
                let pad="  ".repeat(keys.len());
                let exe=json!(exe);
                let body=match runtime{
                    "opencode"=>format!("\"type\": \"local\",\n{pad}  \"command\": [{exe},\"mcp\",\"serve\"],\n{pad}  \"enabled\": true"),
                    _=>{
                        let kind=if runtime=="pi"{String::new()}else{format!("\"type\": \"stdio\",\n{pad}  ")};
                        format!("{kind}\"command\": {exe},\n{pad}  \"args\": [\"mcp\",\"serve\"]")
                    }
                };
                format!("{{\n{pad}  {body}\n{pad}}}")
            });
            let mut new = edit::member(text, keys, entry.as_deref(), 0)?;
            if let Some(o) = owner.as_mut() {
                let prev: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
                let name = "mcp.servers.roca";
                if exe.is_some() {
                    if prev.get("mcp").is_none() {
                        o.claim("mcp", "mcp")?;
                    }
                    if prev["mcp"].get("servers").is_none() {
                        o.claim("mcp", "mcp.servers")?;
                    }
                    let mut v: Value = serde_json::from_str(&new).map_err(|e| e.to_string())?;
                    let item = &mut v["mcp"]["servers"]["roca"];
                    item.as_object_mut()
                        .ok_or("invalid mcp server")?
                        .sort_keys();
                    o.doc["claims"][name] = hash(&item.to_string()).into();
                } else if let Some(map) = o.doc.get_mut("claims").and_then(Value::as_object_mut) {
                    map.shift_remove(name);
                }
            }
            if exe.is_none() {
                for n in (1..keys.len()).rev() {
                    if let Some(o) = owner.as_ref() {
                        if !o.doc["mcp"]
                            .as_array()
                            .is_some_and(|v| v.iter().any(|k| k == &keys[..n].join(".")))
                        {
                            continue;
                        }
                    }
                    let doc: Value = serde_json::from_str(&super::status::uncomment(&new))
                        .map_err(|e| e.to_string())?;
                    if keys[..n].iter().fold(&doc, |v, k| &v[*k]) == &json!({}) {
                        new = edit::member(&new, &keys[..n], None, 0)?;
                    }
                }
            }
            if exe.is_none()
                && let Some(o) = owner
            {
                o.doc.as_object_mut().unwrap().shift_remove("mcp");
            }
            Ok(new)
        }
    }
}

pub(crate) fn withdraw(runtime: &str, file: &Path) -> Result<Option<PathBuf>> {
    let mut owner = (runtime == "zcode" && file.exists())
        .then(|| Ownership::open(file))
        .transpose()?;
    let Some(old) = edit::read(file)? else {
        return Ok(None);
    };
    if !old.contains("roca") || operator_entry(owner.as_ref(), &old)? {
        return Ok(None);
    }
    let next = change(runtime, &old, None, owner.as_mut())?;
    let backup = edit::write(file, Some(&old), &next)?;
    if let Some(o) = owner {
        o.save()?;
    }
    Ok(backup.map(PathBuf::from))
}

pub(crate) fn run(c: &Invocation, p: &Paths) -> Result<()> {
    let install = c.name == "mcp install";
    let all = !install && c.has("all");
    if !install && all == (c.args.len() == 1) {
        return Err(format!("name one runtime ({RUNTIMES}) or ask for --all"));
    }
    if all && c.flag("config").is_some_and(|v| !v.is_empty()) {
        return Err(format!(
            "--config names one runtime's file: name that one runtime ({RUNTIMES}) instead of all of them"
        ));
    }
    let runtimes = if all {
        RUNTIMES.split(", ").collect::<Vec<_>>()
    } else if c.args.len() == 1 {
        vec![c.args[0].as_str()]
    } else {
        return Err(format!("accepts 1 arg(s), received {}", c.args.len()));
    };
    let exe = std::path::absolute(edit::executable(c)?)
        .map_err(|e| e.to_string())?
        .display()
        .to_string();
    let mut rows = vec![];
    for runtime in runtimes {
        rows.push(apply(c, p, runtime, &exe, install)?);
    }
    if c.has("json") {
        let mut receipt = json!({"runtimes":rows});
        if install {
            receipt["executable"] = exe.into();
        }
        print_json(&receipt)
    } else {
        for row in rows {
            let runtime = row["runtime"].as_str().unwrap();
            let path = row["path"].as_str().unwrap();
            if row["operator_entry"] == true {
                if install {
                    println!(
                        "{runtime}: MCP server \"roca\" in {path} is the operator's; left it alone"
                    );
                } else {
                    println!("{runtime}: left the operator's roca entry alone in {path}");
                }
            } else if install {
                if row["changed"] == true {
                    println!("{runtime}: wrote MCP server \"roca\" to {path}")
                } else {
                    println!(
                        "{runtime}: MCP server \"roca\" already declared in {path}; left unchanged"
                    )
                }
                println!("command: {exe} mcp serve");
                if let Some(b) = row["backup"].as_str() {
                    println!("backup: {b}")
                }
            } else {
                edit::describe(&row, false)
            }
        }
    }
    Ok(())
}
fn apply(c: &Invocation, p: &Paths, runtime: &str, exe: &str, install: bool) -> Result<Value> {
    if !RUNTIMES.split(", ").any(|r| r == runtime) {
        return Err(format!(
            "I do not know the runtime {runtime:?}. The supported ones are: {RUNTIMES}"
        ));
    }
    let file = if let Some(name) = c.flag("config") {
        PathBuf::from(name)
    } else {
        if p.home.as_os_str().is_empty() {
            return Err("I do not know where your HOME is: name the file with --config".into());
        }
        path(runtime, &p.home)
    };
    let mut owner = (runtime == "zcode" && (install || file.exists()))
        .then(|| Ownership::open(&file))
        .transpose()?;
    let old = edit::read(&file)?;
    let text = old.as_deref().unwrap_or_default();
    if operator_entry(owner.as_ref(), text).map_err(|e| format!("edit {}: {e}", file.display()))? {
        let mut row = edit::report(runtime, &file, false, None);
        row["operator_entry"] = true.into();
        return Ok(row);
    }
    let new = change(runtime, text, install.then_some(exe), owner.as_mut())
        .map_err(|e| format!("edit {}: {e}", file.display()))?;
    let backup = if new != text {
        edit::write(&file, old.as_deref(), &new)?
    } else {
        None
    };
    if let Some(o) = owner {
        o.save()?;
    }
    Ok(edit::report(runtime, &file, new != text, backup))
}
