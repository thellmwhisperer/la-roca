use super::ids::export_id;
use super::lab::Home;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
pub(super) fn source(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/ingest/testdata")
        .join(path)
}
pub(super) fn db() -> Home {
    let h = Home::new();
    h.init();
    h
}
pub(super) fn load(h: &Home, name: &str) -> Value {
    h.run(&["ingest", source(name).to_str().unwrap()])
}
pub(super) fn delta(r: &Value, sessions: i64, exchanges: i64, memories: i64) {
    assert_eq!(r["errors"], 0, "{r}");
    assert_eq!(
        r["delta"],
        json!({"sessions":sessions,"exchanges":exchanges,"memories":memories,"thinking_blocks":0,"tool_uses":0})
    );
}
const LEGACY: &str = "openai-export-v1";
const SHARDS: &str = "openai-export-sharded";
const CLAUDE: &str = "anthropic-export";
fn models(h: &Home) {
    for (text, model) in [
        ("Call it Amber Kestrel.", "gpt-synthetic-message"),
        (
            "The alternate branch calls it Silver Heron.",
            "gpt-synthetic-default",
        ),
    ] {
        assert_eq!(
            h.value::<String>(&format!(
                "SELECT model FROM exchanges WHERE agent_text='{text}'"
            )),
            model
        );
    }
}
#[test]
fn TestDeclaredChatGPTExportIsIdempotentAndNewerExportAddsOnlyDelta() {
    let h = db();
    let first = load(&h, LEGACY);
    delta(&first, 1, 2, 0);
    assert_eq!(first["records_excluded"], 5);
    assert_eq!(first["records_discarded"], 0);
    assert_eq!(
        h.count("sessions WHERE project IS NOT NULL AND project<>''"),
        0
    );
    let second = load(&h, LEGACY);
    delta(&second, 0, 0, 0);
    assert_eq!(second["files_skipped"], 1);
    let next = load(&h, "openai-export-v2");
    delta(&next, 1, 2, 0);
    let c = &next["sources"]["chatgpt-web"];
    for (key, count) in [
        ("sessions", 1),
        ("sessions_updated", 1),
        ("exchanges", 2),
        ("exchanges_unchanged", 2),
    ] {
        assert_eq!(c[key], count);
    }
    assert_eq!(h.count("sessions"), 2);
    assert_eq!(h.count("exchanges"), 4);
    models(&h);
    assert_eq!(
        h.count("exchanges WHERE agent_text='Call it Amber Kestrel.' AND provider='openai'"),
        1
    );
}
#[test]
fn TestDeclaredChatGPTExportAssignsOnlySnorlaxVirtualProjects() {
    let h = db();
    delta(&load(&h, "openai-export-projects"), 4, 4, 0);
    let project = "g-p-syntheticorchard000000000000";
    assert_eq!(h.column("SELECT coalesce(project,'') FROM sessions WHERE source_agent='chatgpt-web' ORDER BY session_id"),[project,project,"",""]);
}
#[test]
fn TestChatGPTExportIsNeverDiscoveredWithoutADeclaration() {
    let h = db();
    h.file(
        "downloads/openai-export/conversations.json",
        fs::read(source("openai-export-v1/conversations.json")).unwrap(),
    );
    let r = h.ingest();
    assert_eq!(r["scanned"]["chatgpt_web_export_files"], 0);
    assert!(r["sources"]["chatgpt-web"].is_null());
    assert_eq!(h.count("sessions"), 0);
}
#[test]
fn TestDeclaredShardedChatGPTExportIngestsEveryShard() {
    let h = db();
    let r = load(&h, SHARDS);
    delta(&r, 3, 4, 0);
    assert_eq!(r["scanned"]["chatgpt_web_export_files"], 3);
    assert_eq!(r["files_read"], 3);
    assert_eq!(r["files_excluded"], 0);
    assert!(r["warnings"].is_null());
    for (text, model) in [
        ("Call it Amber Kestrel.", "gpt-synthetic-sharded-message"),
        (
            "The alternate branch calls it Silver Heron.",
            "gpt-synthetic-sharded-default",
        ),
        (
            "Calibrate the synthetic star tracker.",
            "gpt-synthetic-second-default",
        ),
    ] {
        assert_eq!(
            h.count(&format!(
                "exchanges WHERE agent_text='{text}' AND model='{model}' AND provider='openai'"
            )),
            1
        );
    }
}
#[test]
fn TestOverlappingChatGPTExportsKeepTheRicherLegacyRows() {
    for separate in [false, true] {
        let h = db();
        if separate {
            load(&h, SHARDS);
            load(&h, LEGACY);
        } else {
            for (dir, name) in [
                (LEGACY, "conversations.json"),
                (SHARDS, "conversations-000.json"),
                (SHARDS, "conversations-001.json"),
            ] {
                h.file(
                    &format!("mixed/{name}"),
                    fs::read(source(dir).join(name)).unwrap(),
                );
            }
            h.run(&["ingest", "mixed"]);
        }
        assert_eq!(h.count("sessions WHERE source_agent='chatgpt-web'"), 2);
        assert_eq!(
            h.count(
                "exchanges e JOIN sessions s USING(session_id) WHERE s.source_agent='chatgpt-web'"
            ),
            3
        );
        models(&h);
    }
}
#[test]
fn TestChatGPTExchangesWithNoRecordedSignalAreOnlyFilled() {
    let h = db();
    load(&h, LEGACY);
    assert_eq!(
        h.count(r##"sessions WHERE metadata LIKE '%source_exchange_signal%'"##),
        1
    );
    h.corpus()
        .execute_batch(
            r##"UPDATE sessions
		SET metadata = json_remove(metadata, '$.chatgpt_web.source_exchange_signal')
		WHERE source_agent = 'chatgpt-web'"##,
        )
        .unwrap();
    assert_eq!(
        h.count(r##"sessions WHERE metadata LIKE '%source_exchange_signal%'"##),
        0
    );
    load(&h, SHARDS);
    models(&h);
}
#[test]
fn TestDeclaredChatGPTCodexExportIsNeverDiscoveredWithoutADeclaration() {
    let h = db();
    h.file(
        "downloads/export/codex.json",
        fs::read(source(SHARDS).join("codex.json")).unwrap(),
    );
    let r = h.ingest();
    assert!(r["sources"]["codex-cloud"].is_null());
    assert_eq!(r["scanned"]["chatgpt_web_export_files"], 0);
    assert_eq!(h.count("sessions"), 0);
}
#[test]
fn TestDeclaredChatGPTExportIngestsCodexJSONUnderADistinctSource() {
    let h = db();
    let r = load(&h, SHARDS);
    assert_eq!(r["scanned"]["chatgpt_web_export_files"], 3);
    assert_eq!(r["files_read"], 3);
    assert_eq!(r["files_excluded"], 0);
    let c = &r["sources"]["codex-cloud"];
    assert_eq!(c["sessions"], 1);
    assert_eq!(c["exchanges"], 1);
    assert_eq!(h.count(&format!("sessions s JOIN exchanges e USING(session_id) WHERE session_id='{}' AND s.source_agent='codex-cloud' AND source_surface='Codex CLI' AND title='Synthetic cloud Codex hatch' AND coalesce(e.model,'')='' AND coalesce(e.provider,'')='' AND coalesce(s.project,'')=''",export_id(0x60000000,1))),1);
}
#[test]
fn TestOverlappingLocalCodexRolloutKeepsTheRicherRow() {
    for cloud_first in [true, false] {
        let h = db();
        let id = "fixture-codex-overlap";
        h.file("cloud/conversations.json", "[]");
        h.file("cloud/codex.json",[r##"[
	  {"id":""##,id,r##"","title":"Synthetic cloud title","archived":false,"turns":[
	    {"id":"u","role":"user","input_items":[{"type":"message","role":"user","content":[{"content_type":"text","text":"Open the imaginary hatch."}]}]},
	    {"id":"a","role":"assistant","previous_turn_id":"u","turn_status":"TaskTurnStatusEnum.COMPLETED","output_items":[
	      {"type":"message","role":"assistant","content":[{"content_type":"text","text":"The hatch is open."}]}
	    ]}
	  ]}
	]"##].concat());
        if cloud_first {
            h.run(&["ingest", "cloud"]);
        }
        h.file(".codex/sessions/2026/08/01/rollout-overlap.jsonl",[r##"{"type":"session_meta","timestamp":"2026-08-01T12:00:00Z","payload":{"id":""##,id,r##"","cwd":"/synthetic/lighthouse","timestamp":"2026-08-01T12:00:00Z","model_provider":"openai"}}
{"type":"turn_context","timestamp":"2026-08-01T12:00:01Z","payload":{"model":"gpt-synthetic-local"}}
{"type":"event_msg","timestamp":"2026-08-01T12:00:01Z","payload":{"type":"user_message","message":"Open the imaginary hatch."}}
{"type":"event_msg","timestamp":"2026-08-01T12:00:02Z","payload":{"type":"task_complete","last_agent_message":"The hatch is open."}}
"##].concat());
        h.ingest();
        if !cloud_first {
            h.run(&["ingest", "cloud"]);
        }
        assert_eq!(
            h.count("sessions WHERE session_id='fixture-codex-overlap'"),
            1
        );
        assert_eq!(
            h.count("exchanges WHERE session_id='fixture-codex-overlap'"),
            1
        );
        assert_eq!(h.count("sessions JOIN exchanges USING(session_id) WHERE session_id='fixture-codex-overlap' AND title='Synthetic cloud title' AND model='gpt-synthetic-local' AND provider='openai' AND human_timestamp='2026-08-01T12:00:01Z' AND agent_timestamp='2026-08-01T12:00:02Z'"),1);
    }
}
#[test]
fn TestDeclaredClaudeWebExportIsIncrementalAndIdempotent() {
    let h = db();
    let first = load(&h, CLAUDE);
    delta(&first, 2, 4, 1);
    assert_eq!(first["records_discarded"], 0);
    let second = load(&h, CLAUDE);
    delta(&second, 0, 0, 0);
    assert_eq!(second["files_skipped"], 2);
    assert_eq!(h.count("ingest_file_state"), 2);
    assert_eq!(h.count(&format!("sessions WHERE session_id='{}' AND coalesce(project,'')='' AND metadata LIKE '%invented-sensors.txt%' AND metadata LIKE '%fictional-labels.csv%'",export_id(0x10000000,1))),1);
}
#[test]
fn TestGrownClaudeWebExportAddsOnlyNewMessageIdentities() {
    let h = db();
    let path = h.file(
        "export/conversations.json",
        fs::read(source(CLAUDE).join("conversations.json")).unwrap(),
    );
    h.run(&["ingest", "export"]);
    let mut docs: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for (index, role, text, stamp) in [
        (
            3,
            "human",
            "Add a fictional lens check.",
            "2026-08-01T09:01:00.000Z",
        ),
        (
            4,
            "assistant",
            "The synthetic lens is clear.",
            "2026-08-01T09:01:01.000Z",
        ),
    ] {
        docs[1]["chat_messages"].as_array_mut().unwrap().push(json!({"uuid":format!("30000000-0000-4000-8000-00000000000{index}"),"text":text,"sender":role,"created_at":stamp,"updated_at":stamp,"parent_message_uuid":format!("30000000-0000-4000-8000-00000000000{}",index-1),"attachments":[],"files":[],"content":[]}));
    }
    fs::write(path, docs.to_string()).unwrap();
    let r = h.run(&["ingest", "export"]);
    delta(&r, 0, 1, 0);
    assert_eq!(r["sources"]["claude-web"]["exchanges"], 1);
    assert_eq!(r["sources"]["claude-web"]["exchanges_unchanged"], 4);
}
#[test]
fn TestClaudeWebParserRevisionBackfillsLegacyCascadeWithoutDuplicates() {
    let h = db();
    let raw = fs::read(source(CLAUDE).join("discarded-ancestors.json")).unwrap();
    let mut docs: Value = serde_json::from_slice(&raw).unwrap();
    docs[0]["chat_messages"].as_array_mut().unwrap().truncate(2);
    docs[1]["chat_messages"].as_array_mut().unwrap().truncate(2);
    let path = h.file("recover/conversations.json", docs.to_string());
    h.run(&["ingest", "recover"]);
    assert_eq!(h.count("exchanges"), 1);
    fs::write(&path, raw).unwrap();
    h.corpus()
        .execute(
            "UPDATE ingest_file_state SET fingerprint=?",
            [roca::incrementality::fingerprint(&path).unwrap()],
        )
        .unwrap();
    let r = h.run(&["ingest", "recover"]);
    delta(&r, 0, 2, 0);
    assert_eq!(r["files_read"], 1);
    assert_eq!(r["records_discarded"], 2);
    assert_eq!(r["sources"]["claude-web"]["exchanges"], 2);
    assert_eq!(r["sources"]["claude-web"]["exchanges_unchanged"], 1);
    assert!(
        r["discard_details"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["reason"].as_str().unwrap().contains("has no text"))
    );
    let again = h.run(&["ingest", "recover"]);
    delta(&again, 0, 0, 0);
    assert_eq!(again["files_skipped"], 1);
    assert_eq!(h.count("sessions"), 2);
    assert_eq!(h.count("exchanges"), 3);
}
#[test]
fn TestMultipleClaudeWebExportsKeepNewestSnapshotAndOneMemory() {
    let h = db();
    for (name, minute) in [("Oldest", "01"), ("Newest", "10"), ("Middle", "05")] {
        h.file(&format!("{name}/conversations.json"),json!([{"uuid":"synthetic-overlap","name":format!("{name} synthetic snapshot"),"summary":format!("{name} synthetic summary."),"created_at":"2026-08-01T09:00:00Z","updated_at":format!("2026-08-01T09:{minute}:00Z"),"chat_messages":[{"uuid":"synthetic-human","text":"Name the synthetic marker.","sender":"human","created_at":"2026-08-01T09:00:01Z"},{"uuid":"synthetic-assistant","text":"Glass Finch.","sender":"assistant","created_at":"2026-08-01T09:00:02Z","parent_message_uuid":"synthetic-human"}]}]).to_string());
        h.file(&format!("{name}/memories.json"),json!([{"uuid":"synthetic-overlap-memory","memory":"Newest synthetic memory.","updated_at":format!("2026-08-01T08:{minute}:00Z")}]).to_string());
        h.run(&["ingest", name]);
    }
    assert_eq!(h.count("memories"), 1);
    assert_eq!(h.count("memories WHERE content='Newest synthetic memory.' AND json_extract(metadata,'$.updated_at')='2026-08-01T08:10:00Z'"),1);
    assert_eq!(h.count("sessions WHERE session_id='synthetic-overlap' AND ended_at='2026-08-01T09:10:00Z' AND duration_minutes=10 AND json_extract(metadata,'$.name')='Newest synthetic snapshot' AND json_extract(metadata,'$.summary')='Newest synthetic summary.' AND json_extract(metadata,'$.updated_at')='2026-08-01T09:10:00Z'"),1);
}
#[test]
fn TestDeclaredClaudeWebExportIngestsProjectsDocsMemoriesAndDesignChats() {
    let h = db();
    let r = load(&h, "anthropic-export-projects");
    delta(&r, 3, 2, 9);
    assert_eq!(r["scanned"]["claude_web_export_files"], 6);
    assert_eq!(
        h.count("sessions WHERE source_agent='claude-web' AND coalesce(project,'')=''"),
        1
    );
    assert_eq!(
        h.count(&format!(
            "sessions WHERE session_id='{}' AND project='{}'",
            export_id(0xcccccccc, 1),
            export_id(0xaaaaaaaa, 1)
        )),
        1
    );
    assert_eq!(
        h.count("memories WHERE source_agent='claude-web' AND layer='user'"),
        5
    );
    assert_eq!(
        h.count("memories WHERE source_agent='claude-web' AND layer='project'"),
        4
    );
    assert_eq!(
        h.count(&format!(
            "memories WHERE source_agent='claude-web' AND project='{}'",
            export_id(0xaaaaaaaa, 1)
        )),
        4
    );
}
#[test]
fn TestClaudeWebExportIsNeverDiscoveredWithoutADeclaration() {
    let h = db();
    h.file(
        "downloads/export/conversations.json",
        fs::read(source(CLAUDE).join("conversations.json")).unwrap(),
    );
    let r = h.ingest();
    assert!(r["sources"]["claude-web"].is_null());
    assert_eq!(r["scanned"]["claude_web_export_files"], 0);
    assert_eq!(h.count("sessions"), 0);
}
