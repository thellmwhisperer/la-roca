#![allow(non_snake_case)]
use super::*;
use crate::{port_home::paths, port_lab::Lab};
fn age(dir: &Path) {
    if dir.is_dir() {
        for item in fs::read_dir(dir).unwrap() {
            age(&item.unwrap().path())
        }
    }
    File::open(dir)
        .unwrap()
        .set_modified(SystemTime::now() - MAX_AGE * 2)
        .unwrap()
}
fn stale(lab: &Lab, id: &str) -> PathBuf {
    let dir = lab.join(format!(".alpha-{id}"));
    mkdir(&dir).unwrap();
    fs::write(dir.join("data"), b"bytes").unwrap();
    age(&dir);
    dir
}
fn locked(lab: &Lab) -> (PathBuf, File) {
    let d = stale(lab, "schema-preflight-lock");
    let f = lock_file(&d.join(".held"), "busy").unwrap();
    age(&d);
    (d, f)
}
fn broken(lab: &Lab) -> PathBuf {
    let d = stale(lab, "bundle-0");
    mkdir(&d.join(".held")).unwrap();
    age(&d);
    d
}
#[test]
fn TestSweepStagingRecordsFolderFailuresAndContinues() {
    let d = Lab::new();
    let bad = broken(&d);
    let good = stale(&d, "bundle-b");
    let result = sweep(&d, "alpha", true);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0]["path"], json!(bad));
    assert!(!good.exists());
    assert!(bad.is_dir());
}

#[test]
fn TestSweepStagingKeepsAgeAndLocksAcrossFolderFailures() {
    let d = Lab::new();
    let bad = broken(&d);
    let (held, lock) = locked(&d);
    let fresh = stale(&d, "bundle-new");
    fs::write(fresh.join("live"), b"active").unwrap();
    for _ in 0..2 {
        assert_eq!(sweep(&d, "alpha", true)[0]["path"], json!(bad));
        assert!(held.exists() && fresh.exists());
    }
    drop(lock);
    sweep(&d, "alpha", true);
    assert!(!held.exists());
}

#[test]
fn TestSweepStagingPreservesRecentDirectoryAndFileActivity() {
    let d = Lab::new();
    for kind in ["bundle", "schema-preflight"] {
        let dir = stale(&d, &format!("{kind}-1"));
        let file = dir.join("data");
        fs::write(&file, "new").unwrap();
        assert!(inspect(&dir, true).is_none());
        assert!(file.exists());
        age(&dir);
        mkdir(&dir.join("writing")).unwrap();
        assert!(inspect(&dir, true).is_none());
        assert!(file.exists());
    }
}

#[test]
fn TestSweepStagingCountsSurvivingBytesAfterPartialRemoval() {
    let d = Lab::new();
    let dir = stale(&d, "bundle-x");
    let child = dir.join("locked");
    mkdir(&child).unwrap();
    fs::write(child.join("keep"), "abcde").unwrap();
    age(&dir);
    fs::set_permissions(&child, fs::Permissions::from_mode(0o500)).unwrap();
    if child.join("probe").try_exists().is_ok() && fs::write(child.join("probe"), "").is_ok() {
        fs::set_permissions(&child, fs::Permissions::from_mode(0o700)).unwrap();
        return;
    }
    let r = inspect(&dir, true);
    fs::set_permissions(&child, fs::Permissions::from_mode(0o700)).unwrap();
    let r = r.unwrap();
    let mut i = Inventory::default();
    i.add(&dir).unwrap();
    assert_eq!(r["bytes"], i.bytes);
    assert!(i.bytes >= 5);
    assert_eq!(fs::read(child.join("keep")).unwrap(), b"abcde");
}

#[test]
fn TestSweepStagingReturnsPluginRootFailure() {
    let d = Lab::new();
    let r = sweep(&d.put("invalid", "file"), "alpha", true);
    assert_eq!(r.len(), 1);
    assert!(r[0]["cause"].as_str().unwrap().contains("read"));
}

#[test]
fn TestSweepStagingListsSizeAgeAndLocksBeforeRemoval() {
    let d = Lab::new();
    let old = stale(&d, "bundle-x");
    let (_dir, _lock) = locked(&d);
    let r = sweep(&d, "alpha", false);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0]["bytes"], 5);
    assert!(old.exists());
    assert!(sweep(&d, "alpha", true).is_empty());
    assert!(!old.exists());
}

