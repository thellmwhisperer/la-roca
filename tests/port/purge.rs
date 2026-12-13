#![allow(non_snake_case)]
use super::*;
use crate::{port_home::paths, port_lab::Lab};
fn setup() -> (Lab, Paths) {
    let d = Lab::new();
    let p = paths(&d);
    d.put(".roca/roca.db", "rows");
    (d, p)
}
fn apply(p: &Paths, owned: Inventory) -> Report {
    let mut r = Report::default();
    r.purge(p, &owned, &p.data.join("archive"));
    r
}
#[test]
fn TestAnOwnedPathIsNeverReportedAsSomebodyElsesFile() {
    use std::os::unix::fs::PermissionsExt;
    let (_d, p) = setup();
    fs::set_permissions(&p.data, fs::Permissions::from_mode(0o500)).unwrap();
    let r = apply(&p, inventory(&p));
    if p.data.exists() {
        fs::set_permissions(&p.data, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            r.kept
                .iter()
                .any(|(path, why)| path == &p.db && why.contains("could not delete"))
        );
        assert!(!r.errors.is_empty());
    }
}

#[test]
fn TestAPurgeConvergesOverAJournalThatCameBack() {
    let (d, p) = setup();
    let owned = inventory(&p);
    assert!(apply(&p, owned.clone()).errors.is_empty());
    let wal = d.put(".roca/roca.db-wal", "back");
    let r = apply(&p, owned);
    assert!(r.deleted.contains(&wal));
    assert!(!p.data.exists());
}

#[test]
fn TestAnOwnedDirectoryGoesWithWhatIsInsideIt() {
    let (d, p) = setup();
    let file = d.put(".roca/backups/roca.20260101T120000Z.backup.db", "bytes");
    let r = apply(&p, inventory(&p));
    let idx = |path: &Path| r.deleted.iter().position(|p| p == path).unwrap();
    assert!(idx(&file) < idx(file.parent().unwrap()));
    assert!(!p.data.exists());
}

#[test]
fn TestThePurgeDeletesWhatItDeclaresAndNamesEveryPath() {
    let (d, p) = setup();
    let paths = [
        p.db.clone(),
        d.put(".roca/config.toml", ""),
        d.put(".roca/roca.db-shm", ""),
        d.put(".roca/roca.db-journal", ""),
    ];
    let r = apply(&p, inventory(&p));
    for f in paths {
        assert!(!f.exists() && r.deleted.contains(&f));
    }
    assert!(r.errors.is_empty() && r.kept.is_empty());
}

#[test]
fn TestThePurgeRunTwiceEndsOkBothTimes() {
    let (_d, p) = setup();
    for _ in 0..2 {
        let r = apply(&p, inventory(&p));
        assert!(r.errors.is_empty() && r.kept.is_empty());
        assert!(!p.data.exists());
    }
}

#[test]
fn TestAnArtefactThatAppearsAfterThePlanIsStillPurged() {
    let (_d, p) = setup();
    let cache = p.data.join("cache");
    let mut plan = inventory(&p);
    plan.insert(cache.clone());
    fs::create_dir(&cache).unwrap();
    let r = apply(&p, plan);
    assert!(r.deleted.contains(&cache));
    assert!(!p.data.exists());
}

#[test]
fn TestAFileRocaDidNotCreateIsKeptAndNamed() {
    let (d, p) = setup();
    let foreign = d.put(".roca/personal", "operator");
    let r = apply(&p, inventory(&p));
    assert_eq!(fs::read(&foreign).unwrap(), b"operator");
    assert!(
        r.kept
            .iter()
            .any(|(path, why)| *path == foreign && why.contains("did not create"))
    );
    assert!(!p.db.exists());
}
