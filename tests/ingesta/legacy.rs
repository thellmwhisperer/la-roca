use super::*;
use crate::port_lab::Lab;
fn source(h: &Lab, telemetry: bool) -> PathBuf {
    let p = h.join("source.db");
    let db = Connection::open(&p).unwrap();
    db.execute_batch(include_str!("fixtures/legacy.sql"))
        .unwrap();
    if telemetry {
        for q in [
            r##"ALTER TABLE exchanges ADD COLUMN model TEXT"##,
            r##"ALTER TABLE exchanges ADD COLUMN provider TEXT"##,
            r##"ALTER TABLE exchanges ADD COLUMN tokens_in INTEGER"##,
            r##"ALTER TABLE exchanges ADD COLUMN tokens_out INTEGER"##,
            r##"ALTER TABLE exchanges ADD COLUMN tokens_reasoning INTEGER"##,
            r##"ALTER TABLE exchanges ADD COLUMN cost_usd REAL"##,
            r##"ALTER TABLE memories ADD COLUMN source_model TEXT"##,
            r##"UPDATE exchanges SET model = 'claude-opus-4', provider = 'anthropic',
			 tokens_in = 11, tokens_out = 7, tokens_reasoning = 3, cost_usd = 0.25 WHERE id = 1"##,
            r##"UPDATE memories SET source_model = 'legacy-memory-model' WHERE id = 1"##,
        ] {
            db.execute_batch(q).unwrap();
        }
    }
    p
}
#[test]
fn TestLegacyStoreConnectionIsReadOnly() {
    let h = Lab::new();
    let path = source(&h, true);
    let db = db::connect(&path, true).unwrap();
    assert!(
        db.execute(
            r##"INSERT INTO sessions (session_id) VALUES ('must-not-land')"##,
            []
        )
        .is_err()
    );
    assert!(project(&db).is_ok());
}
#[test]
fn TestLegacyStoreAcceptsMeasuredSchemaWithoutOptionalProvenance() {
    let h = Lab::new();
    let v = read(&source(&h, false)).unwrap();
    assert_eq!(v.exchanges.len(), 2);
    assert_eq!(v.memories.len(), 5);
    for key in [
        "model",
        "provider",
        "tokens_in",
        "tokens_out",
        "tokens_reasoning",
        "cost_usd",
    ] {
        assert!(v.exchanges[0][key].is_null());
    }
    for m in v.memories {
        assert!(m["source_model"].is_null());
    }
}
#[test]
fn TestLegacyStoreRootsAndDetection() {
    let h = Lab::new();
    let plan = |cfg: &str, from_env: bool| {
        Plan::build(
            &h,
            cfg.parse::<toml::Table>().unwrap().into(),
            None,
            "macos",
            |k| {
                (from_env && k == concat!("ROCA_", "MADRE", "_DB_PATH"))
                    .then(|| "/env/store.db".into())
            },
        )
        .unwrap()
    };
    let empty = plan("", false);
    let db = h.join(concat!(".roca", "-", "madre", "/roca.db"));
    assert_eq!(empty.roots["legacy_store_db"], db);
    assert!(!empty.detected.contains(&SOURCE));
    assert_eq!(
        plan(
            "[defaults]\nlegacy_store_db_path='/declared/store.db'",
            false
        )
        .roots["legacy_store_db"],
        Path::new("/declared/store.db")
    );
    assert_eq!(
        plan("", true).roots["legacy_store_db"],
        Path::new("/env/store.db")
    );
    fs::create_dir_all(db.parent().unwrap()).unwrap();
    fs::write(db, "").unwrap();
    assert!(plan("", false).detected.contains(&SOURCE));
}
