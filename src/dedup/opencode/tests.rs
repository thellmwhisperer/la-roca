use super::*;
use std::fs;
#[test]
fn merge_and_restore_with_reordered_native_keys() -> Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".scratch")
        .join(format!("oc-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let path = dir.join("fixture.db");
    let backup = dir.join("original.db");
    let db = db::connect(&path, false)?;
    db.execute_batch(include_str!("../../db/schema/corpus.sql"))?;
    db.execute_batch(r#"
        CREATE TABLE plugin_schema(singleton INTEGER,plugin_name TEXT);
        INSERT INTO plugin_schema VALUES(1,'roca-corpus');
        INSERT INTO sessions(session_id,source_agent,started_at,metadata) VALUES
        ('opencode:abc1','opencode','2026','{"native_session_id":"abc8","opencode":{"source_exchange_ids":{"msg":4}}}'),
        ('opencode:abc8','opencode','2026','{"native_session_id":"abc8","opencode":{"source_exchange_ids":{"msg":1}}}'),
        ('other','codex','2026','{"parent_session_id":"opencode:abc1"}');
        INSERT INTO exchanges(id,session_id,exchange_number,human_text,agent_text,agent_timestamp) VALUES
        (1,'opencode:abc1',4,NULL,NULL,'2026'),
        (2,'opencode:abc1',4,NULL,'[tool list]','2026'),
        (3,'opencode:abc1',1,'legacy','answer','2025'),
        (4,'opencode:abc8',1,NULL,NULL,'2026');
        INSERT INTO thinking_blocks(session_id,exchange_number,full_text) VALUES
        ('opencode:abc1',4,'same'),('opencode:abc8',1,'same'),('opencode:abc1',1,'only');
        INSERT INTO tool_uses(session_id,exchange_number,tool_name) VALUES
        ('opencode:abc1',4,'list'),('opencode:abc8',1,'list'),('opencode:abc1',1,'legacy');
        INSERT INTO memories(layer,content,origin,source_session,source_sequence) VALUES
        ('project','memory','agent','opencode:abc1',1);
    "#)?;
    let initial = inspect(&path)?;
    let sha = initial["manifest_sha256"].as_str().unwrap();
    assert_eq!(initial["stats"]["exchanges"]["move"], 1);
    assert_eq!(initial["stats"]["duplicate_numbers"], 1);
    assert_eq!(snapshot(&path, &backup, sha)?["quick_check"], "ok");
    assert!(snapshot(&path, &backup, sha).is_err());
    let mut c = Invocation::default();
    for (k, v) in [
        ("opencode", "true"),
        ("apply", "true"),
        ("run-id", "test"),
        ("expected-manifest", sha),
        ("backup", backup.to_str().unwrap()),
    ] {
        c.flags.insert(k.into(), v.into());
    }
    assert!(execute(&c, &path, true).is_err());
    db.execute_batch("UPDATE exchanges SET human_text='changed' WHERE id=3;")?;
    assert!(execute(&c, &path, false).is_err());
    db.execute_batch(
        "UPDATE exchanges SET human_text='legacy' WHERE id=3;
        CREATE TRIGGER stop_merge BEFORE DELETE ON sessions BEGIN SELECT raise(ABORT,'test'); END;",
    )?;
    assert!(execute(&c, &path, false).is_err());
    assert_eq!(inspect(&path)?, initial);
    db.execute_batch("DROP TRIGGER stop_merge;")?;
    execute(&c, &path, false)?;
    assert_eq!(inspect(&path)?["stats"]["pairs"], 0);
    for sql in [
        "SELECT count(*) FROM exchanges WHERE id=4 AND agent_text='[tool list]'",
        "SELECT count(*) FROM exchanges WHERE id=3 AND session_id='opencode:abc8' AND exchange_number=2",
        "SELECT count(*) FROM tool_uses WHERE exchange_number=2 AND tool_name='legacy'",
        "SELECT count(*) FROM thinking_blocks WHERE exchange_number=2 AND full_text='only'",
        "SELECT count(*) FROM memories WHERE source_session='opencode:abc8' AND source_sequence=2",
        "SELECT count(*) FROM sessions WHERE json_extract(metadata,'$.parent_session_id')='opencode:abc8'",
        "SELECT count(*) FROM session_id_remaps WHERE old_id='opencode:abc1' AND canonical_id='opencode:abc8'",
    ] {
        assert_eq!(count(&db, sql)?, 1, "{sql}");
    }
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM exchange_id_remaps WHERE canonical_id=4"
        )?,
        2
    );
    c.flags.remove("apply");
    c.flags.insert("undo".into(), "true".into());
    db.execute_batch("UPDATE exchanges SET human_text='later' WHERE id=3;")?;
    assert!(execute(&c, &path, false).is_err());
    db.execute_batch("UPDATE exchanges SET human_text='legacy' WHERE id=3;")?;
    execute(&c, &path, false)?;
    assert_eq!(inspect(&path)?, initial);
    drop(db);
    fs::remove_dir_all(dir)?;
    Ok(())
}
