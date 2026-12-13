use super::*;

const RUNTIMES: &[(&str, &str)] = &[
    (
        "codex",
        r##"# The operator's Codex configuration
model = "gpt-5-codex"
approval_policy = "on-request"

[mcp_servers.some-other-server]
command = "other-binary"
args = ["--stdio"]

# A trailing comment nobody should lose
"##,
    ),
    (
        "claude",
        r##"{
  "numStartups": 42,
  "mcpServers": {
    "some-other-server": {
      "type": "stdio",
      "command": "other-binary"
    }
  },
  "theme": "dark"
}
"##,
    ),
    (
        "claude-desktop",
        r##"{
  "numStartups": 42,
  "mcpServers": {
    "some-other-server": {
      "type": "stdio",
      "command": "other-binary"
    }
  },
  "theme": "dark"
}
"##,
    ),
    (
        "opencode",
        r##"{
  // OpenCode reads JSONC, so this comment has to survive
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "some-other-server": {
      "type": "local",
      "command": ["other-binary"],
      "enabled": true
    }
  }
}
"##,
    ),
    (
        "hermes",
        r##"# Hermes configuration
runtime: hermes
mcp_servers:
  some-other-server:
    command: other-binary
    args:
      - --stdio

logging: verbose
"##,
    ),
    (
        "pi",
        r##"{
  "mcpServers": {
    "some-other-server": {
      "command": "other-binary"
    }
  }
}
"##,
    ),
    (
        "zcode",
        r##"{
  "theme": "dark",
  "mcp": {
    "servers": {
      "some-other-server": {
        "type": "stdio",
        "command": "other-binary"
      }
    }
  }
}
"##,
    ),
];
fn edit(h: &Home, op: &str, r: &str) -> Value {
    parse(&success(
        &h.cmd(&["mcp", op, r, "--config", "cfg", "--json"])
            .env("ROCA_BIN", h.exe())
            .output()
            .unwrap(),
    ))["runtimes"][0]
        .clone()
}
fn status(h: &Home, r: &str) -> Value {
    h.json(&["mcp", "status", r, "--config", "cfg"])["runtimes"][0].clone()
}
fn each(mut check: impl FnMut(&Home, &str, &str)) {
    for &(r, before) in RUNTIMES {
        let h = Home::new();
        h.file("cfg", before);
        check(&h, r, before)
    }
}
#[test]
fn TestInstallDeclaresTheStdioServerInEveryRuntime() {
    each(|h, r, before| {
        let v = edit(h, "install", r);
        assert_eq!(v["changed"], true);
        assert_eq!(
            fs::read_to_string(h.path(v["backup"].as_str().unwrap())).unwrap(),
            before
        );
        let st = status(h, r);
        assert_eq!(st["state"], "configured");
        assert_eq!(st["instance"], format!("{} mcp serve", h.exe().display()));
        lacks(&h.read("cfg"), &["url"]);
    })
}
#[test]
fn TestInstallingAndWithdrawingGivesBackTheExactPreviousBytes() {
    each(|h, r, before| {
        edit(h, "install", r);
        edit(h, "uninstall", r);
        assert_eq!(h.read("cfg"), before, "{r}");
    })
}
#[test]
fn TestJSONCWithdrawalPreservesBytesBeforeTheNextMember() {
    let h = Home::new();
    let want = "{\n  \"mcp\": {\n    // This comment belongs to the next member.\n    \"other\": {\"type\": \"local\", \"command\": [\"other\"]}\n  }\n}\n";
    h.file("cfg",want.replacen("\"mcp\": {","\"mcp\": {\"roca\": {\"type\": \"local\", \"command\": [\"roca\", \"mcp\", \"serve\"], \"enabled\": true},",1));
    edit(&h, "uninstall", "opencode");
    assert_eq!(h.read("cfg"), want);
}
#[test]
fn TestCodexEditsQuotedRocaTableHeaders() {
    let h = Home::new();
    h.file("cfg","model = \"synthetic\"\n\n[mcp_servers.\"roca\"]\ncommand = \"old-roca\"\nargs = [\"old\"]\n\n[mcp_servers.other]\ncommand = \"other\"\n");
    h.ok(&[
        "mcp",
        "install",
        "codex",
        "--config",
        "cfg",
        "--executable",
        "new-roca",
    ]);
    let installed = h.read("cfg");
    assert_eq!(
        installed.matches("roca]").count() + installed.matches("roca\"]").count(),
        1
    );
    has(
        &installed,
        &[&format!("command = {}", json!(h.path("new-roca")))],
    );
    edit(&h, "uninstall", "codex");
    assert_eq!(
        h.read("cfg"),
        "model = \"synthetic\"\n\n[mcp_servers.other]\ncommand = \"other\"\n"
    );
}
#[test]
fn TestHermesInstallsIntoEmptyServerMappings() {
    for (empty, body) in [
        (
            "",
            "\n  roca:\n    command: roca\n    args:\n      - mcp\n      - serve",
        ),
        (" {}", " {roca: {command: roca, args: [mcp, serve]}}"),
    ] {
        let config = |v: &str| {
            format!("# Hermes configuration\nruntime: hermes\nmcp_servers:{v}\nlogging: verbose\n")
        };
        let h = Home::new();
        h.file("cfg", config(empty));
        edit(&h, "install", "hermes");
        assert_eq!(
            h.read("cfg"),
            config(&body.replace("command: roca", &format!("command: {}", h.exe().display())))
        );
        assert_eq!(status(&h, "hermes")["state"], "configured");
        assert_eq!(edit(&h, "install", "hermes")["changed"], false);
        edit(&h, "uninstall", "hermes");
        assert_eq!(h.read("cfg"), config(empty));
    }
}
#[test]
fn TestTheNeighboursSurviveTheInstallation() {
    each(|h, r, before| {
        edit(h, "install", r);
        let after = h.read("cfg");
        for line in before.lines().filter(|s| !s.trim().is_empty()) {
            has(&after, &[line, "some-other-server"]);
        }
    })
}
#[test]
fn TestInstallingTwiceIsIdempotentAndWritesNothingTheSecondTime() {
    each(|h, r, _| {
        edit(h, "install", r);
        let text = h.read("cfg");
        let v = edit(h, "install", r);
        assert_eq!(v["changed"], false, "{r}");
        assert!(v["backup"].is_null());
        assert_eq!(h.read("cfg"), text);
    })
}
#[test]
fn TestInstallingCreatesTheFileWhenTheRuntimeHasNeverRun() {
    for &(r, _) in RUNTIMES {
        let h = Home::new();
        let v = edit(&h, "install", r);
        assert_eq!(v["changed"], true);
        assert!(v["backup"].is_null());
        assert_eq!(status(&h, r)["state"], "configured");
    }
}
#[test]
fn TestWithdrawingWhatWasNeverInstalledChangesNothing() {
    each(|h, r, before| {
        assert_eq!(edit(h, "uninstall", r)["changed"], false);
        assert_eq!(h.read("cfg"), before);
    })
}
#[test]
fn TestWithdrawingDoesNotCreateAConfigThatIsNotThere() {
    for &(r, _) in RUNTIMES {
        let h = Home::new();
        edit(&h, "uninstall", r);
        assert!(!h.path("cfg").exists());
    }
}
#[test]
fn TestABrokenConfigIsReportedAndNotEdited() {
    each(|h, r, _| {
        let broken = "{[ this is not valid in any of the five formats ::: }";
        h.file("cfg", broken);
        has(&h.err(&["mcp", "install", r, "--config", "cfg"]), &["cfg"]);
        assert_eq!(h.read("cfg"), broken);
        assert_eq!(status(h, r)["state"], "invalid");
    })
}
#[test]
fn TestStatusReportsAConfigThatIsNotThereWithoutCreatingIt() {
    let h = Home::new();
    assert_eq!(status(&h, "codex")["state"], "missing");
    assert!(!h.path("cfg").exists());
}
#[test]
fn TestAnUnknownRuntimeNamesTheOnesThatExist() {
    let msg = Home::new().err(&["mcp", "install", "emacs"]);
    for &(r, _) in RUNTIMES {
        has(&msg, &[r]);
    }
}
#[test]
fn TestTheExecutableWrittenIntoTheConfigIsTheOneAsked() {
    let h = Home::new();
    h.ok(&[
        "mcp",
        "install",
        "codex",
        "--config",
        "cfg",
        "--executable",
        "/opt/roca/bin/roca",
    ]);
    has(&h.read("cfg"), &["/opt/roca/bin/roca"]);
}
#[test]
fn TestWithdrawingFromAConfigWhoseServersKeyWasCreatedByInstallRestoresTheExactBytes() {
    for r in ["pi", "opencode", "claude", "claude-desktop", "zcode"] {
        let h = Home::new();
        h.file("cfg", "{}\n");
        edit(&h, "install", r);
        edit(&h, "uninstall", r);
        assert_eq!(h.read("cfg"), "{}\n");
    }
}
fn config_path(runtime: &str, env: &str, base: &str, tail: &str) {
    let h = Home::new();
    let mut cmd = h.cmd(&["mcp", "status", runtime, "--json"]);
    if !env.is_empty() {
        cmd.env(env, h.path(base));
    }
    let row = &parse(&success(&cmd.output().unwrap()))["runtimes"][0];
    assert_eq!(row["path"], json!(h.path(base).join(tail)));
}
#[test]
fn TestTheConfigPathComesFromTheHomeAndTheEnvironment() {
    for (runtime, tail) in [
        ("codex", ".codex/config.toml"),
        ("claude", ".claude.json"),
        ("opencode", ".config/opencode/opencode.json"),
        ("hermes", ".hermes/config.yaml"),
        ("pi", ".pi/agent/mcp.json"),
        ("zcode", ".zcode/cli/config.json"),
    ] {
        config_path(runtime, "", "", tail)
    }
    config_path("codex", "CODEX_HOME", "elsewhere", "config.toml");
}
#[test]
fn TestAKeyThatMerelyStartsLikeTheServersKeyIsNotRefused() {
    let h = Home::new();
    let before = "mcp_servers_legacy = { old = true }\n\n[mcp_servers.other]\ncommand = \"x\"\n";
    h.file("cfg", before);
    edit(&h, "install", "codex");
    has(&h.read("cfg"), &[before, "[mcp_servers.roca]"]);
}
#[cfg(unix)]
#[test]
fn TestTheOperatorsPermissionsSurviveAnEdit() {
    use std::os::unix::fs::PermissionsExt;
    let h = Home::new();
    let p = h.file("cfg", "[mcp_servers.other]\ncommand = \"x\"\n");
    fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
    edit(&h, "install", "codex");
    assert_eq!(fs::metadata(p).unwrap().permissions().mode() & 0o777, 0o644);
}
#[cfg(unix)]
#[test]
fn TestBackupNameStatErrorsAreReturned() {
    let h = Home::new();
    let name = "x".repeat(250);
    h.file(&name, "model = \"synthetic\"\n");
    has(
        &h.err(&["mcp", "install", "codex", "--config", &name]),
        &["inspect backup"],
    );
}
#[test]
fn TestClaudeDesktopConfigPathFollowsThePlatformLayout() {
    let tail = "Claude/claude_desktop_config.json";
    if cfg!(target_os = "macos") {
        config_path("claude-desktop", "", "Library/Application Support", tail)
    } else if cfg!(windows) {
        config_path("claude-desktop", "", "AppData/Roaming", tail);
        config_path("claude-desktop", "APPDATA", "Roaming", tail)
    } else {
        config_path("claude-desktop", "XDG_CONFIG_HOME", "cfg", tail);
        config_path("claude-desktop", "", ".config", tail)
    }
}
#[cfg(unix)]
#[test]
fn TestClaudeDesktopInstallRefusesSymlinkedConfigWithoutMutation() {
    let h = Home::new();
    let target = h.file("managed.json", "{}\n");
    std::os::unix::fs::symlink(&target, h.path("cfg")).unwrap();
    h.err(&["mcp", "install", "claude-desktop", "--config", "cfg"]);
    assert_eq!(fs::read_link(h.path("cfg")).unwrap(), target);
    assert_eq!(h.read("managed.json"), "{}\n");
    assert!(!h.path("cfg.roca.bak").exists());
}
#[test]
fn TestAFlowMappingWithOtherServersIsNotSilentlyBroken() {
    let h = Home::new();
    let text = "mcp_servers: {other: {command: theirs, args: [x]}}\n";
    h.file("cfg", text);
    let out = h.run(&[
        "mcp",
        "install",
        "hermes",
        "--config",
        "cfg",
        "--executable",
        "roca",
    ]);
    if out.status.success() {
        assert_eq!(h.read("cfg").matches("mcp_servers:").count(), 1);
        has(&h.read("cfg"), &["other:", "theirs"]);
        assert_eq!(status(&h, "hermes")["instance"], "roca mcp serve");
    } else {
        has(&failure(&out), &["mcp_servers"]);
        assert_eq!(h.read("cfg"), text);
    }
}
fn zcode_source() -> &'static str {
    RUNTIMES.iter().find(|(r, _)| *r == "zcode").unwrap().1
}
#[test]
fn TestZcodeUsesTheNestedMCPServersShape() {
    let h = Home::new();
    h.file("cfg", zcode_source());
    edit(&h, "install", "zcode");
    let doc = parse(&h.read("cfg"));
    let server = &doc["mcp"]["servers"]["roca"];
    assert_eq!(server["type"], "stdio");
    assert_eq!(server["command"], json!(h.exe()));
    assert!(doc.get("servers").is_none());
}
#[test]
fn TestZcodeConfigPathTreatsZcodeHomeAsTheRuntimeRoot() {
    config_path("zcode", "ZCODE_HOME", "elsewhere", "cli/config.json");
    config_path("zcode", "", ".zcode", "cli/config.json");
}
const CONTAINERS: &str = "{\n  \"mcp\": {\n    \"servers\": {}\n  }\n}\n";
#[test]
fn TestZcodeUninstallPrunesOnlyContainersThisInstallCreated() {
    for before in ["{}\n", "{\n  \"mcp\": {}\n}\n", CONTAINERS] {
        let h = Home::new();
        h.file("cfg", before);
        edit(&h, "install", "zcode");
        edit(&h, "uninstall", "zcode");
        assert_eq!(h.read("cfg"), before);
        assert!(!h.path("cfg.roca-owned").exists());
    }
}
#[test]
fn TestZcodeUninstallClearsStaleOwnershipBeforeOperatorContainersAppear() {
    let h = Home::new();
    h.file("cfg", "{}\n");
    edit(&h, "install", "zcode");
    h.file("cfg", "{}\n");
    assert_eq!(edit(&h, "uninstall", "zcode")["changed"], false);
    assert!(!h.path("cfg.roca-owned").exists());
    h.file("cfg", CONTAINERS);
    edit(&h, "install", "zcode");
    edit(&h, "uninstall", "zcode");
    assert_eq!(h.read("cfg"), CONTAINERS);
}
fn corrupt_sidecar(op: &str) {
    let h = Home::new();
    h.file("cfg", "{}\n");
    if op == "uninstall" {
        edit(&h, "install", "zcode");
    }
    let before = h.read("cfg");
    h.file("cfg.roca-owned", "{not-json\n");
    has(
        &h.err(&["mcp", op, "zcode", "--config", "cfg"]),
        &["cfg.roca-owned"],
    );
    assert_eq!(h.read("cfg"), before);
    assert_eq!(h.read("cfg.roca-owned"), "{not-json\n");
}
#[test]
fn TestZcodeUninstallRejectsUnreadableOwnershipBeforeEditingConfig() {
    corrupt_sidecar("uninstall");
}
#[test]
fn TestZcodeInstallRejectsUnreadableOwnershipBeforeEditingConfig() {
    corrupt_sidecar("install");
}
#[test]
fn TestZcodeReinstallPreservesMCPContainerOwnership() {
    let h = Home::new();
    h.file("cfg", "{}\n");
    edit(&h, "install", "zcode");
    h.ok(&[
        "mcp",
        "install",
        "zcode",
        "--config",
        "cfg",
        "--executable",
        "/elsewhere/roca",
    ]);
    edit(&h, "uninstall", "zcode");
    assert_eq!(parse(&h.read("cfg")), json!({}));
    edit(&h, "install", "zcode");
    h.file("cfg", "{\"mcp\":{}}\n");
    edit(&h, "install", "zcode");
    edit(&h, "uninstall", "zcode");
    assert_eq!(parse(&h.read("cfg")), json!({"mcp":{}}));
}
#[test]
fn TestZcodeStatusRejectsInvalidMCPContainers() {
    let h = Home::new();
    for cfg in [
        json!({"mcp":null}),
        json!({"mcp":[]}),
        json!({"mcp":{"servers":null}}),
        json!({"mcp":{"servers":[]}}),
    ] {
        h.file("cfg", cfg.to_string());
        assert_eq!(status(&h, "zcode")["state"], "invalid");
    }
}
#[test]
fn TestZcodeRejectsInvalidTrailingJSON() {
    let h = Home::new();
    let before = "{} trailing\n";
    h.file("cfg", before);
    h.err(&["mcp", "install", "zcode", "--config", "cfg"]);
    assert_eq!(h.read("cfg"), before);
    assert_eq!(status(&h, "zcode")["state"], "invalid");
}
#[test]
fn TestZcodeInstallLeavesNeighbouringServersAndTheme() {
    let h = Home::new();
    h.file("cfg", zcode_source());
    edit(&h, "install", "zcode");
    has(&h.read("cfg"), &["theme", "some-other-server"]);
    edit(&h, "uninstall", "zcode");
    assert_eq!(h.read("cfg"), zcode_source());
}
