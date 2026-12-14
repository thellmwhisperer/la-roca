#![allow(non_snake_case)]
use super::*;
use sha2::{Digest, Sha256};
fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}
fn script_cmd(d: &Lab, file: &str) -> Command {
    let mut c = isolated(d, "bash");
    c.arg(root().join("scripts").join(file))
        .env("COPYFILE_DISABLE", "1");
    c
}
fn required(raw: &str, parts: &[&str]) {
    for p in parts {
        assert!(raw.contains(p), "missing {p} in {raw}")
    }
}
fn ordered(raw: &str, parts: &[&str]) {
    let mut tail = raw;
    for p in parts {
        tail = tail
            .split_once(p)
            .unwrap_or_else(|| panic!("missing {p}"))
            .1;
    }
}
fn dragon(d: &Lab, path: &str, rule: &str) -> Result<usize, String> {
    d.put(path, "retired");
    d.put(
        ".slop/dragons/sample.yaml",
        format!("id: sample\nstatus: removed\nforbid:\n  {rule}\n"),
    );
    for args in [vec!["init", "-q"], vec!["add", "--", path]] {
        ok(isolated(d, "git").args(args).output().unwrap());
    }
    super::dragons::check(d)
}
#[test]
fn TestRemovedDragons() {
    let records = super::dragons::check(root()).unwrap();
    assert!(records > 0);
}

#[test]
fn TestGateScopeAndRemovedForbid() {
    for (path, pass) in [("src/old.rs", false), ("tests/old.rs", true)] {
        let d = Lab::new();
        let o = dragon(&d, path, "paths: ['src/**']");
        assert_eq!(o.is_ok(), pass, "{o:?}");
    }
    let d = Lab::new();
    let o = dragon(&d, "src/a.rs", "strings: ['']");
    assert!(o.unwrap_err().contains("empty forbid"));
    // Block lists, double-quoted escapes and globs read like the registry.
    let d = Lab::new();
    let o = dragon(&d, "src/a/b.rs", "paths:\n    - \"src/*/b.rs\"");
    assert!(o.unwrap_err().contains("forbidden path src/a/b.rs"));
    let d = Lab::new();
    let o = dragon(&d, "src/a/b.rs", "paths:\n    - \"src/*.rs\"");
    assert!(o.is_ok(), "{o:?}");
    let d = Lab::new();
    let o = dragon(
        &d,
        "src/a.rs",
        "symbols: []\n  strings:\n    - \"re\\u0074ired\"",
    );
    assert!(o.unwrap_err().contains("forbidden content in src/a.rs"));
}

#[test]
fn TestScopedPublishedBinaryForbid() {
    for (path, pass) in [
        ("scripts/publish.sh", false),
        ("scripts/notes.md", true),
        ("src/tool.rs", true),
    ] {
        let d = Lab::new();
        let o = dragon(&d, path, "strings: ['scripts/**.sh::retired']");
        assert_eq!(o.is_ok(), pass, "{o:?}");
    }
}

