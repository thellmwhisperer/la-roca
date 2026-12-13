#![allow(non_snake_case)]
use super::*;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
#[path = "lab.rs"]
mod lab;
use lab::Lab;
#[test]
fn TestIndexLockTakesTheStateDirectoryOwner() {
    let d = Lab::new();
    let p = d.join("vector.db.index.lock");
    let file = open(&p).unwrap();
    file.try_lock().unwrap();
    let stat = file.metadata().unwrap();
    assert_eq!(stat.uid(), d.metadata().unwrap().uid());
    assert_eq!(stat.gid(), d.metadata().unwrap().gid());
    assert_eq!(stat.permissions().mode() & 0o777, 0o600);
}

#[test]
fn TestExistingIndexLockIsNotReowned() {
    let d = Lab::new();
    let p = d.put("index.lock", "keep");
    let before = p.metadata().unwrap();
    let f = open_with(&p, |_, _| panic!("existing file")).unwrap();
    assert_eq!(before.ino(), f.metadata().unwrap().ino());
    assert_eq!(fs::read(p).unwrap(), b"keep");
}

#[test]
fn TestCreatedIndexLockIsRemovedWhenOwnershipAlignmentFails() {
    let d = Lab::new();
    let p = d.join("index.lock");
    let e = open_with(&p, |_, _| Err(io::ErrorKind::PermissionDenied.into())).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
    assert!(!p.exists());
}

#[test]
fn TestCreatedIndexLockTakesStateDirectoryOwnerThroughDescriptor() {
    let d = Lab::new();
    let path = d.join("new.lock");
    let f = open_with(&path, |held, p| {
        assert!(crate::still_same(held, p)?);
        fs::rename(p, d.join("moved"))?;
        fs::write(p, "new identity")?;
        held.set_permissions(fs::Permissions::from_mode(0o400))
    })
    .unwrap();
    assert_eq!(f.metadata().unwrap().permissions().mode() & 0o777, 0o400);
    assert!(!crate::still_same(&f, &path).unwrap());
    assert!(!path.metadata().unwrap().permissions().readonly());
}

#[test]
fn TestCreatedIndexLockIsRemovedAfterDescriptorChownFailure() {
    let d = Lab::new();
    let path = d.join("new.lock");
    assert!(
        open_with(&path, |_, p| {
            fs::remove_file(p)?;
            fs::write(p, "replacement")?;
            Err(io::ErrorKind::PermissionDenied.into())
        })
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), b"replacement");
}

#[test]
fn TestTryLockDoesNotWaitAndCanBeReacquired() {
    let d = Lab::new();
    let p = d.join("lock");
    let lock = open(&p).unwrap();
    lock.try_lock().unwrap();
    let second = open(&p).unwrap();
    assert!(matches!(
        second.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    drop(lock);
    second.try_lock().unwrap();
}
