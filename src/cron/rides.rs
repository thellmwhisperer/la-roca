// A ride is an executable action. Read the installer receipt and verify its
// immutable files, even on a dry run. Databases can change after installation.
use super::*;
use crate::packages;
use std::collections::BTreeMap;

fn identifier(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .enumerate()
            .all(|(i, c)| c == '_' || c.is_alphabetic() || (i > 0 && c.is_numeric()))
}

fn parse(raw: &str, path: &Path, plugin: &str, config: bool) -> Result<Vec<Value>> {
    let source = path.display();
    let cfg = raw
        .parse::<toml::Table>()
        .map_err(|e| format!("parse {source}: {e}"))?;
    let mut out = vec![];
    if !config && let Some(k) = cfg.keys().find(|k| *k != "ride") {
        return Err(format!("parse {source}: unknown field {k}"));
    }
    for (name, r) in cfg
        .get("ride")
        .and_then(|r| r.as_table())
        .into_iter()
        .flatten()
    {
        if let Some(k) = r.as_table().and_then(|t| {
            t.keys()
                .find(|k| !matches!(k.as_str(), "command" | "train" | "gate"))
        }) {
            return Err(format!("parse {source}: unknown field ride.{name}.{k}"));
        }
        let key = |k: &str| r.get(k).and_then(|v| v.as_str()).unwrap_or("").trim();
        let train = if key("train").is_empty() {
            "nightly"
        } else {
            key("train")
        };
        let gate = key("gate");
        if !identifier(name)
            || !identifier(train)
            || key("command").is_empty()
            || (!gate.is_empty() && !gate.strip_prefix("after_").is_some_and(identifier))
        {
            return Err(format!(
                "{source} ride {name:?} needs safe ride, train, and gate names plus a command"
            ));
        }
        let mut ride = json!({"ride":name,"plugin":plugin,"train":train,"command":key("command")});
        if !gate.is_empty() {
            ride["gate"] = json!(gate)
        }
        out.push(ride);
    }
    if out.is_empty() && !config {
        return Err(format!("{source} declares no rides"));
    }
    Ok(out)
}
fn check_dependencies(path: &Path, rides: &[Value]) -> Result<()> {
    for ride in rides {
        let gate = s(ride, "gate");
        if let Some(dep) = gate.strip_prefix("after_")
            && dep != "ingest"
            && !rides.iter().any(|v| v["ride"] == dep)
        {
            return Err(format!(
                "{} ride {:?} gate {gate:?} does not resolve to a ride in the same plugin",
                path.display(),
                s(ride, "ride")
            ));
        }
    }
    Ok(())
}
fn read(dir: &Path, plugin: &str, raw: &str) -> Result<Vec<Value>> {
    let source = dir.join("rides.toml");
    let rides = parse(raw, &source, plugin, false)?;
    check_dependencies(&source, &rides)?;
    Ok(rides)
}
pub(crate) fn inspect_rides(dir: &Path, plugin: &str) -> Result<Vec<Value>> {
    let source = dir.join("rides.toml");
    if !source.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err("checksum source file rides.toml is not a regular file".into());
    }
    read(dir, plugin, &fs::read_to_string(source).map_err(err)?)
}
pub(crate) fn installed(dir: &Path, name: &str) -> Result<Option<String>> {
    match name {
        "core" => {
            return Err("plugin name \"core\" is reserved for the built-in ride namespace".into());
        }
        "operator" => {
            return Err("plugin name \"operator\" is reserved for operator-declared rides".into());
        }
        _ => (),
    }
    for file in [".roca-plugin.json", "checksums.txt"] {
        if !dir.join(file).symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(format!("installed {file} is not a regular file"));
        }
    }
    let m = packages::read_meta(dir, ".roca-plugin.json")?;
    if m["name"] != name {
        return Err(format!(
            ".roca-plugin.json names plugin {}, not directory {name}",
            s(&m, "name")
        ));
    }
    let (_, files, checksum) = packages::read_sums(dir)?;
    if m["files"] != json!(files) {
        return Err(".roca-plugin.json payload checksums differ from checksums.txt".into());
    }
    if m["checksum"] != checksum {
        return Err(format!(
            ".roca-plugin.json package checksum is {}, want {checksum}",
            s(&m, "checksum")
        ));
    }
    for required in ["plugin.json", s(&m, "database"), s(&m, "executable_file")] {
        if !required.is_empty() && !files.contains_key(required) {
            return Err(format!(
                ".roca-plugin.json does not own required payload {required}"
            ));
        }
    }
    let mut raw = Vec::new();
    for (file, digest) in &files {
        let db = m["database"] == file.as_str()
            || m["databases"].as_array().is_some_and(|dbs| {
                dbs.iter()
                    .any(|d| d["file"] == file.as_str() || d == file.as_str())
            });
        if db {
            if !dir.join(file).symlink_metadata().is_ok_and(|m| m.is_file()) {
                return Err(format!("installed database {file} is not a regular file"));
            }
        } else if file == "rides.toml" {
            packages::verify(dir, file, digest, &mut raw)?;
        } else {
            packages::verify(dir, file, digest, io::sink())?;
        }
    }
    if !files.contains_key("rides.toml") {
        if dir.join("rides.toml").symlink_metadata().is_ok() {
            return Err("rides.toml is not owned by .roca-plugin.json".into());
        }
        return Ok(None);
    }
    if m["risk"] != "executable" {
        return Err(format!(
            "its rides were installed as {}; reinstall it to consent to running them",
            s(&m, "risk")
        ));
    }
    Ok(Some(String::from_utf8(raw).map_err(err)?))
}

