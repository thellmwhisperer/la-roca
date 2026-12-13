//! Refresh registered skill and prompt files without installing agent hooks.
use super::*;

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
    print_json(&refresh_report(p, c.has("force"))?);
    Ok(())
}

pub(crate) fn refresh_report(p: &Paths, force: bool) -> Result<Value> {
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
    let entries = load(&registry)?;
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
            match crate::runtime::read(&path) {
                Ok(text)
                    if text
                        .as_ref()
                        .is_some_and(|t| t.contains(" hooks run claude")) =>
                {
                    kept.push(entry)
                }
                Ok(_) => diverged.push(json!({"path":path,"missing":true,"hook":true})),
                Err(e) => {
                    failures.push(json!({"path":path,"reason":e}));
                    kept.push(entry);
                }
            }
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
