#![allow(non_snake_case)]
use super::*;
use crate::memory::service_tests::Lab;

#[cfg(unix)]
use crate::cron::contract::register;
#[cfg(unix)]
#[test]
fn TestDiscoverRidesReadsEveryInstalledPluginInDeterministicOrder() {
    let p = Lab::empty();
    register(
        &p,
        "vector",
        "[ride.delta_ingest]\ncommand='roca vector ingest --delta'\ngate='after_ingest'",
    );
    register(
        &p,
        "archive",
        "[ride.compact]\ntrain='weekly'\ncommand='roca archive compact'",
    );
    fs::create_dir(p.plugins.join("without-rides")).unwrap();
    let (rows, warnings) = load(&p, false).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["plugin"], "core");
    assert_eq!(
        rows[1],
        json!({"plugin":"archive","ride":"compact","train":"weekly","command":"roca archive compact"})
    );
    assert_eq!(
        rows[2],
        json!({"plugin":"vector","ride":"delta_ingest","gate":"after_ingest","train":"nightly","command":"roca vector ingest --delta"})
    );
}
#[cfg(unix)]
#[test]
fn TestDiscoverRidesRejectsUnknownFieldsAndUnsafeNames() {
    let p = Lab::empty();
    for (name, body) in [
        (
            "unknown-field",
            "[ride.ingest]\ncommand='roca ingest'\nsurprise=true",
        ),
        ("unsafe-name", "[ride.'not safe']\ncommand='roca ingest'"),
        (
            "invalid-gate",
            "[ride.ingest]\ncommand='roca ingest'\ngate='whenever'",
        ),
        (
            "unresolvable-gate",
            "[ride.prune]\ncommand='roca archive prune'\ngate='after_compact'",
        ),
    ] {
        register(&p, name, body)
    }
    let (all, w) = load(&p, false).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(w.len(), 4);
    for msg in w {
        assert!(msg.contains("rides.toml"), "{msg}")
    }
}
#[test]
fn TestDiscoverRidesRejectsAnUnverifiedPluginBeforeReadingItsManifest() {
    let p = Lab::empty();
    let dir = p.plugins.join("unverified");
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("rides.toml"),
        "[ride.payload]\ncommand='echo should-not-run'",
    )
    .unwrap();
    let (all, w) = load(&p, false).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(w.len(), 1);
    assert!(w[0].contains("not from a verified installation") && w[0].contains(".roca-plugin.json"))
}
fn files(p: &Paths, spec: &[(&str, &str)]) {
    let dir = p.data.join("rides.d");
    fs::create_dir(&dir).unwrap();
    for (name, body) in spec {
        fs::write(dir.join(name), body).unwrap()
    }
}
const EXPORT: &str = "[ride.export]\ncommand='echo export'";
const UPLOAD: &str = "[ride.upload]\ncommand='echo upload'\ngate='after_export'";
#[test]
fn TestDiscoverOperatorRidesResolvesGatesAcrossFiles() {
    let p = Lab::empty();
    files(
        &p,
        &[("10-export.toml", EXPORT), ("20-upload.toml", UPLOAD)],
    );
    let rides = operator(&p).unwrap();
    assert_eq!(rides.len(), 2);
    assert_eq!(rides[0]["ride"], "export");
    assert_eq!(rides[1]["ride"], "upload");
    assert_eq!(rides[1]["gate"], "after_export")
}
#[test]
fn TestDiscoverOperatorRidesIgnoresRideFreeConfig() {
    let p = Lab::empty();
    fs::write(&p.config, "[features]\ncron=true\n").unwrap();
    assert!(operator(&p).unwrap().is_empty())
}
#[test]
fn TestDiscoverOperatorRidesRejectsAnUnresolvedAfterDependency() {
    let p = Lab::empty();
    files(
        &p,
        &[(
            "schedule.toml",
            &format!("[ride.keep]\ncommand='echo keep'\n{UPLOAD}"),
        )],
    );
    let e = operator(&p).unwrap_err();
    assert!(
        e.contains("ride \"upload\"") && e.contains("after_export"),
        "{e}"
    )
}
#[test]
fn TestDiscoverOperatorRidesRejectsAnUnreadableDirectory() {
    let p = Lab::empty();
    let dir = p.data.join("rides.d");
    // A non-directory is unreadable even for a privileged test runner.
    fs::write(&dir, b"").unwrap();
    assert!(operator(&p).unwrap_err().contains("could not be read"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::remove_file(&dir).unwrap();
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
        let denied = fs::read_dir(&dir).is_err();
        let result = operator(&p);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        if denied {
            assert!(result.unwrap_err().contains("could not be read"))
        }
    }
}
#[test]
fn TestDiscoverOperatorRidesRejectsAnUnusableFile() {
    let p = Lab::empty();
    files(
        &p,
        &[
            ("10-export.toml", &format!("{EXPORT}\nsurprise=true")),
            ("20-upload.toml", UPLOAD),
            ("30-cleanup.toml", "[ride.cleanup]\ncommand='echo cleanup'"),
        ],
    );
    assert!(
        operator(&p)
            .unwrap_err()
            .contains("operator ride file 10-export.toml is unusable")
    )
}
const FIRST: &str = "[ride.backup]\ncommand='echo first'";
const SECOND: &str = "[ride.backup]\ncommand='echo second'";
#[test]
fn TestDiscoverOperatorRidesRejectsDuplicateNamesAcrossFiles() {
    let p = Lab::empty();
    files(&p, &[("10-backup.toml", FIRST), ("20-backup.toml", SECOND)]);
    assert!(
        operator(&p)
            .unwrap_err()
            .contains("duplicate operator ride")
    )
}
#[test]
fn TestDiscoverOperatorRidesRejectsDuplicateNamesWithinFile() {
    let p = Lab::empty();
    files(&p, &[("backup.toml", &format!("{FIRST}\n{SECOND}"))]);
    assert!(
        operator(&p)
            .unwrap_err()
            .contains("operator ride file backup.toml is unusable")
    )
}
