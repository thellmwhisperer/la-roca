use super::*;
use crate::ingest::test_home::Home;

fn decode(root: &str, name: &str) -> Option<String> {
    project_from_dir(
        name,
        &workspace_roots([root].into_iter(), Path::new("/home")),
    )
}
fn build(h: &Home, config: &str, export: Option<&str>) -> Result<Plan, String> {
    Plan::build(
        &h.0,
        toml::Value::Table(config.parse().unwrap()),
        export,
        "macos",
        |_| None,
    )
}
fn scan(h: &Home) -> Plan {
    build(h, "", None).unwrap()
}
fn resolve(
    platform: &str,
    home: &str,
    vars: &[(&str, &str)],
    cfg: &str,
) -> BTreeMap<String, PathBuf> {
    roots(
        Path::new(home),
        &toml::Value::Table(format!("[defaults]\n{cfg}").parse().unwrap()),
        platform,
        |k| {
            vars.iter()
                .find(|(key, _)| *key == k)
                .map(|(_, v)| v.to_string())
        },
    )
}
const MAC: &str = "/synthetic/mac-home";
const LINUX: &str = "/synthetic/linux-home";
const ID: &str = "99999999-8888-7777-6666-555555555555";
#[test]
fn TestClaudePathEncodingReplacesEveryNonAlphanumericCharacter() {
    for (raw, want) in [
        ("/sample/op/.treehouse/demo", "-sample-op--treehouse-demo"),
        (
            "/vol/work/Here comes the sun",
            "-vol-work-Here-comes-the-sun",
        ),
        (r"C:\sample\op\demo", "C--sample-op-demo"),
    ] {
        assert_eq!(encode(raw), want)
    }
}
#[test]
fn TestADirectoryNameThatIsNotAnEncodedPathIsTheProject() {
    assert_eq!(decode("", "la-roca").as_deref(), Some("la-roca"));
}
#[test]
fn TestAnEncodedAbsolutePathDecodesAgainstTheConfiguredRoot() {
    assert_eq!(decode("/w", "-w-demo").as_deref(), Some("demo"));
}
#[test]
fn TestAnEncodedPathNoRootExplainsIsAmbiguous() {
    assert!(decode("/x", "-w-otro-sitio-demo").is_none());
}
#[test]
fn TestTheLongestRootWins() {
    assert_eq!(
        project_from_dir(
            "-w-teams-alpha-demo",
            &["/w".into(), "/w/teams/alpha".into()]
        )
        .as_deref(),
        Some("demo")
    );
}
#[test]
fn TestAWindowsRootDecodesItsOwnEncoding() {
    for dir in ["C--Users-ale-code-demo", "c--users-ale-code-demo"] {
        assert_eq!(decode(r"C:\Users\ale\code", dir).as_deref(), Some("demo"));
    }
}
#[test]
fn TestAWorkspaceRootCrossingMntCDecodesBothSpellings() {
    for root in [r"C:\People\ale\code", "/mnt/c/People/ale/code"] {
        for dir in ["C--People-ale-code-demo", "-mnt-c-People-ale-code-demo"] {
            assert_eq!(decode(root, dir).as_deref(), Some("demo"));
        }
    }
}
#[test]
fn TestARootThatDecodesToAnotherEncodedPathIsNotAProject() {
    assert!(decode("/", "--w-demo").is_none());
}
#[test]
fn TestWorkspaceRootsAreCanonicalizedAndDeduplicated() {
    assert_eq!(
        workspace_roots(
            [" /w ", "/w", "/w/", "", "/x"].into_iter(),
            Path::new("/home")
        ),
        ["/w", "/x"]
    );
}
#[test]
fn TestProjectFromCwdIsItsLastSegmentInEitherSyntax() {
    for cwd in [
        "/w/demo",
        "/w/demo/",
        r"C:\Users\ale\demo",
        "/mnt/c/code/demo",
        "",
        "/",
    ] {
        assert_eq!(base(cwd), if cwd.len() < 2 { "" } else { "demo" });
    }
}
#[test]
fn TestProjectFromMetadataCwdIgnoresTheVendorsSessionRoot() {
    assert_eq!(metadata_project("/sessions/abc123"), "");
    assert_eq!(metadata_project("/w/sessions/demo"), "demo");
}
#[test]
fn TestProjectFromPathDecodesTheDirectoryTheFileLivesIn() {
    let p = Path::new("/fixture/u/.claude/projects/-w-demo/session.jsonl");
    assert_eq!(
        claude_project(p.parent().unwrap(), &["/w".into()], &Value::Null),
        "demo"
    );
}
#[test]
fn TestFirstClaudeCwdReadsUntilTheFirstCwd() {
    let data = format!(
        "{}{}\n",
        "{\"type\":\"user\",\"message\":{\"content\":\"no cwd\"}}\n".repeat(130),
        r#"{"type":"user","cwd":"/w/demo","message":{"content":"x"}}"#
    );
    assert_eq!(
        first_claude_cwd(data.as_bytes()).as_deref(),
        Some("/w/demo")
    );
}
#[test]
fn TestFirstClaudeCwdReportsNoCwd() {
    assert!(first_claude_cwd(br#"{"type":"user","message":{"content":"x"}}"#.as_slice()).is_none());
}
#[test]
fn TestFirstClaudeCwdStopsAtTheFirstUsableRecord() {
    struct Single(Option<&'static [u8]>);
    impl std::io::Read for Single {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let s = self.0.take().expect("read past the first usable record");
            buf[..s.len()].copy_from_slice(s);
            Ok(s.len())
        }
    }
    let reader=Single(Some(b"{\"type\":\"user\",\"cwd\":\"/w/.treehouse/Here comes the sun\",\"message\":{\"content\":\"x\"}}\n"));
    assert_eq!(
        first_claude_cwd(std::io::BufReader::new(reader)).as_deref(),
        Some("/w/.treehouse/Here comes the sun")
    );
}
#[test]
fn TestRootsOnMacOS() {
    let r = resolve("macos", MAC, &[], "");
    for (k, p) in [
        ("claude_projects", ".claude/projects"),
        ("claude_project_config", ".claude.json"),
        (
            "claude_desktop_sessions",
            "Library/Application Support/Claude/claude-code-sessions",
        ),
        (
            "cowork_sessions",
            "Library/Application Support/Claude/local-agent-mode-sessions",
        ),
        ("codex_root", ".codex"),
        ("codex_sessions", ".codex/sessions"),
        ("opencode_db", ".local/share/opencode/opencode.db"),
        (
            "opencode_telegram_bot_logs",
            "Library/Application Support/opencode-telegram-bot/logs",
        ),
        ("zcode_db", ".zcode/cli/db/db.sqlite"),
        ("zcode_memories", ".zcode/cli/memories"),
        ("pi_root", ".pi"),
        ("pi_sessions", ".pi/agent/sessions"),
        ("hermes_home", ".hermes"),
        ("hermes_db", ".hermes/state.db"),
        (
            "legacy_store_db",
            concat!(".roca", "-", "madre", "/roca.db"),
        ),
        ("grok_sessions", ".grok/sessions"),
        ("grok_memtrace", ".grok/memtrace"),
        ("grok_memory_v2", ".grok/memory-v2"),
    ] {
        assert_eq!(r[k], Path::new(MAC).join(p));
    }
}
#[test]
fn TestRootsOnLinuxFollowTheXDGDirectories() {
    let vars = [
        ("XDG_CONFIG_HOME", "/synthetic/linux-home/cfg"),
        ("XDG_DATA_HOME", "/synthetic/linux-home/data"),
    ];
    for (env, cfg, data) in [
        ([].as_slice(), ".config", ".local/share"),
        (vars.as_slice(), "cfg", "data"),
    ] {
        let r = resolve("linux", LINUX, env, "");
        assert_eq!(
            r["claude_desktop_sessions"],
            Path::new(LINUX)
                .join(cfg)
                .join("Claude/claude-code-sessions")
        );
        assert_eq!(
            r["opencode_db"],
            Path::new(LINUX).join(data).join("opencode/opencode.db")
        );
        assert_eq!(
            r["opencode_telegram_bot_logs"],
            Path::new(LINUX)
                .join(cfg)
                .join("opencode-telegram-bot/logs")
        );
    }
}
const ZENV: [(&str, &str); 2] = [
    ("ZCODE_STORAGE_DIR", "/synthetic/volume/zcode"),
    ("ZCODE_DB_PATH", "/from/the/environment.sqlite"),
];
#[test]
fn TestZCodeDatabasePathPrecedence() {
    assert_eq!(
        resolve("macos", MAC, &ZENV[..1], "")["zcode_db"],
        Path::new("/synthetic/volume/zcode/cli/db/db.sqlite")
    );
    assert_eq!(
        resolve(
            "macos",
            MAC,
            &ZENV,
            "zcode_db_path='/declared/by/the/operator.sqlite'"
        )["zcode_db"],
        Path::new("/declared/by/the/operator.sqlite")
    );
}
#[test]
fn TestZCodeMemoriesFollowStorageDirNotTheDatabaseOverride() {
    assert_eq!(
        resolve("macos", MAC, &ZENV, "")["zcode_memories"],
        Path::new("/synthetic/volume/zcode/cli/memories")
    );
}
#[test]
fn TestGrokSessionsFollowTheEnvironment() {
    let r = resolve(
        "linux",
        LINUX,
        &[(
            "GROK_SESSIONS_ROOT",
            "/synthetic/linux-home/data/grok-sessions",
        )],
        "",
    );
    assert_eq!(
        r["grok_sessions"],
        Path::new("/synthetic/linux-home/data/grok-sessions")
    );
    assert_eq!(
        r["grok_memory_v2"],
        Path::new("/synthetic/linux-home/.grok/memory-v2")
    );
}
#[test]
fn TestRootsOnWindowsUseItsOwnSeparatorAndItsOwnVariables() {
    let r = resolve(
        "windows",
        r"C:\Users\ale",
        &[
            ("APPDATA", r"C:\Users\ale\AppData\Roaming"),
            ("LOCALAPPDATA", r"C:\Users\ale\AppData\Local"),
        ],
        "",
    );
    for (k, p) in [
        ("claude_projects", r".claude\projects"),
        (
            "claude_desktop_sessions",
            r"AppData\Roaming\Claude\claude-code-sessions",
        ),
        ("opencode_db", r"AppData\Local\opencode\opencode.db"),
        (
            "opencode_telegram_bot_logs",
            r"AppData\Roaming\opencode-telegram-bot\logs",
        ),
        ("hermes_home", ".hermes"),
        ("hermes_db", r".hermes\state.db"),
    ] {
        assert_eq!(r[k], PathBuf::from(format!(r"C:\Users\ale\{p}")));
    }
}
#[test]
fn TestUnderWSLTheAgentRootsStayLinuxAndTheWorkspaceCrossesTheMount() {
    let r = resolve(
        "linux",
        "/fixture/ale",
        &[("WSL_DISTRO_NAME", "Ubuntu")],
        "",
    );
    assert_eq!(
        r["claude_projects"],
        Path::new("/fixture/ale/.claude/projects")
    );
    let w = workspace_roots(
        ["/mnt/c/People/ale/code"].into_iter(),
        Path::new("/fixture/ale"),
    );
    assert_eq!(w, ["/mnt/c/People/ale/code"]);
    assert_eq!(
        project_from_dir("C--People-ale-code-demo", &w).as_deref(),
        Some("demo")
    );
}
#[test]
fn TestWhatTheOperatorDeclaresWinsOverThePlatformDefault() {
    let r = resolve(
        "macos",
        MAC,
        &[("CODEX_ROOT", "/from/the/environment")],
        "codex_root='/declared/by/the/operator'",
    );
    assert_eq!(r["codex_root"], Path::new("/declared/by/the/operator"));
    assert_eq!(
        r["codex_sessions"],
        Path::new("/declared/by/the/operator/sessions")
    );
}
#[test]
fn TestTheEnvironmentWinsOverThePlatformDefault() {
    let r = resolve(
        "macos",
        MAC,
        &[
            ("CLAUDE_PROJECTS_ROOT", "/elsewhere/projects"),
            ("HERMES_DB_PATH", "/elsewhere/state.db"),
            ("OPENCODE_TELEGRAM_BOT_LOGS", "/elsewhere/bot-logs"),
        ],
        "",
    );
    assert_eq!(r["claude_projects"], Path::new("/elsewhere/projects"));
    assert_eq!(r["hermes_db"], Path::new("/elsewhere/state.db"));
    assert_eq!(
        r["opencode_telegram_bot_logs"],
        Path::new("/elsewhere/bot-logs")
    );
}
#[test]
fn TestHermesHomeOverrideMovesTheDefaultDatabase() {
    let r = resolve("macos", MAC, &[("HERMES_HOME", "/moved/hermes")], "");
    assert_eq!(r["hermes_home"], Path::new("/moved/hermes"));
    assert_eq!(r["hermes_db"], Path::new("/moved/hermes/state.db"));
}
#[test]
fn TestATildeInADeclaredRootIsExpandedAgainstTheDeclaredHome() {
    assert_eq!(
        resolve("linux", LINUX, &[], "pi_sessions_root='~/sessions/pi'")["pi_sessions"],
        Path::new("/synthetic/linux-home/sessions/pi")
    );
}
#[test]
fn TestAnExplicitExportPathIsScopedToOneInvocationAndDetectedByShape() {
    let h = Home::new();
    for (fixture, key) in [
        ("anthropic-export", "claude_export"),
        ("openai-export-v1", "chatgpt_export"),
        ("openai-export-sharded", "chatgpt_export"),
    ] {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/ingest/testdata")
            .join(fixture);
        let plan = build(&h, "", dir.to_str()).unwrap();
        assert_eq!(plan.roots[key], dir);
        for k in ["claude_export", "chatgpt_export"] {
            assert!(!scan(&h).roots.contains_key(k));
            assert_eq!(plan.roots.contains_key(k), k == key);
        }
    }
}
#[test]
fn TestADirectoryWithNeitherExportShapeIsRefusedNamingBothOfThem() {
    let h = Home::new();
    for path in [
        &h.0,
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ingest/testdata"),
    ] {
        let e = build(&h, "", path.to_str()).err().unwrap();
        assert!(e.contains("memories.json") && e.contains("conversations-*.json"));
    }
}
#[test]
fn TestDetectedAgentsFollowExistingStores() {
    let h = Home::new();
    let plan = scan(&h);
    assert!(plan.detected.is_empty());
    for k in [
        "claude_projects",
        "claude_desktop_sessions",
        "cowork_sessions",
        "codex_root",
        "pi_sessions",
        "grok_sessions",
    ] {
        fs::create_dir_all(&plan.roots[k]).unwrap();
    }
    for k in ["opencode_db", "zcode_db", "hermes_db"] {
        h.file(
            plan.roots[k].strip_prefix(&h.0).unwrap().to_str().unwrap(),
            "",
        );
    }
    assert_eq!(
        scan(&h).detected,
        [
            "claude",
            "claude-desktop",
            "cowork",
            "codex",
            "opencode",
            "zcode",
            "pi",
            "hermes",
            "grok"
        ]
    );
    fs::remove_dir(&plan.roots["cowork_sessions"]).unwrap();
    assert!(!scan(&h).detected.contains(&"cowork"));
}
#[test]
fn TestWorkspaceRootsResolveSessionIdentityWithoutBecomingContent() {
    let h = Home::new();
    let w = h.0.join("work");
    h.file("work/demo/AGENTS.md", "local");
    let path = h.file(
        &format!(
            ".claude/projects/{}/{ID}.jsonl",
            encode(&w.join("demo").to_string_lossy())
        ),
        "{}",
    );
    let p = build(
        &h,
        &format!("[defaults]\nworkspace_roots=['{}']", w.display()),
        None,
    )
    .unwrap();
    assert!(!p.scanned.contains_key("config_files"));
    assert_eq!(p.targets.len(), 1);
    assert_eq!(p.targets[0].path, path);
    assert_eq!(p.targets[0].project, "demo");
}
#[test]
fn TestTheLocalBinaryRunnerIsNeverIngested() {
    let h = Home::new();
    let path = h.file(
        &format!(
            ".claude/projects/{}/{ID}.jsonl",
            encode(&h.0.join(".roca/runner").to_string_lossy())
        ),
        "{}",
    );
    let plan = scan(&h);
    assert!(plan.targets.is_empty());
    assert_eq!(plan.excluded.len(), 1);
    assert_eq!(plan.excluded[0].path, path);
    assert!(plan.warnings.is_empty());
}
#[test]
fn TestGrokSessionsDecodeTheirProjectAndTheRunnerIsExcluded() {
    let h = Home::new();
    let runner =
        h.0.join(".roca/runner")
            .to_string_lossy()
            .replace('/', "%2f");
    for dir in [&runner, "%2Fw%2Fdemo"] {
        let base = format!(".grok/sessions/{dir}/{ID}");
        h.file(
            &format!("{base}/summary.json"),
            r#"{"info":{"id":"grok-fixture-1","cwd":"/w/demo"}}"#,
        );
        h.file(&format!("{base}/updates.jsonl"),r#"{"method":"session/update","params":{"sessionId":"grok-fixture-1","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"synthetic question"},"_meta":{"promptIndex":1}}},"timestamp":1785592800}"#);
    }
    let plan = scan(&h);
    let t = plan
        .targets
        .iter()
        .find(|t| t.kind == "grok_session")
        .unwrap();
    assert_eq!(t.project, "demo");
    assert!(t.path.ends_with(format!("{ID}/updates.jsonl")));
    assert!(
        plan.targets
            .iter()
            .any(|x| x.path == t.path.with_file_name("summary.json"))
    );
    assert!(
        plan.excluded
            .iter()
            .any(|x| x.path.to_string_lossy().contains("runner"))
    );
    assert!(plan.warnings.is_empty());
}
#[test]
fn TestPiScanAccountsForTheCompleteStore() {
    let h = Home::new();
    let files = [
        "agent/sessions/--synthetic-beacon--/root.jsonl",
        "agent/sessions/--synthetic-beacon--/parent/task/run-0/session.jsonl",
        "agent/legacy.jsonl",
        "agent/run-history.jsonl",
        "agent/missions/index/synthetic.json",
        "agent/prompts/synthetic.md",
        "agent/skills/synthetic/SKILL.md",
        "agent/settings.json",
        "agent/npm/node_modules/synthetic/index.js",
        "agent/pi-crash.log",
    ];
    for f in files {
        h.file(&format!(".pi/{f}"), "session");
    }
    let plan = scan(&h);
    assert_eq!(plan.scanned["pi_files"], files.len());
    assert_eq!(plan.scanned["pi_session_files"], 3);
    assert_eq!(plan.targets.iter().filter(|t| t.agent == "pi").count(), 3);
    assert_eq!(plan.excluded.len(), files.len() - 3);
    assert!(plan.excluded.iter().all(|t| !t.reason.is_empty()));
    for why in [
        "Pi runtime and package file",
        "Pi configuration file",
        "Pi runtime log",
        "Pi mission index metadata",
    ] {
        assert!(plan.excluded.iter().any(|t| t.reason == why));
    }
}
#[test]
fn TestPiScanReportsTraversalFailures() {
    let h = Home::new();
    let p = Plan::build(
        &h.0,
        toml::Value::Table(Default::default()),
        None,
        "linux",
        |k| (k == "PI_ROOT").then(|| "synthetic\0pi-root".into()),
    )
    .unwrap();
    assert_eq!(p.warnings.len(), 1);
    assert!(p.warnings[0].contains("Pi root cannot be read"));
}
#[test]
fn TestRemoteSourceRootsIgnoreHubEnvironmentOverrides() {
    let h = Home::new();
    let mirror = Home::new();
    let cfg = format!(
        "[[sources.remote]]\nmachine='mini'\nroot='{}'",
        mirror.0.display()
    );
    let local = h.file(
        "custom-claude-projects/demo/99999999-8888-7777-6666-555555555555.jsonl",
        "{}",
    );
    let remote = mirror.file(
        ".claude/projects/demo/99999999-8888-7777-6666-555555555555.jsonl",
        "{}",
    );
    let codex = mirror.file(".codex/sessions/run.jsonl", "{}");
    let p = Plan::build(
        &h.0,
        toml::Value::Table(cfg.parse().unwrap()),
        None,
        "linux",
        |k| match k {
            "CLAUDE_PROJECTS_ROOT" => Some(
                h.0.join("custom-claude-projects")
                    .to_string_lossy()
                    .to_string(),
            ),
            "CODEX_ROOT" => Some(h.0.join("custom-codex").to_string_lossy().to_string()),
            _ => None,
        },
    )
    .unwrap();
    assert_eq!(
        p.roots["claude_projects"],
        h.0.join("custom-claude-projects")
    );
    assert_eq!(p.roots["codex_root"], h.0.join("custom-codex"));
    assert!(p.targets.iter().any(|x| x.path == local && !x.remote));
    for t in [remote, codex] {
        assert!(
            p.targets
                .iter()
                .any(|x| x.path == t && x.machine == "mini" && x.remote)
        );
    }
}

#[test]
fn TestDeclaredChatGPTExportDiagnosesEveryDeclarationItCannotRead() {
    let h = Home::new();
    let empty = h.0.join("empty");
    fs::create_dir(&empty).unwrap();
    for (root, why) in [
        (empty.clone(), "unrecognized OpenAI export layout"),
        (empty.join("never-extracted"), "cannot be read"),
    ] {
        let mut p = scan(&h);
        p.roots.insert("chatgpt_export".into(), root.clone());
        p.scan(&h.0);
        assert_eq!(p.warnings.len(), 1);
        assert!(p.warnings[0].contains(why) && p.warnings[0].contains(root.to_str().unwrap()));
    }
}

#[test]
fn TestCursorWorkspaceScanTargetsOnlyStateDatabases() {
    let h = Home::new();
    let workspace = "Library/Application Support/Cursor/User/workspaceStorage/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    for name in [
        "state.vscdb",
        "state.vscdb-wal",
        "state.vscdb-shm",
        "workspace.json",
    ] {
        h.file(&format!("{workspace}/{name}"), "synthetic");
    }
    let p = scan(&h);
    assert_eq!(p.targets.len(), 1);
    assert_eq!(p.targets[0].path, h.0.join(workspace).join("state.vscdb"));
    assert_eq!(p.scanned["cursor_database_files"], 1);
    assert_eq!(p.detected, ["cursor"]);
}
#[test]
fn TestCursorStoreScanTargetsOnlyStoreDatabasesAndPairsMeta() {
    let h = Home::new();
    let id = "11111111-aaaa-7bbb-8ccc-222222222222";
    let root = format!(".cursor/chats/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/{id}");
    for name in [
        "store.db",
        "store.db-wal",
        "store.db-shm",
        "meta.json",
        "prompt_history.json",
    ] {
        h.file(&format!("{root}/{name}"), "synthetic");
    }
    let p = scan(&h);
    assert_eq!(p.targets.len(), 1);
    let t = &p.targets[0];
    assert_eq!(t.filename(), "store.db");
    assert!(t.path.parent().unwrap().ends_with(id));
    assert_eq!(p.scanned["cursor_store_files"], 1);
    assert_eq!(p.detected, ["cursor"]);
    let before = t.fingerprint("digest").unwrap();
    h.file(&format!("{root}/meta.json"), "new sidecar");
    assert_ne!(t.fingerprint("digest").unwrap(), before);
}

fn contribution(paths: &[&str]) -> roca::parser_registry::Registration {
    roca::parser_registry::Registration {
        name: "nova",
        harness: "Nova",
        agent: "nova",
        destination: roca::parser_registry::CORPUS,
        locations: paths.iter().map(|p| p.to_string()).collect(),
        harvest_locations: vec![],
    }
}
#[test]
fn TestRegisteredParserLocationsFeedTheIngestPlan() {
    let h = Home::new();
    let wanted = h.file(
        ".nova/sessions/nested/kept.source",
        "synthetic-nova-session",
    );
    h.file(".nova/sessions/foreign.source", "another agent");
    let route = contribution(&[".nova/sessions"]);
    let mut plan = Plan::default();
    plan.contribute(&h.0, &route);
    assert_eq!(plan.targets.len(), 2);
    let mut claimed = vec![];
    let mut excluded = 0;
    for t in &plan.targets {
        assert_eq!((t.kind, t.agent), ("nova", "nova"));
        match route
            .parse_if(
                &fs::read(&t.path).unwrap(),
                |data| String::from_utf8_lossy(data).contains("synthetic-nova-session"),
                |_| Ok(Session::new("synthetic-nova", "nova")),
            )
            .unwrap()
        {
            Some(session) => {
                assert_eq!(session.id, "synthetic-nova");
                claimed.push(t.path.clone())
            }
            None => excluded += 1,
        }
    }
    assert_eq!(claimed, [wanted]);
    assert_eq!(excluded, 1);
    assert_eq!(plan.scanned["nova_files"], 2);
    assert!(plan.detected.contains(&"nova"));
    assert!(plan.warnings.is_empty());
}
#[test]
fn TestContributedLocationsStayInsideTheirDeclaredStore() {
    let h = Home::new();
    h.file("unrelated.source", "synthetic-nova-session");
    fs::create_dir_all(h.0.join(".nova/empty")).unwrap();
    for (location, warn) in [
        ("", true),
        (".", true),
        ("../..", true),
        ("/", true),
        (".nova/sessions", false),
        (".nova/empty", false),
    ] {
        let mut plan = Plan::default();
        plan.contribute(&h.0, &contribution(&[location]));
        assert!(plan.targets.is_empty());
        assert_eq!(plan.scanned["nova_files"], 0);
        assert_eq!(!plan.warnings.is_empty(), warn, "{location}");
    }
}
#[test]
fn TestContributedRelativeLocationWithoutHomeIsReported() {
    let mut plan = Plan::default();
    plan.contribute(Path::new(""), &contribution(&[".nova/sessions"]));
    assert_eq!(plan.scanned["nova_files"], 0);
    assert_eq!(plan.warnings.len(), 1);
}
