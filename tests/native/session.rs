use super::*;
#[test]
#[allow(non_snake_case)]
fn TestZcodeHookJSONWrapsAdditionalContext() {
    assert_eq!(zcode_json(""), "{}\n");
    assert_eq!(
        zcode_json("latest handoff"),
        "{\"additionalContext\":\"latest handoff\"}\n"
    );
}
#[test]
fn edit() {
    let home = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".scratch")
        .join(format!("session-{}", std::process::id()));
    fs::create_dir_all(&home).unwrap();
    let path = home.join("operator-file");
    let content = format!(
        r#"#!/bin/bash
# Managed by roca hooks install zcode.
set -euo pipefail
if OUTPUT=$('{}/bin/roca' hooks run session --runtime zcode 2>/dev/null) && [ -n "$OUTPUT" ]; then
  printf '%s\n' "$OUTPUT"
else
  printf '{{}}\n'
fi
"#,
        home.display()
    );
    fs::write(&path, &content).unwrap();
    let previous = fs::read(&path).unwrap();
    assert_eq!(previous, content.as_bytes());
    fs::write(&path, format!("{content}# operator edit\n")).unwrap();
    let err = skills::replace_checked(
        &path,
        Some(&previous),
        format!("{content}# refreshed\n").as_bytes(),
    )
    .unwrap_err();
    assert!(!home.join("operator-file.roca.bak").exists());
    assert!(!err.is_empty());
    fs::remove_dir_all(home).unwrap();
}
#[allow(non_snake_case)]
#[test]
fn TestSessionHookStdoutSpeaksEachHarnessOwnEnvelope() {
    for (r, want) in [
        (
            "claude",
            r#"{"hookSpecificOutput":{"additionalContext":"context","hookEventName":"SessionStart"}}"#,
        ),
        (
            "codex",
            r#"{"hookSpecificOutput":{"additionalContext":"context","hookEventName":"SessionStart"}}"#,
        ),
        ("cursor", r#"{"additional_context":"context"}"#),
        ("zcode", r#"{"additionalContext":"context"}"#),
        ("pi", "context"),
        ("opencode", "context"),
    ] {
        assert_eq!(session_output(r, "context").trim(), want);
        if !matches!(r, "pi" | "opencode") {
            assert_eq!(session_output(r, ""), "{}\n");
        }
    }
}
