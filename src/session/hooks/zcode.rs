use super::*;
use roca::platform::fs::OpenOptionsExt;
#[cfg(unix)]
use roca::platform::fs::PermissionsExt;
use std::path::PathBuf;

const FILE: &str = "files.zcode-hook-wrapper";
const ENABLED: &str = "hooks.enabled";
const SESSION: &str = "hooks.events.SessionStart.roca";
const MARK: &str = "# Managed by roca hooks install zcode.";
pub(crate) fn hash(s: &str) -> String {
    format!("sha256:{}", skills::digest(s))
}
pub(crate) struct Ownership {
    _lock: fs::File,
    file: PathBuf,
    previous: Option<String>,
    pub doc: Value,
}
impl Ownership {
    pub fn open(config: &Path) -> Result<Self> {
        let file = config.with_added_extension("roca-owned");
        db::mkdir(file.parent().unwrap())?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(roca::NOFOLLOW)
            .open(file.with_added_extension("lock"))
            .map_err(|e| e.to_string())?;
        lock.lock().map_err(|e| e.to_string())?;
        let previous = if file.is_symlink() && !file.exists() {
            None
        } else {
            edit::read(&file)?
        };
        let doc: Value = match &previous {
            None => json!({"roca":"owned-containers-v1"}),
            Some(text) => {
                serde_json::from_str(text).map_err(|e| format!("read {}: {e}", file.display()))?
            }
        };
        if doc["roca"] != "owned-containers-v1"
            || doc.get("claims").is_some_and(|v| !v.is_object())
            || ["hooks", "mcp"]
                .iter()
                .any(|&k| doc.get(k).is_some_and(|v| !v.is_array()))
        {
            return Err(format!("unrecognized ownership file {}", file.display()));
        }
        Ok(Self {
            _lock: lock,
            file,
            previous,
            doc,
        })
    }
    pub fn save(mut self) -> Result<()> {
        if self.file.is_symlink() || edit::read(&self.file)? != self.previous {
            return Err(format!("ownership file changed: {}", self.file.display()));
        }
        if let Some(claims) = self.doc.get_mut("claims").and_then(Value::as_object_mut) {
            claims.sort_keys();
            if claims.is_empty() {
                self.doc.as_object_mut().unwrap().shift_remove("claims");
            }
        }
        if self.doc.as_object().unwrap().len() == 1 {
            if self.previous.is_some() {
                fs::remove_file(&self.file).map_err(|e| e.to_string())?
            }
            return Ok(());
        }
        skills::replace_checked(
            &self.file,
            self.previous.as_deref().map(str::as_bytes),
            format!("{:#}\n", self.doc).as_bytes(),
        )
    }
    pub fn claim(&mut self, kind: &str, name: &str) -> Result<()> {
        let v = array(&mut self.doc, kind)?;
        if !v.iter().any(|x| x == name) {
            v.push(name.into())
        }
        Ok(())
    }
    fn owns(&self, k: &str) -> bool {
        self.doc["hooks"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == k))
    }
}
fn validate(v: &Value) -> Result<()> {
    for (parent, key) in [(v, "hooks"), (&v["hooks"], "events")] {
        if parent.get(key).is_some_and(|v| !v.is_object()) {
            return Err(format!("{key} must be an object"));
        }
    }
    if !v.is_object() || v["hooks"].get("enabled").is_some_and(|v| !v.is_boolean()) {
        return Err("invalid hooks configuration".into());
    }
    if let Some(events) = v["hooks"]["events"].get("SessionStart") {
        for group in events.as_array().ok_or("SessionStart must be an array")? {
            for h in group["hooks"].as_array().ok_or("hooks must be an array")? {
                if !h["type"].is_string()
                    || h["type"] == "command" && !h["command"].is_string()
                    || h.get("timeoutMs").is_some_and(|v| !v.is_u64())
                {
                    return Err("invalid SessionStart hook".into());
                }
            }
        }
    }
    Ok(())
}
fn wrapper(cmd: &str) -> String {
    format!(
        "#!/bin/bash\n{MARK}\nset -euo pipefail\nif OUTPUT=$({cmd} 2>/dev/null) && [ -n \"$OUTPUT\" ]; then\n  printf '%s\\n' \"$OUTPUT\"\nelse\n  printf '{{}}\\n'\nfi\n"
    )
}
pub fn update(root: &Path, cmd: &str, install: bool) -> Result<Value> {
    let path = root.join("cli/config.json");
    let file = root.join("hooks/roca-handoff.sh");
    let mut owner = Ownership::open(&path)?;
    let old = edit::read(&path)?;
    let mut v: Value =
        serde_json::from_str(old.as_deref().unwrap_or("{}")).map_err(|e| e.to_string())?;
    validate(&v)?;
    let before = v.clone();
    let script = wrapper(cmd);
    let prior = edit::read(&file)?;
    let operator_file = prior.as_ref().is_some_and(|s| {
        let digest = &owner.doc["claims"][FILE];
        if digest.is_null() {
            !s.starts_with(&format!("#!/bin/bash\n{MARK}\n"))
        } else {
            digest != &hash(s)
        }
    });
    if install && operator_file {
        return Err(format!(
            "refuse to change operator wrapper {}",
            file.display()
        ));
    }
    let hook = json!({"command":file,"timeoutMs":15000,"type":"command"});
    let existing = v["hooks"]["events"]["SessionStart"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| g["hooks"].as_array())
        .flatten();
    let mut legacy = false;
    for entry in existing {
        if entry["command"] != hook["command"] {
            continue;
        }
        if entry != &hook {
            // The operator adopted this entry. Its script and enabled flag belong together.
            return Ok(edit::report("zcode", &path, false, None));
        }
        legacy = owner.owns("hooks") && owner.doc["claims"][SESSION].is_null();
    }
    if legacy && v["hooks"]["enabled"] == true && owner.doc["claims"][ENABLED].is_null() {
        owner.doc["claims"][ENABLED] = hash("true").into();
    }
    if install {
        for (name, container, k) in [
            ("hooks", &v, "hooks"),
            ("hooks.events", &v["hooks"], "events"),
            (
                "hooks.events.SessionStart",
                &v["hooks"]["events"],
                "SessionStart",
            ),
        ] {
            if container.get(k).is_none() {
                owner.claim("hooks", name)?
            }
        }
        if v["hooks"].get("enabled").is_none() {
            v["hooks"]["enabled"] = true.into();
            owner.doc["claims"][ENABLED] = hash("true").into()
        }
    }
    if install || v["hooks"]["events"].get("SessionStart").is_some() {
        let groups = array(&mut v["hooks"]["events"], "SessionStart")?;
        let mut present = false;
        groups.retain_mut(|group| {
            let commands = group["hooks"].as_array_mut().unwrap();
            let count = commands.len();
            commands.retain(|item| {
                if item != &hook {
                    return true;
                }
                present = true;
                install
            });
            count == 0 || !commands.is_empty() || group.as_object().unwrap().len() != 1
        });
        if install && !present {
            groups.push(json!({"hooks":[hook]}))
        }
        if !install && present {
            if groups.is_empty() && owner.owns("hooks.events.SessionStart") {
                v["hooks"]["events"]
                    .as_object_mut()
                    .unwrap()
                    .shift_remove("SessionStart");
            }
        }
    }
    if install {
        owner.doc["claims"][SESSION] = hash(&hook.to_string()).into();
        owner.doc["claims"][FILE] = hash(&script).into();
    } else {
        if v["hooks"]["enabled"] == true && owner.doc["claims"][ENABLED] == hash("true") {
            v["hooks"].as_object_mut().unwrap().shift_remove("enabled");
        }
        if v["hooks"]["events"] == json!({}) && owner.owns("hooks.events") {
            v["hooks"].as_object_mut().unwrap().shift_remove("events");
        }
        if v["hooks"] == json!({}) && owner.owns("hooks") {
            v.as_object_mut().unwrap().shift_remove("hooks");
        }
        owner.doc.as_object_mut().unwrap().shift_remove("hooks");
        if let Some(claims) = owner.doc.get_mut("claims").and_then(Value::as_object_mut) {
            for k in [FILE, ENABLED, SESSION] {
                claims.shift_remove(k);
            }
        }
    }
    let changed = v != before;
    let mut backup = None;
    let wrapper_changed = if install {
        prior.as_deref() != Some(&script)
    } else {
        let referenced = v["hooks"]["events"]
            .as_object()
            .into_iter()
            .flat_map(|o| o.values())
            .filter_map(Value::as_array)
            .flatten()
            .filter_map(|g| g["hooks"].as_array())
            .flatten()
            .any(|h| h["command"] == json!(file));
        prior.is_some() && !operator_file && !referenced
    };
    if changed {
        backup = edit::write(&path, old.as_deref(), &format!("{v:#}\n"))?;
    }
    if wrapper_changed {
        if install {
            let b = edit::write(&file, prior.as_deref(), &script)?;
            #[cfg(unix)]
            fs::set_permissions(&file, fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
            backup = backup.or(b);
        } else if edit::read(&file)? == prior {
            fs::remove_file(&file).map_err(|e| e.to_string())?
        }
    }
    owner.save()?;
    Ok(edit::report(
        "zcode",
        &path,
        changed || wrapper_changed,
        backup,
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[allow(non_snake_case)]
    fn TestZcodeHookWriteRefusesWrapperChangedAfterOwnershipCheck() {
        let root = std::env::current_dir()
            .unwrap()
            .join(".scratch")
            .join(format!("hook-race-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let file = root.join("roca-handoff.sh");
        let content = wrapper("'roca' hooks run session --runtime zcode");
        fs::write(&file, &content).unwrap();
        let validated = edit::read(&file).unwrap();
        let edited = format!("{content}# operator edit\n");
        fs::write(&file, &edited).unwrap();
        assert!(
            edit::write(
                &file,
                validated.as_deref(),
                &format!("{content}# refreshed\n")
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), edited);
        assert!(!file.with_added_extension("roca.bak").exists());
        fs::remove_file(file).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
