use super::*;
#[cfg(unix)]
fn propose(h: &Home) {
    h.script(".roca/plugins/roca-playground/roca-playground",r#"#!/bin/sh
case "$1" in
capabilities) echo '[{"ID":"claude-cli-provider","Proposal":{"Alert":"Claude Code is on PATH","Prompt":"Enable Claude?"}}]' ;;
probe) echo '{}' ;;
esac
"#);
    h.script("bin/claude", "#!/bin/sh\nexit 1\n");
    h.file(CONFIG, "[models]\norder = [\"ollama\"]\n");
}
#[cfg(unix)]
#[test]
fn TestFirstTTYCommandOffersOpenCapabilitiesOnceForTheBuild() {
    for tty in [true, false] {
        let h = Home::new();
        propose(&h);
        for first in [true, false] {
            let o = if tty {
                super::init::terminal(&mut h.cmd(&["plugins"]), "n\n")
            } else {
                h.run(&["query", "what changed?"])
            };
            if tty {
                success(&o);
            } else {
                has(&failure(&o), &["no Roca database"]);
            }
            assert_eq!(
                stderr(&o).contains("Claude Code is on PATH"),
                first,
                "{o:?}"
            );
            assert_eq!(stderr(&o).contains("Enable Claude?"), first && tty);
        }
    }
}
#[cfg(unix)]
#[test]
fn TestDoctorListsAnOpenProposalEvenAfterItsVersionStamp() {
    let h = Home::ready();
    propose(&h);
    h.file(
        ".roca/reconciliation.json",
        json!({"claude-cli-provider":VERSION}).to_string(),
    );
    has(
        &h.ok(&["doctor"]),
        &["open capability proposals", "Claude Code is on PATH"],
    );
}
#[test]
fn TestMigrateExecutableRefusesNewerOpsSchema() {
    let h = Home::ready();
    h.sql(CORE,"INSERT INTO memories(layer,content,origin) VALUES('project','schema guard fixture','agent')");
    let version = || h.count(OPS, "SELECT schema_version FROM plugin_schema");
    let current = version();
    h.sql(
        OPS,
        "UPDATE plugin_schema SET schema_version=schema_version-1",
    );
    let core = h.path(CORE);
    let args = ["--db-path", core.to_str().unwrap(), "migrate"];
    has(
        &h.err(&args),
        &[&format!(
            "refusing to migrate roca-ops from schema {} to {current}",
            current - 1
        )],
    );
    assert_eq!(version(), current - 1);
    success(
        &h.cmd(&args)
            .env("ROCA_ALLOW_HOME_MIGRATE", "1")
            .output()
            .unwrap(),
    );
    assert_eq!(version(), current);
}
