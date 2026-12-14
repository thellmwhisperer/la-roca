//! The package metadata and the pinned toolchain are part of the crate contract.
#[test]
fn cargo_manifest_declares_package_metadata() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let manifest: toml::Table = toml::from_str(&text).unwrap();
    let package = manifest["package"].as_table().unwrap();
    for (key, expected) in [
        ("repository", "https://github.com/thellmwhisperer/la-roca"),
        ("readme", "README.md"),
        ("rust-version", "1.93"),
    ] {
        assert_eq!(
            package.get(key).and_then(|v| v.as_str()),
            Some(expected),
            "{key}"
        );
    }
    let description = package.get("description").and_then(|v| v.as_str());
    assert!(
        description.is_some_and(|d| !d.trim().is_empty()),
        "description"
    );
}

#[test]
fn rust_toolchain_pins_ci_channel() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(root.join("rust-toolchain.toml")).unwrap();
    let file: toml::Table = toml::from_str(&text).unwrap();
    let channel = file["toolchain"].as_table().unwrap()["channel"].as_str();
    assert_eq!(channel, Some("1.93.1"));
}
