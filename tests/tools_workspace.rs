//! The roca package ships only product binaries; packaging tools live in roca-tools.
use serde_json::Value;
use std::process::Command;

#[test]
fn roca_package_has_only_product_binaries() {
    let out = Command::new(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "metadata",
            "--no-deps",
            "--offline",
            "--locked",
            "--format-version",
            "1",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let meta: Value = serde_json::from_slice(&out.stdout).unwrap();
    let bins = |name: &str| -> Vec<String> {
        let pkg = meta["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .unwrap();
        let mut v: Vec<String> = pkg["targets"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["kind"][0] == "bin")
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        v.sort();
        v
    };
    assert_eq!(bins("roca"), ["roca", "roca-vector"]);
    assert_eq!(
        bins("roca-tools"),
        ["bundle-vector", "fixture", "model-release", "package"]
    );
}
