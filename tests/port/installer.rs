#![allow(non_snake_case)]
use super::*;
use sha2::{Digest, Sha256};
fn setup() -> Lab {
    let d = Lab::new();
    script(
        &d,
        "bin/uname",
        r#"case "$1" in -s) echo "${OS:-Linux}";; *) echo x86_64;; esac"#,
    );
    script(
        &d,
        "bin/curl",
        r#"echo "$*" >> "$HOME/calls"
while [ "$#" -gt 1 ]; do
 case "$1" in
 -o) output=$2; shift;;
 --config) cat >> "$HOME/config-input";shift;;
 esac
 shift
done
case "$1" in
 */releases/*) [ "$FAIL" != api ] || exit 6;cp "$HOME/release" "$output";;
 *) if [ "$FAIL" = asset ];then printf 000;exit 7;fi
 case "$1" in */bytes) cp "$HOME/candidate" "$output";; */sums) cp "$HOME/digest" "$output";; *) printf 404;exit 22;; esac
 printf 200;;
esac"#,
    );
    script(
        &d,
        "candidate",
        r#"case "$1" in
 --version|version) echo 'roca v9.0.0';;
 _install-bundled-plugins) if [ "$FAIL" = bundle ];then echo "placement failed" >&2;exit 1;fi
 printf companion > "$ROCA_PREFIX/roca-vector";;
 *) exit 1;;
esac"#,
    );
    let name = "roca-v9.0.0-linux-x64";
    let meta = json!({"tag_name":"v9.0.0","assets":[{"name":name,"url":"https://example.invalid/bytes"},{"name":"checksums.txt","url":"https://example.invalid/sums"}]});
    d.put("release", format!("{meta:#}"));
    d.put(
        "digest",
        format!(
            "{:x}  {name}\n",
            Sha256::digest(fs::read(d.join("candidate")).unwrap())
        ),
    );
    d
}
fn installer(d: &Lab) -> Command {
    let mut c = isolated(d, "sh");
    c.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("install.sh"))
        .env("FAIL", "")
        .env("ROCA_PREFIX", d.join("custom"))
        .env("ROCA_GITHUB_API", "https://example.invalid");
    c
}
fn refused(c: &mut Command, why: &str) -> String {
    let o = c.output().unwrap();
    let s = streams(&o);
    assert!(!o.status.success() && s.contains(why), "{s}");
    s
}
fn old(d: &Lab) -> Vec<u8> {
    script(d, "custom/roca", "echo roca v1.0.0");
    fs::read(d.join("custom/roca")).unwrap()
}
#[test]
fn TestAPrefixThatCannotBeWrittenToIsRefusedByTheInstaller() {
    let d = setup();
    d.put("custom", "occupied");
    refused(&mut installer(&d), "cannot create");
    assert!(!d.join("calls").exists());
}

#[test]
fn TestAPrefixThatExistsAndIsNotWritableIsRefusedBeforeTheDownload() {
    let d = setup();
    let p = d.join("custom");
    fs::create_dir(&p).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o500)).unwrap();
    if fs::write(p.join("probe"), "").is_err() {
        refused(&mut installer(&d), "cannot write");
        assert!(!d.join("calls").exists());
    }
    fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn TestAPlatformTheChannelDoesNotBuildForIsNamed() {
    let d = setup();
    let s = refused(installer(&d).env("OS", "SunOS"), "SunOS/x86_64");
    assert!(s.contains("linux-arm64") && s.contains("darwin-arm64"));
    assert!(!d.join("calls").exists());
}

#[test]
fn TestWindowsRecommendsWSLAndNamesNativeLimitations() {
    let d = setup();
    let s = refused(installer(&d).env("OS", "Windows_NT"), "WSL");
    assert!(s.contains("manual") && s.contains("/mnt/c"));
}

#[test]
fn TestAChannelThatDoesNotAnswerLeavesThePrefixAlone() {
    let d = setup();
    let bytes = old(&d);
    refused(installer(&d).env("FAIL", "api"), "did not answer");
    assert_eq!(fs::read(d.join("custom/roca")).unwrap(), bytes);
}

