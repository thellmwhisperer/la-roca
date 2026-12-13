//! Skill files consist of a replaceable SYSTEM zone and an operator-owned
//! USER zone. The registry records hashes of the SYSTEM zone only.
pub(crate) mod artifacts;
use super::*;
use crate::{VERSION, ingest, print_json, toon};
use roca::platform::fs::OpenOptionsExt;
use sha2::{Digest, Sha256};
use std::{
    env,
    io::Write,
    path::{Path, PathBuf},
};

pub(crate) const RUNTIMES: &[(&str, &str, &str)] = &[
    ("antigravity", "", ".gemini/config"),
    ("claude", "CLAUDE_CONFIG_DIR", ".claude"),
    ("codex", "CODEX_HOME", ".codex"),
    ("cursor", "CURSOR_HOME", ".cursor"),
    ("grok", "GROK_HOME", ".grok"),
    ("hermes", "HERMES_HOME", ".hermes"),
    ("opencode", "OPENCODE_CONFIG", ".config/opencode"),
    ("pi", "PI_CODING_AGENT_DIR", ".pi/agent"),
    ("qwen", "QWEN_HOME", ".qwen"),
    ("zcode", "ZCODE_HOME", ".zcode"),
];
pub(crate) const SKILLS: &[(&str, &str)] = &[
    ("roca", include_str!("../ingest/skills/agents.md")),
    (
        "roca-operations",
        include_str!("../ingest/skills/OPERATIONS.md"),
    ),
    ("roca-vector", include_str!("../ingest/skills/VECTOR.md")),
    ("roca-semantica", ""),
];
const NO_PLUGINS: &str = "## No plugin databases installed\n\nThe kernel is installed without plugin databases. \x60roca plugin install\n<local dir | git URL | owner/repo>\x60 adds one, and its tables appear\nhere with the next \x60roca skill install\x60 or plugin lifecycle run.\n";

pub(crate) fn directory(paths: &Paths, runtime: &str) -> Option<PathBuf> {
    let &(_, variable, suffix) = RUNTIMES.iter().find(|(r, _, _)| *r == runtime)?;
    let mut root = paths.home.join(suffix);
    if !variable.is_empty()
        && let Ok(value) = env::var(variable)
        && !value.is_empty()
    {
        root = match value.strip_prefix("~/") {
            Some(rest) => paths.home.join(rest),
            None if value == "~" => paths.home.clone(),
            None => PathBuf::from(value),
        };
        if variable == "OPENCODE_CONFIG" {
            root.pop();
        }
    }
    Some(root.join("skills"))
}

fn catalog(p: &Paths) -> String {
    let mut catalog = ingest::catalog(p);
    if catalog == concat!(include_str!("../ingest/skills/catalog-header.md"), "\n") {
        catalog.push_str(NO_PLUGINS)
    }
    catalog
}

/// A package change can refresh an existing catalog. It cannot opt a runtime
/// into skills or recreate an artifact removed by the operator.
pub(crate) fn refresh_catalog(p: &Paths) -> Result<()> {
    let registry = p.home.join(".roca/artifacts.json");
    let mut entries = load(&registry)?;
    let mut body = None;
    let mut changed = false;
    for entry in &mut entries {
        if entry["kind"] != "skill-catalog" || entry["withdrawn"] == true {
            continue;
        }
        let runtime = entry["runtime"].as_str().unwrap_or_default();
        let Some(root) = directory(p, runtime) else {
            continue;
        };
        let file = root.join("roca-semantica/SKILL.md");
        if entry["path"] != json!(file) {
            continue;
        }
        if !file.exists() {
            eprintln!(
                "warning: {} was removed after La Roca registered it; run \x60roca skill install {runtime} --force\x60 to replace it",
                file.display()
            );
            continue;
        }
        let system = body.get_or_insert_with(|| catalog(p));
        let previous = entry["system_sha256"].as_str().unwrap_or_default();
        let outcome = install(&file, runtime, "roca-semantica", system, previous, false)?;
        if outcome["diverged"] != true {
            entry["system_sha256"] = outcome["system_sha256"].clone();
            entry["installed_version"] = json!(VERSION);
            entry["available_version"] = json!(VERSION);
            changed = true;
        }
    }
    if changed {
        save(&registry, &mut entries)?;
    }
    Ok(())
}

