#![allow(non_snake_case)]
use super::*;
use crate::port_lab::Lab;
use std::{
    fs,
    sync::atomic::{AtomicUsize, Ordering},
};
fn digest() -> String {
    format!("{:x}", Sha256::digest(b"abc"))
}
fn write(p: &Path) -> Result<(), String> {
    fs::write(p, b"abc").map_err(|e| e.to_string())
}
#[test]
fn TestEnsureDownloadsOnceWithHashAndAtomicRename() {
    let d = Lab::new();
    let p = d.join("model");
    ensure(&p, &digest(), 3, |part| {
        assert!(!p.exists());
        assert_eq!(part, p.with_added_extension("partial"));
        write(part)
    })
    .unwrap();
    ensure(&p, &digest(), 3, |_| panic!("fetched again")).unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"abc");
}

#[test]
fn TestEnsureRejectsHashMismatchAndLeavesNoPartial() {
    let d = Lab::new();
    let p = d.join("model");
    assert!(ensure(&p, &"a".repeat(64), 3, write).is_err());
    assert!(!p.exists() && !p.with_added_extension("partial").exists());
}

#[test]
fn TestEnsureRetriesIntegrityFailureWithinOneInstall() {
    let d = Lab::new();
    let p = d.join("model");
    let mut n = 0;
    ensure(&p, &digest(), 3, |part| {
        n += 1;
        if n == 1 {
            fs::write(part, b"bad").unwrap();
            Ok(())
        } else {
            assert!(!part.exists());
            write(part)
        }
    })
    .unwrap();
    assert_eq!(n, 2);
    assert_eq!(fs::read(p).unwrap(), b"abc");
}

#[test]
fn TestConcurrentEnsureSerializesOnePartialDownload() {
    let d = Lab::new();
    let p = d.join("model");
    let n = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| {
                ensure(&p, &digest(), 3, |part| {
                    n.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    write(part)
                })
                .unwrap()
            });
        }
    });
    assert_eq!(n.load(Ordering::SeqCst), 1);
}

#[test]
fn TestCostModelVerification() {
    let d = Lab::new();
    let body = vec![0u8; 1 << 20];
    let p = d.put("model", &body);
    let hash = format!("{:x}", Sha256::digest(&body));
    for cached in [false, true] {
        verify(&p, &hash, body.len() as u64, cached, true).unwrap();
    }
    assert!(verify(&p, &hash, 1, true, false).is_err());
}

#[test]
fn TestVerificationInvalidatesChangedFile() {
    let d = Lab::new();
    let p = d.put("model", "abc");
    verify(&p, &digest(), 3, true, true).unwrap();
    fs::rename(d.put("new", "xyz"), &p).unwrap();
    assert!(verify(&p, &digest(), 3, true, true).is_err());
}

#[test]
fn TestExistingReadOnlyVerifiesWithoutPublishingReceipt() {
    let d = Lab::new();
    let p = d.put("model", "abc");
    verify(&p, &digest(), 3, true, false).unwrap();
    let f = File::open(&p).unwrap();
    assert!(!cached(
        &f,
        identity(&f.metadata().unwrap(), &digest()).as_bytes()
    ));
    assert!(verify(&p, "bad", 3, true, false).is_err());
}
