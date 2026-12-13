//! Edits to user-owned files. Keep comments, spacing and unrelated JSON
//! members byte-for-byte, even when the runtime accepts JSONC.
use crate::{Invocation, db, session::skills};
use roca::platform::fs::OpenOptionsExt;
use serde_json::{Value, json};
use std::{env, fs, io::Read, path::Path};
type Result<T> = std::result::Result<T, String>;
pub fn executable(c: &Invocation) -> Result<String> {
    Ok(c.flag("executable")
        .map(str::to_owned)
        .filter(|v| !v.trim().is_empty())
        .or_else(|| env::var("ROCA_BIN").ok().filter(|v| !v.trim().is_empty()))
        .unwrap_or(
            env::current_exe()
                .map_err(|e| e.to_string())?
                .display()
                .to_string(),
        ))
}
pub fn read(path: &Path) -> Result<Option<String>> {
    let mut text = String::new();
    match fs::OpenOptions::new()
        .read(true)
        .custom_flags(roca::NOFOLLOW | roca::NONBLOCK)
        .open(path)
    {
        Ok(mut file) => {
            if !file.metadata().is_ok_and(|m| m.is_file()) {
                return Err(format!("read {}: not a regular file", path.display()));
            }
            file.read_to_string(&mut text)
                .map_err(|e| format!("read {}: {e}", path.display()))?;
            Ok(Some(text))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("read {}: {e}", path.display())),
    }
}
pub fn write(path: &Path, old: Option<&str>, new: &str) -> Result<Option<String>> {
    if old == Some(new) {
        return Ok(None);
    }
    db::mkdir(path.parent().unwrap())?;
    if read(path)?.as_deref() != old {
        return Err(format!(
            "{} changed while it was being edited",
            path.display()
        ));
    }
    #[cfg(unix)]
    let original = old
        .map(|_| fs::symlink_metadata(path).map(|m| m.permissions()))
        .transpose()
        .map_err(|e| e.to_string())?;
    let bak = old.map(|old| skills::backup(path, old)).transpose()?;
    skills::replace_checked(path, old.map(str::as_bytes), new.as_bytes())?;
    #[cfg(unix)]
    if let Some(permissions) = original {
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(roca::NOFOLLOW | roca::NONBLOCK)
            .open(path)
            .and_then(|file| file.set_permissions(permissions))
            .map_err(|e| format!("restore permissions on {}: {e}", path.display()))?;
    }
    Ok(bak)
}
pub fn report(runtime: &str, path: &Path, changed: bool, backup: Option<String>) -> Value {
    let mut row = json!({"runtime":runtime,"path":path,"changed":changed});
    if let Some(b) = backup {
        row["backup"] = b.into()
    }
    row
}
pub fn describe(row: &Value, install: bool) {
    let action = if row["changed"] != true {
        "unchanged"
    } else if install {
        "updated"
    } else {
        "withdrawn"
    };
    let backup = row["backup"]
        .as_str()
        .map(|v| format!(" (backup: {v})"))
        .unwrap_or_default();
    println!(
        "{}: {action} {}{backup}",
        row["runtime"].as_str().unwrap(),
        row["path"].as_str().unwrap()
    )
}

