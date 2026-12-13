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
