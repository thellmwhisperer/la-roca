use super::*;
const AGENTS: [&str; 10] = [
    "claude",
    "claude-desktop",
    "cowork",
    "codex",
    "opencode",
    "zcode",
    "pi",
    "hermes",
    "grok",
    "cursor",
];
const COUNTERS: &str = "antigravity_session_files chatgpt_web_export_files claude_desktop_files claude_memory_files claude_web_export_files codex_files codex_history_files codex_session_files cowork_files cursor_database_files cursor_store_files glm_skill_files grok_memory_files grok_memtrace_files grok_session_files hermes_databases hermes_files legacy_store_databases opencode_databases pi_files pi_session_files qwen_code_files session_files subagent_files zcode_databases zcode_memory_files";
pub(super) use roca::incrementality::Target;
#[derive(Default)]
pub(super) struct Plan {
    pub targets: Vec<Target>,
    pub excluded: Vec<Target>,
    pub roots: BTreeMap<String, PathBuf>,
    pub detected: Vec<&'static str>,
    pub scanned: BTreeMap<String, usize>,
    pub warnings: Vec<String>,
    pub workspace: Vec<String>,
    pub links: Vec<PathBuf>,
    machine: String,
    remote: bool,
}
fn entries(root: &Path) -> Vec<PathBuf> {
    let mut paths = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|x| x.file_type().is_ok_and(|t| !t.is_symlink()))
        .map(|x| x.path())
        .collect::<Vec<_>>();
    paths.sort();
    paths
}
fn files(root: &Path, recursive: bool) -> Vec<PathBuf> {
    let mut found = vec![];
    for path in entries(root) {
        if path.is_file() {
            found.push(path)
        } else if recursive && path.is_dir() {
            found.extend(files(&path, true));
        }
    }
    found
}
// Pi stores both old top-level sessions and recursively nested child runs.
// Its other files still contribute to the source coverage report.
fn pi_exclusion(relative: &str) -> &'static str {
    let below = |dirs: &[&str]| dirs.iter().any(|dir| relative.starts_with(dir));
    if relative.ends_with(".jsonl")
        && (relative.starts_with("agent/sessions/")
            || relative.starts_with("agent/")
                && relative.matches('/').count() == 1
                && relative != "agent/run-history.jsonl")
    {
        ""
    } else if relative.starts_with("agent/missions/index/") {
        "Pi mission index metadata"
    } else if relative == "agent/run-history.jsonl" || relative.ends_with(".log") {
        "Pi runtime log"
    } else if below(&["agent/npm/", "agent/git/", "agent/bin/", "agent/cache/"]) {
        "Pi runtime and package file"
    } else if below(&[
        "agent/prompts/",
        "agent/skills/",
        "extensions/",
        "agent/extensions/",
    ]) || relative.contains("/themes/")
        || relative.ends_with(".json")
        || relative.rsplit_once('/').is_some_and(|(_, file)| {
            matches!(
                file.to_ascii_uppercase().as_str(),
                "AGENTS.MD" | "CLAUDE.MD" | "SYSTEM.MD" | "APPEND_SYSTEM.MD"
            )
        })
    {
        "Pi configuration file"
    } else {
        "unrecognized Pi non-session file"
    }
}
pub(super) fn base(path: &str) -> String {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_string()
}
fn expand(path: &str, home: &Path) -> PathBuf {
    if path == "~" {
        home.to_path_buf()
    } else if let Some(relative) = path.strip_prefix("~/") {
        home.join(relative)
    } else {
        path.into()
    }
}
pub(crate) fn hostname() -> String {
    let mut buf = [0u8; 256];
    unsafe extern "C" {
        fn gethostname(name: *mut u8, len: usize) -> i32;
    }
    // gethostname writes at most the provided buffer length. No shell or PATH lookup.
    if unsafe { gethostname(buf.as_mut_ptr(), buf.len()) } != 0 {
        return "local".to_owned();
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}
fn config<'a>(config: &'a toml::Value, key: &str) -> Option<&'a toml::Value> {
    config.get("defaults").and_then(|d| d.get(key))
}
fn roots(
    home: &Path,
    cfg: &toml::Value,
    platform: &str,
    getenv: impl Fn(&str) -> Option<String>,
) -> BTreeMap<String, PathBuf> {
    let pick = |key: &str, fallback: PathBuf| {
        let val = config(cfg, key)
            .and_then(|x| x.as_str())
            .filter(|x| !x.is_empty())
            .map(String::from)
            .or_else(|| getenv(&key.to_uppercase()).filter(|v| !v.is_empty()));
        val.map(|x| expand(&x, home)).unwrap_or(fallback)
    };
    let darwin = platform == "macos";
    let support = if darwin {
        home.join("Library/Application Support")
    } else if platform == "windows" {
        pick("appdata", home.join("AppData/Roaming"))
    } else {
        pick("xdg_config_home", home.join(".config"))
    };
    let codex = pick("codex_root", home.join(".codex"));
    let pi = pick("pi_root", home.join(".pi"));
    let hermes = pick("hermes_home", home.join(".hermes"));
    let zcode = pick("zcode_storage_dir", home.join(".zcode/")).join("cli");
    let data = if platform == "windows" {
        pick("localappdata", home.join("AppData/Local"))
    } else {
        pick("xdg_data_home", home.join(".local/share"))
    };
    let mut result = BTreeMap::from([
        (
            "claude_projects".into(),
            pick("claude_projects_root", home.join(".claude/projects")),
        ),
        ("claude_project_config".into(), home.join(".claude.json")),
        (
            "claude_desktop_sessions".into(),
            pick(
                "claude_desktop_sessions_root",
                support.join("Claude/claude-code-sessions"),
            ),
        ),
        (
            "cowork_sessions".into(),
            pick(
                "cowork_sessions_root",
                support.join("Claude/local-agent-mode-sessions"),
            ),
        ),
        ("codex_root".into(), codex.clone()),
        (
            "codex_sessions".into(),
            pick("codex_sessions_root", codex.join("sessions")),
        ),
        ("pi_root".into(), pi.clone()),
        (
            "pi_sessions".into(),
            pick("pi_sessions_root", pi.join("agent/sessions")),
        ),
        ("hermes_home".into(), hermes.clone()),
        (
            "hermes_db".into(),
            pick("hermes_db_path", hermes.join("state.db")),
        ),
        ("zcode_memories".into(), zcode.join("memories")),
        (
            "zcode_db".into(),
            pick("zcode_db_path", zcode.join("db/db.sqlite")),
        ),
        (
            "grok_sessions".into(),
            pick("grok_sessions_root", home.join(".grok/sessions")),
        ),
        ("grok_memtrace".into(), home.join(".grok/memtrace")),
        ("grok_memory_v2".into(), home.join(".grok/memory-v2")),
        (
            "opencode_db".into(),
            pick("opencode_db_path", data.join("opencode/opencode.db")),
        ),
        (
            "opencode_telegram_bot_logs".into(),
            pick(
                "opencode_telegram_bot_logs",
                support.join("opencode-telegram-bot/logs"),
            ),
        ),
        (
            "legacy_store_db".into(),
            pick(
                "legacy_store_db_path",
                pick(
                    concat!("roca", "_", "madre", "_db_path"),
                    home.join(concat!(".roca", "-", "madre", "/roca.db")),
                ),
            ),
        ),
    ]);
    if platform == "windows" {
        for path in result.values_mut() {
            *path = PathBuf::from(path.to_string_lossy().replace('/', "\\"));
        }
    }
    result
}