#[test]
fn TestAnUnreachableAssetEndpointNamesTheNetworkNotTheRelease() {
    let d = setup();
    let s = refused(installer(&d).env("FAIL", "asset"), "did not answer");
    assert!(!s.contains("publishes no artefact"));
    assert!(!d.join("custom/roca").exists());
}

#[test]
fn TestTheInstallerDoesNotPutTheTokenOnCurlArgv() {
    let d = setup();
    ok(installer(&d)
        .env("GITHUB_TOKEN", "fixture-marker")
        .output()
        .unwrap());
    let args = fs::read_to_string(d.join("calls")).unwrap();
    assert!(!args.contains("fixture-marker"));
    assert!(args.contains("--config -"));
    assert!(
        fs::read_to_string(d.join("config-input"))
            .unwrap()
            .contains("Bearer fixture-marker")
    );
}

#[test]
fn TestTheInstallerBuildsItsWorkdirPortably() {
    let d = setup();
    script(
        &d,
        "bin/mktemp",
        r#"test "$1" = -d; test "$2" = "$HOME/roca-install.XXXXXX"; echo "$2" > "$HOME/template";exec /usr/bin/mktemp "$@""#,
    );
    ok(installer(&d).output().unwrap());
    assert!(d.join("template").is_file());
    assert!(
        !fs::read_dir(&*d)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("roca-install."))
    );
}

#[test]
fn TestInstallerRefusesRootOverUserOwnedState() {
    let d = setup();
    d.put(".roca/config.toml", "");
    script(&d, "bin/id", "echo 0");
    script(
        &d,
        "bin/stat",
        r#"case "$*" in --version) exit 0;; *%u*) echo 501;; *) echo operator;; esac"#,
    );
    let s = refused(&mut installer(&d), "running as root");
    assert!(s.contains("Re-run as operator"));
    assert!(!d.join("calls").exists());
}

#[test]
fn TestTheInstallerResolvesAPrettyPrintedReleaseDocument() {
    let d = setup();
    ok(installer(&d).output().unwrap());
    let calls = fs::read_to_string(d.join("calls")).unwrap();
    assert!(calls.contains("example.invalid/bytes") && calls.contains("example.invalid/sums"));
    assert_eq!(
        fs::read(d.join("custom/roca")).unwrap(),
        fs::read(d.join("candidate")).unwrap()
    );
}

#[test]
fn TestTheInstallerPlacesBundledVectorBesideACustomPrefix() {
    let d = setup();
    ok(installer(&d).output().unwrap());
    assert_eq!(
        fs::read(d.join("custom/roca-vector")).unwrap(),
        b"companion"
    );
    assert!(!d.join(".local/bin/roca-vector").exists());
}

#[test]
fn TestTheInstallerUpdatesWhenAZeroByteLockIsPresent() {
    let d = setup();
    let before = old(&d);
    let lock = d.put(".roca/plugins/roca-vector/state/vector.db.index.lock", "");
    ok(installer(&d).output().unwrap());
    assert_ne!(before, fs::read(d.join("custom/roca")).unwrap());
    assert_eq!(lock.metadata().unwrap().len(), 0);
}

#[test]
fn TestIssue401LiveUpdatePreservesOperatorRide() {
    let d = setup();
    old(&d);
    let cfg=d.put(".roca/config.toml","[features]\ncron=true\n[ride.vector_delta]\ncommand='echo preserved'\ngate='after_ingest'\n");
    let bytes = fs::read(&cfg).unwrap();
    ok(installer(&d).output().unwrap());
    assert_eq!(bytes, fs::read(cfg).unwrap());
    let list = cli(&d, &["--read-only", "--json", "cron", "list"]);
    assert!(
        list["rides"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["plugin"] == "operator" && r["command"] == "echo preserved")
    );
}

#[test]
fn TestTheInstallerRestoresThePreviousBinaryWhenBundledPlacementFails() {
    let d = setup();
    let original = old(&d);
    refused(
        installer(&d).env("FAIL", "bundle"),
        "previous binary is back",
    );
    assert_eq!(fs::read(d.join("custom/roca")).unwrap(), original);
}
