#![allow(non_snake_case)]
use super::*;
fn coverage(d: &Lab) -> Command {
    d.put(
        "scripts/cover-diff.sh",
        include_bytes!("../../scripts/cover-diff.sh"),
    );
    script(
        d,
        "bin/git",
        r#"case "$1 $2" in
'rev-parse --show-toplevel') pwd;;
'merge-base HEAD') exit 1;;
'diff --quiet') [ "$CASE" = empty ];;
'diff -U0') printf '+++ b/src/example.rs\n@@ -1 +9,3 @@\n';;
esac"#,
    );
    script(
        d,
        "bin/rustc",
        r#"case "$1" in --print) pwd;; *) echo 'host: local';; esac"#,
    );
    script(
        d,
        "bin/cargo",
        r#"echo "$RUSTFLAGS" > flags; [ "$CASE" != fail ]"#,
    );
    script(
        d,
        "bin/python3",
        r#"if [ "${2:-}" = tests/acceptance.py ];then echo "$LLVM_PROFILE_FILE" > acceptance; exit 0;fi
exec /usr/bin/python3 "$@""#,
    );
    script(
        d,
        "scripts/upgrade-gauntlet.sh",
        "echo \"$LLVM_PROFILE_FILE\" > upgrade",
    );
    script(d, "lib/rustlib/local/bin/llvm-profdata", "true");
    script(
        d,
        "lib/rustlib/local/bin/llvm-cov",
        r#"printf "SF:$PWD/src/example.rs\nDA:8,0\nDA:9,1\nDA:10,$HITS\nDA:11,1\n""#,
    );
    let mut c = isolated(d, "sh");
    c.arg("scripts/cover-diff.sh")
        .env("COVER_BASE", "base")
        .env("CASE", "cover")
        .env("HITS", "1");
    c
}
#[test]
fn TestCoverDiffNamesTheUncoveredChangedLines() {
    let d = Lab::new();
    let o = coverage(&d).env("HITS", "0").output().unwrap();
    assert!(!o.status.success());
    assert!(
        streams(&o).contains("('src/example.rs', 10)"),
        "{}",
        streams(&o)
    );
    assert!(!streams(&o).contains("rs', 8"));
    ok(coverage(&d).output().unwrap());
}

#[test]
fn TestCoverDiffNoGoChangesAndMissingBase() {
    let d = Lab::new();
    let s = ok(coverage(&d).env("CASE", "empty").output().unwrap());
    assert!(s.contains("no Rust changes"));
    let o = coverage(&d).env_remove("COVER_BASE").output().unwrap();
    assert!(!o.status.success() && streams(&o).contains("cannot find the base commit"));
}

#[test]
fn TestMakeBuildInstrumentsOnlyUnderGoCoverDir() {
    let d = Lab::new();
    ok(coverage(&d).output().unwrap());
    assert!(
        fs::read_to_string(d.join("flags"))
            .unwrap()
            .contains("instrument-coverage")
    );
    assert!(!include_str!("../../scripts/dist").contains("instrument-coverage"));
    assert!(!include_str!("../../Makefile").contains("instrument-coverage"));
}

#[test]
fn TestCoverDiffMakeTargetStopsAtFirstFailure() {
    let d = Lab::new();
    let o = coverage(&d).env("CASE", "fail").output().unwrap();
    assert!(!o.status.success());
    assert!(
        d.join("flags").exists() && !d.join("acceptance").exists() && !d.join("upgrade").exists()
    );
}

#[test]
fn TestCoverDiffAcceptanceEnvironments() {
    let d = Lab::new();
    ok(coverage(&d).output().unwrap());
    for file in ["acceptance", "upgrade"] {
        assert!(
            fs::read_to_string(d.join(file))
                .unwrap()
                .contains("%p-%m.profraw")
        );
    }
    assert!(include_str!("../acceptance.py").contains("env[\"LLVM_PROFILE_FILE\"]"));
    assert!(include_str!("../../scripts/upgrade-gauntlet.sh").contains("LLVM_PROFILE_FILE="));
}

fn make(d: &Lab, target: &str) -> Command {
    d.put("Makefile", include_bytes!("../../Makefile"));
    script(d, "bin/roca", "echo built");
    script(d, "installed", "echo installed");
    script(d, "published", "echo published");
    script(
        d,
        "bin/python3",
        r#"test "$2" = tests/upgrade.py; "$3"; "$4""#,
    );
    script(
        d,
        "bin/cargo",
        r#"case "$*" in
 *journey::TestPublishedReleaseUpdateInitSmoke) "$ROCA_PUBLISHED_BIN"; "$ROCA_BIN" ;;
 *TestE2EFederationJourney) test "$ROCA_TEST_FEDERATION_BIN" = "$HOME/installed"; echo selected ;;
 *) exit 1 ;;
esac"#,
    );
    let mut c = isolated(d, "make");
    c.args(["-s", "-o", "build", target, "VERSION=v1", "COMMIT=test"])
        .env("ROCA_BIN", d.join("installed"))
        .env("ROCA_PUBLISHED_BIN", d.join("published"));
    c
}
#[test]
fn TestMakeTargetsSelectTheirRequiredBinary() {
    let d = Lab::new();
    for target in ["upgrade-live", "e2e-smoke"] {
        let s = ok(make(&d, target).output().unwrap());
        assert_eq!(s.trim(), "published\nbuilt");
    }
    let s = ok(make(&d, "e2e-federation").output().unwrap());
    assert_eq!(s.trim(), "published\ninstalled\nselected");
}

#[test]
fn TestMakeBinPinProbe() {
    let d = Lab::new();
    let mut cmd = make(&d, "e2e-federation");
    script(&d, "installed", "echo probe");
    assert!(ok(cmd.output().unwrap()).contains("probe"));
}

#[test]
fn TestMakeE2ERequiresExplicitPublishedBinary() {
    let d = Lab::new();
    for target in ["e2e-smoke", "e2e-federation"] {
        let o = make(&d, target)
            .env_remove("ROCA_PUBLISHED_BIN")
            .output()
            .unwrap();
        assert!(!o.status.success() && streams(&o).contains("set ROCA_PUBLISHED_BIN"));
    }
}

#[test]
fn TestMakeFederationRequiresInstalledCandidate() {
    let d = Lab::new();
    for invalid in ["", "missing"] {
        let o = make(&d, "e2e-federation")
            .env("ROCA_BIN", invalid)
            .output()
            .unwrap();
        assert!(
            !o.status.success() && streams(&o).contains("set ROCA_BIN to an installed candidate")
        );
    }
}
