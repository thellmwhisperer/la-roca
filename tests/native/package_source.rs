use super::*;
#[test]
fn refuse_unsafe_sources() {
    for name in ["../outside", "a/b", "a.b", "", "name\n"] {
        assert!(!safe_name(name));
    }
    assert!(safe_name("test-plugin_2"));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".scratch")
        .join(format!("pkg-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let file = root.join("payload");
    fs::write(&file, "a").unwrap();
    let hash = format!("{:x}", Sha256::digest(b"a"));
    let mut bytes = Vec::new();
    verify(&root, "payload", &hash, &mut bytes).unwrap();
    assert_eq!(bytes, b"a");
    fs::write(&file, "b").unwrap();
    assert!(verify(&root, "payload", &hash, &mut Vec::new()).is_err());
    fs::remove_dir_all(root).unwrap();
}
