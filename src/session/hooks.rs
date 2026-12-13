//! Session integrations and their withdrawal. Only edit managed commands.
use super::*;
use crate::{VERSION, print_json, runtime as edit};
use std::path::Path;
pub(crate) mod zcode;

fn array<'a>(v: &'a mut Value, key: &str) -> Result<&'a mut Vec<Value>> {
    if v.get(key).is_none() {
        v[key] = json!([])
    }
    v[key]
        .as_array_mut()
        .ok_or_else(|| format!("{key} must be an array"))
}
fn command(exe: &str, args: &[&str]) -> String {
    format!("'{}' {}", exe.replace('\'', "'\"'\"'"), args.join(" "))
}
fn remove_skills(p: &Paths, root: &Path) -> Result<()> {
    let registry = p.home.join(".roca/artifacts.json");
    let mut entries = skills::load(&registry)?;
    let before = entries.len();
    let mut failures = vec![];
    entries.retain(|entry| {
        if entry["runtime"] != "antigravity" {
            return true;
        }
        for (name, _) in skills::SKILLS {
            let path = root.join("skills").join(name).join("SKILL.md");
            if entry["path"] != json!(path) {
                continue;
            }
            let result = (|| -> Result<bool> {
                if let Some(text) = edit::read(&path)? {
                    let Ok((system, user)) = skills::split_zones(&text) else {
                        return Ok(true);
                    };
                    if entry["system_sha256"] != skills::digest(&system) || !user.trim().is_empty()
                    {
                        return Ok(true);
                    }
                    fs::remove_file(&path)
                        .map_err(|e| format!("remove {}: {e}", path.display()))?;
                    let _ = fs::remove_dir(path.parent().unwrap());
                }
                Ok(false)
            })();
            return result.unwrap_or_else(|e| {
                failures.push(e);
                true
            });
        }
        true
    });
    if entries.len() != before {
        skills::save(&registry, &mut entries)?
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}
fn antigravity(c: &Invocation, p: &Paths, root: &Path, cmd: &str, install: bool) -> Result<Value> {
    let path = root.join("hooks.json");
    let old = edit::read(&path)?;
    let text = old.as_deref().unwrap_or("{}\n");
    let valid = (|| -> Result<Value> {
        let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if !v.is_object()
            || v.get("roca").is_some_and(|r| !r.is_object())
            || v["roca"].get("SessionStart").is_some_and(|r| !r.is_array())
        {
            return Err("invalid roca.SessionStart".into());
        }
        Ok(v)
    })();
    let doc = match valid {
        Ok(v) => v,
        Err(e) if !install => {
            eprintln!("warning: cannot withdraw roca.SessionStart: {e}");
            return Ok(edit::report("antigravity", &path, false, None));
        }
        Err(e) => return Err(e),
    };
    let mut events = doc["roca"]["SessionStart"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    events.retain(|v| {
        !v["command"]
            .as_str()
            .is_some_and(|t| t.contains("' hooks run session --runtime antigravity"))
    });
    if install {
        db::config_toml(p).map_err(|e| format!("{}: {e}", p.config.display()))?;
        events.push(json!({"command":cmd,"timeout":30,"type":"command"}));
    }
    let new = if events.is_empty()
        && doc["roca"]
            .as_object()
            .is_some_and(|o| o.len() == 1 && o.contains_key("SessionStart"))
    {
        edit::member(text, &["roca"], None, 0)?
    } else {
        let body = format!("{:#}", json!(events)).replace('\n', "\n    ");
        edit::member(
            text,
            &["roca", "SessionStart"],
            (!events.is_empty()).then_some(body.as_str()),
            0,
        )?
    };
    if install {
        skills::run(c, p)?
    } else {
        remove_skills(p, root)?
    }
    let backup = if new != text {
        edit::write(&path, old.as_deref(), &new)?
    } else {
        None
    };
    Ok(edit::report("antigravity", &path, new != text, backup))
}
fn script(
    p: &Paths,
    root: &Path,
    r: &str,
    exe: &str,
    args: &[&str],
    install: bool,
    force: bool,
) -> Result<Value> {
    let (name, template) = if r == "pi" {
        (
            "extensions/roca-session.ts",
            include_str!("hooks/roca-session.ts"),
        )
    } else {
        (
            "plugins/roca-session.js",
            include_str!("hooks/roca-session.js"),
        )
    };
    let file = root.join(name);
    let old = edit::read(&file)?;
    if old
        .as_deref()
        .is_some_and(|v| !v.contains("// ROCA_MANAGED_HOOK=session"))
    {
        return Err(format!("refuse to replace {}", file.display()));
    }
    let registry = p.home.join(".roca/artifacts.json");
    let mut entries = skills::load(&registry)?;
    if !force
        && let Some(text) = &old
        && entries
            .iter()
            .find(|v| v["kind"] == "hook" && v["path"] == json!(file))
            .is_some_and(|v| v["system_sha256"] != skills::digest(text))
    {
        eprintln!(
            "warning: {} was edited; run \x60roca hooks install {r} --force\x60 to replace it",
            file.display()
        );
        return Ok(edit::report(r, &file, false, None));
    }
    let values = args
        .iter()
        .map(|v| json!(v).to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let new = template
        .replace("@ROCA_ARGS@", &format!("[{values}]"))
        .replace("@ROCA@", &json!(exe).to_string());
    let changed = if install {
        old.as_deref() != Some(&new)
    } else {
        old.is_some()
    };
    let backup = if install {
        edit::write(&file, old.as_deref(), &new)?
    } else {
        if changed {
            fs::remove_file(&file).map_err(|e| e.to_string())?
        }
        None
    };
    let count = entries.len();
    entries.retain(|v| v["kind"] != "hook" || v["path"] != json!(file));
    if install {
        entries.push(json!({"kind":"hook","runtime":r,"path":file,"installed_version":VERSION,"available_version":VERSION,"system_sha256":skills::digest(&new),"format":"json-fragment-v1"}));
    }
    if install || count != entries.len() {
        skills::save(&registry, &mut entries)?;
    }
    Ok(edit::report(r, &file, changed, backup))
}
fn grouped(doc: &mut Value, event: &str, hook: Value, install: bool, marker: &str) -> Result<()> {
    let groups = array(doc, event)?;
    groups.retain_mut(|group| {
        let matcher = event == "PreToolUse" && group["matcher"] == "Bash";
        if let Some(children) = group.get_mut("hooks").and_then(Value::as_array_mut) {
            let count = children.len();
            children.retain(|v| {
                !v["command"]
                    .as_str()
                    .is_some_and(|cmd| cmd.contains(marker))
            });
            if count > 0 && children.is_empty() {
                return group.as_object().unwrap().len() > 1 + usize::from(matcher);
            }
        }
        true
    });
    if install {
        let mut group = json!({"hooks":[hook]});
        if event == "PreToolUse" {
            group["matcher"] = "Bash".into()
        }
        groups.push(group);
    }
    if groups.is_empty() {
        doc.as_object_mut().unwrap().shift_remove(event);
    }
    Ok(())
}
// The signing hook is the command in a Bash PreToolUse group, not every
// occurrence of that text in a file. Compare normalized keys for ownership.
pub(super) fn signing(doc: &mut Value) -> Option<&mut Value> {
    doc.get_mut("hooks")?
        .get_mut("PreToolUse")?
        .as_array_mut()?
        .iter_mut()
        .filter(|g| g["matcher"] == "Bash")
        .filter_map(|g| g["hooks"].as_array_mut())
        .flatten()
        .find(|e| {
            e["type"] == "command"
                && e["command"]
                    .as_str()
                    .is_some_and(|s| s.ends_with("' hooks run claude"))
        })
}
pub(super) fn checksum(value: &Value) -> String {
    let mut item = value.clone();
    item.sort_all_objects();
    skills::digest(&item.to_string())
}
pub(super) fn signing_command(exe: &str) -> String {
    command(exe, &["hooks", "run", "claude"])
}
pub(crate) fn withdraw(p: &Paths, r: &str, root: &Path) -> Result<Value> {
    standard(p, root, r, "", String::new(), false, false)
}

fn warning(path: &Path, r: &str, reason: &str) {
    let legacy = if r == "claude" {
        "PreToolUse hooks run claude, hooks run claude-pills, hooks run claude-handoff, "
    } else {
        ""
    };
    eprintln!(
        "warning: {}: {reason}. Check {legacy}hooks.SessionStart hooks run session --runtime {r} manually",
        path.display()
    )
}
fn standard(
    p: &Paths,
    root: &Path,
    r: &str,
    exe: &str,
    cmd: String,
    install: bool,
    force: bool,
) -> Result<Value> {
    let path = root.join(if r == "claude" {
        "settings.json"
    } else {
        "hooks.json"
    });
    let target = if r == "claude" && path.is_symlink() {
        path.canonicalize()
            .map_err(|e| format!("read {}: {e}", path.display()))?
    } else {
        path.clone()
    };
    let old = edit::read(&target)?;
    let unchanged = || edit::report(r, &path, false, None);
    let mut doc: Value = match serde_json::from_str::<Value>(old.as_deref().unwrap_or("{}")) {
        Ok(v) if v.is_object() && v.get("hooks").is_none_or(Value::is_object) => v,
        _ if install => {
            return Err(format!(
                "{}: invalid JSON settings or hooks is not an object",
                path.display()
            ));
        }
        _ => {
            warning(&path, r, "invalid settings");
            return Ok(unchanged());
        }
    };
    if !install && doc.get("hooks").is_none() {
        return Ok(unchanged());
    }
    let before = doc.clone();
    let event = if r == "cursor" {
        "sessionStart"
    } else {
        "SessionStart"
    };
    let session_valid = doc["hooks"].get(event).is_none_or(Value::is_array);
    let signing_valid = r != "claude" || doc["hooks"].get("PreToolUse").is_none_or(Value::is_array);
    if !session_valid || !signing_valid {
        let key = if !session_valid { event } else { "PreToolUse" };
        let reason = format!("{key} must be an array");
        if install {
            return Err(format!("{}: {reason}", path.display()));
        }
        warning(&path, r, &reason);
    }
    let registry = p.home.join(".roca/artifacts.json");
    let mut update = None;
    if r == "claude" && signing_valid {
        let mut entries = skills::load(&registry)?;
        let matches = |item: &Value| item["kind"] == "hook" && item["path"] == json!(path);
        let current = signing(&mut doc).map(|item| checksum(item));
        let diverged = entries
            .iter()
            .find(|v| matches(v) && v["withdrawn"] != true)
            .is_some_and(|v| {
                current
                    .as_ref()
                    .is_some_and(|hash| &v["system_sha256"] != hash)
            });
        if install && !force && diverged {
            eprintln!(
                "warning: {} contains an edited signing hook; run \x60roca hooks install claude --force\x60 to replace it",
                path.display()
            );
        } else {
            let item = json!({"command":signing_command(exe),"type":"command"});
            grouped(
                &mut doc["hooks"],
                "PreToolUse",
                item.clone(),
                install,
                "' hooks run claude",
            )?;
            let size = entries.len();
            entries.retain(|v| !matches(v));
            if install {
                entries.push(json!({"kind":"hook","runtime":r,"path":path,"installed_version":VERSION,"available_version":VERSION,"system_sha256":checksum(&item),"format":"json-fragment-v1"}));
            }
            if install || size != entries.len() {
                update = Some(entries);
            }
        }
    }
    if session_valid {
        if r == "cursor" {
            let events = array(&mut doc["hooks"], event)?;
            events.retain(|v| {
                !v["command"]
                    .as_str()
                    .is_some_and(|s| s.contains("' hooks run session --runtime cursor"))
            });
            if install {
                events.push(json!({"command":cmd}));
                if doc.get("version").is_none() {
                    doc["version"] = 1.into();
                }
            } else if events.is_empty() {
                doc["hooks"].as_object_mut().unwrap().shift_remove(event);
            }
        } else {
            let mut session = json!({"command":cmd,"type":"command"});
            if r == "codex" {
                session["timeout"] = 15.into();
            }
            if r == "claude" {
                for legacy in ["' hooks run claude-pills", "' hooks run claude-handoff"] {
                    grouped(&mut doc["hooks"], event, Value::Null, false, legacy)?;
                }
            }
            grouped(
                &mut doc["hooks"],
                event,
                session,
                install,
                &format!("' hooks run session --runtime {r}"),
            )?;
        }
    }
    if !install && doc["hooks"] == json!({}) && before["hooks"] != json!({}) {
        doc.as_object_mut().unwrap().shift_remove("hooks");
    }
    let mut backup = None;
    if doc != before {
        let new = if r == "cursor" && doc.get("hooks").is_none() {
            edit::remove_member(old.as_deref().unwrap(), "hooks")?
        } else {
            format!("{doc:#}\n")
        };
        backup = edit::write(&target, old.as_deref(), &new)?;
    }
    if let Some(mut entries) = update {
        skills::save(&registry, &mut entries)?;
    }
    Ok(edit::report(r, &path, doc != before, backup))
}
pub(crate) fn run(c: &Invocation, p: &Paths) -> Result<()> {
    if p.home.as_os_str().is_empty() {
        return Err("I do not know where your HOME is".into());
    }
    if c.args.len() > 1 {
        return Err(format!(
            "accepts at most 1 arg(s), received {}",
            c.args.len()
        ));
    }
    let r = c.args.first().map(String::as_str).unwrap_or("claude");
    if !HOOK_RUNTIMES.split(", ").any(|n| n == r) {
        return Err(format!(
            "unsupported hook runtime {r:?} (want {HOOK_RUNTIMES})"
        ));
    }
    let root = skills::directory(p, r).unwrap();
    let root = root.parent().unwrap();
    let exe = edit::executable(c)?;
    let install = c.name == "hooks install";
    let mut args = vec!["hooks", "run", "session", "--runtime", r];
    if c.has("pills") {
        args.push("--pills")
    }
    if c.has("handoff") {
        args.push("--handoff")
    }
    let cmd = command(&exe, &args);
    let row = match r {
        "antigravity" => antigravity(c, p, root, &cmd, install)?,
        "pi" | "opencode" => script(p, root, r, &exe, &args, install, c.has("force"))?,
        "zcode" => zcode::update(root, &cmd, install)?,
        _ => standard(p, root, r, &exe, cmd, install, c.has("force"))?,
    };
    if c.has("json") {
        print_json(&json!({"runtimes":[row]}))
    } else {
        edit::describe(&row, install)
    }
    if r == "codex" && install && row["changed"] == true {
        eprintln!(
            "note: Codex runs a hook only once you have trusted its exact command; open Codex and accept the new hook, or the session context is skipped in silence"
        )
    }
    Ok(())
}
