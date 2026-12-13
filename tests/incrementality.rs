//! External users own the transaction, including failed or rolled-back scans.
use roca::incrementality::{Target, load_state, record_state, unchanged, unchanged_metadata};
use rusqlite::Connection;

#[test]
fn state_is_transactional_and_failed_files_are_retried() -> rusqlite::Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../src/db/schema/schema.sql"))?;
    let target = Target {
        path: "example".into(),
        kind: "opencode_database",
        agent: "opencode",
        machine: "sample".into(),
        ..Default::default()
    };
    let fp = "stamp:digest:machine:sample";
    let tx = db.transaction()?;
    record_state(&tx, &target, fp, "", "{}")?;
    tx.rollback()?;
    assert!(load_state(&db)?.is_empty());
    for error in ["", "incomplete"] {
        let tx = db.transaction()?;
        record_state(&tx, &target, fp, error, "{}")?;
        tx.commit()?;
        let state = load_state(&db)?;
        assert_eq!(unchanged(&state, &target.path, fp), error.is_empty());
        assert_eq!(
            unchanged_metadata(&state, &target.path, "stamp", "sample"),
            error.is_empty()
        );
        assert!(!unchanged_metadata(&state, &target.path, "stamp", "other"));
    }
    Ok(())
}

#[test]
fn same_length_replacement_is_not_the_locked_file() -> std::io::Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".scratch")
        .join(format!("same-{}", std::process::id()));
    std::fs::create_dir_all(&root)?;
    let path = root.join("original");
    let linked = root.join("linked");
    std::fs::write(&path, "abc")?;
    let file = std::fs::File::open(&path)?;
    std::fs::hard_link(&path, &linked)?;
    assert!(roca::still_same(&file, &linked)?);
    std::fs::remove_file(&linked)?;
    std::fs::write(&linked, "abc")?;
    assert!(!roca::still_same(&file, &linked)?);
    std::fs::remove_dir_all(root)
}
