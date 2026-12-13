//! Installation, withdrawal, and consent scenarios from lifecycle.feature
//! and skill.feature. The two update flows live in release.rs.
use super::*;

fn files(h: &Home, dir: &Path) -> Vec<PathBuf> {
    let mut found = vec![];
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            if path != h.path(".roca/logs") {
                found.extend(files(h, &path))
            }
        } else {
            found.push(path)
        }
    }
    found
}
fn fingerprint(h: &Home) -> BTreeMap<PathBuf, String> {
    files(h, &h.0)
        .into_iter()
        .map(|f| {
            let sum = digest(fs::read(&f).unwrap());
            (f, sum)
        })
        .collect()
}
pub(super) fn unreachable() {
    let h = prepared();
    let before = fingerprint(&h);
    let count = h.logs("executions").len();
    let out = h.run(&[
        "update",
        "--api",
        "http://127.0.0.1:1",
        "--repo",
        "synthetic/unreachable",
        "--binary",
        h.exe().to_str().unwrap(),
    ]);
    let msg = failure(&out).to_lowercase();
    has(&msg, &["error:", "release"]);
    lacks(&msg, &["panic", "traceback"]);
    assert_eq!(fingerprint(&h), before);
    assert_eq!(h.logs("executions").len(), count + 1);
}
pub(super) fn installer() {
    // update::published_names tests the release function against exactly
    // these four names inside the binary crate.
    let script = include_str!("../../../install.sh");
    has(
        script,
        &[
            r#"ARTEFACT="$BINARY-$TAG-$PLATFORM""#,
            "roca-<version>-windows-x64.exe",
        ],
    );
    lacks(script, &[r#"ARTEFACT="$BINARY-$PLATFORM""#]);
    for platform in ["darwin-arm64", "linux-x64", "linux-arm64"] {
        has(script, &[platform]);
    }
}
fn seats() -> impl Iterator<Item = (&'static str, &'static str)> {
    skills::SEATS
        .into_iter()
        .filter(|(r, _, _)| *r != "antigravity")
        .map(|(name, root, _)| (name, root))
}
fn assert_skills(h: &Home, selected: Option<&str>) {
    for (agent, root) in seats() {
        for name in ["roca", "roca-semantica"] {
            let path = format!("{root}/skills/{name}/SKILL.md");
            if selected == Some(agent) {
                has(&h.read(&path), &[&format!("name: {name}\n")]);
            } else {
                assert!(!h.path(&path).exists(), "{path}");
            }
        }
    }
}
pub(super) fn skill_installs() {
    for (agent, root) in seats().filter(|(r, _)| *r != "zcode") {
        let h = prepared();
        let answer = h.ok(&["skill", "install", agent]);
        let path = h.path(&format!("{root}/skills/roca/SKILL.md"));
        has(&answer, &[path.to_str().unwrap()]);
        assert_skills(&h, Some(agent));
    }
    let h = prepared();
    h.err(&["skill", "install"]);
    assert_skills(&h, None);
    h.ok(&["skill", "install", "claude"]);
    let mine = "My own note beside the roca skill.\n";
    let edited = h.read(skills::SKILL).replace(
        "<!-- ROCA USER END -->",
        &format!("{mine}<!-- ROCA USER END -->"),
    );
    h.file(skills::SKILL, edited);
    h.ok(&["skill", "install", "claude"]);
    assert_eq!(h.read(skills::SKILL), skills::zoned(skills::PAYLOAD, mine));
    let entries = parse(&h.read(skills::REG));
    assert!(
        entries["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "skill"
                && e["path"] == json!(h.path(skills::SKILL))
                && e["system_sha256"] == digest(skills::PAYLOAD))
    );
}

pub(super) fn uninstall() {
    for purge in [false, true] {
        let h = prepared();
        let mut operator = BTreeMap::new();
        for (agent, root) in seats() {
            let path = match agent {
                "codex" => Some(".codex/config.toml"),
                "claude" => Some(".claude.json"),
                "hermes" => Some(".hermes/config.yaml"),
                "opencode" => Some(".config/opencode/opencode.json"),
                "pi" => Some(".pi/agent/mcp.json"),
                "zcode" => Some(".zcode/cli/config.json"),
                _ => None,
            };
            if let Some(name) = path {
                let initial = if name.ends_with(".toml") {
                    "model = \"synthetic\"\n"
                } else if name.ends_with(".yaml") {
                    "theme: dark\n"
                } else {
                    "{\n  \"theme\": \"dark\"\n}\n"
                };
                operator.insert(h.file(name, initial), (initial.to_owned(), true));
                h.ok(&["mcp", "install", agent]);
            }
            let instructions = format!("Operator-owned instructions for {agent}.\n");
            let root = if agent == "zcode" { ".zcode/cli" } else { root };
            operator.insert(
                h.file(&format!("{root}/OPERATOR-INSTRUCTIONS.md"), &instructions),
                (instructions, false),
            );
            h.ok(&["skill", "install", agent]);
        }
        h.ok(&["uninstall", if purge { "--purge" } else { "--keep-data" }]);
        assert!(!h.exe().exists());
        for (path, (wanted, is_config)) in &operator {
            let current = fs::read_to_string(path).unwrap();
            if *is_config {
                for line in wanted.lines().map(str::trim) {
                    has(&current, &[line]);
                }
                lacks(&current.to_lowercase(), &["roca"]);
            } else {
                assert_eq!(&current, wanted);
            }
        }
        assert_skills(&h, None);
        if purge {
            assert!(!h.path(".roca").exists());
            for path in files(&h, &h.0) {
                if operator.contains_key(&path) {
                    continue;
                }
                let file = path.file_name().unwrap().to_str().unwrap();
                assert!(
                    !file.contains(".bak")
                        && file != "roca"
                        && !path.to_string_lossy().contains("/skills/roca"),
                    "{path:?}"
                );
            }
        } else {
            assert!(h.path(CORE).is_file() && h.path(".roca/prompt.md").is_file());
        }
    }
}

pub(super) fn prompt() {
    let h = Home::new();
    let mut files = BTreeMap::new();
    for (i, name) in [
        ".claude/CLAUDE.md",
        ".codex/AGENTS.md",
        ".config/opencode/AGENTS.md",
        ".hermes/AGENTS.md",
        ".pi/agent/AGENTS.md",
    ]
    .into_iter()
    .enumerate()
    {
        let content = format!("# Operator instructions {}\nKeep this exact text.\n", i + 1);
        h.file(name, &content);
        files.insert(name, content);
    }
    let out = h.init();
    has(
        &out,
        &[
            &format!("agent prompt: {}", h.path(".roca/prompt.md").display()),
            "Paste its contents into the agent instructions you choose.",
        ],
    );
    lacks(
        &out,
        &[
            "## La Roca — local semantic memory",
            "La Roca never edits agent instruction files",
        ],
    );
    has(
        &h.read(".roca/prompt.md"),
        &["La Roca never edits agent instruction files"],
    );
    for (name, original) in files {
        assert_eq!(h.read(name), original);
    }
}

pub(super) fn hooks() {
    let h = prepared();
    let docs = [
        (
            "claude",
            hooks::CLAUDE,
            r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"pane-state session"}]}]}}"#,
        ),
        (
            "codex",
            hooks::CODEX,
            r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"pane-state session","timeout":10}]}]}}"#,
        ),
        (
            "cursor",
            hooks::CURSOR,
            r#"{"version":1,"hooks":{"sessionStart":[{"command":"pane-state session"}]}}"#,
        ),
        (
            "zcode",
            ".zcode/cli/config.json",
            r#"{"hooks":{"enabled":true,"events":{"SessionStart":[{"hooks":[{"type":"command","command":"pane-state","timeoutMs":5000}]}]}}}"#,
        ),
    ];
    let scripts = [
        (
            "pi",
            ".pi/agent/extensions/pane-state.ts",
            hooks::PI,
            "export default function () {}\n",
        ),
        (
            "opencode",
            ".config/opencode/plugins/pane-state.js",
            hooks::OPEN,
            "export default { id: \"pane.state\" };\n",
        ),
    ];
    for (_, file, initial) in docs {
        h.file(file, initial);
    }
    for (_, file, _, initial) in scripts {
        h.file(file, initial);
    }
    for installing in [true, false] {
        for runtime in docs.iter().map(|r| r.0).chain(scripts.iter().map(|r| r.0)) {
            if installing {
                h.ok(&["hooks", "install", runtime, "--pills", "--handoff"]);
            } else {
                h.ok(&["hooks", "uninstall", runtime]);
            }
        }
        for (runtime, file, script, original) in scripts {
            assert_eq!(h.read(file), original);
            if installing {
                has(&h.read(script), &[&format!("\"--runtime\", \"{runtime}\"")]);
            } else {
                assert!(!h.path(script).exists());
            }
        }
        for (runtime, file, _) in docs {
            let doc = parse(&h.read(file));
            let hooks = &doc["hooks"];
            let rows = match runtime {
                "cursor" => &hooks["sessionStart"],
                "zcode" => &hooks["events"]["SessionStart"],
                _ => &hooks["SessionStart"],
            };
            let mut commands = vec![];
            for row in rows.as_array().unwrap() {
                if runtime == "cursor" {
                    commands.push(row["command"].as_str().unwrap());
                } else {
                    for command in row["hooks"].as_array().unwrap() {
                        commands.push(command["command"].as_str().unwrap());
                    }
                }
            }
            let (foreign, owned) = if runtime == "zcode" {
                (
                    "pane-state",
                    h.path(".zcode/hooks/roca-handoff.sh").display().to_string(),
                )
            } else {
                let exe = h.exe().to_str().unwrap().replace('\'', "'\"'\"'");
                (
                    "pane-state session",
                    format!("'{exe}' hooks run session --runtime {runtime} --pills --handoff"),
                )
            };
            assert_eq!(
                commands.iter().filter(|c| **c == foreign).count(),
                1,
                "{runtime} {commands:?}"
            );
            assert_eq!(
                commands.iter().filter(|c| **c == owned).count(),
                usize::from(installing),
                "{runtime} {commands:?}"
            );
        }
    }
}
