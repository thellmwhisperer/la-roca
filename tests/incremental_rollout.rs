// A rollout still being written can contain calls without a completed turn.
// Rescanning it must preserve the order and identity of these calls.
use serde_json::{Value, json};
use std::{fs, process::Command};
#[test]
fn growing_rollout_does_not_duplicate_calls() {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".scratch");
    fs::create_dir_all(&base).unwrap();
    let home = base.join(format!(
        "rollout-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let sessions = home.join(".codex/sessions");
    let qwen = home.join(".qwen/projects/demo");
    fs::create_dir_all(&sessions).unwrap();
    fs::create_dir_all(&qwen).unwrap();
    fs::write(qwen.join("settings.json"), "{}").unwrap();
    let file = sessions.join("rollout-demo.jsonl");
    let mut lines=json!({"type":"session_meta","payload":{"id":"demo","timestamp":"2026-12-10T10:00:00Z","cwd":"/demo"}}).to_string();
    let call = |name: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_roca"))
            .env_clear()
            .env("HOME", &home)
            .env("TMPDIR", &home)
            .env("ROCA_VECTOR_OFFLINE", "1")
            .current_dir(&home)
            .args([name, "--json", "--db-path"])
            .arg(home.join(".roca/roca.db"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    for i in 1..=3 {
        lines.push('\n');
        lines+=&json!({"type":"response_item","payload":{"type":"function_call","name":"demo_tool","arguments":"{}","call_id":format!("call-{i}")}}).to_string();
        fs::write(&file, format!("{lines}\n")).unwrap();
        let doc = call(if i == 1 { "init" } else { "ingest" });
        let ingest = doc.get("ingest").unwrap_or(&doc);
        assert_eq!(ingest["errors"], 0);
        assert_eq!(ingest["counts_after"]["tool_uses"], i);
        assert_eq!(ingest["delta"]["tool_uses"], 1);
    }
    let doc = call("ingest");
    assert_eq!(doc["delta"]["tool_uses"], 0);
    assert_eq!(doc["counts_after"]["tool_uses"], 3);
    fs::remove_dir_all(home).unwrap();
}
