#![allow(non_snake_case)]
use super::*;
use crate::cli_contracts::Fixture;
#[test]
fn TestRenderSnapshotDoctorReportsCountAndSize() {
    let f = Fixture::new();
    let root = f.0.home.join("scratch");
    let out = render(&root, 6, 9410884608);
    for s in [
        "read-only snapshots:",
        "6 leftover directories",
        "9410884608 bytes",
        root.to_str().unwrap(),
        "interactive \x60roca doctor\x60 offers to delete",
    ] {
        assert!(out.contains(s));
    }
}
#[test]
fn TestOfferSnapshotCleanupDeletesOnlyInspectedOrphansOnYes() {
    let f = Fixture::new();
    let old = f.0.home.join(format!("{PREFIX}orphan"));
    fs::create_dir(&old).unwrap();
    fs::write(old.join("payload"), [0_u8; 32]).unwrap();
    let inspected = Snapshots::inspect(f.0.home.clone());
    let new = f.0.home.join(format!("{PREFIX}new"));
    fs::create_dir(&new).unwrap();
    fs::write(new.join("payload"), "active snapshot").unwrap();
    let msg = inspected.confirm(&b"y\n"[..]).unwrap().unwrap();
    assert!(!old.exists());
    assert_eq!(
        fs::read_to_string(new.join("payload")).unwrap(),
        "active snapshot"
    );
    assert_eq!(
        msg,
        "removed 1 leftover read-only snapshot directories · 32 bytes"
    );
}
#[test]
fn TestDoctorDoesNotDeleteLeftoversOnItsOwn() {
    let f = Fixture::new();
    let old = f.0.home.join(format!("{PREFIX}kept"));
    fs::create_dir(&old).unwrap();
    fs::write(old.join("payload"), "keep").unwrap();
    let inspected = Snapshots::inspect(f.0.home.clone());
    assert_eq!(inspected.json()["count"], 1);
    assert_eq!(fs::read_to_string(old.join("payload")).unwrap(), "keep");
    assert_eq!(inspected.confirm(&b"\n"[..]).unwrap(), None);
    assert!(old.exists());
}
