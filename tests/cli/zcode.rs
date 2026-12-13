use super::*;
const FILE: &str = ".zcode/cli/config.json";
const WRAP: &str = ".zcode/hooks/roca-handoff.sh";
const OWNER: &str = ".zcode/cli/config.json.roca-owned";
const MARK: &str = "# Managed by roca hooks install zcode.";
const ADD: &[&str] = &["hooks", "install", "zcode"];
const REMOVE: &[&str] = &["hooks", "uninstall", "zcode"];
fn new(config: Value) -> Home {
    let h = Home::new();
    h.file(FILE, config.to_string());
    h
}
fn doc(h: &Home) -> Value {
    parse(&h.read(FILE))
}
fn edit_timeout(h: &Home) -> String {
    h.ok(ADD);
    let mut v = doc(h);
    v["hooks"]["events"]["SessionStart"][0]["hooks"][0]["timeoutMs"] = 9876.into();
    let after = v.to_string();
    h.file(FILE, &after);
    after
}
#[test]
fn TestZcodeHookInstallNeverChangesOperatorEnabled() {
    let before = json!({"hooks":{"enabled":false}});
    let h = new(before.clone());
    h.ok(ADD);
    assert_eq!(doc(&h)["hooks"]["enabled"], false);
    h.ok(REMOVE);
    assert_eq!(doc(&h), before);
}
#[test]
fn TestZcodeHookUninstallRemovesEnabledOnlyWhileItHoldsRocaValue() {
    let before = json!({"hooks":{"events":{}}});
    let h = new(before.clone());
    h.ok(ADD);
    h.ok(REMOVE);
    assert_eq!(doc(&h), before);
    h.ok(ADD);
    let mut v = doc(&h);
    v["hooks"]["enabled"] = false.into();
    h.file(FILE, v.to_string());
    h.ok(REMOVE);
    assert_eq!(doc(&h), json!({"hooks":{"events":{},"enabled":false}}));
}
#[test]
fn TestZcodeHookInstallRefusesUnmarkedWrapperBeforeWriting() {
    let h = Home::new();
    let operator = "#!/bin/sh\nprintf '{}\\n'\n";
    h.file(WRAP, operator);
    h.err(ADD);
    assert!(!h.path(FILE).exists());
    h.run(REMOVE);
    assert_eq!(h.read(WRAP), operator);
}
#[test]
fn TestZcodeHookEditedMarkedWrapperSurvivesInstallAndUninstall() {
    let h = new(json!({}));
    h.ok(ADD);
    let before = h.read(FILE);
    let operator = h.read(WRAP) + "# operator change\n";
    h.file(WRAP, &operator);
    h.err(ADD);
    assert_eq!(h.read(WRAP), operator);
    assert_eq!(h.read(FILE), before);
    h.ok(REMOVE);
    assert_eq!(h.read(WRAP), operator);
}
#[test]
fn TestZcodeHookUninstallKeepsWrapperReferencedByEditedEntry() {
    let h = new(json!({}));
    let edited = edit_timeout(&h);
    h.ok(REMOVE);
    assert_eq!(h.read(FILE), edited);
    assert!(h.path(WRAP).is_file());
}
#[test]
fn TestZcodeHookUninstallKeepsWrapperReferencedByOtherEvent() {
    let h = new(json!({}));
    h.ok(ADD);
    let mut d = doc(&h);
    d["hooks"]["events"]["Stop"] = json!([{"hooks":[{"type":"command","command":h.path(WRAP)}]}]);
    h.file(FILE, d.to_string());
    h.ok(REMOVE);
    assert!(h.path(WRAP).is_file());
    assert_eq!(
        doc(&h)["hooks"]["events"]["Stop"],
        d["hooks"]["events"]["Stop"]
    );
}
#[test]
fn TestZcodeHookInstallUninstallRestoresConfigWithoutHooks() {
    let h = Home::new();
    let before = "{\n  \"theme\": \"dark\"\n}\n";
    h.file(FILE, before);
    h.ok(ADD);
    h.ok(REMOVE);
    assert_eq!(h.read(FILE), before);
}
#[test]
fn TestZcodeHookEditedTimeoutSurvivesReinstallAndUninstall() {
    let h = new(json!({}));
    let edited = edit_timeout(&h);
    for action in [ADD, REMOVE] {
        h.ok(action);
        assert_eq!(h.read(FILE), edited);
    }
}
#[test]
fn TestZcodeHookUninstallKeepsOperatorEmptyGroup() {
    let before = json!({"hooks":{"events":{"SessionStart":[{"hooks":[]}]}}});
    let h = new(before.clone());
    h.ok(ADD);
    h.ok(REMOVE);
    assert_eq!(doc(&h), before);
}
#[test]
fn TestZcodeHookLegacyClaimOnExactHookIsRocas() {
    let h = new(json!({"theme":"dark"}));
    h.ok(ADD);
    h.file(OWNER,json!({"roca":"owned-containers-v1","hooks":["hooks","hooks.events","hooks.events.SessionStart"]}).to_string());
    h.ok(ADD);
    assert_eq!(
        doc(&h)["hooks"]["events"]["SessionStart"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    h.ok(REMOVE);
    assert_eq!(doc(&h), json!({"theme":"dark"}));
    assert!(!h.path(WRAP).exists());
}
#[cfg(unix)]
#[test]
fn TestZcodeHookInstallerWritesNestedSessionStartAndJSONWrapper() {
    let h = new(
        json!({"theme":"dark","hooks":{"enabled":false,"events":{"SessionStart":[{"hooks":[{"type":"command","command":"operator-hook","timeoutMs":5000}]}]}}}),
    );
    let shim = h.script(
        "bin/fake",
        r#"#!/bin/sh
[ "$1 $2 $3 $4 $5" = "hooks run session --runtime zcode" ] || exit 1
printf '%s\n' '{"additionalContext":"synthetic handoff"}'
"#,
    );
    for _ in 0..2 {
        success(&h.cmd(ADD).env("ROCA_BIN", &shim).output().unwrap());
    }
    let v = doc(&h);
    assert_eq!(v["theme"], "dark");
    assert_eq!(v["hooks"]["enabled"], false);
    assert!(v["hooks"].get("SessionStart").is_none());
    assert_eq!(
        v["hooks"]["events"]["SessionStart"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    has(&h.read(WRAP), &[MARK]);
    let invoke = || {
        parse(&success(
            &Command::new(h.path(WRAP))
                .env_clear()
                .env("HOME", &h.0)
                .current_dir(&h.0)
                .output()
                .unwrap(),
        ))
    };
    assert_eq!(invoke(), json!({"additionalContext":"synthetic handoff"}));
    h.script("bin/fake", "#!/bin/sh\nexit 1\n");
    assert_eq!(invoke(), json!({}));
    h.ok(REMOVE);
    assert!(!h.path(WRAP).exists());
    has(&h.read(FILE), &["operator-hook", "theme"]);
    lacks(&h.read(FILE), &["roca-handoff.sh"]);
}
#[test]
fn TestZcodeReinstallWithFlagsReportsTheWrapperChange() {
    let h = new(json!({"hooks":{"enabled":false}}));
    has(&h.ok(ADD), &["updated"]);
    has(
        &h.ok(&["hooks", "install", "zcode", "--pills", "--handoff"]),
        &["updated", "backup:"],
    );
    has(
        &h.read(WRAP),
        &["hooks run session --runtime zcode --pills --handoff"],
    );
}
#[test]
fn TestZcodeHookUninstallDoesNotRemoveOperatorOwnedEmptyHooks() {
    let v = json!({"hooks":{}});
    let h = new(v.clone());
    h.ok(ADD);
    h.ok(REMOVE);
    assert_eq!(doc(&h), v);
}
fn bad_owner(args: &[&str]) {
    let h = new(json!({}));
    if args == REMOVE {
        h.ok(ADD);
    }
    let config = h.read(FILE);
    let wrapper = fs::read(h.path(WRAP)).ok();
    h.file(OWNER, "{not-json\n");
    h.err(args);
    assert_eq!(h.read(FILE), config);
    assert_eq!(h.read(OWNER), "{not-json\n");
    assert_eq!(fs::read(h.path(WRAP)).ok(), wrapper);
}
#[test]
fn TestZcodeHookUninstallRejectsUnreadableOwnershipBeforeMutation() {
    bad_owner(REMOVE)
}
#[test]
fn TestZcodeHookInstallRejectsUnreadableOwnershipBeforeMutation() {
    bad_owner(ADD)
}
#[test]
fn TestZcodeHookInstallRejectsInvalidContainersBeforeWritingWrapper() {
    for broken in [
        r#"{"hooks":null}"#,
        r#"{"hooks":[]}"#,
        r#"{"hooks":{"events":null}}"#,
        r#"{"hooks":{"events":{"SessionStart":null}}}"#,
        r#"{"hooks":{"events":{"SessionStart":[null]}}}"#,
        r#"{"hooks":{"events":{"SessionStart":[{}]}}}"#,
        r#"{"hooks":{"events":{"SessionStart":[{"hooks":null}]}}}"#,
        r#"{"hooks":{"events":{"SessionStart":[{"hooks":[null]}]}}}"#,
        r#"{"hooks":{"events":{"SessionStart":[{"hooks":[{}]}]}}}"#,
        r#"{"hooks":{"events":{"SessionStart":[{"hooks":[{"type":"command","command":null,"timeoutMs":5000}]}]}}}"#,
        r#"{"hooks":{"events":{"SessionStart":[{"hooks":[{"type":"command","command":"operator-hook","timeoutMs":"bad"}]}]}}}"#,
    ] {
        let h = Home::new();
        h.file(FILE, broken);
        h.err(ADD);
        assert_eq!(h.read(FILE), broken);
        assert!(!h.path(WRAP).exists());
    }
}
#[cfg(unix)]
#[test]
fn TestZcodeHookOwnershipFailureRetainsWorkingHookWithoutFollowingSymlink() {
    let h = new(json!({}));
    let target = h.path("elsewhere");
    std::os::unix::fs::symlink(&target, h.path(OWNER)).unwrap();
    h.err(ADD);
    assert!(!target.exists());
    assert_eq!(fs::read_link(h.path(OWNER)).unwrap(), target);
    assert!(h.path(WRAP).is_file());
    assert_eq!(
        doc(&h)["hooks"]["events"]["SessionStart"][0]["hooks"][0]["command"],
        json!(h.path(WRAP))
    );
}
#[cfg(unix)]
#[test]
fn TestZcodeHookInstallRollsBackWrapperAfterConfigEditFailure() {
    use std::os::unix::fs::PermissionsExt;
    for prior in [false, true] {
        let h = Home::new();
        h.file(FILE, "{}\n");
        if prior {
            let old = format!("#!/bin/sh\n{MARK}\nprintf 'earlier wrapper\\n'\n");
            let file = h.file(WRAP, &old);
            fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
            h.file(OWNER,json!({"roca":"owned-containers-v1","claims":{"files.zcode-hook-wrapper":format!("sha256:{}",digest(&old))}}).to_string());
        }
        h.file(".zcode/cli/config.json.roca-owned.lock", "");
        let initial = fs::read(h.path(WRAP)).ok();
        let dir = h.path(".zcode/cli");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
        // Mode bits do not constrain a privileged runner. In that case cap
        // the subprocess file size so its configuration backup cannot finish.
        let privileged = fs::write(dir.join("probe"), "probe").is_ok();
        if privileged {
            h.file(FILE, json!({"operator":"x".repeat(20000)}).to_string());
        }
        let original = h.read(FILE);
        let out = if privileged {
            Command::new("/bin/sh")
                .env_clear()
                .env("HOME", &h.0)
                .env("TMPDIR", h.path("tmp"))
                .current_dir(&h.0)
                .args([
                    "-c",
                    r#"trap '' XFSZ && ulimit -f 8 && exec "$1" hooks install zcode"#,
                    "sh",
                ])
                .arg(h.exe())
                .output()
                .unwrap()
        } else {
            h.run(ADD)
        };
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        has(&failure(&out), &["config.json"]);
        assert_eq!(h.read(FILE), original);
        assert_eq!(fs::read(h.path(WRAP)).ok(), initial);
        if prior {
            assert_eq!(
                fs::metadata(h.path(WRAP)).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert!(!h.path(".zcode/hooks/roca-handoff.sh.roca.bak").exists());
    }
}
#[test]
fn TestZcodeHookReinstallPreservesContainerOwnership() {
    let h = new(json!({}));
    h.ok(ADD);
    h.file(FILE, r#"{"hooks":{"enabled":true}}"#);
    h.ok(ADD);
    h.ok(REMOVE);
    assert!(doc(&h).get("hooks").is_none());
}
#[test]
fn TestZcodeHookUninstallPreservesGroupMetadata() {
    let h = new(json!({}));
    h.ok(ADD);
    let mut v = doc(&h);
    v["hooks"]["events"]["SessionStart"][0]["matcher"] = "operator-owned".into();
    h.file(FILE, v.to_string());
    h.ok(REMOVE);
    assert_eq!(
        doc(&h)["hooks"]["events"]["SessionStart"][0],
        json!({"matcher":"operator-owned","hooks":[]})
    );
}
#[test]
fn TestZcodeHookLifecyclePreservesLargeOperatorNumbers() {
    let seq = 9007199254740993u64;
    let h = new(
        json!({"hooks":{"enabled":true,"events":{"SessionStart":[{"operatorSequence":seq,"hooks":[{"type":"command","command":"operator-hook","timeoutMs":5000}]}]}}}),
    );
    for a in [ADD, REMOVE] {
        h.ok(a);
        assert_eq!(
            doc(&h)["hooks"]["events"]["SessionStart"][0]["operatorSequence"],
            seq
        );
    }
}
