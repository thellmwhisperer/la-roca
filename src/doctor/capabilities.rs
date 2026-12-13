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

fn set(text: &str, table: &str, key: &str, value: &Value) -> Result<String> {
    if [table, key].iter().any(|x| {
        x.is_empty()
            || !x
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    }) {
        return Err("invalid configuration key".into());
    }
    let header = format!("[{table}]");
    let field = format!("{key} = {value}\n");
    let (mut in_scope, mut start, mut pos) = (false, None, 0);
    for line in text.split_inclusive('\n') {
        let clean = line.split('#').next().unwrap_or_default().trim();
        if clean.starts_with('[') {
            in_scope = clean == header;
            if in_scope {
                start = Some(pos + line.len())
            }
        } else if in_scope
            && clean
                .split_once('=')
                .is_some_and(|(name, _)| name.trim() == key)
        {
            return Ok(format!(
                "{}{field}{}",
                &text[..pos],
                &text[pos + line.len()..]
            ));
        }
        pos += line.len();
    }
    if let Some(i) = start {
        return Ok(format!("{}{field}{}", &text[..i], &text[i..]));
    }
    let gap = if text.is_empty() {
        ""
    } else if text.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    Ok(format!("{text}{gap}{header}\n{field}"))
}

fn save(p: &Paths, previous: &str, next: &str) -> Result<()> {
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
        // Never write secrets to a recovery copy. Refuse configurations that
        // need a provider-specific redaction rule this build does not know.
        if regex::Regex::new(r"(?i)api[_-]?key|token|password|credential|secret")
            .unwrap()
            .is_match(previous)
        {
            return Err("cannot safely redact this configuration backup".into());
        }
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
            f.write_all(previous.as_bytes()).map_err(err)?;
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
    eprintln!("configuration updated: {}{backup}", path.display());
    Ok(())
}

pub(super) fn offer(p: &Paths, entries: &[Value]) -> Result<()> {
    let stdin = io::stdin();
    if !stdin.is_terminal() {
        return Ok(());
    }
    for item in entries {
        let proposal = &item["Proposal"];
        let text = |key: &str| proposal[key].as_str().unwrap_or_default();
        eprintln!("capability: {}", text("Alert"));
        eprint!("{} [y/N]: ", text("Prompt"));
        let mut line = String::new();
        stdin.read_line(&mut line).map_err(err)?;
        if !matches!(line.trim().to_lowercase().as_str(), "yes" | "y") {
            continue;
        }
        let mut input = String::new();
        if !text("InputPrompt").is_empty() {
            eprint!("{}", text("InputPrompt"));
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
            if change["Kind"] != "set" {
                return Err("unsupported capability change".into());
            }
            let value = if change["Value"] == "{operator-input}" {
                json!(input.trim())
            } else {
                change["Value"].clone()
            };
            next = set(
                &next,
                change["Table"].as_str().unwrap_or_default(),
                change["Key"].as_str().unwrap_or_default(),
                &value,
            )?;
        }
        save(p, &original, &next)?;
    }
    Ok(())
}
