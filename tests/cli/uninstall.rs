use super::*;
const PURGE: &[&str] = &["uninstall", "--purge"];
fn keep(h: &Home, relative: &str) -> Value {
    let sentinel = h.file(relative, "mine");
    let report = h.json(PURGE);
    assert_eq!(report["purged"], true, "{report}");
    assert_eq!(h.read(relative), "mine");
    let rows = report["kept"].as_array().unwrap();
    assert_eq!(
        rows.iter().filter(|v| v["path"] == json!(sentinel)).count(),
        1,
        "{report}"
    );
    report
}
#[test]
fn TestAWiderInventoryStillDeletesNothingOfTheOperators() {
    keep(&Home::new(), ".roca/notes-of-my-own.txt");
}
#[test]
fn TestPurgeOwnsExactLegacyProviderCredentials() {
    let h = Home::new();
    let credentials = ["codex.json", "deepseek.key", "zai.key", "xai.key"]
        .map(|f| h.file(&format!(".roca/credentials/{f}"), "legacy-secret"));
    keep(&h, ".roca/credentials/operator.txt");
    for path in credentials {
        assert!(!path.exists());
    }
}
#[test]
fn TestPurgePreservesGenericSiblingDirectoryContents() {
    keep(&Home::new(), ".roca/backups/operator.txt");
}
#[test]
fn TestPurgeRemovesTheGeneratedVectorRegistry() {
    let h = Home::new();
    let p = h.file(".roca/plugins/vector-registry.json", "{}");
    assert_eq!(h.json(PURGE)["purged"], true);
    assert!(!p.exists());
}
#[test]
fn TestPurgeReleasesAndRemovesItsLogLock() {
    let h = Home::new();
    let p = h.file(".roca/logs/.roca.lock", "");
    let report = keep(&h, ".roca/logs/operator.txt");
    assert!(!p.exists());
    assert_eq!(report["errors"], json!([]));
}
#[test]
fn TestPurgeReportsForeignLogSurvivorsOnce() {
    let h = Home::new();
    let report = keep(&h, ".roca/logs/operator.log");
    let rows = report["kept"].as_array().unwrap();
    let unique = rows
        .iter()
        .map(|r| r["path"].as_str().unwrap())
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(unique.len(), rows.len());
}
#[test]
fn TestUninstallCleansTheEmptySkillChainAndNamesEverySurvivor() {
    let h = Home::new();
    h.file(".claude.json", r#"{"model":"opus"}"#);
    h.init();
    h.ok(&["skill", "install", "claude"]);
    h.ok(&["mcp", "install", "claude"]);
    let text = h.ok(PURGE);
    assert!(!h.path(".claude/skills").exists());
    let mut dirs = vec![h.0.clone()];
    while let Some(dir) = dirs.pop() {
        for item in fs::read_dir(dir).unwrap() {
            let entry = item.unwrap();
            if entry.file_type().unwrap().is_dir() {
                dirs.push(entry.path());
            } else {
                has(&text, &[entry.path().to_str().unwrap()]);
            }
        }
    }
}
#[test]
fn TestUninstallLeavesAnUnregisteredCatalogFileAlone() {
    let h = Home::new();
    let file = ".claude/skills/roca-semantica/SKILL.md";
    let raw = "<!-- ROCA SYSTEM BEGIN -->\nan operator's SYSTEM content\n<!-- ROCA SYSTEM END -->\n<!-- ROCA USER BEGIN -->\n<!-- ROCA USER END -->\n";
    h.file(file, raw);
    h.ok(&["uninstall", "--keep-data"]);
    assert_eq!(h.read(file), raw);
}
#[test]
fn TestUnreadableRecoveryBackupDirectoryFailsTheReport() {
    let h = Home::new();
    h.file(".codex", "this path is a file");
    let out = h.run(PURGE);
    assert!(!out.status.success());
    has(
        &String::from_utf8(out.stdout).unwrap(),
        &["read recovery backups", "purged: no"],
    );
}
#[cfg(unix)]
#[test]
fn TestAFailedWithdrawalIsNotReportedAsAPurge() {
    use std::os::unix::fs::PermissionsExt;
    let h = Home::new();
    let file = h.file(
        ".codex/config.toml",
        "[mcp_servers.roca]\ncommand = \"roca\"\nargs = [\"mcp\", \"serve\"]\n",
    );
    let dir = file.parent().unwrap();
    fs::set_permissions(dir, fs::Permissions::from_mode(0o500)).unwrap();
    // A privileged runner bypasses mode bits. Supply a non-regular config there.
    if fs::write(dir.join("probe"), "").is_ok() {
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
    }
    let out = h.run(PURGE);
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(out.status.code(), Some(1));
    let body = String::from_utf8(out.stdout).unwrap();
    has(&body, &["purged: no", "withdraw roca from codex"]);
    lacks(&body, &["purged: yes"]);
}
