use super::*;
pub(super) const CODEX: &str = ".codex/hooks.json";
pub(super) const CURSOR: &str = ".cursor/hooks.json";
pub(super) const PI: &str = ".pi/agent/extensions/roca-session.ts";
pub(super) const OPEN: &str = ".config/opencode/plugins/roca-session.js";
pub(super) const CLAUDE: &str = ".claude/settings.json";
const REG: &str = ".roca/artifacts.json";
const ADD: &[&str] = &["hooks", "install", "claude"];
const REMOVE: &[&str] = &["hooks", "uninstall", "claude"];
const PANE: &str = "bash '/opt/pane-state.sh' session";
fn count(s: &str, needle: &str, n: usize) {
    assert_eq!(s.matches(needle).count(), n, "{needle} in {s}");
}
fn once(s: &str, needle: &str) {
    count(s, needle, 1);
}
#[test]
fn TestCodexInstallKeepsForeignSessionHooks() {
    let h = Home::new();
    h.file(CODEX,json!({"hooks":{"SessionStart":[{"hooks":[{"command":"tasks-axi","timeout":10,"type":"command"}],"matcher":""},{"hooks":[{"command":PANE,"timeout":10,"type":"command"}]}]}}).to_string());
    for action in ["install", "install", "uninstall"] {
        let args = ["hooks", action, "codex", "--pills"];
        h.ok(&args[..if action == "install" { 4 } else { 3 }]);
        let doc = h.read(CODEX);
        once(&doc, PANE);
        once(&doc, "tasks-axi");
        count(
            &doc,
            "hooks run session --runtime codex --pills",
            usize::from(action == "install"),
        );
    }
}
#[test]
fn TestCodexReinstallRepointsAMovedBinary() {
    let h = Home::new();
    for exe in ["first", "moved"] {
        success(
            &h.cmd(&["hooks", "install", "codex"])
                .env("ROCA_BIN", h.path(exe))
                .output()
                .unwrap(),
        );
    }
    let d = parse(&h.read(CODEX));
    let groups = d["hooks"]["SessionStart"].as_array().unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(
        groups[0]["hooks"][0]["command"],
        format!(
            "'{}' hooks run session --runtime codex",
            h.path("moved").display()
        )
    );
}
#[test]
fn TestCursorInstallKeepsForeignSessionHooksAndSchemaVersion() {
    let h = Home::new();
    h.file(
        CURSOR,
        json!({"hooks":{"sessionStart":[{"command":PANE}]},"version":1}).to_string(),
    );
    for _ in 0..2 {
        h.ok(&["hooks", "install", "cursor", "--handoff"]);
        let d = h.read(CURSOR);
        once(&d, PANE);
        once(&d, "hooks run session --runtime cursor --handoff");
        assert_eq!(parse(&d)["version"], 1);
    }
    h.ok(&["hooks", "uninstall", "cursor"]);
    let d = h.read(CURSOR);
    once(&d, PANE);
    lacks(&d, &["hooks run session"]);
}
#[test]
fn TestCursorInstallCreatesADocumentCursorCanRead() {
    let h = Home::new();
    h.ok(&["hooks", "install", "cursor"]);
    let d = parse(&h.read(CURSOR));
    assert_eq!(d["version"], 1);
    assert_eq!(
        d["hooks"]["sessionStart"],
        json!([{"command":format!("'{}' hooks run session --runtime cursor",h.exe().display())}])
    );
}
#[test]
fn TestCodexInstallNamesTheTrustStepItCannotTake() {
    let h = Home::new();
    let codex = ["hooks", "install", "codex"];
    has(&h.warning(&codex), &["trusted"]);
    assert!(h.warning(&codex).is_empty());
    assert!(h.warning(&["hooks", "install", "cursor"]).is_empty());
}
#[test]
fn TestJSONHookWithdrawalLeavesAnUnreadableDocumentAlone() {
    let h = Home::new();
    for (r, p) in [("cursor", CURSOR), ("codex", CODEX)] {
        let before = r#"{"hooks": "operator-owned"}"#;
        h.file(p, before);
        has(
            &h.warning(&["hooks", "uninstall", r]),
            &[p, &format!("hooks run session --runtime {r}")],
        );
        assert_eq!(h.read(p), before);
    }
}
#[test]
fn TestScriptInstallLeavesForeignExtensionsAlone() {
    let h = Home::new();
    for (r, p) in [("pi", PI), ("opencode", OPEN)] {
        let other = p.replace("roca-session", "foreign");
        let text = "// installed by another tool\nexport default function () {}\n";
        h.file(&other, text);
        for _ in 0..2 {
            h.ok(&["hooks", "install", r, "--pills", "--handoff"]);
            let script = h.read(p);
            has(
                &script,
                &[
                    "\"--runtime\"",
                    &format!("\"{r}\""),
                    "\"--pills\"",
                    "\"--handoff\"",
                    h.exe().to_str().unwrap(),
                ],
            );
            assert_eq!(h.read(&other), text);
        }
        h.ok(&["hooks", "uninstall", r]);
        assert!(!h.path(p).exists());
        assert_eq!(h.read(&other), text);
    }
}
#[test]
fn TestScriptInstallWritesTheShapeEachHarnessLoads() {
    let h = Home::new();
    h.ok(&["hooks", "install", "pi"]);
    has(
        &h.read(PI),
        &[
            "export default function (pi)",
            "pi.on(\"session_start\"",
            "pi.on(\"before_agent_start\"",
        ],
    );
    h.ok(&["hooks", "install", "opencode"]);
    has(
        &h.read(OPEN),
        &[
            "export const RocaSessionContextPlugin",
            "\"experimental.chat.system.transform\"",
            "output.system.push(body)",
        ],
    );
}
#[test]
fn TestScriptInstallKeepsAnEditedScriptUntilForced() {
    let h = Home::new();
    h.ok(&["hooks", "install", "pi"]);
    let edited = h.read(PI) + "\n// operator note\n";
    h.file(PI, &edited);
    has(
        &h.warning(&["hooks", "install", "pi", "--pills"]),
        &["--force"],
    );
    assert_eq!(h.read(PI), edited);
    h.ok(&["hooks", "install", "pi", "--pills", "--force"]);
    lacks(&h.read(PI), &["operator note"]);
    has(&h.read(PI), &["--pills"]);
    assert_eq!(h.read(&format!("{PI}.roca.bak")), edited);
}
#[test]
fn TestScriptInstallRefusesAFileItDidNotWrite() {
    let h = Home::new();
    let other = "export default { id: \"someone.else\" };\n";
    h.file(OPEN, other);
    h.err(&["hooks", "install", "opencode", "--force"]);
    assert_eq!(h.read(OPEN), other);
}
#[test]
fn TestEverySessionHookCarriesTheFixedFragment() {
    let h = Home::new();
    for r in ["claude", "codex", "cursor", "zcode", "pi", "opencode"] {
        let out = success(
            &h.cmd(&[
                "hooks",
                "run",
                "session",
                "--runtime",
                r,
                "--handoff",
                "--pills",
            ])
            .env("ROCA_DB_PATH", h.path("missing/roca.db"))
            .output()
            .unwrap(),
        );
        has(
            &out,
            &[
                "roca vector query",
                "roca exec",
                "roca-semantica",
                "last resort",
            ],
        );
    }
}
#[test]
fn TestScriptInstallRefusesBeforeWritingWhenTheRegistryIsUnreadable() {
    let h = Home::new();
    h.mkdir(REG);
    h.err(&["hooks", "install", "pi", "--pills"]);
    assert!(!h.path(PI).exists());
}
#[cfg(unix)]
#[test]
fn TestClaudeHooksEditTheTargetOfASymlinkedSettingsPath() {
    let h = Home::new();
    let before = r#"{"permissions":{"allow":["Write"]}}"#;
    let target = h.file("dotfiles/claude.json", before);
    h.mkdir(".claude");
    let link = h.path(CLAUDE);
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let out = h.json(ADD);
    let backup = out["runtimes"][0]["backup"].as_str().unwrap();
    assert_eq!(fs::read_to_string(backup).unwrap(), before);
    assert_eq!(fs::read_link(&link).unwrap(), target);
    once(&h.read(CLAUDE), "hooks run claude");
    h.ok(&["hooks", "install", "claude", "--pills"]);
    let doc = h.read(CLAUDE);
    once(&doc, "hooks run claude");
    once(&doc, "hooks run session --runtime claude --pills");
    h.ok(REMOVE);
    assert_eq!(fs::read_link(&link).unwrap(), target);
    assert_eq!(parse(&h.read(CLAUDE)), parse(before));
}
#[cfg(unix)]
#[test]
fn TestClaudeHooksRefuseASymlinkWithNoRegularTarget() {
    for directory in [true, false] {
        let h = Home::new();
        let target = h.path("dotfile");
        if directory {
            h.mkdir("dotfile");
        }
        h.mkdir(".claude");
        let link = h.path(CLAUDE);
        std::os::unix::fs::symlink(&target, &link).unwrap();
        h.err(ADD);
        h.err(REMOVE);
        assert_eq!(fs::read_link(link).unwrap(), target);
        assert_eq!(target.is_dir(), directory);
        assert_eq!(target.exists(), directory);
    }
}
#[test]
fn TestClaudeHookSignsRocaStoreFromTheTranscriptIdentity() {
    let h = Home::new();
    h.file(
        "session.jsonl",
        "{\"message\":{\"role\":\"assistant\",\"model\":\"claude-sonnet-4-6\"}}\n",
    );
    let sign = |command: &str, file: &str| {
        success(&h.input(&["hooks","run","claude"],&json!({"hook_event_name":"PreToolUse","tool_name":"Bash","transcript_path":h.path(file),"tool_input":{"command":command,"timeout":5000}}).to_string()))
    };
    for (file, model) in [
        ("session.jsonl", "claude-sonnet-4-6"),
        ("missing", "unknown"),
    ] {
        let s = sign("roca store --layer handoff --content note", file);
        has(&s, &["--agent claude", &format!("--model '{model}'")]);
        once(&s, "--agent");
        once(&s, "--model");
    }
    for cmd in [
        "roca store --agent claude --model opus --layer handoff --content note",
        r#"roca store --content "a || b" --agent codex --model gpt-5"#,
        "echo 'roca store --layer handoff'",
    ] {
        assert!(sign(cmd, "session.jsonl").is_empty());
    }
    has(
        &sign(
            "roca store --layer handoff --content '--agent is documentation'",
            "session.jsonl",
        ),
        &["--agent claude"],
    );
    let s = sign(
        r#"roca store --content "a || b" --layer handoff && echo done"#,
        "session.jsonl",
    );
    once(&s, "--agent");
    once(&s, "--model");
}
#[test]
fn TestClaudeHookInstallerPreservesSettingsAndIsIdempotent() {
    let h = Home::new();
    h.file(CLAUDE, r#"{"permissions":{"allow":["Write"]}}"#);
    h.ok(ADD);
    let once = h.read(CLAUDE);
    has(&once, &["permissions", "Write", "hooks run claude"]);
    assert_eq!(h.json(ADD)["runtimes"][0]["changed"], false);
    assert_eq!(h.read(CLAUDE), once);
    h.ok(REMOVE);
    lacks(&h.read(CLAUDE), &["hooks run claude"]);
    has(&h.read(CLAUDE), &["permissions", "Write"]);
}
fn diverge(h: &Home) {
    h.ok(ADD);
    let edited = h
        .read(CLAUDE)
        .replace(h.exe().to_str().unwrap(), "operator/roca");
    h.file(CLAUDE, edited);
}
#[test]
fn TestHookCommandRegistersTheOwnedClaudeFragment() {
    let h = Home::new();
    diverge(&h);
    let a = &parse(&h.read(REG))["artifacts"][0];
    assert_eq!(a["kind"], "hook");
    assert_eq!(a["runtime"], "claude");
    assert_eq!(a["path"], json!(h.path(CLAUDE)));
    assert!(!a["installed_version"].as_str().unwrap().is_empty());
    assert_eq!(a["system_sha256"].as_str().unwrap().len(), 64);
    has(&h.warning(ADD), &["hooks install claude --force"]);
    has(&h.read(CLAUDE), &["operator/roca"]);
    h.ok(&["hooks", "install", "claude", "--force"]);
    lacks(&h.read(CLAUDE), &["operator/roca"]);
    has(&h.read(CLAUDE), &[h.exe().to_str().unwrap()]);
    h.ok(REMOVE);
    assert_eq!(parse(&h.read(REG))["artifacts"], json!([]));
}
#[test]
fn TestHookRefreshChangesOnlyItsRegisteredCommandBytes() {
    let h = Home::new();
    h.file(".roca/config.toml", "[features]\nartifact_refresh = true\n");
    success(&h.cmd(ADD).env("ROCA_BIN", "old/roca").output().unwrap());
    let entry = r#"[{"matcher":"Bash","hooks":[{"type":"command","command":"'old/roca' hooks run claude"}]}]"#;
    for before in [
        format!(r#"{{"numeric_spelling":1e3,"hooks":{{"PreToolUse":{entry}}},"tail":"  keep  "}}"#),
        format!(r#"{{"hooks":{{"PreToolUse":{entry},"PostToolUse":{entry}}}}}"#),
    ] {
        h.file(CLAUDE, &before);
        let old = h.read(REG);
        let report = h.json(&["_artifacts", "--executable", "new/roca"]);
        assert_eq!(report["refreshed"], 1, "{report}");
        assert_eq!(h.read(CLAUDE), before.replacen("old/roca", "new/roca", 1));
        h.file(REG, old);
    }
}
#[test]
fn TestADisabledHookRefreshStillReportsDivergence() {
    let h = Home::new();
    diverge(&h);
    let before = h.read(CLAUDE);
    let report = h.json(&["_artifacts", "--executable", "new/roca", "--force"]);
    assert_eq!(report["refreshed"], 0);
    assert_eq!(report["diverged"][0]["path"], json!(h.path(CLAUDE)));
    assert_eq!(h.read(CLAUDE), before);
}
#[test]
fn TestMalformedClaudeSettingsRefuseInstallAndNeverBlockWithdrawal() {
    for text in [
        "{not json",
        r#"{"hooks":"none"}"#,
        r#"{"hooks":{"PreToolUse":"none"}}"#,
    ] {
        let h = Home::new();
        h.file(CLAUDE, text);
        h.err(ADD);
        let note = h.warning(REMOVE);
        once(&note, "warning:");
        has(&note, &[CLAUDE, "hooks run claude", "PreToolUse"]);
        let note = h.warning(&["uninstall", "--keep-data"]);
        has(&note, &[CLAUDE, "PreToolUse"]);
        if !text.contains("PreToolUse") {
            has(
                &note,
                &[
                    "hooks.SessionStart",
                    "hooks run claude-pills",
                    "hooks run claude-handoff",
                ],
            );
        }
        assert_eq!(h.read(CLAUDE), text);
    }
}
fn legacy(h: &Home, broken: bool) {
    let mut v = json!({"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"'roca' hooks run claude-pills"}]},{"hooks":[{"type":"command","command":"'roca' hooks run claude-handoff"}]}]}});
    if broken {
        v["hooks"]["PreToolUse"] = "unreadable".into();
    }
    h.file(CLAUDE, v.to_string());
}
#[test]
fn TestProductUninstallWithdrawsSessionHooksWhenPreToolUseIsUnreadable() {
    let h = Home::new();
    legacy(&h, true);
    has(&h.warning(&["uninstall", "--keep-data"]), &["PreToolUse"]);
    lacks(
        &h.read(CLAUDE),
        &["hooks run claude-pills", "hooks run claude-handoff"],
    );
    assert_eq!(parse(&h.read(CLAUDE))["hooks"]["PreToolUse"], "unreadable");
}
#[test]
fn TestSessionStartHooksInstallAndUninstallAreIdempotent() {
    let h = Home::new();
    let init = json!({"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"/opt/acme pill"}]}]}});
    h.file(CLAUDE, init.to_string());
    for _ in 0..2 {
        success(
            &h.cmd(&["hooks", "install", "claude", "--pills", "--handoff"])
                .env("ROCA_BIN", "O'Brien Tools/roca")
                .output()
                .unwrap(),
        );
        let text = h.read(CLAUDE);
        once(&text, "/opt/acme pill");
        once(
            &text,
            "hooks run session --runtime claude --pills --handoff",
        );
        once(&text, "hooks run claude");
        has(&text, &["Bash", "Brien Tools"]);
        has(&h.read(REG), &["hook", "claude"]);
    }
    for _ in 0..2 {
        h.ok(REMOVE);
        assert_eq!(parse(&h.read(CLAUDE)), init);
    }
}
#[test]
fn TestBareInstallWritesTheSessionHookWithoutOptionalContext() {
    let h = Home::new();
    h.ok(ADD);
    let body = h.read(CLAUDE);
    once(&body, "hooks run session --runtime claude");
    once(&body, "hooks run claude");
    lacks(&body, &["--pills", "--handoff"]);
}
#[test]
fn TestInstallWithdrawsTheSupersededSessionEntries() {
    let h = Home::new();
    legacy(&h, false);
    h.ok(&["hooks", "install", "claude", "--pills"]);
    let d = h.read(CLAUDE);
    lacks(&d, &["hooks run claude-pills", "hooks run claude-handoff"]);
    once(&d, "hooks run session --runtime claude --pills");
}
#[test]
fn TestSessionHookInstallLeavesADivergedSigningHookAlone() {
    let h = Home::new();
    diverge(&h);
    has(
        &h.warning(&["hooks", "install", "claude", "--pills", "--handoff"]),
        &["--force"],
    );
    let d = h.read(CLAUDE);
    once(&d, "operator/roca' hooks run claude");
    once(&d, "hooks run session --runtime claude --pills --handoff");
}
#[test]
fn TestInstallRefusesMalformedClaudeHookEvents() {
    for event in ["PreToolUse", "SessionStart"] {
        let h = Home::new();
        let before = json!({"hooks":{(event):"operator-owned"}});
        h.file(CLAUDE, before.to_string());
        has(
            &h.err(&["hooks", "install", "claude", "--pills"]),
            &[CLAUDE],
        );
        assert_eq!(parse(&h.read(CLAUDE)), before);
        assert!(!h.path(REG).exists());
    }
}
#[test]
fn TestUninstallReportsEveryOwnedMarkerOnce() {
    let h = Home::new();
    let before = r#"{"hooks":{"SessionStart":"operator-owned"}}"#;
    h.file(CLAUDE, before);
    let warning = h.warning(REMOVE);
    for s in [
        "hooks run claude-pills",
        "hooks run claude-handoff",
        "hooks run session --runtime claude",
    ] {
        once(&warning, s);
    }
    assert_eq!(warning.lines().count(), 1);
    assert_eq!(h.read(CLAUDE), before);
}
