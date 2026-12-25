#![allow(non_snake_case)]
use super::*;

fn init(d: &Lab) -> Value {
    cli(
        d,
        &[
            "init",
            "--json",
            "--db-path",
            d.join(".roca/roca.db").to_str().unwrap(),
        ],
    )
}
fn fails(o: &Output, s: &str) {
    assert!(
        !o.status.success() && String::from_utf8_lossy(&o.stderr).contains(s),
        "expected {s}: {}",
        streams(o)
    );
    assert_eq!(o.status.code(), Some(1));
}

#[test]
fn TestStoreRejectsANonIntegerSupersedesFlag() {
    let d = Lab::new();
    init(&d);
    fails(
        &run(&d, &["store", "--supersedes", "abc"]),
        r#"invalid argument "abc" for "--supersedes" flag: not an integer"#,
    );
}

#[test]
fn TestHandoffLatestRejectsANonBooleanAllProjectsFlag() {
    let d = Lab::new();
    init(&d);
    fails(
        &run(&d, &["handoff", "latest", "--all-projects=maybe"]),
        r#"invalid argument "maybe" for "--all-projects" flag: not a boolean"#,
    );
}

#[test]
fn TestStoreRejectsANonIntegerSupersedesArgument() {
    let d = Lab::new();
    init(&d);
    let replies = oracle::mcp(
        &d,
        false,
        &[(
            "roca_store",
            json!({"layer":"discovery","content":"synthetic","origin":"agent","supersedes":"abc"}),
        )],
    );
    let r = &replies[0];
    assert_eq!(r["isError"], true, "{r}");
    assert!(
        r["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains(r#"supersedes must be an integer, got "abc""#),
        "{r}"
    );
}

#[cfg(feature = "vector")]
#[test]
fn TestVectorQueryRejectsANonIntegerK() {
    let d = Lab::new();
    let o = Command::new(env!("CARGO_BIN_EXE_roca-vector"))
        .env_clear()
        .current_dir(&*d)
        .env("HOME", &*d)
        .env("TMPDIR", &*d)
        .env("ROCA_VECTOR_OFFLINE", "1")
        .args(["query", "synthetic question", "abc"])
        .output()
        .unwrap();
    assert!(
        !o.status.success()
            && String::from_utf8_lossy(&o.stderr).contains(r#"k must be an integer, got "abc""#),
        "{}",
        streams(&o)
    );
    assert_eq!(o.status.code(), Some(1));
}
