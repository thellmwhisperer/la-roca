use super::*;
pub(crate) fn catalog(paths: &Paths) -> String {
    let cutover = db::config_toml(paths).ok().is_some_and(|cfg| {
        cfg.get("layout")
            .and_then(|t| t.get("serving"))
            .and_then(|s| s.as_str())
            == Some("cutover")
    });
    let mut body = concat!(include_str!("skills/catalog-header.md"), "\n").to_owned();
    let mut notes = std::collections::BTreeSet::new();
    let mut names = fs::read_dir(&paths.plugins)
        .into_iter()
        .flatten()
        .flatten()
        .map(|d| d.path())
        .collect::<Vec<_>>();
    names.sort();
    for root in names {
        let mut plugin = if let Ok(bytes) = fs::read(root.join("plugin.json")) {
            let Ok(doc) = serde_json::from_slice::<Value>(&bytes) else {
                continue;
            };
            doc
        } else if root.join("semantic.yaml").is_file() && root.join("plugin.db").is_file() {
            json!({"name":root.file_name().and_then(|s|s.to_str()).unwrap_or_default()})
        } else {
            continue;
        };
        // Single-database packages (including cron) keep the description in
        // semantic.yaml beside the database, outside the version manifest.
        if plugin.get("databases").is_none()
            && let Some(name) = plugin.get("name").and_then(Value::as_str)
            && let Ok(mut semantic) = crate::packages::legacy_semantics(&root)
        {
            let alias = format!("plugin_{}", name.replace(['-', '.'], "_"));
            semantic["database"] = json!(name);
            plugin["databases"] = json!([{"name":name,"alias":alias}]);
            plugin["semantic"] = json!({"databases":[semantic]});
        }
        let name = s(&plugin["name"]);
        for db in list(&plugin["databases"]) {
            let key = s(&db["name"]);
            let alias = s(&db["alias"]);
            let Some(sem) = list(&plugin["semantic"]["databases"])
                .iter()
                .find(|d| d["database"] == key)
            else {
                if plugin["semantic"]["databases"].is_array() {
                    notes.insert(format!("- plugin {name} is unavailable: semantic layer does not match its database\n"));
                }
                continue;
            };
            let vecs = list(&plugin["vector"]["databases"])
                .iter()
                .find(|d| d["database"] == key)
                .map(|d| list(&d["tables"]))
                .unwrap_or_default();
            let title = if key.is_empty() || key == name {
                name.into()
            } else {
                format!("{name} — {key}")
            };
            body += &format!("## {title} (alias {alias})\n\n{}\n", s(&sem["description"]));
            questions(&mut body, "Questions it serves", &sem["questions"]);
            body += if vecs.is_empty() {
                "\nVector coverage: not declared; this database keeps exactly its existing FTS/SQL behavior.\n\n"
            } else {
                "\nVector coverage: declared below. Tables without a `Vector:` line keep exactly their existing FTS/SQL behavior.\n\n"
            };
            for table in list(&sem["tables"]) {
                let k = s(&table["name"]);
                if crate::sql::hidden(k) || (!cutover && name == "roca-ops" && k == "core_memories")
                {
                    continue;
                }
                let columns = list(&table["columns"])
                    .iter()
                    .map(s)
                    .collect::<Vec<_>>()
                    .join(", ");
                body += &format!(
                    "### {k} · {alias}.{k}\n\n{}\n\nColumns: {columns}\n",
                    s(&table["description"])
                );
                if let Some(vector) = vecs.iter().find(|v| v["name"] == k) {
                    let text = list(&vector["text_columns"])
                        .iter()
                        .map(s)
                        .collect::<Vec<_>>()
                        .join("`, `");
                    body += &format!(
                        "\nVector: source id `{}`; opt-in text columns: `{text}`.\n",
                        s(&vector["id_column"])
                    );
                }
                questions(&mut body, "Questions", &table["questions"]);
                body.push('\n');
            }
        }
    }
    if !notes.is_empty() {
        body.push_str("## Not currently queryable\n\n");
        for note in notes {
            body.push_str(&note);
        }
    }
    body
}
fn questions(body: &mut String, label: &str, questions: &Value) {
    if !list(questions).is_empty() {
        body.push_str(&format!("\n{label}:\n"));
        for q in list(questions) {
            body.push_str(&format!("- {}\n", s(q)));
        }
    }
}
const SEATS: [(&str, &str, &str); 8] = [
    ("claude", "CLAUDE_CONFIG_DIR", ".claude"),
    ("codex", "CODEX_HOME", ".codex"),
    ("cursor", "CURSOR_HOME", ".cursor"),
    ("grok", "GROK_HOME", ".grok"),
    ("hermes", "HERMES_HOME", ".hermes"),
    ("opencode", "OPENCODE_CONFIG", ".config/opencode"),
    ("pi", "PI_CODING_AGENT_DIR", ".pi/agent"),
    ("qwen", "QWEN_HOME", ".qwen"),
];
pub fn seed_skills(paths: &Paths, init: bool) -> Result<(), String> {
    let mut roots = vec![];
    for (runtime, var, relative) in SEATS {
        let mut root = paths.home.join(relative);
        if let Some(value) = env::var_os(var).filter(|x| !x.is_empty()) {
            root = PathBuf::from(value);
            if var == "OPENCODE_CONFIG" {
                root.pop();
            }
        }
        if root.is_dir() {
            roots.push((runtime, root));
        }
    }
    if roots.is_empty() {
        return Ok(());
    }
    let registry = paths.home.join(".roca/artifacts.json");
    let mut data = match fs::read(&registry) {
        Ok(raw) => serde_json::from_slice::<Value>(&raw).map_err(str_err)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({"schema":1,"artifacts":[]}),
        Err(e) => return Err(str_err(e)),
    };
    let entries = data["artifacts"]
        .as_array_mut()
        .ok_or("invalid artifact registry")?;
    let catalog = if init { catalog(paths) } else { String::new() };
    let mut updated = false;
    for (runtime, root) in roots {
        for (name, body) in [
            ("roca", include_str!("skills/agents.md")),
            ("roca-operations", include_str!("skills/OPERATIONS.md")),
            ("roca-vector", include_str!("skills/VECTOR.md")),
            ("roca-semantica", catalog.as_str()),
        ] {
            if body.is_empty() {
                continue;
            }
            let kind = if name == "roca-semantica" {
                "skill-catalog"
            } else {
                "skill"
            };
            let path = root.join("skills").join(name).join("SKILL.md");
            let found = entries
                .iter()
                .position(|entry| entry["path"] == json!(path));
            if found.is_some() && !init {
                continue;
            }
            let item = json!({"kind":kind,"runtime":runtime,"path":path,"installed_version":crate::VERSION,"available_version":crate::VERSION,"system_sha256":hash(body),"format":"zoned-v1"});
            let head = body.replacen("---\n", "---\n# ROCA SYSTEM BEGIN\n", 1);
            let payload = format!(
                "{head}<!-- ROCA SYSTEM END -->\n<!-- ROCA USER BEGIN -->\n<!-- ROCA USER END -->\n"
            );
            // Automatic reseeding cannot overwrite an edited skill.
            if path.exists() && fs::read(&path).map_err(str_err)? != payload.as_bytes() {
                continue;
            }
            db::mkdir(path.parent().unwrap())?;
            db::save(&path, &payload)?;
            if let Some(i) = found {
                entries[i] = item;
            } else {
                entries.push(item);
            }
            updated = true;
        }
    }
    if updated {
        entries.sort_by(|a, b| {
            ["kind", "runtime", "path"]
                .into_iter()
                .map(|k| s(&a[k]))
                .cmp(["kind", "runtime", "path"].into_iter().map(|k| s(&b[k])))
        });
        db::save(&registry, format!("{data:#}\n"))?;
    }
    Ok(())
}