fn workspace_roots<'a>(declared: impl Iterator<Item = &'a str>, home: &Path) -> Vec<String> {
    let mut values = vec![];
    for item in declared {
        let path = expand(item.trim(), home);
        let raw = path.to_string_lossy();
        let trimmed = raw.trim_end_matches(['/', '\\']);
        let root = if trimmed.is_empty() {
            raw.get(..1).unwrap_or("")
        } else {
            trimmed
        }
        .to_owned();
        if !root.is_empty() && !values.contains(&root) {
            values.push(root)
        }
    }
    values
}

fn encode(path: &str) -> String {
    path.chars()
        .map(|x| if x.is_ascii_alphanumeric() { x } else { '-' })
        .collect()
}

fn encoded_absolute(name: &str) -> bool {
    name.starts_with('-')
        || (name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && name.get(1..3) == Some("--"))
}

fn spellings(root: &str) -> Vec<(String, bool)> {
    let drive = root.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && root.as_bytes().get(1) == Some(&b':');
    let mut roots = vec![(encode(root), drive || root.contains('\\'))];
    if drive {
        let rest = root[2..].trim_start_matches(['\\', '/']);
        roots.push((
            encode(&format!("/mnt/{}/{rest}", root[..1].to_ascii_lowercase())),
            false,
        ));
    } else if let Some((drive, path)) = root.strip_prefix("/mnt/").and_then(|s| s.split_once('/'))
        && drive.len() == 1
        && drive.as_bytes()[0].is_ascii_alphabetic()
    {
        roots.push((encode(&format!("{drive}:\\{path}")), true));
    }
    roots
}
fn project_from_dir(name: &str, workspace: &[String]) -> Option<String> {
    if !encoded_absolute(name) {
        return Some(name.into());
    }
    workspace
        .iter()
        .filter(|root| !base(root).is_empty())
        .flat_map(|root| spellings(root))
        .filter_map(|(root, windows)| {
            let prefix = format!("{root}-");
            let part = name.get(..prefix.len())?;
            let candidate = &name[prefix.len()..];
            ((part == prefix || (windows && part.eq_ignore_ascii_case(&prefix)))
                && !candidate.is_empty()
                && !encoded_absolute(candidate))
            .then_some(candidate)
        })
        .min_by_key(|v| v.len())
        .map(String::from)
}

