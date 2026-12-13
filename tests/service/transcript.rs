use std::{fs, path::Path};
pub fn seed(home: &Path) {
    let demo = home.join("w/demo");
    fs::create_dir_all(&demo).unwrap();
    let absolute = demo.to_string_lossy();
    let encoded = absolute
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>();
    let project = home.join(".claude/projects").join(encoded);
    fs::create_dir_all(project.join("memory")).unwrap();
    fs::write(project.join("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee.jsonl"),format!("{}\n{}\n",
 serde_json::json!({"type":"user","timestamp":"2026-08-01T10:00:00Z","cwd":demo,"message":{"content":"what is the sextant for"}}),
 serde_json::json!({"type":"assistant","timestamp":"2026-08-01T10:00:01Z","message":{"model":"fixture-upgrade-model","usage":{"input_tokens":3,"output_tokens":2},"content":[{"type":"text","text":"to know where you are"}]}}))).unwrap();
    fs::write(project.join("memory/sextant.md"),"---\nname: the-sextant\ntype: project\n---\nThe sextant measures the angle, not the position.\n").unwrap();
}
