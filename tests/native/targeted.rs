#![allow(non_snake_case)]
use super::*;
#[test]
fn targeted_session_validation() {
    assert!(expand(&json!({"title":"missing id"})).is_err());
    let item =
        json!({"session_id":"example","title":"Public health research","project_name":"sample"});
    assert!(!expand(&item).unwrap().is_empty());
    assert!(!is_path("before/after"));
    assert!(is_path("src/main.rs"));
}
#[test]
fn TestSessionEmbeddingTextKeepsOnlyHumanContent() {
    for (title, want) in [
        (
            "Scottish public health 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef 123e4567-e89b-12d3-a456-426614174000",
            "Scottish public health",
        ),
        ("Useful /synthetic/work/health deadbeef", "Useful"),
        ("Personal wellbeing", "Personal wellbeing"),
    ] {
        let parts = expand(
            &json!({"title":title,"session_id":"s","project":"g-p-syntheticsextant000000000000"}),
        )
        .unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].text, format!("[{want}] {want}"))
    }
}

#[test]
fn TestCoreCLIResolvesSessionWithHumanProjectName() {
    let a=expand(&json!({"session_id":"session-design","title":"Synthetic canvas","project_name":"Synthetic orchard","project":"opaque"})).unwrap();
    assert_eq!(a.len(), 2);
    assert!(a[0].text.ends_with("Synthetic canvas"));
    assert!(a[1].text.ends_with("Synthetic orchard"));
    assert_eq!(a[0].key.0, a[1].key.0);
    assert_eq!(
        serde_json::from_str::<Value>(&a[1].locator).unwrap()["session_id"],
        "session-design"
    );
}

#[test]
fn TestStableSourceIDsUseCoreNaturalKeys() {
    let key = |title: &str| {
        expand(&json!({"title":title,"session_id":"session/a"}))
            .unwrap()
            .remove(0)
            .key
            .0
    };
    assert!(key("first title").starts_with("sessions/session%2Fa/"));
    assert_ne!(key("first title"), key("second title"));
    assert_eq!(key("first title"), key("first title"));
}
#[cfg(unix)]
#[test]
fn TestTargetedSessionDeltaIsObservableAndIdempotentThroughCLI() {
    use crate::{engine::Native, port_lab::Lab};
    use std::{env, fs, os::unix::fs::PermissionsExt, process::Command, time::Duration};
    if env::var_os("TEST_TARGETED_CLI").is_some() {
        let dir = setup::Directories {
            root: "plugins".into(),
            state: "state".into(),
        };
        let mut args = vec!["--source".into(), "sessions".into()];
        ingest(&dir, "lab.db", &mut args, true, |_, _| {
            Native::start("logs".into(), Duration::from_secs(3), || {
                Ok(|text: Option<&str>| {
                    if let Some(s) = text {
                        assert!(s.starts_with("search_document: "));
                        fs::write("observed", s).unwrap()
                    }
                    Ok((vec![1.; 768], "cpu", ""))
                })
            })
        })
        .unwrap();
        return;
    }
    let d = Lab::new();
    d.put("state/vector.db", "");
    d.put("state/vector.db.index.lock", "");
    let host = d.put(
        "host",
        r#"#!/bin/sh
test "$ROCA_READ_ONLY" = 1 || exit 2
while IFS= read -r line; do
case "$line" in
*SUM*) echo '{"result":{"rows":[{"total":1}]}}';;
*) echo '{"result":{"rows":[{"session_id":"demo","title":"Cobalt harbor"}]}}';;
esac
done
"#,
    );
    fs::set_permissions(&host, fs::Permissions::from_mode(0o700)).unwrap();
    for iteration in 0..2 {
        let o = Command::new(env::current_exe().unwrap())
            .current_dir(&*d)
            .env_clear()
            .env("HOME", &*d)
            .env("TEST_TARGETED_CLI", "yes")
            .env("ROCA_VECTOR_ROCA_BINARY", &host)
            .args([
                "--exact",
                "delta::tests::TestTargetedSessionDeltaIsObservableAndIdempotentThroughCLI",
                "--nocapture",
            ])
            .output()
            .unwrap();
        assert!(o.status.success(), "{o:?}");
        let doc = String::from_utf8(o.stdout).unwrap();
        assert!(
            doc.contains(&format!("\"unchanged\": {iteration}"))
                && doc.contains(&format!("\"added\": {}", 1 - iteration)),
            "{doc}"
        );
        let p = d.join("observed");
        if iteration == 0 {
            assert!(fs::read_to_string(&p).unwrap().contains("Cobalt harbor"));
            fs::remove_file(p).unwrap()
        } else {
            assert!(!p.exists())
        }
    }
}
