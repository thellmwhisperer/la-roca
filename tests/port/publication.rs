#![allow(non_snake_case)]
use super::*;
use crate::{port_lab::Lab, session::skills};
fn mode(p: &Path) -> u32 {
    p.metadata().unwrap().mode() & 0o777
}
fn edit(commit: impl FnOnce(&Path, &Path) -> io::Result<()>) -> (Lab, Result<File, String>) {
    let d = Lab::new();
    let p = d.put("config", "previous");
    fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    let r = publish(&p, Some(b"previous"), b"next", commit);
    (d, r)
}
fn unsupported(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
#[test]
fn TestCreatePreservingParentModePublishesCompleteFile() {
    let d = Lab::new();
    fs::set_permissions(&*d, fs::Permissions::from_mode(0o750)).unwrap();
    let p = d.join("file");
    publish(&p, None, b"complete", |stage, target| {
        assert!(!target.exists());
        assert_eq!(fs::read(stage)?, b"complete");
        fs::hard_link(stage, target)
    })
    .unwrap();
    assert_eq!(mode(&d), 0o750);
    assert_eq!(mode(&p), 0o600);
    assert_eq!(fs::read(p).unwrap(), b"complete");
}

#[test]
fn TestCreatePreservingParentModePreservesConcurrentTarget() {
    let d = Lab::new();
    let path = d.join("f");
    let r = publish(&path, None, b"new", |from, to| {
        fs::write(to, b"operator")?;
        fs::hard_link(from, to)
    });
    assert!(r.is_err());
    assert_eq!(fs::read(path).unwrap(), b"operator");
}

#[test]
fn TestCreatePreservingParentModeFailsWithoutAtomicPrimitive() {
    let d = Lab::new();
    let path = d.join("f");
    assert!(publish(&path, None, b"new", unsupported).is_err());
    assert!(!path.exists());
    assert_eq!(fs::read_dir(&*d).unwrap().count(), 0);
}

#[test]
fn TestStateOwnershipScenarios() {
    use crate::doctor::ownership::{Identity, refuse, scan};
    let d = Lab::new();
    let lock = d.put("index.lock", "");
    let user = Identity {
        uid: 501,
        name: "operator".into(),
    };
    let root = Identity {
        uid: 0,
        name: "root".into(),
    };
    let rows = scan(&d, &user, |p| {
        Ok(if p == lock {
            root.clone()
        } else {
            user.clone()
        })
    });
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["owner"], "root");
    assert_eq!(
        rows[0]["chown"],
        format!("sudo chown -h operator '{}'", lock.display())
    );
    assert!(scan(&d, &user, |_| Ok(user.clone())).is_empty());
    assert!(
        refuse(&d, 0, |_| Ok(user.clone()))
            .unwrap_err()
            .contains("operator")
    );
    assert!(refuse(&d, 501, |_| Ok(root.clone())).is_ok());
}

#[test]
fn TestReplacePreservesEditLandingBeforePublication() {
    for rename in [true, false] {
        let (d, r) = edit(|stage, target| {
            if rename {
                let other = target.with_file_name("other");
                fs::write(&other, "concurrent")?;
                fs::rename(other, target)?
            } else {
                fs::write(target, "concurrent")?
            }
            exchange(stage, target)
        });
        assert!(r.unwrap_err().contains("changed while"));
        assert_eq!(fs::read(d.join("config")).unwrap(), b"concurrent");
        assert_eq!(fs::read_dir(&*d).unwrap().count(), 1)
    }
}

#[test]
fn TestReplaceReturnsThePublishedIdentity() {
    let mut inode = 0;
    let (d, r) = edit(|stage, target| {
        inode = stage.metadata()?.ino();
        exchange(stage, target)?;
        let other = target.with_file_name("other");
        fs::write(&other, "later")?;
        fs::rename(other, target)
    });
    let published = r.unwrap();
    assert_eq!(published.metadata().unwrap().ino(), inode);
    assert!(!roca::still_same(&published, &d.join("config")).unwrap());
    assert_eq!(fs::read(d.join("config")).unwrap(), b"later");
}

#[test]
fn TestReplaceLeavesACompleteFileAtEveryCrashPoint() {
    let (d, r) = edit(|stage, target| {
        assert_eq!(fs::read(target)?, b"previous");
        assert_eq!(fs::read(stage)?, b"next");
        exchange(stage, target)?;
        assert_eq!(fs::read(target)?, b"next");
        assert_eq!(fs::read(stage)?, b"previous");
        assert!(!stage.file_name().unwrap().as_bytes().starts_with(b"."));
        Ok(())
    });
    r.unwrap();
    assert_eq!(fs::read_dir(&*d).unwrap().count(), 1);
}

#[test]
fn TestReplaceRefusesWithoutAtomicExchange() {
    let (d, r) = edit(unsupported);
    assert!(r.is_err());
    assert_eq!(fs::read(d.join("config")).unwrap(), b"previous");
    assert_eq!(fs::read_dir(&*d).unwrap().count(), 1);
}

#[test]
fn TestReplaceRegularPreservesConcurrentPermissionChange() {
    let (d, r) = edit(|a, b| {
        fs::set_permissions(b, fs::Permissions::from_mode(0o400))?;
        exchange(a, b)
    });
    assert!(r.unwrap_err().contains("changed while"));
    let p = d.join("config");
    assert_eq!(mode(&p), 0o400);
    assert_eq!(fs::read(p).unwrap(), b"previous");
}

#[test]
fn TestReplaceFromAbsentSnapshotRefusesConcurrentIdenticalWrite() {
    let d = Lab::new();
    let p = d.put("config", "same");
    let before = File::open(&p).unwrap();
    assert!(
        replace(&p, None, b"same")
            .unwrap_err()
            .contains("existing file was preserved")
    );
    assert!(roca::still_same(&before, &p).unwrap());
}

#[test]
fn TestConcurrentBackupsNeverOverwriteEachOther() {
    let d = Lab::new();
    let path = d.join("config");
    std::thread::scope(|scope| {
        let jobs = (0..12)
            .map(|i| {
                let path = &path;
                scope.spawn(move || {
                    let body = i.to_string();
                    let backup = skills::backup(path, &body).unwrap();
                    assert_eq!(fs::read_to_string(&backup).unwrap(), body);
                    backup
                })
            })
            .collect::<Vec<_>>();
        let set = jobs
            .into_iter()
            .map(|job| job.join().unwrap())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(set.len(), 12)
    });
}
