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
fn TestATarballWithAnIncompleteBinaryIsRefused() {
    let (_d, p) = installed();
    let mut header = tar::Header::new_gnu();
    header.set_path("roca").unwrap();
    header.set_mode(0o755);
    header.set_size(512);
    header.set_cksum();
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gzip.write_all(header.as_bytes()).unwrap();
    gzip.write_all(OK).unwrap();
    let raw = gzip.finish().unwrap();
    assert!(
        replace(&p, &raw, "core.tar.gz", "v1")
            .unwrap_err()
            .contains("Nothing was replaced")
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

// Fail the first probe deterministically, without depending on thread timing.
#[test]
fn update_survives_a_busy_staged_executable() {
    use std::cell::Cell;
    let (dir, path) = installed();
    let probes = Cell::new(0);
    #[cfg(target_os = "linux")]
    let writer = std::cell::RefCell::new(None);
    let result = replace_with(&path, OK, "core", "v1", |program| {
        let cmd = Command::new(program);
        if program == path {
            return cmd;
        }
        probes.set(probes.get() + 1);
        #[cfg(target_os = "linux")]
        {
            // Keep the same writable reference the kernel sees after a
            // concurrent fork. Release it only when the updater retries.
            if probes.get() == 1 {
                writer.replace(Some(
                    fs::OpenOptions::new().write(true).open(program).unwrap(),
                ));
                let error = Command::new(program).arg("--version").output().unwrap_err();
                assert_eq!(error.raw_os_error(), Some(libc::ETXTBSY));
            } else {
                writer.take();
            }
        }
        #[cfg(not(target_os = "linux"))]
        if probes.get() == 1 {
            // Other kernels may permit executing an open script.
            return refused_spawn(cmd, libc::ETXTBSY);
        }
        cmd
    });
    result.unwrap();
    assert!(probes.get() >= 2);
    assert_eq!(fs::read(path).unwrap(), OK);
    assert_eq!(fs::read_dir(&*dir).unwrap().count(), 1);
}

fn refused_spawn(mut cmd: Command, errno: i32) -> Command {
    use std::os::unix::process::CommandExt;
    // SAFETY: constructing an error from a raw errno does not allocate,
    // take locks or otherwise call into the runtime after fork.
    unsafe { cmd.pre_exec(move || Err(std::io::Error::from_raw_os_error(errno))) };
    cmd
}

#[test]
fn only_busy_spawns_are_retried_and_exhaustion_keeps_the_original() {
    for (errno, attempts) in [(libc::ETXTBSY, 9), (libc::EACCES, 1)] {
        let (dir, path) = installed();
        let calls = std::cell::Cell::new(0);
        let error = replace_with(&path, OK, "core", "v1", |program| {
            calls.set(calls.get() + 1);
            assert!(calls.get() <= attempts);
            refused_spawn(Command::new(program), errno)
        })
        .unwrap_err();
        assert_eq!(calls.get(), attempts);
        assert!(
            error.contains(&std::io::Error::from_raw_os_error(errno).to_string()),
            "{error}"
        );
        assert_eq!(fs::read(path).unwrap(), b"old");
        assert_eq!(fs::read_dir(&*dir).unwrap().count(), 1);
    }
}
