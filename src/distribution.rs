use crate::{
    COMMIT, Invocation, VERSION, capture,
    db::{self, Paths},
    escape, print_json, toon,
};
use roca::platform::fs::{OpenOptionsExt, PermissionsExt};
use serde_json::{Value, json};
use std::{fs, io::Write, path::PathBuf};
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub fn feature(p: &Paths, key: &str) -> bool {
    db::config_toml(p)
        .ok()
        .and_then(|c| c.get("features")?.get(key)?.as_bool())
        .unwrap_or(false)
}
fn neighbors(p: &Paths) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    let cwd = std::env::current_dir().ok();
    let vector = feature(p, "vector");
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        if !dir.is_absolute() || dir.canonicalize().ok() == cwd {
            continue;
        }
        for item in fs::read_dir(dir).into_iter().flatten().flatten() {
            let Some(name) = item
                .file_name()
                .to_string_lossy()
                .strip_prefix("roca-")
                .map(str::to_string)
            else {
                continue;
            };
            #[cfg(windows)]
            let Some(name) = name.strip_suffix(".exe").map(str::to_owned) else {
                continue;
            };
            if name.is_empty() || name == "vector" && !vector {
                continue;
            }
            if item
                .path()
                .metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            {
                found.push((name, item.path()))
            }
        }
    }
    found.sort_by(|a, b| a.1.cmp(&b.1));
    found.dedup();
    found
}
pub fn companion(p: &Paths, name: &str) -> Option<PathBuf> {
    if name.contains('/') || name.is_empty() {
        return None;
    }
    let managed = std::env::var_os("ROCA_PREFIX")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| (!p.home.as_os_str().is_empty()).then(|| p.home.join(".local/bin")));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let cwd = std::env::current_dir().ok();
    let candidates = std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute() && dir.canonicalize().ok() != cwd);
    let filename = format!("roca-{name}{}", std::env::consts::EXE_SUFFIX);
    managed
        .into_iter()
        .chain(candidates)
        .map(|dir| dir.join(&filename))
        .find(|file| {
            file.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}
pub fn unknown(c: &mut Invocation, _p: &Paths) -> Result<(), String> {
    let name = &c.args[0];
    let mut phrase = format!("unknown command {name:?} for \"roca\"");
    let mut suggestions = vec![];
    for line in crate::usage::page("")
        .unwrap()
        .split("Available Commands:\n")
        .nth(1)
        .unwrap()
        .split("\n\n")
        .next()
        .unwrap()
        .lines()
    {
        let cmd = line.split_whitespace().next().unwrap();
        let mut d = (0..=cmd.len()).collect::<Vec<_>>();
        for (i, x) in name.bytes().enumerate() {
            let mut prev = d[0];
            d[0] = i + 1;
            for (j, y) in cmd.bytes().enumerate() {
                let old = d[j + 1];
                d[j + 1] = (old + 1).min(d[j] + 1).min(prev + usize::from(x != y));
                prev = old;
            }
        }
        if cmd.starts_with(name) || d[cmd.len()] <= 2 {
            suggestions.push(cmd)
        }
    }
    if !suggestions.is_empty() {
        phrase.push_str(&format!(
            "\n\nDid you mean this?\n\t{}",
            suggestions.join("\n\t")
        ))
    }
    phrase.push_str("; run `roca --help` to list commands");
    if std::env::args().nth(1).is_some_and(|s| !s.starts_with('-')) {
        phrase.push_str(&format!(
            "; a `roca-{name}` executable on your PATH would handle this"
        ))
    }
    Err(phrase)
}
fn remote(c: &Invocation, p: &Paths) -> Result<(), String> {
    let path = p.home.join(".roca/remotes.json");
    let add = c.name == "remote add";
    let name = c.args.first().map(String::as_str).unwrap_or_default();
    let mut action = "added";
    let mut target = "";
    let mut _lock = None;
    if add {
        if c.args.len() != 1 {
            return Err(format!("accepts 1 arg(s), received {}", c.args.len()));
        }
        target = c.flag("ssh").ok_or("required flag(s) \"ssh\" not set")?;
        if !regex::Regex::new("^[A-Za-z_][A-Za-z0-9_]*$")
            .unwrap()
            .is_match(name)
            || name.eq_ignore_ascii_case("local")
        {
            return Err(format!(
                "remote name {name:?} must be a SQLite-safe identifier and cannot be local"
            ));
        }
        if target.is_empty()
            || target.starts_with('-')
            || target.contains([' ', '\t', '\r', '\n', '\0'])
        {
            return Err("--ssh must be one ssh_config target without whitespace".into());
        }
        fs::create_dir_all(path.parent().unwrap()).map_err(err)?;
        let file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path.with_extension("json.lock"))
            .map_err(err)?;
        file.lock().map_err(err)?;
        _lock = Some(file);
    }
    let mut doc: Value = if path.exists() {
        serde_json::from_slice(&fs::read(&path).map_err(err)?).map_err(err)?
    } else {
        json!({"schema":1,"remotes":[]})
    };
    if doc["schema"] != 1 {
        return Err(format!(
            "remote registry {} has schema {}, want 1",
            path.display(),
            doc["schema"]
        ));
    }
    let remotes = doc["remotes"].as_array_mut().ok_or("invalid remotes")?;
    if add {
        let entry = json!({"name":name,"ssh":target});
        if let Some(old) = remotes.iter_mut().find(|v| {
            v["name"]
                .as_str()
                .unwrap_or_default()
                .eq_ignore_ascii_case(name)
        }) {
            if old["name"] != name {
                return Err(format!(
                    "remote name {name:?} collides case-insensitively with {}",
                    old["name"]
                ));
            }
            *old = entry;
            action = "updated"
        } else {
            remotes.push(entry)
        }
        remotes.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(err)?;
        writeln!(
            file,
            "{}",
            escape(serde_json::to_string_pretty(&doc).unwrap())
        )
        .map_err(err)?;
        fs::rename(tmp, &path).map_err(err)?;
    }
    let result = json!({"remotes":doc["remotes"],"version":VERSION,"source_sha":COMMIT});
    capture(&result);
    if c.has("json") {
        print_json(&result)
    } else if add {
        println!("remote {name} {action}");
        print!(
            "{}",
            toon::help(&[
                "Run `roca remote list` to inspect registered SSH targets",
                &format!("Run `roca remote exec {name} \"<SELECT>\"` to query it")
            ])
        )
    } else {
        let arr = doc["remotes"].as_array().unwrap();
        println!("remotes[{}]{{name,ssh}}:", arr.len());
        for x in arr {
            println!(
                "  {},{}",
                toon::string(x["name"].as_str().unwrap_or_default()),
                toon::string(x["ssh"].as_str().unwrap_or_default())
            )
        }
        print!(
            "{}",
            toon::help(&[
                "Run `roca remote add <name> --ssh <user@host>` to add or update a target",
                "Run `roca remote exec <name> \"<SELECT>\"` to query one target"
            ])
        )
    }
    Ok(())
}
pub fn run(c: &Invocation, p: &Paths, _ro: bool) -> Result<(), String> {
    match c.name.as_str() {
        "plugin install" | "plugin update" => crate::packages::run(c, p, _ro),
        "plugin uninstall" if feature(p, "plugins") => uninstall_plugin(c, p, _ro),
        "plugins" => {
            let all = neighbors(p);
            if c.has("json") {
                print_json(
                    &json!({"plugins":all.into_iter().map(|(n,path)|json!({"name":n,"path":path})).collect::<Vec<_>>()}),
                )
            } else {
                for (n, path) in all {
                    println!("{n}\t{}", path.display())
                }
            }
            Ok(())
        }
        "plugin uninstall" => Err(format!(
            "the experimental plugin system is disabled; set features.plugins = true in {}",
            p.config.display()
        )),
        "remote list" | "remote add" => remote(c, p),
        _ => Err(format!("{}: not implemented", c.name)),
    }
}
pub(crate) fn uninstall_plugin(c: &Invocation, p: &Paths, ro: bool) -> Result<(), String> {
    if c.args.len() != 1 {
        return Err(format!("accepts 1 arg(s), received {}", c.args.len()));
    }
    let name = &c.args[0];
    if !regex::Regex::new("^[a-z0-9][a-z0-9-]*$")
        .unwrap()
        .is_match(name)
    {
        return Err(format!("invalid plugin name {name:?}"));
    }
    let path = p.plugins.join(name);
    let f = path.join(".roca-plugin.json");
    if path.is_symlink() || f.is_symlink() || !f.is_file() {
        return Err("read .roca-plugin.json: source is not a regular file".into());
    }
    let m: Value = serde_json::from_slice(&fs::read(&f).map_err(err)?).map_err(err)?;
    if m["name"] != *name {
        return Err(format!("plugin manifest names {}, not {name:?}", m["name"]));
    }
    if !crate::packages::confirm(c, "uninstall", &m, "")? {
        return Ok(());
    }
    if ro {
        return Err("plugin uninstall refuses to write in read-only mode".into());
    }
    let executable = crate::packages::owned_executable(p, &m)?;
    let mut out = json!({"action":"uninstalled","checksum":m["checksum"],"directory":path,"name":name,"risk":m["risk"],"version":m["version"]});
    if m["executable"].as_str().is_some_and(|s| !s.is_empty()) {
        out["executable"] = m["executable"].clone();
        out.as_object_mut().unwrap().sort_keys();
    }
    if m["custody"] == true {
        let parent = p.plugins.parent().unwrap().join("plugin-custody");
        db::mkdir(&parent)?;
        let dest = parent.join(format!(
            "{name}-{}",
            chrono::Utc::now().format("%Y%m%dT%H%M%SZ")
        ));
        if dest.symlink_metadata().is_ok() {
            return Err(format!(
                "custody archive already exists at {}",
                dest.display()
            ));
        }
        fs::rename(&path, &dest).map_err(err)?;
        out["archived_to"] = json!(dest);
        out.as_object_mut().unwrap().sort_keys();
        if !c.has("json") {
            println!(
                "plugin {name} uninstalled; custodial data archived at {}",
                dest.display()
            )
        }
    } else {
        fs::remove_dir_all(&path).map_err(err)?;
        if !c.has("json") {
            println!("plugin {name} uninstalled at {}", path.display())
        }
    }
    if let Some(file) = executable {
        fs::remove_file(file).map_err(|e| format!("remove plugin executable: {e}"))?;
    }
    crate::packages::refresh(p);
    if c.has("json") {
        print_json(&out)
    }
    Ok(())
}
pub fn dispatch(c: &mut Invocation, path: &std::path::Path) -> Result<(), String> {
    use std::io::{self, Read};
    use std::process::{Command, Stdio};
    if c.name == "vector"
        && let Some(answer) = crate::mcp::try_vector(&c.args, path)
    {
        return answer;
    }
    let mut cmd = Command::new(path);
    if std::env::var("ROCA_VECTOR_ROCA_BINARY")
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        cmd.env(
            "ROCA_VECTOR_ROCA_BINARY",
            std::env::current_exe().map_err(err)?,
        );
    }
    cmd.args(&c.args);
    let sensitive=regex::Regex::new("(?i)(api[_-]?key|access[_-]?key|private[_-]?key|signing[_-]?key|session[_-]?key|token|password|passwd|secret|credential|authorization|cookie)").unwrap();
    for i in 0..c.args.len() {
        let arg = &c.args[i];
        if !arg.starts_with('-') {
            continue;
        }
        let k = arg.split('=').next().unwrap();
        if !sensitive.is_match(k) {
            continue;
        }
        if k.len() < arg.len() {
            c.args[i] = format!("{k}=[REDACTED]")
        } else if let Some(s) = c.args.get_mut(i + 1) {
            *s = "[REDACTED]".into()
        }
    }
    let mut proc = cmd
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("execute plugin {}: {e}", path.display()))?;
    let mut stderr = proc.stderr.take().unwrap();
    let mut buf = [0; 8192];
    let mut wrote = false;
    loop {
        let n = stderr.read(&mut buf).map_err(err)?;
        if n == 0 {
            break;
        }
        wrote = true;
        let _ = io::stderr().write_all(&buf[..n]);
    }
    let status = proc.wait().map_err(err)?;
    if status.success() {
        return Ok(());
    }
    let code = status.code().unwrap_or(-1);
    c.exit_code = Some(code);
    c.explained = wrote && !(c.name == "vector" && c.args.iter().any(|x| x == "ingest"));
    Err(format!(
        "plugin {} exited with code {code}{}",
        c.name,
        if wrote {
            ""
        } else {
            " without writing a reason"
        }
    ))
}

pub fn pending(p: &Paths) -> Result<Value, String> {
    db::config_toml(p)?;
    let count = crate::doctor::capabilities::proposals(p, None).len();
    Ok(json!({"pending":count}))
}
