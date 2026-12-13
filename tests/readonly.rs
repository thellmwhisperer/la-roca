//! The test measures the files from outside both CLI processes.
#[test]
fn read_only_preserves_databases_config_and_indices() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let tmp = root.join(".scratch/tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let status = std::process::Command::new("python3")
        .current_dir(root)
        .args(["-B", "tests/readonly_lab.py"])
        .env("TMPDIR", tmp)
        .env("TEST_CORE", env!("CARGO_BIN_EXE_roca"))
        .env("TEST_VECTOR", env!("CARGO_BIN_EXE_roca-vector"))
        .status()
        .unwrap();
    assert!(status.success());
}
