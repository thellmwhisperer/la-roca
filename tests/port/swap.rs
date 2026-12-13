#![allow(non_snake_case)]
use super::*;
use crate::port_lab::Lab;
const OK: &[u8] = b"#!/bin/sh\necho new\n";
fn installed() -> (Lab, PathBuf) {
    let lab = Lab::new();
    let path = lab.put("roca", "old");
    (lab, path)
}
fn archive(f: &str) -> Vec<u8> {
    let d = Lab::new();
    d.put(f, OK);
    let c = Command::new("/usr/bin/tar")
        .current_dir(&*d)
        .env("COPYFILE_DISABLE", "1")
        .args(["-czf", "-", f])
        .output()
        .unwrap();
    assert!(c.status.success());
    c.stdout
}
#[test]
fn TestAKilledUpdateLeavesNothingForTheNextOneToFind() {
    let (d, p) = installed();
    let orphan = d.put(".roca-update-987654321", OK);
    let other = d.put(".roca-update-not-ours", "keep");
    replace(&p, OK, "core", "v1").unwrap();
    assert!(!orphan.exists());
    assert!(other.exists());
}

#[test]
fn TestWhenEvenTheRollbackFailsThePreviousBinarySurvives() {
    let (d, p) = installed();
    let code = b"#!/bin/sh\ncase \"$0\" in */roca) rm \"$0\"; mkdir \"$0\"; exit 1;; esac\n";
    let reason = replace(&p, code, "core", "v1").unwrap_err();
    let backup = fs::read_dir(&*d)
        .unwrap()
        .flatten()
        .find(|e| e.path().is_file())
        .unwrap()
        .path();
    assert_eq!(fs::read(&backup).unwrap(), b"old");
    assert!(reason.contains(backup.to_str().unwrap()));
}

#[test]
fn TestAPrefixWithNoWritePermissionSaysNothingWasReplaced() {
    use std::os::unix::fs::PermissionsExt;
    let (d, p) = installed();
    fs::set_permissions(&*d, fs::Permissions::from_mode(0o500)).unwrap();
    let result = replace(&p, OK, "core", "v1");
    fs::set_permissions(&*d, fs::Permissions::from_mode(0o700)).unwrap();
    let msg = result.unwrap_err();
    assert!(msg.contains(d.to_str().unwrap()) && msg.contains("Nothing was replaced"));
    assert_eq!(fs::read(p).unwrap(), b"old");
}

#[test]
fn TestTheArtefactIsNamedTheWayTheChannelBuildsIt() {
    for (os, arch, suffix) in [
        ("darwin", "arm64", "darwin-arm64"),
        ("linux", "amd64", "linux-x64"),
        ("linux", "arm64", "linux-arm64"),
        ("windows", "amd64", "windows-x64.exe"),
    ] {
        assert_eq!(
            artifact("v1", platform(os, arch).unwrap()),
            format!("roca-v1-{suffix}")
        );
    }
}

#[test]
fn TestAnUnbuiltPlatformIsRefusedByName() {
    assert!(
        platform("freebsd", "mips")
            .unwrap_err()
            .contains("freebsd/mips")
    );
}

#[test]
fn TestAChecksumMismatchIsRefusedAndNamesBothDigests() {
    let msg = verify(b"hello", b"bad  core", "core").unwrap_err();
    assert!(msg.contains("bad") && msg.contains(&format!("{:x}", Sha256::digest(b"hello"))));
}

#[test]
fn TestAnArtefactWithNoChecksumLineIsRefused() {
    assert!(
        verify(b"hello", b"bad  other", "core")
            .unwrap_err()
            .contains("no line for core")
    );
}

#[test]
fn TestAMatchingChecksumPasses() {
    verify(
        b"abc",
        format!("{:x}  core", Sha256::digest(b"abc")).as_bytes(),
        "core",
    )
    .unwrap();
}

#[test]
fn TestAStandardSha256sumBinaryChecksumPasses() {
    verify(
        b"abc",
        format!("{:x} *core", Sha256::digest(b"abc")).as_bytes(),
        "core",
    )
    .unwrap();
}

#[test]
fn TestReleaseAssetsStayOnTheSelectedHTTPSOrigin() {
    let base = "https://example.org";
    for url in [
        "http://example.org/x",
        "https://example.org.example/x",
        "https://a@example.org/x",
        "https://example.org/x#z",
    ] {
        assert!(
            download(base, "fixture/repo", &json!({"url":url}))
                .unwrap_err()
                .contains("HTTPS release origin")
        )
    }
    assert_eq!(origin("https://example.org/x"), origin(base));
}

#[test]
fn TestTheBinaryIsTakenOutOfTheTarball() {
    let (_d, p) = installed();
    replace(&p, &archive("roca"), "core.tar.gz", "v1").unwrap();
    assert_eq!(fs::read(p).unwrap(), OK);
}

#[test]
fn TestABareArtefactIsInstalledAsItIs() {
    let (_d, p) = installed();
    replace(&p, OK, "core", "v1").unwrap();
    assert_eq!(fs::read(p).unwrap(), OK);
}

#[test]
fn TestATarballWithoutTheBinaryIsRefused() {
    let (_d, p) = installed();
    assert!(
        replace(&p, &archive("other"), "core.tar.gz", "v1")
            .unwrap_err()
            .contains("carries no")
    );
    assert_eq!(fs::read(p).unwrap(), b"old");
}

#[test]
fn TestTheSwapLeavesTheNewBinaryInPlace() {
    let (d, p) = installed();
    replace(&p, OK, "core", "v1").unwrap();
    assert_eq!(
        Command::new(p).arg("--version").output().unwrap().stdout,
        b"new\n"
    );
    assert_eq!(fs::read_dir(&*d).unwrap().count(), 1);
}

#[test]
fn TestABinaryThatDoesNotAnswerIsNeverSwappedIn() {
    let (d, p) = installed();
    assert!(
        replace(&p, b"#!/bin/sh\nexit 9\n", "core", "v1")
            .unwrap_err()
            .contains("does not answer")
    );
    assert_eq!(fs::read(p).unwrap(), b"old");
    assert_eq!(fs::read_dir(&*d).unwrap().count(), 1);
}

#[test]
fn TestAnUnswappableBinaryIsRolledBack() {
    let (_d, p) = installed();
    assert!(
        replace(
            &p,
            b"#!/bin/sh\ncase \"$0\" in */roca) exit 1;; esac\n",
            "core",
            "v1"
        )
        .unwrap_err()
        .contains("previous one is back")
    );
    assert_eq!(fs::read(p).unwrap(), b"old");
}
