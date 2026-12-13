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
