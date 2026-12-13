//! Refresh registered skill and prompt files without installing agent hooks.
use super::*;

// Only files with valid ownership markers belong to the product.
// The original skill predates those markers on automatically seeded seats.
fn discover_skills(p: &Paths, entries: &mut Vec<Value>) {
    for &(runtime, _, _) in RUNTIMES {
        let Some(dir) = directory(p, runtime) else {
            continue;
        };
        if dir.is_symlink() {
            continue;
        }
        for &(name, _) in SKILLS.iter().filter(|(_, s)| !s.is_empty()) {
            let path = dir.join(name).join("SKILL.md");
            if path.is_symlink()
                || dir.join(name).is_symlink()
                || entries
                    .iter()
                    .any(|e| e["path"].as_str().is_some_and(|s| Path::new(s) == path))
            {
                continue;
            }
            let Ok(current) = fs::read_to_string(&path) else {
                continue;
            };
            let (system, format) = match split_zones(&current) {
                Ok((system, _)) => (system, "zoned-v1"),
                Err(_)
                    if name == "roca"
                        && !matches!(runtime, "antigravity" | "zcode")
                        && current.starts_with("---\nname: roca\n") =>
                {
                    (current, "legacy")
                }
                _ => continue,
            };
            entries.push(json!({"kind":"skill","path":path,"runtime":runtime,"system_sha256":digest(&system),"format":format,"installed_version":"legacy"}));
        }
    }
}
fn proposals(p: &Paths, entries: &[Value]) -> Vec<String> {
    let mut offer = Vec::new();
    let registered = |kind: &str, runtime: &str, path: &Path| {
        entries.iter().any(|entry| {
            entry["kind"] == kind
                && entry["runtime"] == runtime
                && entry["path"].as_str().is_some_and(|v| Path::new(v) == path)
        })
    };
    for &(runtime, _, _) in RUNTIMES {
        let Some(skills) = directory(p, runtime) else {
            continue;
        };
        let Some(root) = skills.parent().filter(|root| root.is_dir()) else {
            continue;
        };
        let path = skills.join("roca/SKILL.md");
        if !matches!(runtime, "antigravity" | "zcode")
            && !path.exists()
            && !registered("skill", runtime, &path)
        {
            offer.push(format!("roca skill install {runtime}"));
        }
        if runtime == "claude" {
            let settings = root.join("settings.json");
            if !registered("hook", runtime, &settings) && !settings.exists() {
                offer.push("roca hooks install claude".to_owned());
            }
        }
    }
    offer.sort();
    offer
}

pub(crate) fn refresh(c: &Invocation, p: &Paths) -> Result<()> {
    print_json(&report_for(
        p,
        c.has("force"),
        &crate::runtime::executable(c)?,
    )?);
    Ok(())
}

pub(crate) fn refresh_report(p: &Paths, force: bool) -> Result<Value> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    report_for(p, force, &exe.to_string_lossy())
}