fn directories(path: &Path) -> io::Result<Vec<std::path::PathBuf>> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    let mut paths = entries
        .map(|f| f.map(|f| f.path()))
        .collect::<io::Result<Vec<_>>>()?
        .into_iter()
        .filter(|p| !p.is_symlink() && !p.file_name().unwrap().to_string_lossy().starts_with('.'))
        .collect::<Vec<_>>();
    paths.sort();
    Ok(paths)
}
fn operator(p: &Paths) -> Result<Vec<Value>> {
    let dir = p.data.join("rides.d");
    let mut entries = directories(&dir).map_err(|e| {
        format!(
            "operator rides directory {} could not be read: {e}",
            dir.display()
        )
    })?;
    entries.retain(|f| f.is_file() && f.extension().is_some_and(|e| e == "toml"));
    if p.config.exists() {
        entries.push(p.config.clone())
    }
    let mut owners = BTreeMap::new();
    let mut all = vec![];
    for path in entries {
        let label = path.file_name().unwrap_or_default().to_string_lossy();
        let config = path == p.config;
        let raw = fs::read_to_string(&path).map_err(err)?;
        let rides = parse(&raw, &path, "operator", config).map_err(|e| {
            if config {
                format!("operator rides in {} are unusable: {e}", path.display())
            } else {
                format!("operator ride file {label} is unusable: {e}")
            }
        })?;
        for ride in rides {
            let name = s(&ride, "ride");
            if let Some(before) = owners.insert(name.to_owned(), label.to_string()) {
                return Err(format!(
                    "duplicate operator ride {name:?} declared in {before} and {label}"
                ));
            }
            all.push(ride)
        }
    }
    check_dependencies(&dir, &all)?;
    Ok(all)
}

pub(super) fn load(p: &Paths, vector: bool) -> Result<(Vec<Value>, Vec<String>)> {
    let exe = std::env::current_exe()
        .map_err(err)?
        .display()
        .to_string()
        .replace('\'', "'\"'\"'");
    let mut warnings = vec![];
    let mut all = vec![];
    for dir in directories(&p.plugins)
        .unwrap_or_default()
        .into_iter()
        .filter(|d| d.is_dir())
    {
        // An ordinary plugin directory does not imply a ride declaration.
        if dir
            .join("rides.toml")
            .symlink_metadata()
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
            && !dir.join(".roca-plugin.json").exists()
        {
            continue;
        }
        let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !name
            .chars()
            .all(|c| c.is_alphanumeric() || "-_.".contains(c))
        {
            continue;
        }
        let raw = match installed(&dir, name) {
            Ok(None) => continue,
            Ok(Some(raw)) => raw,
            Err(e) => {
                warnings.push(format!(
                    "plugin {name} rides are not from a verified installation: {e}"
                ));
                continue;
            }
        };
        let rides = match read(&dir, name, &raw) {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!("plugin {name} has no usable rides.toml: {e}"));
                continue;
            }
        };
        for mut r in rides {
            if name == "roca-vector" && r["ride"] == "vector_delta" {
                if !vector {
                    continue;
                }
                r["command"] = json!(format!("'{exe}' vector ingest --delta"));
            }
            all.push(r);
        }
    }
    let operators = operator(p)?;
    if operators.iter().any(|r| r["ride"] == "vector_delta") {
        all.retain(|r| {
            if r["plugin"] == "roca-vector" && r["ride"] == "vector_delta" {
                warnings.push(
                    "operator ride vector_delta overrides plugin roca-vector/vector_delta"
                        .to_string(),
                );
                false
            } else {
                true
            }
        })
    }
    all.extend(operators);
    all.sort_by(|a, b| (s(a, "plugin"), s(a, "ride")).cmp(&(s(b, "plugin"), s(b, "ride"))));
    all.insert(0,json!({"ride":"ingest","plugin":"core","train":"nightly","command":format!("'{exe}' ingest")}));
    Ok((all, warnings))
}

#[cfg(test)]
#[path = "../../tests/service/rides.rs"]
mod rides_tests;