fn metadata_project(cwd: &str) -> String {
    if cwd.starts_with("/sessions/") {
        String::new()
    } else {
        base(cwd)
    }
}
fn first_claude_cwd(reader: impl std::io::BufRead) -> Option<String> {
    reader.lines().map_while(Result::ok).find_map(|line| {
        let v = serde_json::from_str::<Value>(&line).ok()?;
        let cwd = s(&v["cwd"]);
        (!metadata_project(cwd).is_empty()).then(|| cwd.into())
    })
}
fn observed_project(names: &[PathBuf]) -> Option<String> {
    for file in names {
        if let Ok(fd) = fs::File::open(file)
            && let Some(cwd) = first_claude_cwd(std::io::BufReader::new(fd))
        {
            return Some(metadata_project(&cwd));
        }
    }
    None
}
fn claude_project(dir: &Path, workspace: &[String], projects: &Value) -> String {
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    if encoded_absolute(&name)
        && let Some(known) = projects.as_object()
    {
        for path in known.keys() {
            if encode(path) == name {
                return base(path);
            }
        }
    }
    project_from_dir(&name, workspace).unwrap_or_default()
}
const RUNNER: &str = "La Roca local-binary runner session is excluded";
impl Plan {
    pub fn missing(&self) -> Vec<&'static str> {
        AGENTS
            .into_iter()
            .filter(|x| !self.detected.contains(x))
            .collect()
    }
    fn add(
        &mut self,
        key: &str,
        agent: &'static str,
        kind: &'static str,
        path: PathBuf,
        project: &str,
        reason: &'static str,
    ) {
        let t = Target {
            path,
            agent,
            kind,
            project: project.into(),
            machine: self.machine.clone(),
            reason,
            remote: self.remote,
            ..Target::default()
        };
        *self.scanned.entry(key.to_owned()).or_default() += 1;
        if reason.is_empty() {
            self.targets.push(t)
        } else {
            self.excluded.push(t)
        }
    }
    fn detect(&mut self, agent: &'static str, present: bool) {
        if present && !self.detected.contains(&agent) {
            self.detected.push(agent);
        }
    }
    pub fn new(paths: &Paths, export: Option<&str>) -> Result<Self, String> {
        let home = &paths.home;
        let cfg = fs::read_to_string(&paths.config)
            .unwrap_or_default()
            .parse::<toml::Table>()
            .unwrap_or_default()
            .into();
        Self::build(home, cfg, export, env::consts::OS, |key| env::var(key).ok())
    }
    pub(super) fn build(
        home: &Path,
        cfg: toml::Value,
        export: Option<&str>,
        platform: &str,
        getenv: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, String> {
        let mut plan = Self {
            machine: hostname(),
            roots: roots(home, &cfg, platform, getenv),
            ..Self::default()
        };
        for name in COUNTERS.split_whitespace() {
            plan.scanned.insert(name.into(), 0);
        }
        let declared = db::config::default_list(&cfg, "workspace_roots");
        plan.workspace = workspace_roots(declared.iter().map(String::as_str), home);
        if let Some(path) = export {
            let dir = Path::new(path);
            let first = fs::read(dir.join("conversations.json"))
                .ok()
                .and_then(|x| serde_json::from_slice::<Value>(&x).ok())
                .unwrap_or(Value::Null);
            let claude = dir.join("memories.json").is_file()
                || first[0].get("chat_messages").is_some()
                || first[0].get("uuid").is_some();
            let openai = files(dir, false).iter().any(|f| {
                let name = f.file_name().unwrap().to_string_lossy();
                name == "conversations.json"
                    || (name.starts_with("conversations-") && name.ends_with(".json"))
            });
            if !claude && !openai {
                return Err(format!(
                    "{path:?} holds no extracted account export: a Claude export holds memories.json or a conversations.json of chat_messages records, and a ChatGPT export holds conversations.json or conversations-*.json"
                ));
            }
            plan.roots.insert(
                if claude {
                    "claude_export"
                } else {
                    "chatgpt_export"
                }
                .into(),
                dir.to_owned(),
            );
        }
        plan.scan(home);
        if let Some(remotes) = cfg
            .get("sources")
            .and_then(|v| v.get("remote"))
            .and_then(|v| v.as_array())
        {
            let mut seen = HashMap::from([(
                home.canonicalize().unwrap_or_else(|_| home.to_path_buf()),
                "the local HOME".to_owned(),
            )]);
            for src in remotes {
                if let (Some(machine), Some(root)) = (
                    src.get("machine").and_then(|v| v.as_str()),
                    src.get("root").and_then(|v| v.as_str()),
                ) {
                    if machine.trim().is_empty() || root.trim().is_empty() {
                        continue;
                    }
                    let root = expand(root, home);
                    let key = root.canonicalize().unwrap_or_else(|_| root.clone());
                    if let Some(owner) = seen.get(&key) {
                        plan.warnings.push(format!("remote source {machine:?} at {} was ignored because it duplicates {owner}",root.display()));
                        continue;
                    }
                    seen.insert(key, machine.into());
                    plan.roots.insert(format!("remote.{machine}"), root.clone());
                    let old = std::mem::replace(
                        &mut plan.roots,
                        roots(
                            &root,
                            &toml::Value::Table(Default::default()),
                            platform,
                            |_| None,
                        ),
                    );
                    plan.machine = machine.into();
                    plan.remote = true;
                    plan.scan(&root);
                    plan.roots = old;
                }
            }
        }
        Ok(plan)
    }
    fn scan(&mut self, home: &Path) {
        let r = self.roots.clone();
        let local = home.join(".roca/runner");
        let runners = [local.clone(), local.canonicalize().unwrap_or(local)];

        self.detect("claude", r["claude_projects"].exists());
        self.detect("claude-desktop", r["claude_desktop_sessions"].exists());
        self.detect("claude-web", r.contains_key("claude_export"));
        self.detect("chatgpt-web", r.contains_key("chatgpt_export"));
        self.detect("cowork", r["cowork_sessions"].exists());
        self.detect(
            "codex",
            r["codex_root"].exists() || r["codex_sessions"].exists(),
        );
        self.detect("opencode", r["opencode_db"].is_file());
        self.detect(
            "zcode",
            r["zcode_db"].is_file() || r["zcode_memories"].join("projects").exists(),
        );
        self.detect("pi", r["pi_root"].exists() || r["pi_sessions"].exists());
        self.detect(
            "hermes",
            r["hermes_db"].is_file() || r["hermes_home"].join("memories/MEMORY.md").is_file(),
        );
        self.detect(
            "grok",
            r["grok_sessions"].exists() || r["grok_memory_v2"].exists(),
        );
        if !self.remote && r["legacy_store_db"].is_file() {
            self.detect("legacy-store", true);
            self.add(
                "legacy_store_databases",
                "legacy-store",
                "legacy_store_database",
                r["legacy_store_db"].clone(),
                "",
                "",
            );
        }
        let projects = fs::read(&r["claude_project_config"])
            .ok()
            .and_then(|data| serde_json::from_slice::<Value>(&data).ok())
            .unwrap_or_default();
        let uuid =
            regex::Regex::new("(?i)^[a-f0-9]{8}(-[a-f0-9]{4}){3}-[a-f0-9]{12}\\.jsonl$").unwrap();
        let re = regex::Regex::new(r"\[[^]]*\]\(([^)#]+\.md)(?:#[^)]*)?\)").unwrap();
        let mut sessions = vec![];
        let mut children = vec![];
        let mut ambiguous = 0;
        for dir in entries(&r["claude_projects"])
            .into_iter()
            .filter(|d| d.is_dir())
        {
            let all = files(&dir, false);
            let names = all
                .iter()
                .filter(|p| uuid.is_match(&p.file_name().unwrap().to_string_lossy()))
                .cloned()
                .collect::<Vec<_>>();
            if runners.iter().any(|p| {
                dir.file_name().unwrap_or_default().to_string_lossy()
                    == encode(&p.to_string_lossy())
            }) {
                for path in names {
                    self.add(
                        "session_files",
                        "claude",
                        "claude_session",
                        path,
                        "",
                        RUNNER,
                    );
                }
                continue;
            }
            let cwd = observed_project(&names);
            let observed = cwd.is_some();
            let project =
                cwd.unwrap_or_else(|| claude_project(&dir, &self.workspace, &projects["projects"]));
            if project.is_empty() && !all.is_empty() {
                ambiguous += 1;
            }
            for path in names {
                sessions.push((path, project.clone()));
            }
            for child in entries(&dir).into_iter().chain([dir.clone()]) {
                for p in files(&child.join("subagents"), false)
                    .into_iter()
                    .filter(|f| f.extension().is_some_and(|v| v == "jsonl"))
                {
                    children.push((p, project.clone()));
                }
            }
            if self.remote {
                continue;
            }
            for path in files(&dir.join("memory"), false)
                .into_iter()
                .filter(|p| p.extension().is_some_and(|v| v == "md"))
            {
                let reason = if path.ends_with("MEMORY.md") {
                    for c in re.captures_iter(&fs::read_to_string(&path).unwrap_or_default()) {
                        if !c[1].contains('/') {
                            let target = dir.join("memory").join(&c[1]);
                            if !self.links.contains(&target) {
                                self.links.push(target);
                            }
                        }
                    }
                    "Claude memory completeness manifest is not corpus content"
                } else {
                    ""
                };
                self.add(
                    "claude_memory_files",
                    "claude",
                    "claude_memory",
                    path,
                    &project,
                    reason,
                );
                if reason.is_empty() {
                    self.targets.last_mut().unwrap().observed_project = observed;
                }
            }
        }
        if ambiguous > 0 {
            self.warnings.push(format!("{ambiguous} project directories encode an absolute path no declared workspace root explains, so their sessions are stored with no project: declare the root under workspace_roots and run the ingest again"));
        }
        if !self.remote {
            for path in files(&r["codex_root"].join("memories"), false)
                .into_iter()
                .filter(|p| p.extension().is_some_and(|v| v == "md"))
            {
                let reason = if path.ends_with("MEMORY.md") || path.ends_with("memory_summary.md") {
                    "derived Codex memory aggregate is excluded"
                } else {
                    ""
                };
                let kind = if path.ends_with("raw_memories.md") {
                    "codex_memory_aggregate"
                } else {
                    "codex_file"
                };
                self.add("codex_files", "codex", kind, path, "", reason);
            }
            for path in files(&r["codex_root"].join("rules"), false)
                .into_iter()
                .filter(|p| {
                    p.extension().is_some_and(|v| v == "rules") && !p.ends_with("default.rules")
                })
            {
                self.add("codex_files", "codex", "codex_file", path, "", "");
            }
            for dir in entries(&r["codex_root"].join("skills")) {
                let path = dir.join("SKILL.md");
                if path.is_file() {
                    self.add(
                        "codex_files",
                        "codex",
                        "codex_file",
                        path,
                        "",
                        "Codex skill instruction document is excluded",
                    );
                }
            }
            let projects = r["zcode_memories"].join("projects");
            if !projects.is_dir() && r["zcode_db"].is_file() {
                *self.scanned.entry("zcode_memory_files".into()).or_default() += 1;
                self.excluded.push(Target {
                    agent: "zcode",
                    kind: "zcode_memory",
                    path: projects.clone(),
                    reason: "ZCode project memory directory is absent",
                    ..Target::default()
                });
            }
            for path in files(&projects, true) {
                if path.extension().is_some_and(|v| v == "md")
                    && path.parent().is_some_and(|p| p.ends_with("memory"))
                {
                    let project = path
                        .ancestors()
                        .nth(2)
                        .and_then(|p| p.file_name())
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    self.add(
                        "zcode_memory_files",
                        "zcode",
                        "zcode_memory",
                        path,
                        &project,
                        "",
                    );
                }
            }
            for path in files(&r["grok_memtrace"], false)
                .into_iter()
                .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
            {
                self.add(
                    "grok_memtrace_files",
                    "grok",
                    "grok_memtrace",
                    path,
                    "",
                    "Grok process memory telemetry is not conversation content",
                );
            }
            if !r["grok_memory_v2"].is_dir() && r["grok_sessions"].exists() {
                *self.scanned.entry("grok_memory_files".into()).or_default() += 1;
                self.excluded.push(Target {
                    agent: "grok",
                    kind: "grok_memory",
                    path: r["grok_memory_v2"].clone(),
                    reason: "Grok memory-v2 directory is absent",
                    ..Target::default()
                });
            }
            for path in files(&r["grok_memory_v2"], true) {
                let reason = if path.ends_with("MEMORY.md") {
                    ""
                } else if path
                    .file_name()
                    .is_some_and(|v| v.to_string_lossy().starts_with("memory_state.sqlite"))
                {
                    "Grok memory state database is not corpus content"
                } else {
                    continue;
                };
                let project = path
                    .parent()
                    .and_then(Path::file_name)
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                self.add(
                    "grok_memory_files",
                    "grok",
                    "grok_memory",
                    path,
                    &project,
                    reason,
                );
            }
        }
        for (path, project) in sessions {
            self.add(
                "session_files",
                "claude",
                "claude_session",
                path,
                &project,
                "",
            );
        }
        for path in files(&r["codex_sessions"], true)
            .into_iter()
            .filter(|p| p.extension().is_some_and(|v| v == "jsonl"))
        {
            self.add(
                "codex_session_files",
                "codex",
                "codex_session",
                path,
                "",
                "",
            );
        }
        let history = r["codex_root"].join("history.jsonl");
        if history.is_file() {
            self.add(
                "codex_history_files",
                "codex",
                "codex_history",
                history,
                "",
                "",
            );
        }
        for (root, key, agent) in [
            (
                "claude_desktop_sessions",
                "claude_desktop_files",
                "claude-desktop",
            ),
            ("cowork_sessions", "cowork_files", "cowork"),
        ] {
            for path in files(&r[root], true)
                .into_iter()
                .filter(|p| p.extension().is_some_and(|v| v == "json"))
            {
                let audit = path.with_extension("").join("audit.jsonl");
                let exclusion = if agent == "cowork"
                    && path.parent().unwrap().to_string_lossy().contains("/local_")
                {
                    "Cowork session sandbox file is not session metadata"
                } else {
                    ""
                };
                self.add(key, agent, "session_metadata", path, "", exclusion);
                if agent == "cowork" && exclusion.is_empty() && audit.is_file() {
                    self.add(key, agent, "cowork_audit", audit, "", "");
                }
            }
        }
        for (path, project) in children {
            self.add("subagent_files", "claude", "subagent", path, &project, "");
        }
        if let Err(e) = fs::read_dir(&r["pi_root"])
            && e.kind() != std::io::ErrorKind::NotFound
        {
            self.warnings.push(format!(
                "Pi root cannot be read at {:?} ({e})",
                r["pi_root"]
            ));
        }
        let mut seen = HashSet::new();
        for path in files(&r["pi_root"], true).into_iter().chain(
            files(&r["pi_sessions"], true)
                .into_iter()
                .filter(|p| p.extension().is_some_and(|v| v == "jsonl")),
        ) {
            if !seen.insert(path.clone()) {
                continue;
            }
            let reason = path
                .strip_prefix(&r["pi_root"])
                .map(|relative| pi_exclusion(&relative.to_string_lossy().replace('\\', "/")))
                .unwrap_or("");
            if reason.is_empty() {
                self.add("pi_session_files", "pi", "pi_session", path, "", "");
            } else {
                self.excluded.push(Target {
                    agent: "pi",
                    kind: "pi_session",
                    path,
                    reason,
                    ..Target::default()
                });
            }
            *self.scanned.get_mut("pi_files").unwrap() += 1;
        }
        for path in files(&r["grok_sessions"], true) {
            let kind = if path.ends_with("updates.jsonl") {
                "grok_session"
            } else if path.ends_with("summary.json") {
                "grok_session_metadata"
            } else {
                continue;
            };
            let Some(dir) = path.parent() else {
                continue;
            };
            let id = dir.file_name().unwrap_or_default().to_string_lossy();
            if !uuid.is_match(&format!("{id}.jsonl"))
                || dir.parent().and_then(Path::parent) != Some(&r["grok_sessions"])
            {
                continue;
            }
            let project = dir
                .parent()
                .and_then(Path::file_name)
                .map(|v| local::path_decode(&v.to_string_lossy()))
                .unwrap_or_default();
            let reason = if runners.iter().any(|p| p == Path::new(&project)) {
                RUNNER
            } else {
                ""
            };
            self.add(
                "grok_session_files",
                "grok",
                kind,
                path,
                &base(&project),
                reason,
            );
        }
        for (agent, kind) in [
            ("opencode", "opencode_database"),
            ("zcode", "zcode_database"),
            ("hermes", "hermes_database"),
        ] {
            let path = &r[&format!("{agent}_db")];
            if !path.is_file() {
                continue;
            }
            self.add(&format!("{kind}s"), agent, kind, path.clone(), "", "");
            if agent == "opencode" {
                let logs = &r["opencode_telegram_bot_logs"];
                let paths = files(logs, false)
                    .into_iter()
                    .filter(|p| {
                        p.file_name()
                            .and_then(|s| s.to_str())
                            .is_some_and(|s| s.starts_with("bot-") && s.ends_with(".log"))
                    })
                    .collect::<Vec<_>>();
                self.scanned
                    .insert("opencode_telegram_bot_logs".into(), paths.len());
                if paths.is_empty() {
                    self.excluded.push(Target {
                        agent,
                        kind,
                        path: logs.clone(),
                        reason: "OpenCode Telegram bot logs are absent",
                        ..Target::default()
                    });
                } else if let Some(store) = self.targets.last_mut() {
                    store.companion_paths = paths;
                }
            }
        }
        if let Some(dir) = r.get("claude_export") {
            for (name, kind) in [
                ("memories.json", "claude_web_memories"),
                ("conversations.json", "claude_web_conversations"),
            ] {
                if dir.join(name).is_file() {
                    self.add(
                        "claude_web_export_files",
                        "claude-web",
                        kind,
                        dir.join(name),
                        "",
                        "",
                    );
                }
            }
            for (name, kind) in [
                ("projects", "claude_web_projects"),
                ("design_chats", "claude_web_design_chats"),
            ] {
                for path in files(&dir.join(name), false)
                    .into_iter()
                    .filter(|p| p.extension().is_some_and(|v| v == "json"))
                {
                    self.add("claude_web_export_files", "claude-web", kind, path, "", "");
                }
            }
        }
        if let Some(dir) = r.get("chatgpt_export") {
            let mut exports = files(dir, false);
            if let Err(err) = fs::read_dir(dir) {
                self.warnings
                    .push(format!("OpenAI export at {dir:?} cannot be read: {err}"));
            } else if !exports.iter().any(|p| {
                p.file_name().and_then(|v| v.to_str()).is_some_and(|name| {
                    name == "codex.json"
                        || name == "conversations.json"
                        || name.starts_with("conversations-") && name.ends_with(".json")
                })
            }) {
                self.warnings.push(format!("unrecognized OpenAI export layout at {dir:?}: expected conversations.json or conversations-*.json"));
            }
            exports.sort_by_key(|p| !p.ends_with("conversations.json"));
            for path in exports {
                let (agent, kind, reason) =
                    match path.file_name().unwrap().to_str().unwrap_or_default() {
                        "conversation_asset_file_names.json" | "ads.json" | "chat.html" => continue,
                        "shared_conversations.json" => (
                            "chatgpt-web",
                            "",
                            "shared ChatGPT conversations are out of scope",
                        ),
                        "codex.json" => ("codex-cloud", "chatgpt_codex", ""),
                        name if name == "conversations.json"
                            || name.starts_with("conversations-") && name.ends_with(".json") =>
                        {
                            ("chatgpt-web", "chatgpt_web_conversations", "")
                        }
                        _ => (
                            "chatgpt-web",
                            "",
                            "ChatGPT export attachment is out of scope",
                        ),
                    };
                self.add("chatgpt_web_export_files", agent, kind, path, "", reason);
            }
        }
        if !self.remote {
            let home = &r["hermes_home"];
            for path in files(&home.join("memories"), true) {
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase();
                let reason = match name.as_str() {
                    "memory.md" => "",
                    "user.md" => "Hermes USER.md is not the curated MEMORY.md document",
                    n if n.ends_with(".lock") => "Hermes memory lock file is not corpus content",
                    n if n.contains(".bak") => "Hermes memory backup is not corpus content",
                    _ => "Hermes memory companion is not the curated MEMORY.md document",
                };
                self.add("hermes_files", "hermes", "hermes_memory", path, "", reason);
            }
            for (file, reason) in [
                ("kanban.db", "Hermes kanban is empty and unread"),
                ("sessions.db", "Hermes sessions.db is empty and unread"),
                (
                    "projects.db",
                    "Hermes projects database is not conversation content",
                ),
                (
                    "verification_evidence.db",
                    "Hermes verification evidence is not conversation content",
                ),
                (
                    "cron/executions.db",
                    "Hermes cron executions are not conversation content",
                ),
            ] {
                let path = home.join(file);
                if path.is_file() {
                    self.add(
                        "hermes_databases",
                        "hermes",
                        "hermes_database",
                        path,
                        "",
                        reason,
                    );
                }
            }
        }
        for route in roca::parser_registry::registered() {
            if !route.locations.is_empty()
                && (!self.remote || route.destination != roca::parser_registry::STORE)
            {
                self.contribute(home, &route);
            }
        }
    }
    fn contribute(&mut self, home: &Path, route: &roca::parser_registry::Registration) {
        let counter = format!("{}_files", route.name);
        self.scanned.entry(counter.clone()).or_default();
        let (paths, issues) = route.resolve(home, false);
        self.warnings.extend(issues);
        for path in paths {
            if route.agent != "cursor" {
                self.detect(route.agent, path.exists());
            }
            let candidates = if path.is_file() {
                vec![path]
            } else {
                files(&path, true)
            };
            for file in candidates {
                let accept = match route.name {
                    "qwen_code" => file
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl")),
                    "antigravity_session" => file.ends_with("transcript_full.jsonl"),
                    "cursor_database" => {
                        file.ends_with("state.vscdb") || file.ends_with("ai-code-tracking.db")
                    }
                    "cursor_store" => file.ends_with("store.db"),
                    _ => true,
                };
                if accept {
                    self.detect(route.agent, true);
                    self.add(&counter, route.agent, route.name, file, "", "");
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(non_snake_case)]
#[path = "../../tests/ingesta/scan.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/cli/scan.rs"]
mod cli_sources;

#[cfg(test)]
#[allow(non_snake_case)]
#[path = "../../tests/ingesta/conformance.rs"]
mod conformance;