#[test]
fn TestSweepStagingPreservesFreshFolders() {
    let d = Lab::new();
    let file = d.put(".alpha-bundle-fresh/data", "");
    let foreign = stale(&d, "other-x");
    assert!(sweep(&d, "alpha", true).is_empty());
    assert!(file.is_file() && foreign.exists());
}

fn claim(d: &Lab, identity: &str) -> PathBuf {
    d.put(
        ".worker",
        format!("{} nonce {identity}", std::process::id()),
    )
}
#[test]
fn TestWorkerRunningRequiresTheClaimedProcessStart() {
    let d = Lab::new();
    let id = start_id(std::process::id() as i32).unwrap();
    let path = claim(&d, &id);
    age(&path);
    assert!(reserve(&d).is_err());
    assert!(path.is_file());
}

#[test]
fn TestReserveWorkerReclaimsAClaimAfterPIDReuse() {
    let d = Lab::new();
    let path = claim(&d, "earlier");
    let held = reserve(&d).unwrap().unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap().trim(),
        std::process::id().to_string()
    );
    drop(held);
    assert!(!path.exists());
}

#[test]
fn TestBundledVectorRefusesActiveStateLocks() {
    for name in ["vector", VECTOR, ".roca-vector.previous"] {
        let d = Lab::new();
        let p = paths(&d);
        let dir = p.plugins.join(name).join("state");
        mkdir(&dir).unwrap();
        let _f = lock_file(&dir.join("vector.db.index.lock"), "busy").unwrap();
        assert!(apply(&p, b"x").unwrap_err().contains("index is active"));
        assert!(!dir.join(".worker").exists());
        assert!(dir.exists())
    }
}