// Input has already passed the runtime's parser. Ignore comments and quote
// escapes when identifying the boundaries of each top-level member.
fn tokens(text: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let mut tokens = vec![];
    let mut i = 0;
    while i < b.len() {
        let start = i;
        i += 1;
        match b[start] {
            b'/' if b.get(i) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1
                }
                continue;
            }
            b'/' if b.get(i) == Some(&b'*') => {
                i += 1;
                while i + 1 < b.len() && &b[i..i + 2] != b"*/" {
                    i += 1
                }
                i += 2;
                continue;
            }
            b'"' => {
                while i < b.len() {
                    let c = b[i];
                    i += 1;
                    if c == b'\\' {
                        i += 1
                    } else if c == b'"' {
                        break;
                    }
                }
            }
            c if c.is_ascii_whitespace() => continue,
            _ => {}
        }
        tokens.push((start, i))
    }
    tokens
}
pub fn member(text: &str, keys: &[&str], raw: Option<&str>, depth: usize) -> Result<String> {
    splice(text, keys, raw, depth, false)
}
/// Cursor preserves the space and newline after the removed comma.
pub fn remove_member(text: &str, key: &str) -> Result<String> {
    splice(text, &[key], None, 0, true)
}
fn splice(
    text: &str,
    keys: &[&str],
    raw: Option<&str>,
    depth: usize,
    keep_space: bool,
) -> Result<String> {
    let t = tokens(text);
    let b = text.as_bytes();
    if t.len() < 2 || b[t[0].0] != b'{' {
        return Err("configuration must be an object".into());
    }
    let mut i = 1;
    let mut last = None;
    let close = t.len() - 1;
    let key = keys[0];
    while i < close {
        let start = t[i].0;
        let name: String = serde_json::from_str(&text[start..t[i].1]).map_err(|e| e.to_string())?;
        i += 2;
        if i >= close {
            return Err("missing member value".into());
        }
        let value = t[i].0;
        let mut level = 0;
        while i < close {
            match b[t[i].0] {
                b'{' | b'[' => level += 1,
                b'}' | b']' => level -= 1,
                b',' if level == 0 => break,
                _ => {}
            }
            i += 1;
        }
        let end = t[i - 1].1;
        if name == key {
            let mut next = text.to_owned();
            if keys.len() > 1 {
                let sub = member(&text[value..end], &keys[1..], raw, depth + 1)?;
                next.replace_range(value..end, &sub);
            } else if let Some(raw) = raw {
                next.replace_range(value..end, raw)
            } else if let Some(prev) = last {
                next.replace_range(prev..end, "")
            } else if i < close {
                let stop = if keep_space || !text[t[i].1..t[i + 1].0].trim().is_empty() {
                    t[i].1
                } else {
                    t[i + 1].0
                };
                next.replace_range(start..stop, "")
            } else {
                next.replace_range(t[0].1..t[close].0, "")
            }
            return Ok(next);
        }
        last = Some(end);
        i += 1
    }
    let Some(raw) = raw else {
        return Ok(text.into());
    };
    let value = if keys.len() == 1 {
        raw.to_owned()
    } else {
        member("{}", &keys[1..], Some(raw), depth + 1)?
    };
    let spaces = "  ".repeat(depth);
    let field = format!("\n{spaces}  {}: {value}", json!(key));
    let mut next = text.to_owned();
    match last {
        Some(pos) => next.insert_str(pos, &format!(",{field}")),
        None => next.insert_str(t[0].1, &format!("{field}\n{spaces}")),
    }
    Ok(next)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reversible() {
        let original = "{\n // {\n \"mcp\": { \"other\" : [1, \"},\", 2] }\n}\n";
        let keys = &["mcp", "roca"];
        let installed = member(original, keys, Some("{}"), 0).unwrap();
        assert_eq!(member(&installed, keys, None, 0).unwrap(), original)
    }
}

#[cfg(all(test, unix))]
#[allow(non_snake_case)]
mod races {
    use super::*;
    fn changed(existing: bool) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            ".scratch/desktop-edit-{}-{existing}",
            std::process::id()
        ));
        fs::create_dir_all(dir.parent().unwrap()).unwrap();
        fs::create_dir(&dir).unwrap();
        let target = dir.join("managed.json");
        let path = dir.join("desktop.json");
        fs::write(&target, "{}").unwrap();
        if existing {
            fs::write(&path, "{}").unwrap()
        }
        let before = read(&path).unwrap();
        if existing {
            fs::remove_file(&path).unwrap()
        }
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(write(&path, before.as_deref(), "replacement").is_err());
        assert_eq!(fs::read_link(&path).unwrap(), target);
        assert_eq!(fs::read_to_string(target).unwrap(), "{}");
        assert!(!path.with_added_extension("roca.bak").exists());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn TestClaudeDesktopEditPreservesPathCreatedDuringMissingConfigEdit() {
        changed(false)
    }
    #[test]
    fn TestClaudeDesktopEditPreservesSameContentSymlinkReplacement() {
        changed(true)
    }
}