#[test]
fn TestReleaseLaneArchivePreservesActualArtifactSetAndModes() {
    let d = Lab::new();
    script(&d, "lane/roca-tool", "true");
    d.put("lane/roca-vector.tgz", "data");
    d.put("lane/unrelated", "no");
    ok(script_cmd(&d, "archive-release-lane.sh")
        .args(["lane", "out/release.tgz"])
        .output()
        .unwrap());
    ok(isolated(&d, "tar")
        .args(["-C", "out", "-xzf", "out/release.tgz"])
        .output()
        .unwrap());
    assert_eq!(fs::read_dir(d.join("out")).unwrap().count(), 3);
    assert_eq!(
        d.join("out/roca-tool")
            .metadata()
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert!(!d.join("out/unrelated").exists());
}

const RELEASE: &str = include_str!("../../.github/workflows/release.yml");
const PLEASE: &str = include_str!("../../.github/workflows/release-please.yml");
#[test]
fn TestReleaseWorkflowBuildsNativelyAndAggregatesBeforePublishing() {
    required(
        RELEASE,
        &[
            "macos-15",
            "linux-release-build.yml",
            "needs: [upgrade-gauntlet, native-artifacts, linux-artifacts]",
        ],
    );
    ordered(
        RELEASE,
        &[
            "native-artifacts:",
            "archive-release-lane.sh",
            "publish:",
            "release-aggregate.sh",
            "release-verify.sh",
            "release-checksums.sh",
            "release-publish.sh",
        ],
    );
}

#[test]
fn TestReleaseWorkflowSeparatesBinaryAndModelJobs() {
    let (b, m) = RELEASE.split_once("  publish-models:").unwrap();
    required(
        b,
        &[
            "!startsWith(inputs.tag || github.ref_name, 'models-v')",
            "release-publish.sh",
        ],
    );
    required(
        m,
        &[
            "startsWith(inputs.tag || github.ref_name, 'models-v')",
            "publish-model-release.sh",
        ],
    );
    assert!(!m.contains("release-publish.sh") && !b.contains("publish-model-release.sh"));
}

#[test]
fn TestPublishModelReleaseKeepsBinaryLatestAndPublishesChecksumsLast() {
    for present in [true, false] {
        let d = Lab::new();
        let publish = d.put(
            "scripts/publish-model-release.sh",
            include_bytes!("../../scripts/publish-model-release.sh"),
        );
        script(
            &d,
            "bin/cargo",
            r#"mkdir -p out; touch out/fixture.gguf out/checksums.txt out/LICENSE-model.txt"#,
        );
        script(
            &d,
            "bin/gh",
            r#"echo "$@" >> calls; if [ "$2" = view ]; then exit "$VIEW"; fi"#,
        );
        ok(isolated(&d, "bash")
            .env("VIEW", if present { "0" } else { "1" })
            .arg(publish)
            .args(["models-v1", "out"])
            .output()
            .unwrap());
        let log = fs::read_to_string(d.join("calls")).unwrap();
        ordered(
            &log,
            &[
                if present {
                    "release edit"
                } else {
                    "release create"
                },
                "--latest=false",
                "release upload",
                "fixture.gguf",
                "LICENSE-model.txt",
                "release upload",
                "checksums.txt",
            ],
        );
    }
}

#[test]
fn TestReleasePleaseReplicatesTheTrustedMainControlPlane() {
    required(
        PLEASE,
        &[
            "branches: [main]",
            "contents: write",
            "pull-requests: write",
            "target-branch: main",
            "secrets.RELEASE_PLEASE_TOKEN",
        ],
    );
    let pin = PLEASE
        .split("release-please-action@")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    assert_eq!(pin.len(), 40);
    assert!(pin.bytes().all(|b| b.is_ascii_hexdigit()));
}

fn block(which: usize) -> String {
    PLEASE
        .split("run: |\n")
        .nth(which)
        .unwrap()
        .lines()
        .take_while(|line| line.starts_with("          "))
        .collect::<Vec<_>>()
        .join("\n")
}
#[test]
fn TestReleasePleaseTokenValidationFailsClosed() {
    let d = Lab::new();
    for token in ["", "example"] {
        let o = isolated(&d, "bash")
            .env("TOKEN", token)
            .args(["-ec", &block(1)])
            .output()
            .unwrap();
        assert_eq!(o.status.success(), !token.is_empty());
        if token.is_empty() {
            assert!(streams(&o).contains("RELEASE_PLEASE_TOKEN"));
        }
    }
}

#[test]
fn TestReleasePleaseArmsAutoMergeOnlyAfterTheProtectedPR() {
    let d = Lab::new();
    required(
        PLEASE,
        &["steps.release.outputs.pr", "AUTO_MERGE_AFTER_PR: \"249\""],
    );
    script(&d, "bin/jq", "cat");
    script(&d, "bin/gh", "echo \"$@\"");
    for n in ["248", "249", "250"] {
        let s = ok(isolated(&d, "bash")
            .env("RELEASE_PR", n)
            .env("AUTO_MERGE_AFTER_PR", "249")
            .args(["-ec", &block(2)])
            .output()
            .unwrap());
        assert_eq!(
            s.trim(),
            if n == "250" {
                "pr merge --merge --auto 250"
            } else {
                ""
            }
        )
    }
}

#[test]
fn TestReleasePleaseOwnsOneStableVersion() {
    let manifest: Value =
        serde_json::from_str(include_str!("../../.release-please-manifest.json")).unwrap();
    assert_eq!(manifest.as_object().unwrap().len(), 1);
    let package: Value = serde_json::from_str(include_str!("../../plugin.json")).unwrap();
    assert_eq!(manifest["."], package["version"]);
    assert_eq!(manifest["."], env!("CARGO_PKG_VERSION"));
    let config: Value =
        serde_json::from_str(include_str!("../../release-please-config.json")).unwrap();
    assert_eq!(config["packages"]["."]["release-type"], "rust");
}

fn versions() -> Vec<&'static str> {
    include_str!("../../testdata/upgrade/versions.txt")
        .lines()
        .filter(|s| !s.is_empty())
        .collect()
}
#[test]
fn TestUpgradeGauntletOwnsReleasedHomes() {
    let d = Lab::new();
    let listed = ok(script_cmd(&d, "upgrade-gauntlet.sh")
        .arg("--versions")
        .output()
        .unwrap());
    assert_eq!(
        serde_json::from_str::<Value>(&listed).unwrap(),
        json!(versions())
    );
    assert!(!versions().is_empty());
    for v in versions() {
        assert!(
            root()
                .join(format!("testdata/upgrade/homes/{v}.tar.gz"))
                .is_file()
        )
    }
    required(
        RELEASE,
        &[
            "upgrade-gauntlet.sh --versions",
            "fromJSON(needs.upgrade-homes.outputs.versions)",
        ],
    );
}

