#![allow(non_snake_case)]
use super::*;
use crate::{port_home::paths, port_lab::Lab};
use std::os::unix::fs::symlink;
pub(super) fn data(names: &[&str]) -> Value {
    let databases:Vec<_>=names.iter().map(|n|json!({"name":n,"path":format!("{n}.db"),"alias":format!("plugin_{n}"),"attachment":"on-demand","custody":true,"retention":"manual"})).collect();
    let semantics:Vec<_>=names.iter().map(|n|json!({"database":n,"description":"sample","questions":["How many?"],"tables":[{"name":"entries","description":"stored","columns":["id"]}]})).collect();
    json!({"schema":1,"name":"sample","binary":"roca","version":"v1","databases":databases,"semantic":{"databases":semantics}})
}
pub(super) fn tool() -> Value {
    json!({"schema":1,"name":"sample","version":"v1","kind":"executable","state_directory":"state"})
}
pub(super) fn build(d: &Lab, m: &Value, files: &[(&str, &str)]) -> Result<Package> {
    let path = d.join("pkg");
    db::mkdir(&path)?;
    let mut sums = String::new();
    let meta = m.to_string();
    for (file, body) in files.iter().copied().chain([(META, meta.as_str())]) {
        let p = path.join(file);
        fs::write(&p, body).unwrap();
        if file == "roca-sample" {
            fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap()
        }
        sums += &format!("{:x}  {file}\n", Sha256::digest(body));
    }
    fs::write(path.join(SUMS), sums).unwrap();
    Package::inspect(path.to_str().unwrap(), &paths(d))
}
pub(super) fn install(d: &Lab, pkg: &Package, previous: Option<&Value>) -> PathBuf {
    let p = paths(d);
    let dir = p.plugins.join("sample");
    pkg.apply(&p, &dir, previous).unwrap();
    dir
}
pub(super) fn packaged(d: &Lab) -> Package {
    build(d, &data(&["records"]), &[("records.db", "seed")]).unwrap()
}
fn uninstall(d: &Lab) -> PathBuf {
    let p = paths(d);
    let c =
        Invocation::parse(&["plugin", "uninstall", "sample", "--yes", "--json"].map(String::from));
    distribution::uninstall_plugin(&c, &p, false).unwrap();
    assert!(!p.plugins.join("sample").exists());
    fs::read_dir(p.data.join("plugin-custody"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
}
const RIDE: &str = "[ride.scan]\ncommand = \"roca sample scan\"\n";
fn with_rides(d: &Lab, ride: &str) -> Result<Package> {
    build(
        d,
        &data(&["records"]),
        &[("records.db", "seed"), ("rides.toml", ride)],
    )
}
#[test]
fn TestExecutableNameKeepsAFamilyPrefix() {
    for name in ["sample", "roca-sample"] {
        let m = json!({"name":name});
        let f = Sums::from([("roca-sample".into(), String::new())]);
        assert_eq!(executable(&m, &f), "roca-sample");
    }
}

#[test]
fn TestInspectAcceptsAnOptionalCompanionDeclaration() {
    let d = Lab::new();
    let mut m = tool();
    m["companion"] = json!({"executable":"roca-sample","args":["serve"]});
    let files = [("roca-sample", "bin")];
    assert!(build(&d, &m, &files).is_ok());
    m["companion"]["executable"] = json!("wrong");
    assert!(build(&d, &m, &files).is_err());
}

#[test]
fn TestInspectVerifiesTheSourceAndClassifiesItsRisk() {
    for exec in [true, false] {
        let d = Lab::new();
        let pkg = if exec {
            build(&d, &tool(), &[("roca-sample", "bin")]).unwrap()
        } else {
            packaged(&d)
        };
        assert_eq!(
            pkg.receipt["risk"],
            if exec { "executable" } else { "data-only" }
        );
        fs::write(pkg.source.join(META), "corrupted").unwrap();
        assert!(
            Package::inspect(pkg.source.to_str().unwrap(), &paths(&d))
                .err()
                .unwrap()
                .contains("checksum")
        );
    }
}

#[test]
fn TestInspectAcceptsAndVerifiesAnOptionalRideManifest() {
    let d = Lab::new();
    let pkg = with_rides(&d, RIDE).unwrap();
    assert_eq!(pkg.receipt["risk"], "executable");
    assert!(pkg.files.contains_key("rides.toml"));
    fs::write(pkg.source.join("rides.toml"), "changed").unwrap();
    assert!(Package::inspect(pkg.source.to_str().unwrap(), &paths(&d)).is_err());
    assert!(with_rides(&d, &format!("{RIDE}gate = \"after_compact\"\n")).is_err());
}

#[test]
fn TestVerifyInstalledPayloadRejectsTamperedRidesAndManifestIdentity() {
    let d = Lab::new();
    let pkg = with_rides(&d, RIDE).unwrap();
    let dir = install(&d, &pkg, None);
    let check = || crate::cron::rides::installed(&dir, "sample");
    assert_eq!(check().unwrap().unwrap(), RIDE);
    fs::write(dir.join("rides.toml"), "changed").unwrap();
    assert!(check().is_err());
    fs::write(dir.join("rides.toml"), RIDE).unwrap();
    let mut bad = pkg.receipt;
    bad["name"] = json!("other");
    fs::write(dir.join(RECEIPT), bad.to_string()).unwrap();
    assert!(check().is_err());
}

#[test]
fn TestInstallRefusesASourceFileSwappedForASymlinkAfterInspection() {
    let d = Lab::new();
    let pkg = packaged(&d);
    let file = pkg.source.join("records.db");
    fs::remove_file(&file).unwrap();
    symlink(d.put("same", "seed"), file).unwrap();
    let p = paths(&d);
    let target = p.plugins.join("sample");
    assert!(pkg.apply(&p, &target, None).is_err());
    assert!(!target.exists());
}

#[test]
fn TestInstallUpdateAndUninstallPreservePluginOwnedData() {
    let d = Lab::new();
    let pkg = packaged(&d);
    let dir = install(&d, &pkg, None);
    for file in ["records.db", "records.vector.db", "records.vector.db-wal"] {
        fs::write(dir.join(file), file).unwrap()
    }
    let mut m = data(&["records"]);
    m["version"] = json!("v2");
    let new = build(&d, &m, &[("records.db", "reset")]).unwrap();
    install(&d, &new, Some(&pkg.receipt));
    let saved = uninstall(&d);
    for file in ["records.db", "records.vector.db", "records.vector.db-wal"] {
        assert_eq!(fs::read_to_string(saved.join(file)).unwrap(), file)
    }
}

#[test]
fn TestFederatedManifestInstallsAndPreservesEveryDeclaredDatabase() {
    let d = Lab::new();
    let mut m = data(&["records", "runs"]);
    let files = [("records.db", "fresh"), ("runs.db", "new")];
    let a = build(&d, &m, &files).unwrap();
    let dir = install(&d, &a, None);
    for (f, _) in files {
        fs::write(dir.join(f), f).unwrap()
    }
    m["version"] = json!("v2");
    let b = build(&d, &m, &files).unwrap();
    install(&d, &b, Some(&a.receipt));
    for (f, _) in files {
        assert_eq!(fs::read_to_string(dir.join(f)).unwrap(), f);
    }
}

#[test]
fn TestAFederatedPackageDeclaresEitherTheHostBinaryOrOneItShips() {
    let d = Lab::new();
    let mut m = data(&["records"]);
    let files = [("records.db", "data"), ("roca-sample", "bin")];
    assert!(build(&d, &m, &files[..1]).is_ok());
    m["binary"] = json!("roca-sample");
    assert!(build(&d, &m, &files[..1]).is_err());
    assert!(build(&d, &m, &files).is_ok());
    m["binary"] = json!("foreign");
    assert!(build(&d, &m, &files).is_err());
}

#[test]
fn TestFederatedManifestNamesMustSurviveTheWholeLifecycle() {
    let d = Lab::new();
    let mut m = data(&["records"]);
    m["name"] = json!("unsafe.name");
    assert!(
        build(&d, &m, &[("records.db", "")])
            .err()
            .unwrap()
            .contains("safe name")
    );
}

#[test]
fn TestExecutableOnlyPackageOwnsAndPreservesItsStateDirectory() {
    let d = Lab::new();
    let mut m = tool();
    let a = build(&d, &m, &[("roca-sample", "one")]).unwrap();
    let dir = install(&d, &a, None);
    let index = dir.join("state/index.db");
    fs::write(&index, "saved").unwrap();
    m["version"] = json!("v2");
    let b = build(&d, &m, &[("roca-sample", "two")]).unwrap();
    install(&d, &b, Some(&a.receipt));
    assert_eq!(fs::read(index).unwrap(), b"saved");
    assert_eq!(fs::read(d.join(".local/bin/roca-sample")).unwrap(), b"two");
    m["state_directory"] = json!("other");
    assert!(
        build(&d, &m, &[("roca-sample", "three")])
            .unwrap()
            .check_update(&dir, &b.receipt)
            .is_err()
    );
}

#[test]
fn TestCustodialUninstallArchivesTheWholePlugin() {
    let d = Lab::new();
    let pkg = packaged(&d);
    let dir = install(&d, &pkg, None);
    fs::write(dir.join("operator"), "custom").unwrap();
    let saved = uninstall(&d);
    for f in [RECEIPT, SUMS, META, "records.db", "operator"] {
        assert!(saved.join(f).is_file())
    }
}

#[test]
fn TestInstallOverAnExistingPluginNamesTheExactUpdateInvocation() {
    let d = Lab::new();
    let mut pkg = packaged(&d);
    pkg.receipt["source"] = json!("owner/project");
    let dir = install(&d, &pkg, None);
    let e = pkg.apply(&paths(&d), &dir, None).unwrap_err();
    assert!(e.contains("roca plugin update sample owner/project"));
}

#[test]
fn TestRecoverUpdateRestoresTransferredVectorSidecars() {
    let d = Lab::new();
    let p = paths(&d);
    let first = packaged(&d);
    let dir = install(&d, &first, None);
    fs::write(dir.join("records.db"), "retained").unwrap();
    let previous = p.plugins.join(".sample.previous");
    fs::rename(&dir, &previous).unwrap();
    let mut m = data(&["records"]);
    m["version"] = json!("v2");
    let new = build(&d, &m, &[("records.db", "fresh")]).unwrap();
    install(&d, &new, None);
    for n in ["records.vector.db", "records.vector.db-wal"] {
        fs::write(dir.join(n), n).unwrap()
    }
    recovery::recover(&p.plugins, "sample").unwrap();
    assert_eq!(fs::read(dir.join("records.db")).unwrap(), b"retained");
    for n in ["records.vector.db", "records.vector.db-wal"] {
        assert_eq!(fs::read_to_string(dir.join(n)).unwrap(), n)
    }
}

#[test]
fn TestInterruptedUpdateRecoveryTombstoneConverges() {
    for (pending, linked, empty) in [
        (true, true, false),
        (false, true, false),
        (false, false, true),
        (false, false, false),
    ] {
        let d = Lab::new();
        let p = paths(&d);
        let pkg = build(&d, &tool(), &[("roca-sample", "old")]).unwrap();
        let dir = install(&d, &pkg, None);
        fs::write(dir.join("state/index.db"), "remain").unwrap();
        if pending {
            fs::rename(&dir, p.plugins.join(".sample.previous")).unwrap();
        }
        let t = p.plugins.join(".sample.recovery");
        fs::create_dir(&t).unwrap();
        let j = t.with_added_extension("journal");
        let proof = format!(
            "roca-plugin-update-recovery-v1\nsample\n{}\n",
            text(&pkg.receipt, "checksum")
        );
        fs::write(&j, &proof).unwrap();
        if !empty {
            fs::write(t.join("partial"), "bytes").unwrap();
            let marker = t.join(".roca-update-recovery");
            if linked {
                fs::hard_link(&j, marker).unwrap()
            } else {
                fs::write(marker, proof).unwrap()
            }
        }
        let result = recovery::recover(&p.plugins, "sample");
        if linked || empty {
            result.unwrap();
            recovery::recover(&p.plugins, "sample").unwrap();
            assert!(!t.exists() && !j.exists())
        } else {
            assert!(result.is_err());
            assert!(t.join("partial").exists());
        }
        assert_eq!(fs::read(dir.join("state/index.db")).unwrap(), b"remain");
    }
}