fn report_for(p: &Paths, force: bool, exe: &str) -> Result<Value> {
    let config = db::config_toml(p)?;
    let enabled = config
        .get("features")
        .and_then(|s| s.get("artifact_refresh"))
        .and_then(|b| b.as_bool())
        .unwrap_or(false);
    let registry = p.home.join(".roca/artifacts.json");
    let mut kept = Vec::new();
    let mut catalog_body = None;
    let mut outdated = 0;
    let mut refreshed = 0;
    let mut diverged = Vec::new();
    let mut failures = Vec::new();
    let mut backups = Vec::new();
    let force = enabled && force;
    let mut entries = load(&registry)?;
    discover_skills(p, &mut entries);
    let proposals = proposals(p, &entries);
    for mut entry in entries {
        let kind = entry["kind"].as_str().unwrap_or_default().to_owned();
        let runtime = entry["runtime"].as_str().unwrap_or_default().to_owned();
        let path = PathBuf::from(entry["path"].as_str().unwrap_or_default());
        entry["available_version"] = json!(VERSION);
        let path_name = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|v| v.to_str())
            .unwrap_or_default();
        if kind == "hook"
            && runtime == "claude"
            && directory(p, &runtime)
                .is_some_and(|dir| dir.parent().unwrap().join("settings.json") == path)
        {
            match refresh_hook(&path, &mut entry, exe, enabled, force) {
                Ok(out) if out["missing"] == true => {
                    // Keep the withdrawal even if the whole settings file is
                    // gone. A later refresh must not offer to install it again.
                    if entry["withdrawn"] != true {
                        diverged.push(out);
                        entry["withdrawn"] = json!(true);
                    }
                }
                Ok(out) if out["diverged"] == true => {
                    diverged.push(json!({"path":path,"hook":true}));
                    outdated += 1;
                }
                Ok(out) if out["outdated"] == true => outdated += 1,
                Ok(out) => {
                    if let Some(backup) = out["backup"].as_str() {
                        backups.push(backup.to_owned());
                        refreshed += 1;
                    }
                }
                Err(reason) => failures.push(json!({"path":path,"reason":reason})),
            }
            kept.push(entry);
            continue;
        }
        if kind == "prompt" && !path.try_exists().unwrap_or(true) {
            diverged.push(json!({"path":path,"missing":true}));
            continue;
        }
        let body = match kind.as_str() {
            "prompt" if path == p.data.join("prompt.md") => {
                include_str!("../../db/schema/prompt.md")
            }
            "skill" | "skill-catalog"
                if directory(p, &runtime)
                    .is_some_and(|root| root.join(path_name).join("SKILL.md") == path) =>
            {
                match SKILLS.iter().find(|(n, _)| *n == path_name) {
                    Some((_, "")) => catalog_body.get_or_insert_with(|| catalog(p)).as_str(),
                    Some((_, s)) => *s,
                    None => {
                        kept.push(entry);
                        continue;
                    }
                }
            }
            _ => {
                kept.push(entry);
                continue;
            }
        };
        let current = match fs::read_to_string(&path) {
            Ok(value) => value,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if entry["withdrawn"] != true {
                    diverged.push(json!({"path":path,"missing":true}))
                }
                if kind == "skill" {
                    entry["withdrawn"] = json!(true);
                    kept.push(entry)
                }
                continue;
            }
            Err(e) => {
                failures.push(json!({"path":path,"reason":format!("read {}: {e}",path.display())}));
                outdated += 1;
                kept.push(entry);
                continue;
            }
        };
        let previous = entry["system_sha256"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let parsed = split_zones(&current);
        let identical = parsed.as_ref().is_ok_and(|(s, _)| s == body);
        let edited = parsed.as_ref().is_ok_and(|(s, _)| digest(s) != previous);
        let mut stamped = identical;
        if !identical && !force && edited {
            let mut record = json!({"path":path});
            if previous.is_empty() {
                record["unregistered"] = json!(true)
            }
            diverged.push(record);
        } else if !identical && enabled {
            if path.is_symlink() {
                return Err(format!(
                    "refuse to edit non-regular file {}",
                    path.display()
                ));
            }
            match install(&path, &runtime, path_name, body, &previous, force) {
                Ok(out) => {
                    if let Some(s) = out["backup"].as_str() {
                        backups.push(s.to_owned())
                    }
                    if out["changed"] == true {
                        refreshed += 1;
                    }
                    stamped = out["system_sha256"] == digest(body);
                }
                Err(reason) => {
                    let mut failure = json!({"path":path,"reason":reason});
                    if reason.contains("zone markers are broken") {
                        failure["repairable"] = json!(true)
                    }
                    failures.push(failure);
                }
            }
        }
        if stamped {
            entry["installed_version"] = json!(VERSION);
            entry["system_sha256"] = json!(digest(body));
            entry["format"] = json!("zoned-v1");
        } else {
            outdated += 1;
        }
        entry.as_object_mut().unwrap().remove("withdrawn");
        kept.push(entry);
    }
    for list in [&mut failures, &mut diverged] {
        list.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()))
    }
    backups.sort();
    save(&registry, &mut kept)?;
    Ok(
        json!({"enabled":enabled,"outdated":outdated,"refreshed":refreshed,"diverged":diverged,"failed":failures,"backups":backups,"proposals":proposals}),
    )
}

// Match on the decoded PreToolUse fragment. A replacement must produce
// exactly the intended document, including when another event has the same
// command. The surrounding bytes never go through a serializer.
fn refresh_hook(
    path: &Path,
    entry: &mut Value,
    exe: &str,
    enabled: bool,
    force: bool,
) -> Result<Value> {
    use crate::{runtime, session::hooks};
    let missing = || json!({"path":path,"missing":true,"hook":true});
    let Some(raw) = runtime::read(path)? else {
        return Ok(missing());
    };
    let mut doc: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    let Some(item) = hooks::signing(&mut doc) else {
        return Ok(missing());
    };
    entry.as_object_mut().unwrap().remove("withdrawn");
    let desired = json!(hooks::signing_command(exe));
    let mut result = json!({});
    if item["command"] != desired {
        if !force && entry["system_sha256"] != hooks::checksum(item) {
            return Ok(json!({"diverged":true}));
        }
        if !enabled {
            return Ok(json!({"outdated":true}));
        }
        let from = item["command"].to_string();
        let to = desired.to_string();
        item["command"] = desired;
        let updated = raw
            .match_indices(&from)
            .find_map(|(i, _)| {
                let mut changed = raw.clone();
                changed.replace_range(i..i + from.len(), &to);
                serde_json::from_str::<Value>(&changed)
                    .is_ok_and(|d| d == doc)
                    .then_some(changed)
            })
            .ok_or("cannot safely identify the registered signing command")?;
        result["backup"] = json!(runtime::write(path, Some(&raw), &updated)?);
    }
    entry["installed_version"] = json!(VERSION);
    entry["system_sha256"] = hooks::checksum(hooks::signing(&mut doc).unwrap()).into();
    Ok(result)
}
