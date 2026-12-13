#![allow(non_snake_case)]
use super::*;
fn uninstall(d: &Lab, name: &str, flag: &str) -> String {
    let exe = d.join(name);
    fs::copy(env!("CARGO_BIN_EXE_roca"), &exe).unwrap();
    ok(isolated(d, exe)
        .args(["uninstall", flag, "--json"])
        .output()
        .unwrap())
}
#[test]
fn TestABinaryThatIsNotRocaIsNotDeleted() {
    let d = Lab::new();
    let out = uninstall(&d, "tool", "--keep-data");
    assert!(d.join("tool").is_file());
    assert!(out.contains("not a roca binary"));
}

#[test]
fn TestKeepingTheDataLeavesTheDatabaseWhereItIs() {
    let d = Lab::new();
    let db = d.put(".roca/roca.db", "data");
    uninstall(&d, "roca", "--keep-data");
    assert_eq!(fs::read(db).unwrap(), b"data");
    assert!(!d.join("roca").exists());
}