#[test]
fn TestUpgradeGauntletExecutesAgainstAnIsolatedFixture() {
    let d = Lab::new();
    let v = versions()[0];
    let result = ok(script_cmd(&d, "upgrade-gauntlet.sh")
        .args([env!("CARGO_BIN_EXE_roca"), v])
        .output()
        .unwrap());
    assert!(result.contains(&format!("{v} passed")));
    assert!(!d.join(".roca").exists());
}

#[test]
fn TestPackageContainsOnlyExecutableManifestAndChecksums() {
    let d = Lab::new();
    d.put("input", "payload");
    ok(isolated(&d, crate::executable::tool("package"))
        .args(["--binary", "input", "--out", "plugin", "--version", "v1"])
        .output()
        .unwrap());
    let p = d.join("plugin");
    assert_eq!(fs::read_dir(&p).unwrap().count(), 3);
    let sums = fs::read_to_string(p.join("checksums.txt")).unwrap();
    for f in ["roca-vector", "plugin.json"] {
        let bytes = fs::read(p.join(f)).unwrap();
        assert!(sums.contains(&format!("{:x}  {f}", Sha256::digest(bytes))));
    }
    assert_ne!(
        p.join("roca-vector")
            .metadata()
            .unwrap()
            .permissions()
            .mode()
            & 0o100,
        0
    );
}

fn floor(v: &str) -> Output {
    let d = Lab::new();
    script(&d, "bin/readelf", "echo GLIBC_2.9 GLIBC_$NEED");
    script_cmd(&d, "linux-glibc-floor.sh")
        .env("NEED", v)
        .args(["roca", "roca-vector"])
        .output()
        .unwrap()
}
#[test]
fn TestLinuxGlibcFloorRefusesTheV194CompanionAboveTheFloor() {
    let out = floor("2.43");
    assert!(!out.status.success());
    required(
        &streams(&out),
        &["roca-vector", "GLIBC_2.43", "above the floor GLIBC_2.35"],
    );
}

#[test]
fn TestLinuxGlibcFloorPassesBinariesWithinTheFloor() {
    for v in ["2.35", "2.34"] {
        assert!(ok(floor(v)).contains(&format!("roca-vector GLIBC_{v}")));
    }
}

#[test]
fn TestLinuxReleaseLane() {
    for (arch, need, version, pass) in [
        ("x64", "2.34", "v9", true),
        ("arm64", "2.43", "v9", false),
        ("arm64", "2.34", "v8", false),
    ] {
        let d = Lab::new();
        script(&d, "bin/make", "echo \"$@\" >> make.log");
        script(&d, "bin/readelf", &format!("echo GLIBC_{need}"));
        script(
            &d,
            "package/roca-vector",
            &format!("echo roca-vector {version}"),
        );
        script(
            &d,
            &format!("bin/roca-v9-linux-{arch}"),
            "cp package/roca-vector \"$ROCA_PREFIX/roca-vector\"",
        );
        ok(isolated(&d, "tar")
            .args([
                "-czf",
                &format!("bin/roca-vector-v9-linux-{arch}.tar.gz"),
                "-C",
                "package",
                "roca-vector",
            ])
            .output()
            .unwrap());
        let out = script_cmd(&d, "linux-release-lane.sh")
            .args([
                if arch == "x64" {
                    "linux-amd64"
                } else {
                    "linux-arm64"
                },
                "v9",
            ])
            .output()
            .unwrap();
        assert_eq!(out.status.success(), pass, "{}", streams(&out));
        if pass {
            assert!(
                fs::read_to_string(d.join("make.log"))
                    .unwrap()
                    .contains("windows-amd64 VERSION=v9")
            );
            assert!(d.join("release-linux-amd64.tar.gz").exists())
        } else {
            assert!(streams(&out).contains(if need == "2.43" {
                "above the floor"
            } else {
                "reports"
            }));
        }
    }
}

#[test]
fn TestReviewLabelBlocksReviewRequired() {
    let d = Lab::new();
    for (label, pass) in [
        ("", true),
        ("review-completed", true),
        ("review-required", false),
        ("risk-reviewed,review-required", false),
        ("not-review-required", true),
    ] {
        assert_eq!(
            script_cmd(&d, "review-label.sh")
                .arg(label)
                .status()
                .unwrap()
                .success(),
            pass
        );
    }
}