pub(super) fn run(c: &Invocation, p: &Paths) -> Result<()> {
    let runtimes = RUNTIMES
        .iter()
        .map(|(name, _, _)| *name)
        .collect::<Vec<_>>();
    if p.home.as_os_str().is_empty() {
        return Err("I do not know where your HOME is".into());
    }
    let mut rows = vec![];
    let mut errors = vec![];
    if c.name == "skill" {
        for runtime in runtimes {
            let root = directory(p, runtime).unwrap();
            for (skill, _) in SKILLS {
                let path = root.join(skill).join("SKILL.md");
                rows.push(json!({"runtime":runtime,"skill":skill,"path":path}));
            }
        }
        if !c.has("json") {
            println!(
                "{}",
                toon::rows(&["runtime", "skill", "path"].map(String::from), &rows)
            );
            print!(
                "{}",
                toon::help(&[
                    "Run \x60roca skill install <runtime>\x60 to install one destination",
                    "Run \x60roca skill install --all\x60 to install every destination"
                ])
            );
            return Ok(());
        }
    } else {
        if c.args.len() > 1 {
            return Err(format!(
                "accepts at most 1 arg(s), received {}",
                c.args.len()
            ));
        }
        let names = runtimes.join(", ");
        if c.has("all") == (!c.args.is_empty()) {
            return Err(format!("name one runtime ({names}) or ask for --all"));
        }
        let _ = db::config_toml(p)?;
        let catalog = catalog(p);
        let registry = p.home.join(".roca/artifacts.json");
        let targets = if c.has("all") {
            runtimes
        } else {
            vec![c.args[0].as_str()]
        };
        for runtime in targets {
            let Some(root) = directory(p, runtime) else {
                errors.push(format!(
                    "unsupported skill runtime {runtime:?} (want {names})"
                ));
                continue;
            };
            let mut entries = match load(&registry) {
                Ok(v) => v,
                Err(e) => {
                    errors.push(e);
                    continue;
                }
            };
            for &(name, body) in SKILLS {
                let system = if body.is_empty() { &catalog } else { body };
                let file = root.join(name).join("SKILL.md");
                let kind = if name == "roca-semantica" {
                    "skill-catalog"
                } else {
                    "skill"
                };
                let previous = entries.iter().position(|e| {
                    e["kind"] == kind && e["runtime"] == runtime && e["path"] == json!(file)
                });
                let hash = previous
                    .and_then(|i| entries[i]["system_sha256"].as_str())
                    .unwrap_or_default();
                let outcome = match install(&file, runtime, name, system, hash, c.has("force")) {
                    Ok(v) => v,
                    Err(e) => {
                        errors.push(e);
                        continue;
                    }
                };
                if outcome["diverged"] != true {
                    let entry = json!({"kind":kind,"runtime":runtime,"path":file,"installed_version":VERSION,"available_version":VERSION,"system_sha256":outcome["system_sha256"],"format":"zoned-v1"});
                    if let Some(i) = previous {
                        entries[i] = entry
                    } else {
                        entries.push(entry)
                    }
                    if let Err(e) = save(&registry, &mut entries) {
                        errors.push(e);
                        break;
                    }
                }
                rows.push(outcome);
            }
        }
    }
    if c.name == "hooks install" {
        // The caller prints a single report for both configuration and skills.
    } else if c.has("json") {
        print_json(&json!({"runtimes":rows}))
    } else {
        for row in rows {
            let action = if row["changed"] == true {
                "wrote"
            } else {
                "unchanged"
            };
            let backup = row["backup"]
                .as_str()
                .map(|s| format!(" (replaced content kept at {s})"))
                .unwrap_or_default();
            println!(
                "{}: {} {}{}",
                row["runtime"].as_str().unwrap(),
                action,
                row["path"].as_str().unwrap(),
                backup
            );
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

pub(crate) fn load(path: &Path) -> Result<Vec<Value>> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(format!("read artifact registry {}: {e}", path.display())),
    };
    let mut registry: Value = serde_json::from_slice(&bytes).map_err(|e| {
        format!(
            "read artifact registry {}: {}",
            path.display(),
            memory::json_error(&String::from_utf8_lossy(&bytes), e)
        )
    })?;
    if let Some(schema) = registry["schema"].as_i64()
        && schema != 1
    {
        return Err(format!(
            "artifact registry {} has schema {schema}, want 1",
            path.display()
        ));
    }
    if registry["artifacts"].is_null() {
        return Ok(vec![]);
    }
    registry["artifacts"]
        .as_array_mut()
        .map(std::mem::take)
        .ok_or_else(|| "invalid artifact registry".into())
}
pub(crate) fn save(path: &Path, entries: &mut [Value]) -> Result<()> {
    // Write fields in registry order even when a prior release omitted a
    // version or withdrawal flag and this run has filled it in.
    const FIELDS: &[&str] = &[
        "kind",
        "runtime",
        "path",
        "installed_version",
        "available_version",
        "system_sha256",
        "format",
        "withdrawn",
    ];
    for row in entries.iter_mut() {
        if let Some(object) = row.as_object_mut() {
            let mut ordered = serde_json::Map::new();
            for key in FIELDS {
                if let Some(value) = object.shift_remove(*key) {
                    ordered.insert((*key).into(), value);
                }
            }
            ordered.append(object);
            *object = ordered;
        }
    }
    let key =
        |row: &Value| ["kind", "runtime", "path"].map(|s| row[s].as_str().unwrap_or("").to_owned());
    entries.sort_by_cached_key(key);
    let registry = json!({"schema":1,"artifacts":entries});
    db::mkdir(path.parent().unwrap())?;
    db::save(path, escape(format!("{registry:#}\n")))
}
pub(crate) fn digest(body: &str) -> String {
    format!("{:x}", Sha256::digest(body))
}
pub(crate) fn split_zones(contents: &str) -> Result<(String, &str)> {
    const INVALID: &str = "artifact does not contain one ordered SYSTEM and USER zone";
    let (header, zones) = if let Some(s) = contents.strip_prefix("---\n# ROCA SYSTEM BEGIN\n") {
        ("---\n", s)
    } else {
        (
            "",
            contents
                .strip_prefix("<!-- ROCA SYSTEM BEGIN -->\n")
                .ok_or(INVALID)?,
        )
    };
    let (system, rest) = zones
        .split_once("<!-- ROCA SYSTEM END -->\n")
        .ok_or(INVALID)?;
    if system.contains("<!-- ROCA USER BEGIN -->\n") {
        return Err(INVALID.into());
    }
    let user = rest
        .strip_prefix("<!-- ROCA USER BEGIN -->\n")
        .ok_or(INVALID)?;
    let (user, trailing) = user.rsplit_once("<!-- ROCA USER END -->").ok_or(INVALID)?;
    if !matches!(trailing, "" | "\n") {
        return Err("artifact has content outside its SYSTEM and USER zones".into());
    }
    Ok((format!("{header}{system}"), user))
}
pub(crate) fn backup(path: &Path, old: &str) -> Result<String> {
    let base = format!("{}.roca.bak", path.display());
    for n in 0u64.. {
        let file = if n == 0 {
            base.clone()
        } else {
            format!("{base}.{n}")
        };
        let mut handle = match fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&file)
        {
            Ok(h) => h,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("inspect backup {file}: {e}")),
        };
        if let Err(e) = handle.write_all(old.as_bytes()) {
            let _ = fs::remove_file(&file);
            return Err(format!("back up {}: {e}", path.display()));
        }
        return Ok(file);
    }
    unreachable!()
}
#[cfg(unix)]
mod publication;
#[cfg(unix)]
pub(crate) fn replace_checked(path: &Path, old: Option<&[u8]>, new: &[u8]) -> Result<()> {
    publication::replace(path, old, new)
}
#[cfg(windows)]
/// Publish an edit only if the operator has not changed the inspected bytes.
pub(crate) fn replace_checked(path: &Path, old: Option<&[u8]>, new: &[u8]) -> Result<()> {
    let seen = match fs::read(path) {
        Ok(v) => Some(v),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("read {}: {e}", path.display())),
    };
    if seen.as_deref() != old {
        return Err(format!(
            "{} changed while it was being edited: close the runtime that owns it and try again",
            path.display()
        ));
    }
    db::save(path, new)
}
fn install(
    path: &Path,
    runtime: &str,
    name: &str,
    system: &str,
    previous: &str,
    force: bool,
) -> Result<Value> {
    let location = path.display();
    let mut outcome = json!({"runtime":runtime,"path":path,"changed":false});
    let hash = digest(system);
    let old = match fs::read_to_string(path) {
        Ok(v) => Some(v),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("read {location}: {e}")),
    };
    let mut user = "";
    if let Some(current) = &old {
        match split_zones(current) {
            Ok((existing, notes)) => {
                if existing == system {
                    outcome["system_sha256"] = json!(hash);
                    return Ok(outcome);
                }
                if !force && digest(&existing) != previous {
                    let message = if previous.is_empty() {
                        "has no record in La Roca's artifact registry, so its SYSTEM zone cannot be proven to be ours"
                    } else {
                        "has edits in its SYSTEM zone"
                    };
                    eprintln!(
                        "warning: {location} {message}; run \x60roca skill install {runtime} --force\x60 to replace it"
                    );
                    outcome["diverged"] = json!(true);
                    if previous.is_empty() {
                        outcome["unregistered"] = json!(true)
                    }
                    outcome["system_sha256"] = json!(hash);
                    return Ok(outcome);
                }
                user = notes;
            }
            Err(why)
                if current.contains("<!-- ROCA ") || current.contains("# ROCA SYSTEM BEGIN") =>
            {
                if !force {
                    return Err(format!(
                        "read zones from {location}: zone markers are broken: {why}; run \x60roca skill install {runtime} --force\x60 to replace it, keeping the file in its recovery copy"
                    ));
                }
            }
            Err(_) => {
                if name != "roca" || !current.starts_with("---\nname: roca\n") {
                    user = current
                }
            }
        }
        outcome["backup"] = json!(backup(path, current)?);
    }
    let header = if system.starts_with("---\n") {
        system.replacen("---\n", "---\n# ROCA SYSTEM BEGIN\n", 1)
    } else {
        format!("<!-- ROCA SYSTEM BEGIN -->\n{system}")
    };
    let bytes = format!(
        "{header}<!-- ROCA SYSTEM END -->\n<!-- ROCA USER BEGIN -->\n{user}<!-- ROCA USER END -->\n"
    );
    db::mkdir(path.parent().unwrap())?;
    let mode = fs::metadata(path).ok().map(|m| m.permissions());
    if let Err(error) = replace_checked(path, old.as_deref().map(str::as_bytes), bytes.as_bytes()) {
        if let Some(backup) = outcome["backup"].as_str() {
            let _ = fs::remove_file(backup);
        }
        return Err(error);
    }
    if let Some(mode) = mode {
        fs::set_permissions(path, mode).map_err(|e| e.to_string())?
    }
    outcome["changed"] = json!(true);
    outcome["system_sha256"] = json!(hash);
    Ok(outcome)
}
