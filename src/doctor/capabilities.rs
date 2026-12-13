use super::*;
use roca::platform::fs::OpenOptionsExt;
use std::{
    io::{self, IsTerminal, Write},
    process::Command,
};
type Result<T> = std::result::Result<T, String>;

pub(crate) fn proposals(p: &Paths, path: Option<&str>) -> Vec<Value> {
    let plugin = p.plugins.join("roca-playground/roca-playground");
    if !plugin.is_file() {
        return Vec::new();
    }
    let mut command = Command::new(plugin);
    command.arg("capabilities");
    if let Some(path) = path.filter(|s| !s.is_empty()) {
        command.args(["--db-path", path]);
    }
    command
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_slice(&o.stdout).ok())
        .unwrap_or_default()
}

fn available(entry: &Value, lookup: impl FnOnce(&str) -> bool) -> bool {
    entry["Detection"]["Binary"]
        .as_str()
        .is_none_or(|s| s.is_empty() || lookup(s))
}

fn on_path(name: &str) -> bool {
    use roca::platform::fs::PermissionsExt;
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .any(|dir| {
            let exe = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            exe.metadata().is_ok_and(|m| {
                m.is_file() && (cfg!(windows) || m.permissions().mode() & 0o111 != 0)
            })
        })
}

fn save(p: &Paths, previous: &str, next: &str, out: &mut impl Write) -> Result<()> {
    if previous == next {
        return Ok(());
    }
    toml::from_str::<toml::Table>(next).map_err(err)?;
    let path = &p.config;
    let mut backup = String::new();
    let mut create = fs::OpenOptions::new();
    create.write(true).mode(0o600).create_new(true);
    if path.is_symlink() {
        return Err(format!(
            "refuse to edit non-regular configuration {}",
            path.display()
        ));
    }
    if path.exists() {
        if !path.is_file() {
            return Err("configuration is not a regular file".into());
        }
        let safe = db::config::redact_provider_secrets(previous)?;
        for index in 0.. {
            let suffix = if index == 0 {
                String::new()
            } else {
                format!(".{index}")
            };
            let name = format!("{}.roca.bak{suffix}", path.display());
            let mut f = match create.open(&name) {
                Ok(f) => f,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(err(e)),
            };
            f.write_all(safe.as_bytes()).map_err(err)?;
            backup = format!(" (backup: {name})");
            break;
        }
        let tmp = path.with_extension(format!("{}.new", crate::audit::id()));
        let mut f = create.open(&tmp).map_err(err)?;
        let changed = (|| {
            f.write_all(next.as_bytes()).map_err(err)?;
            if fs::read_to_string(path).map_err(err)? != previous || path.is_symlink() {
                return Err("configuration changed while editing".into());
            }
            fs::rename(&tmp, path).map_err(err)
        })();
        if changed.is_err() {
            let _ = fs::remove_file(tmp);
        }
        changed?;
    } else {
        create
            .open(path)
            .map_err(err)?
            .write_all(next.as_bytes())
            .map_err(err)?;
    }
    writeln!(out, "configuration updated: {}{backup}", path.display()).map_err(err)?;
    Ok(())
}

pub(super) fn offer(p: &Paths, entries: &[Value]) -> Result<()> {
    let stdin = io::stdin();
    if !stdin.is_terminal() {
        return Ok(());
    }
    reconcile(p, entries, None, Some(stdin.lock()), &mut io::stderr())
}

pub(crate) fn after(c: &Invocation, p: &Paths) -> Result<()> {
    if matches!(c.name.as_str(), "init" | "doctor" | "update" | "uninstall")
        || c.name.starts_with('_')
        || !p.data.is_dir()
    {
        return Ok(());
    }
    let entries = proposals(p, c.flag("db-path"));
    if entries.is_empty() {
        return Ok(());
    }
    let stdin = io::stdin();
    reconcile(
        p,
        &entries,
        Some(VERSION),
        (stdin.is_terminal() && !c.has("json")).then(|| stdin.lock()),
        &mut io::stderr(),
    )
}

fn reconcile(
    p: &Paths,
    entries: &[Value],
    version: Option<&str>,
    mut input_stream: Option<impl io::BufRead>,
    out: &mut impl Write,
) -> Result<()> {
    let path = p.data.join("reconciliation.json");
    let mut stamps: BTreeMap<String, String> = match fs::read(&path) {
        Ok(data) => serde_json::from_slice(&data).map_err(err)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
        Err(e) => return Err(err(e)),
    };
    let mut changed = false;
    for item in entries {
        if !available(item, on_path) {
            continue;
        }
        if let Some(v) = version {
            let id = item["ID"].as_str().unwrap_or_default();
            if stamps.get(id).is_some_and(|prev| prev == v) {
                continue;
            }
            stamps.insert(id.to_owned(), v.to_owned());
            changed = true;
        }
        let proposal = &item["Proposal"];
        let text = |key: &str| proposal[key].as_str().unwrap_or_default();
        writeln!(out, "capability: {}", text("Alert")).map_err(err)?;
        let Some(stdin) = &mut input_stream else {
            continue;
        };
        write!(out, "{} [y/N]: ", text("Prompt")).map_err(err)?;
        let mut line = String::new();
        stdin.read_line(&mut line).map_err(err)?;
        if !matches!(line.trim().to_lowercase().as_str(), "yes" | "y") {
            continue;
        }
        let mut input = String::new();
        if !text("InputPrompt").is_empty() {
            write!(out, "{}", text("InputPrompt")).map_err(err)?;
            stdin.read_line(&mut input).map_err(err)?;
            if input.trim().is_empty() {
                return Err(format!(
                    "the value for {} is empty",
                    item["ID"].as_str().unwrap_or_default()
                ));
            }
        }
        let original = match fs::read_to_string(&p.config) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(err(e)),
        };
        let mut next = original.clone();
        for change in proposal["Changes"].as_array().into_iter().flatten() {
            if !matches!(change["Kind"].as_str(), Some("set" | "prepend-unique")) {
                return Err("unsupported capability change".into());
            }
            let value = if change["Value"] == "{operator-input}" {
                json!(input.trim())
            } else {
                change["Value"].clone()
            };
            let table = change["Table"].as_str().unwrap_or_default();
            let key = change["Key"].as_str().unwrap_or_default();
            if [table, key].iter().any(|x| {
                x.is_empty()
                    || !x
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            }) {
                return Err("invalid configuration key".into());
            }
            let mut val: toml::Value = serde_json::from_value(value).map_err(err)?;
            if change["Kind"] == "prepend-unique" {
                let doc = toml::from_str::<toml::Table>(&next).map_err(err)?;
                let mut order = doc
                    .get(table)
                    .and_then(|t| t.get(key))
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_else(|| {
                        serde_json::from_value(change["Default"].clone()).unwrap_or_default()
                    });
                order.retain(|v| v != &val);
                order.insert(0, val);
                val = toml::Value::Array(order);
            }
            next = db::config::set(&next, table, key, val)?;
        }
        save(p, &original, &next, out)?;
    }
    if changed {
        db::save(&path, serde_json::to_vec(&stamps).map_err(err)?)?;
    }
    Ok(())
}
#[cfg(all(test, unix))]
#[path = "../../tests/port/capabilities.rs"]
mod contract;
