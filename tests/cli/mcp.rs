use super::*;

#[test]
fn TestClaudeDesktopInstallWritesTheNativeConfig() {
    let h = Home::new();
    let path = if cfg!(target_os = "macos") {
        "Library/Application Support"
    } else if cfg!(windows) {
        "AppData/Roaming"
    } else {
        ".config"
    };
    let file = h.path(path).join("Claude/claude_desktop_config.json");
    let out = h.ok(&["mcp", "install", "claude-desktop"]);
    assert!(out.contains(file.to_str().unwrap()));
    let config = fs::read_to_string(file).unwrap();
    has(&config, &["\"mcpServers\"", "\"type\": \"stdio\""]);
    assert_eq!(
        parse(&config)["mcpServers"]["roca"]["args"],
        json!(["mcp", "serve"])
    );
}
#[test]
fn TestAConfigPathIsRefusedForMoreThanOneRuntime() {
    let h = Home::new();
    let path = h.path("not-read.json");
    for mut args in [vec!["mcp", "uninstall", "--all"], vec!["mcp", "status"]] {
        args.extend(["--config", path.to_str().unwrap()]);
        has(&h.err(&args), &["one runtime"]);
        assert!(!path.exists());
    }
}
#[test]
fn TestAConfigPathIsAcceptedForOneNamedRuntime() {
    let h = Home::new();
    let path = h.path("not-read.json");
    let name = path.to_str().unwrap();
    has(
        &h.ok(&["mcp", "status", "claude", "--config", name]),
        &["claude", name],
    );
    assert!(!path.exists());
}
fn install(h: &Home) -> Command {
    h.cmd(&[
        "mcp",
        "install",
        "claude",
        "--config",
        h.path("claude.json").to_str().unwrap(),
    ])
}
#[test]
fn TestMCPInstallDeclaresTheRunningExecutable() {
    let h = Home::new();
    let out = success(&install(&h).output().unwrap());
    assert_eq!(
        parse(&h.read("claude.json"))["mcpServers"]["roca"]["command"],
        json!(h.exe())
    );
    has(
        &out,
        &[
            "wrote MCP server \"roca\"",
            h.path("claude.json").to_str().unwrap(),
            &format!("command: {} mcp serve", h.exe().display()),
        ],
    );
}
#[test]
fn TestMCPInstallIgnoresAWhitespaceOnlyOverride() {
    let h = Home::new();
    success(&install(&h).env("ROCA_BIN", "   ").output().unwrap());
    assert_eq!(
        parse(&h.read("claude.json"))["mcpServers"]["roca"]["command"],
        json!(h.exe())
    );
}
#[test]
fn TestMCPInstallJSONNamesTheDeclaredExecutable() {
    let h = Home::new();
    let receipt = parse(&success(&install(&h).arg("--json").output().unwrap()));
    assert_eq!(receipt["executable"], json!(h.exe()));
}
const FILE: &str = ".zcode/cli/config.json";
const OWNED: &str = ".zcode/cli/config.json.roca-owned";
const LEGACY: &str = r#"{"roca":"owned-containers-v1","mcp":["mcp","mcp.servers"]}"#;
const OPERATOR: &str = r#"{"mcp":{"servers":{"roca":{"type":"stdio","command":"/opt/operator/roca-fork","args":["serve"]}}}}"#;
fn zcode(h: &Home, action: &str) -> String {
    let mut cmd = h.cmd(&[
        "mcp",
        action,
        "zcode",
        "--config",
        h.path(FILE).to_str().unwrap(),
    ]);
    if action == "install" {
        cmd.arg("--executable").arg(h.exe());
    }
    success(&cmd.output().unwrap())
}
fn original(h: &Home) -> Value {
    json!({"mcp":{"servers":{"roca":{"type":"stdio","command":h.exe(),"args":["mcp","serve"]}}}})
}
#[test]
fn TestZcodeMCPStaleClaimLeavesTheOperatorEntryAlone() {
    let h = Home::new();
    h.file(FILE, "{}\n");
    zcode(&h, "install");
    h.file(FILE, OPERATOR);
    for verb in ["install", "uninstall"] {
        has(&zcode(&h, verb), &["operator"]);
        assert_eq!(h.read(FILE), OPERATOR);
    }
}
#[test]
fn TestZcodeMCPNeverAdoptsAnUnclaimedEntry() {
    let h = Home::new();
    for body in [OPERATOR.to_owned(), original(&h).to_string()] {
        h.file(FILE, &body);
        for verb in ["install", "uninstall"] {
            zcode(&h, verb);
            assert_eq!(h.read(FILE), body);
        }
    }
}
#[test]
fn TestZcodeMCPUninstallNeverPrunesOperatorContainers() {
    let h = Home::new();
    for body in [r#"{"mcpServers":{}}"#, r#"{"mcp":{"servers":{}}}"#] {
        h.file(FILE, body);
        zcode(&h, "uninstall");
        assert_eq!(h.read(FILE), body);
    }
    h.file(FILE, "{}\n");
    zcode(&h, "install");
    let empty = json!({"mcp":{"servers":{}}});
    h.file(FILE, empty.to_string());
    zcode(&h, "install");
    zcode(&h, "uninstall");
    assert_eq!(parse(&h.read(FILE)), empty);
}
#[test]
fn TestZcodeMCPLegacyClaimUpdatesItsOwnEntry() {
    let h = Home::new();
    let mut before = original(&h);
    before["theme"] = "dark".into();
    let mut previous = before.clone();
    previous["mcp"]["servers"]["roca"]["command"] = "/old/place/roca".into();
    h.file(FILE, previous.to_string());
    h.file(OWNED, LEGACY);
    zcode(&h, "install");
    assert_eq!(parse(&h.read(FILE)), before);
    zcode(&h, "uninstall");
    assert_eq!(parse(&h.read(FILE)), json!({"theme":"dark"}));
}
#[test]
fn TestZcodeMCPLegacyClaimOnAnEditedEntryIsTheOperators() {
    let h = Home::new();
    let mut v = original(&h);
    v["mcp"]["servers"]["roca"]["command"] = "/old/place/roca".into();
    v["mcp"]["servers"]["roca"]["args"] = json!(["mcp", "serve", "--verbose"]);
    let body = v.to_string();
    h.file(FILE, &body);
    h.file(OWNED, LEGACY);
    for verb in ["install", "uninstall"] {
        zcode(&h, verb);
        assert_eq!(h.read(FILE), body);
    }
}
#[cfg(unix)]
#[test]
fn TestZcodeConcurrentMCPAndHookInstallsKeepBothClaims() {
    let h = Home::new();
    let before = json!({"theme":"dark"});
    h.file(FILE, before.to_string());
    let parallel = |action: &str| {
        std::thread::scope(|s| {
            s.spawn(|| zcode(&h, action));
            s.spawn(|| h.ok(&["hooks", action, "zcode"]));
        });
    };
    parallel("install");
    let owner = parse(&h.read(OWNED));
    for key in ["mcp", "hooks"] {
        assert!(!owner[key].as_array().unwrap().is_empty());
    }
    assert!(
        owner["claims"]["mcp.servers.roca"]
            .as_str()
            .unwrap()
            .starts_with("sha256:")
    );
    parallel("uninstall");
    assert_eq!(parse(&h.read(FILE)), before);
}
fn menu(h: &Home) -> Vec<String> {
    h.ok(&["--help"])
        .split_once("Available Commands:\n")
        .unwrap()
        .1
        .split_once("\n\n")
        .unwrap()
        .0
        .lines()
        .map(|line| {
            line.strip_prefix("  ")
                .unwrap()
                .split_once(' ')
                .unwrap()
                .0
                .to_string()
        })
        .collect()
}
#[test]
fn TestRootMenuShowsExactlyThePublicCommands() {
    let h = Home::new();
    assert_eq!(
        menu(&h),
        [
            "doctor",
            "exec",
            "explore",
            "handoff",
            "hooks",
            "ingest",
            "init",
            "layers",
            "migrate",
            "model",
            "pill",
            "playground",
            "plugin",
            "plugins",
            "query",
            "remote",
            "store",
            "uninstall",
            "update",
            "vector"
        ]
    );
    has(&h.ok(&["help", "query"]), &["roca query"]);
}
#[test]
fn TestCronAppearsInTheMenuOnlyWhenEnabled() {
    let h = Home::new();
    assert!(!menu(&h).iter().any(|name| name == "cron"));
    h.file(CONFIG, "[features]\ncron = true\n");
    assert!(menu(&h).iter().any(|name| name == "cron"));
    has(&h.ok(&["cron", "--help"]), &["roca cron"]);
}
#[test]
fn TestHiddenCommandsStillHaveHelp() {
    let h = Home::new();
    for cmd in [
        "health", "index", "login", "mcp", "models", "schema", "skill", "version",
    ] {
        let o = h.run(&[cmd, "--help"]);
        let help = success(&o) + &stderr(&o);
        assert!(!help.trim().is_empty(), "{cmd}");
    }
}
#[test]
fn TestServeLivesUnderMCP() {
    let h = Home::new();
    has(&h.ok(&["mcp", "serve", "--help"]), &["roca mcp serve"]);
    has(&h.err(&["serve"]), &["unknown command"]);
}
#[test]
fn TestSchemaRejectsUnknownArguments() {
    let h = Home::new();
    has(&h.err(&["schema", "archive-orphans"]), &["archive-orphans"]);
}
