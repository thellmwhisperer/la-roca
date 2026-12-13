#![allow(non_snake_case)]
use super::*;
#[test]
fn TestCrossConcatenationEnvelopeAndValues() {
    let names = ["empty".into(), "remote".into()];
    let sets = [
        json!({"columns":["id","value"],"rows":[{"id":1152921504606853875i64,"value":7},{"id":null,"value":"7"}]}),
        json!({"columns":["missing"]}),
        json!({"rows":[{"value":2.5,"flag":true},{"flag":false}]}),
    ];
    let before = sets.clone();
    let result = gather(&names, &sets, || false).unwrap();
    let sql = r#"SELECT "origin","id","value",NULL AS "missing",NULL AS "flag" FROM "r_local" UNION ALL SELECT "origin",NULL AS "id",NULL AS "value","missing",NULL AS "flag" FROM "r_empty" UNION ALL SELECT "origin",NULL AS "id","value",NULL AS "missing","flag" FROM "r_remote""#;
    assert_eq!(
        result,
        json!({"columns":["origin","id","value","missing","flag"],"sql":sql,
 "rows":[{"origin":"local","id":1152921504606853875i64,"value":7,"missing":null,"flag":null},{"origin":"local","id":null,"value":"7","missing":null,"flag":null},{"origin":"remote","id":null,"value":2.5,"missing":null,"flag":true},{"origin":"remote","id":null,"value":null,"missing":null,"flag":false}],"row_count":4})
    );
    assert_eq!(sets, before);
    for cols in [
        vec!["origin"],
        vec!["Origin"],
        vec!["value", "value"],
        vec!["value", "VALUE"],
    ] {
        assert!(gather(&[], &[json!({"columns":cols})], || false).is_err());
    }
    let empty = gather(&[], &[json!({"columns":["text"]})], || false).unwrap();
    assert_eq!(empty["row_count"], 0);
    assert!(empty.get("rows").is_none());
    let long = gather(
        &[],
        &[json!({"columns":["text"],"rows":[{"text":"界".repeat(501)}]})],
        || false,
    )
    .unwrap();
    assert_eq!(long["rows"][0]["text"], format!("{}…", "界".repeat(499)));
    assert!(gather(&[], &[json!({"columns":["É","é"]})], || false).is_ok());
    assert_eq!(
        gather(&names, &sets, || true).unwrap_err().1,
        "context canceled"
    );
}
#[test]
fn TestCostCrossNoSQLiteConnections() {
    use rusqlite::ffi;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static OPENS: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn count(
        _: *mut ffi::sqlite3,
        _: *mut *mut std::ffi::c_char,
        _: *const ffi::sqlite3_api_routines,
    ) -> i32 {
        OPENS.fetch_add(1, Ordering::SeqCst);
        ffi::SQLITE_OK
    }
    // The extension sees all connections in its process. Run only this test
    // there to exclude parallel SQLite consumers from the measurement.
    if std::env::var("ROCA_TEST_CROSS_CONNECTIONS").as_deref() != Ok("1") {
        let f = crate::cli_contracts::Fixture::new();
        let o = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "remote::cross_contract::TestCostCrossNoSQLiteConnections",
            ])
            .env_clear()
            .env("HOME", &f.0.home)
            .env("TMPDIR", &f.0.home)
            .env("ROCA_TEST_CROSS_CONNECTIONS", "1")
            .current_dir(&f.0.home)
            .output()
            .unwrap();
        assert!(
            o.status.success() && String::from_utf8_lossy(&o.stdout).contains("1 passed"),
            "{o:?}"
        );
        return;
    }
    // SAFETY: count has SQLite's extension signature and does not access any
    // callback arguments. Its storage lives until this child process exits.
    unsafe {
        assert_eq!(ffi::sqlite3_auto_extension(Some(count)), ffi::SQLITE_OK);
    }
    let database = rusqlite::Connection::open_in_memory().unwrap();
    database.execute_batch("SELECT 1").unwrap();
    assert_eq!(OPENS.swap(0, Ordering::SeqCst), 1);
    TestCrossConcatenationEnvelopeAndValues();
    assert_eq!(OPENS.load(Ordering::SeqCst), 0);
}