#[test]
fn TestWorkerRunningRejectsAReusedPID() {
    let d = Lab::new();
    let path = claim(&d, "different");
    assert!(reserve(&d).unwrap().is_some());
    assert!(!path.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn TestLinuxProcessIdentityUsesBootIDAndRawStartTicks() {
    let pid = std::process::id();
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    let data = fs::read_to_string("/proc/self/stat").unwrap();
    let ticks = data
        .rsplit_once(')')
        .unwrap()
        .1
        .split_whitespace()
        .nth(19)
        .unwrap();
    assert_eq!(
        start_id(pid as i32).unwrap(),
        format!("{}:{ticks}", boot.trim())
    );
}

fn apply(p: &Paths, body: &[u8]) -> Res<()> {
    place_with(p, &p.home.join("bin"), || Ok(body.to_vec()))
}
fn bin(p: &Paths) -> PathBuf {
    p.home.join("bin").join(PROGRAM)
}
fn legacy(p: &Paths) -> PathBuf {
    let dir = p.plugins.join("vector");
    mkdir(&dir).unwrap();
    let path = bin(p);
    mkdir(path.parent().unwrap()).unwrap();
    let mut m = install_vector(&dir, &path, b"old").unwrap();
    m["name"] = json!("vector");
    m["version"] = json!("v1");
    m["files"].as_object_mut().unwrap().remove("rides.toml");
    fs::remove_file(dir.join("rides.toml")).unwrap();
    m["checksum"] = json!(bundles::package_hash(
        &serde_json::from_value(m["files"].clone()).unwrap()
    ));
    fs::write(dir.join(".roca-plugin.json"), m.to_string()).unwrap();
    executable(&path, b"old").unwrap();
    let state = dir.join("state/index.db");
    fs::write(&state, b"index").unwrap();
    state
}
#[test]
fn TestEnsureAllPreflightsEveryBundleBeforeUpdatingAny() {
    let d = Lab::new();
    let p = paths(&d);
    bundles::ensure(&p, bundles::OPS).unwrap();
    let file = p.ops.parent().unwrap().join(".roca-plugin.json");
    let mut m: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    m["version"] = json!("old");
    fs::write(&file, m.to_string()).unwrap();
    mkdir(&p.home.join("bin")).unwrap();
    fs::write(bin(&p), "mine").unwrap();
    assert!(
        apply(&p, b"new")
            .unwrap_err()
            .contains("existing executable")
    );
    assert_eq!(fs::read_to_string(file).unwrap(), m.to_string());
    assert!(!p.cron.exists());
}

#[test]
fn TestPayloadEnvelopeRoundTripsAndReplacesTheExecutable() {
    let d = Lab::new();
    for data in ["first", "second"] {
        let mut payload = b"roca".to_vec();
        payload.extend_from_slice(data.as_bytes());
        payload.extend_from_slice(b"ROCA_VECTOR_V1\0\0");
        payload.extend_from_slice(&(data.len() as u64).to_le_bytes());
        payload.extend_from_slice(&Sha256::digest(data));
        let path = d.put("envelope", &payload);
        let read = || read_payload(&mut File::open(&path).unwrap());
        executable(&d.join("published"), &read().unwrap()).unwrap();
        assert_eq!(fs::read_to_string(d.join("published")).unwrap(), data);
        payload[4] ^= 1;
        fs::write(&path, payload).unwrap();
        assert!(read().unwrap_err().contains("checksum"));
    }
}

#[test]
fn TestBundledVectorRefreshAndCollisionPolicy() {
    let d = Lab::new();
    let p = paths(&d);
    apply(&p, b"one").unwrap();
    let s = p.plugins.join(VECTOR).join("state/db");
    fs::write(&s, "state").unwrap();
    assert!(apply(&p, b"two").unwrap_err().contains("differs"));
    assert_eq!(fs::read(bin(&p)).unwrap(), b"one");
    let meta = p.plugins.join(VECTOR).join(".roca-plugin.json");
    let mut m = existing_vector(meta.parent().unwrap()).unwrap().unwrap();
    m["version"] = json!("old");
    fs::write(&meta, m.to_string()).unwrap();
    apply(&p, b"two").unwrap();
    assert_eq!(fs::read(bin(&p)).unwrap(), b"two");
    assert_eq!(fs::read(&s).unwrap(), b"state");
    m["source"] = json!("foreign");
    fs::write(meta, m.to_string()).unwrap();
    assert!(apply(&p, b"three").unwrap_err().contains("collides"));
}

#[test]
fn TestBundledVectorMigratesLegacyInstall() {
    use std::os::unix::fs::MetadataExt;
    let d = Lab::new();
    let p = paths(&d);
    let index = legacy(&p);
    let ino = index.metadata().unwrap().ino();
    apply(&p, b"next").unwrap();
    let now = p.plugins.join(VECTOR).join("state/index.db");
    assert_eq!(now.metadata().unwrap().ino(), ino);
    assert_eq!(fs::read(&now).unwrap(), b"index");
    assert!(!index.exists());
    assert!(!now.with_file_name(".worker").exists());
    assert_eq!(fs::read(bin(&p)).unwrap(), b"next");
}

#[test]
fn TestBundledVectorRestoresLegacyNameWhenApplyFails() {
    let d = Lab::new();
    let p = paths(&d);
    let index = legacy(&p);
    fs::write(
        bin(&p).with_extension(format!("{}.tmp", std::process::id())),
        b"busy",
    )
    .unwrap();
    assert!(apply(&p, b"next").is_err());
    assert_eq!(fs::read(index).unwrap(), b"index");
    assert!(!p.plugins.join(VECTOR).exists());
    assert_eq!(
        existing_vector(&p.plugins.join("vector")).unwrap().unwrap()["name"],
        "vector"
    );
}

#[test]
fn TestBundledVectorRepairsOnlyAMissingSameVersionExecutable() {
    let d = Lab::new();
    let p = paths(&d);
    apply(&p, b"one").unwrap();
    let executable = bin(&p);
    fs::remove_file(&executable).unwrap();
    apply(&p, b"one").unwrap();
    assert_eq!(fs::read(&executable).unwrap(), b"one");
    fs::write(&executable, "mine").unwrap();
    assert!(
        apply(&p, b"one")
            .unwrap_err()
            .contains("changed since install")
    );
    assert_eq!(fs::read(executable).unwrap(), b"mine");
}

#[test]
fn TestBundledVectorRideChecksumIsTheSameAtTwoPrefixes() {
    let d = Lab::new();
    let install = |name: &str| {
        let dir = d.join(name);
        mkdir(&dir).unwrap();
        install_vector(&dir, &dir.join(PROGRAM), b"data").unwrap()["files"]["rides.toml"].clone()
    };
    let a = install("prefix1");
    assert!(a.is_string());
    assert_eq!(a, install("different"));
}
