use super::*;
const ORCHARD: &str = "aaaaaaaa-0000-4000-8000-000000000001";
const ATLAS: &str = "aaaaaaaa-0000-4000-8000-000000000002";
const CLOUD: &str = r##"[
  {
    "id": "fixture-codex-cloud",
    "title": "Synthetic GitHub mention hatch",
    "archived": false,
    "turns": [
      {
        "id": "turn-user-1",
        "role": "user",
        "custom_instructions": "Stay inside the invented lighthouse.",
        "input_items": [
          {
            "type": "message",
            "role": "user",
            "content": [{"content_type": "text", "text": "Open the imaginary hatch."}]
          },
          {
            "type": "pull_request_info",
            "title": "Synthetic PR",
            "body": "Invented pull request body",
            "base_ref": "main",
            "head_ref": "synthetic-branch",
            "merge_commit_sha": null
          }
        ]
      },
      {
        "id": "turn-asst-1",
        "role": "assistant",
        "previous_turn_id": "turn-user-1",
        "branch": "synthetic-codex-cloud",
        "branch_name": null,
        "external_pull_request_id": "pr-synthetic-1",
        "pull_request_status": "created",
        "turn_status": "TaskTurnStatusEnum.COMPLETED",
        "output_items": [
          {
            "type": "message",
            "role": "assistant",
            "content": [
              {"content_type": "text", "text": "The hatch is open."},
              {"content_type": "repo_file_citation", "path": "README.md", "line_range_start": 1, "line_range_end": 2}
            ]
          },
          {
            "type": "partial_repo_snapshot",
            "files": [{"path": "README.md", "contents": null}]
          }
        ]
      }
    ]
  }
]"##;
fn decode(kind: &'static str, path: &str, data: &str) -> Records {
    let t = Target {
        kind,
        path: path.into(),
        agent: if kind == "chatgpt_codex" {
            "codex-cloud"
        } else if kind.starts_with("claude") {
            "claude-web"
        } else {
            "chatgpt-web"
        },
        ..Target::default()
    };
    parse(&t, data.as_bytes()).unwrap()
}
fn fixture(kind: &'static str, path: &str) -> Records {
    let f = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("internal/ingest/testdata")
        .join(path);
    decode(kind, path, &fs::read_to_string(f).unwrap())
}
fn codex(data: &str) -> Records {
    decode("chatgpt_codex", "codex.json", data)
}
fn gpt(data: &str) -> Records {
    decode("chatgpt_web_conversations", "conversations.json", data)
}
fn web(path: &str) -> Records {
    fixture("chatgpt_web_conversations", path)
}
fn anthropic() -> Records {
    fixture(
        "claude_web_conversations",
        "anthropic-export/conversations.json",
    )
}
fn one(r: &Records) -> &Session {
    assert_eq!(r.sessions.len(), 1);
    &r.sessions[0]
}
fn turn(r: &Records) -> &Exchange {
    assert_eq!(one(r).exchanges.len(), 1);
    &one(r).exchanges[0]
}
fn ids(r: &Records) -> Vec<&str> {
    r.sessions
        .iter()
        .flat_map(|s| &s.exchanges)
        .map(|e| e.source_id.as_str())
        .collect()
}

#[test]
fn TestChatGPTCodexPairsTurnsAndLeavesUnknownsEmpty() {
    let r = codex(CLOUD);
    let s = one(&r);
    let e = turn(&r);
    assert_eq!(s.id, "fixture-codex-cloud");
    assert_eq!(s.agent, "codex-cloud");
    assert_eq!(s.title, "Synthetic GitHub mention hatch");
    assert!(s.started.is_empty() && s.ended.is_empty());
    assert_eq!(s.meta["archived"], false);
    assert_eq!(e.human, "Open the imaginary hatch.");
    assert_eq!(e.agent, "The hatch is open.");
    assert!(
        e.start.is_empty()
            && e.end.is_empty()
            && e.provider.is_empty()
            && e.model.is_empty()
            && e.tokens_in.is_none()
            && e.tokens_out.is_none()
    );
    assert_eq!(e.source_id, "turn-asst-1");
    assert!(e.signal.unwrap() > 0);
}
#[test]
fn TestChatGPTCodexDetectsDeclaredCloudSourceAndRejectsLocalRollouts() {
    for (raw, agent, expected) in [
        (CLOUD, "codex-cloud", true),
        (
            r##"{"type":"session_meta","payload":{"id":"fixture-codex"}}"##,
            "codex",
            false,
        ),
        (
            r##"[{"conversation_id":"x","mapping":{}}]"##,
            "chatgpt-web",
            false,
        ),
        (r##"[{"id":"x","turns":[]}]"##, "", false),
        (r##"[{"id":"x"}]"##, "codex-cloud", false),
        (r##"[{"turns":[]}]"##, "codex-cloud", false),
    ] {
        let data = serde_json::from_str::<Value>(raw).unwrap();
        assert_eq!(cloud_shape(agent, data.get(0).unwrap_or(&data)), expected);
    }
}
#[test]
fn TestChatGPTCodexUsesOptionalTimestampsWhenTheSourceStatesThem() {
    let r = codex(
        r##"[
	  {"id":"timed","title":"Timed","archived":false,"create_time":1767225600.125,"turns":[
	    {"id":"u","role":"user","create_time":1767225601.125,"input_items":[
	      {"type":"message","role":"user","content":[{"content_type":"text","text":"Ping."}]}
	    ]},
	    {"id":"a","role":"assistant","previous_turn_id":"u","create_time":1767225602.625,"output_items":[
	      {"type":"message","role":"assistant","content":[{"content_type":"text","text":"Pong."}]}
	    ]}
	  ]}
	]"##,
    );
    let s = one(&r);
    let e = turn(&r);
    assert_eq!(s.started, "2026-01-01T00:00:00.125Z");
    assert!(s.ended.is_empty());
    assert_eq!(e.start, "2026-01-01T00:00:01.125Z");
    assert_eq!(e.end, "2026-01-01T00:00:02.625Z");
}
#[test]
fn TestChatGPTCodexDiscardsEmptyAssistantTurnsWithoutPoisoningTheFile() {
    let r = codex(
        r##"[
	  {"id":"ok","title":"Kept","archived":false,"turns":[
	    {"id":"u1","role":"user","input_items":[{"type":"message","role":"user","content":[{"content_type":"text","text":"Keep me."}]}]},
	    {"id":"a1","role":"assistant","previous_turn_id":"u1","output_items":[
	      {"type":"message","role":"assistant","content":[{"content_type":"text","text":"Kept."}]}
	    ]}
	  ]},
	  {"id":"failed","title":"Failed","archived":false,"turns":[
	    {"id":"u2","role":"user","input_items":[{"type":"message","role":"user","content":[{"content_type":"text","text":"This failed."}]}]},
	    {"id":"a2","role":"assistant","previous_turn_id":"u2","turn_status":"TaskTurnStatusEnum.FAILED","output_items":[]}
	  ]}
	]"##,
    );
    assert_eq!(r.sessions.len(), 2);
    assert_eq!(r.sessions[0].exchanges.len(), 1);
    assert_eq!(r.sessions[0].exchanges[0].agent, "Kept.");
    assert!(r.sessions[1].exchanges.is_empty());
    assert!(!r.discards.is_empty() && r.discards.iter().all(|d| d.excluded));
}
#[test]
fn TestChatGPTCodexDoesNotPairTurnsWithBlankIDs() {
    let r = codex(
        r##"[{"id":"blank-turns","turns":[
	  {"id":"","role":"user","input_items":[{"type":"message","content":[{"content_type":"text","text":"Unlinked human."}]}]},
	  {"id":"blank-assistant","role":"assistant","previous_turn_id":"","output_items":[{"type":"message","content":[{"content_type":"text","text":"Unlinked answer."}]}]},
	  {"id":"linked-user","role":"user","input_items":[{"type":"message","content":[{"content_type":"text","text":"Linked human."}]}]},
	  {"id":"","role":"assistant","previous_turn_id":"linked-user","output_items":[{"type":"message","content":[{"content_type":"text","text":"Linked answer."}]}]}
	]}]"##,
    );
    let e = turn(&r);
    assert_eq!(e.human, "Linked human.");
    assert_eq!(e.agent, "Linked answer.");
    assert!(e.source_id.is_empty());
}
#[test]
fn TestChatGPTCodexMalformedConversationDoesNotPoisonExport() {
    let r = codex(
        r##"[{"id":"ok","title":"Ok","turns":[
	    {"id":"u","role":"user","input_items":[{"type":"message","content":[{"content_type":"text","text":"Hello."}]}]},
	    {"id":"a","role":"assistant","previous_turn_id":"u","output_items":[{"type":"message","content":[{"content_type":"text","text":"Hi."}]}]}
	  ]}, 3]"##,
    );
    assert_eq!(one(&r).id, "ok");
    assert!(!r.discards.is_empty());
}

#[test]
fn TestChatGPTWebExportWalksBranchesAndFillsProvenance() {
    let r = web("openai-export-v1/conversations.json");
    let s = one(&r);
    assert_eq!(s.id, "40000000-0000-4000-8000-000000000001");
    assert_eq!(s.agent, "chatgpt-web");
    assert_eq!(s.title, "Synthetic lighthouse planning");
    assert_eq!(s.started, "2026-01-01T00:00:00.125Z");
    assert_eq!(s.ended, "2026-01-01T00:00:04.875Z");
    assert_eq!(
        ids(&r),
        [
            "42000000-0000-4000-8000-000000000001",
            "42000000-0000-4000-8000-000000000002"
        ]
    );
    let a = &s.exchanges[0];
    let b = &s.exchanges[1];
    assert_eq!(a.start, "2026-01-01T00:00:01.125Z");
    assert_eq!(a.end, "2026-01-01T00:00:02.625Z");
    assert_eq!(a.model, "gpt-synthetic-message");
    assert_eq!(b.model, "gpt-synthetic-default");
    assert_eq!(a.provider, "openai");
    assert_eq!(b.provider, "openai");
    assert!(
        a.tokens_in.is_none()
            && a.tokens_out.is_none()
            && a.reasoning.is_none()
            && a.cost.is_none()
    );
    assert_eq!(r.discards.len(), 3);
    assert!(r.discards.iter().all(|d| d.excluded));
}
#[test]
fn TestChatGPTWebSignalCountsWhatEachShapeStated() {
    for (path, expected) in [
        ("openai-export-v1/conversations.json", vec![7, 6]),
        ("openai-export-sharded/conversations-000.json", vec![1, 0]),
        ("openai-export-sharded/conversations-001.json", vec![0]),
    ] {
        let r = web(path);
        assert_eq!(
            one(&r)
                .exchanges
                .iter()
                .map(|e| e.signal.unwrap())
                .collect::<Vec<_>>(),
            expected
        );
    }
}
#[test]
fn TestChatGPTWebDiscardedNodesDoNotPoisonDescendants() {
    let r = web("openai-export-discarded/conversations.json");
    assert_eq!(
        ids(&r),
        [
            "visible-after-empty",
            "visible-after-hidden",
            "visible-after-bad-role"
        ]
    );
    assert_eq!(r.discards.len(), 4);
    assert_eq!(
        r.discards
            .iter()
            .filter(|d| !d.excluded)
            .map(|d| d.reason.as_str())
            .collect::<Vec<_>>(),
        [r##"message bad-role has unsupported author role "critic""##]
    );
}
#[test]
fn TestChatGPTWebMalformedMessageDoesNotPoisonConversation() {
    let r = gpt(r##"[{
		"conversation_id":"synthetic-malformed-message",
		"mapping":{
			"root":{"id":"root","parent":null,"children":["user"],"message":null},
			"user":{"id":"user","parent":"root","children":["broken","sibling"],"message":{"author":{"role":"user"},"content":{"parts":["Synthetic prompt."]}}},
			"broken":{"id":"broken","parent":"user","children":["descendant"],"message":"corrupt"},
			"descendant":{"id":"descendant","parent":"broken","children":[],"message":{"author":{"role":"assistant"},"content":{"parts":["Recovered descendant."]}}},
			"sibling":{"id":"sibling","parent":"user","children":[],"message":{"author":{"role":"assistant"},"content":{"parts":["Readable sibling."]}}}
		}
	}]"##);
    assert_eq!(ids(&r), ["descendant", "sibling"]);
    assert_eq!(r.discards.len(), 2);
    let d = &r.discards[1];
    assert_eq!(d.category, "ChatGPT message is unreadable");
    assert!(
        !d.excluded
            && d.reason.contains("message broken is unreadable")
            && d.reason.contains("cannot unmarshal string")
    );
}
#[test]
fn TestChatGPTWebMalformedEnvelopePreservesValidParent() {
    let r = gpt(r##"[{
		"conversation_id":"synthetic-malformed-envelope",
		"mapping":{
			"root":{"id":"root","parent":null,"children":["user"],"message":null},
			"user":{"id":"user","parent":"root","children":["broken"],"message":{"author":{"role":"user"},"content":{"parts":["Synthetic prompt."]}}},
			"broken":{"id":"broken","parent":"user","children":"corrupt","message":{"author":{"role":"assistant"},"content":{"parts":["Unreadable envelope."]}}},
			"descendant":{"id":"descendant","parent":"broken","children":[],"message":{"author":{"role":"assistant"},"content":{"parts":["Recovered descendant."]}}}
		}
	}]"##);
    assert_eq!(turn(&r).source_id, "descendant");
    assert_eq!(turn(&r).human, "Synthetic prompt.");
    assert_eq!(r.discards.len(), 2);
    let d = &r.discards[1];
    assert_eq!(
        d.category,
        "ChatGPT conversation node has unreadable children"
    );
    assert!(!d.excluded && d.reason.contains("node broken has unreadable children"));
}
#[test]
fn TestChatGPTWebMalformedConversationDoesNotPoisonExport() {
    let r = gpt(r##"[
		{"conversation_id":"synthetic-readable-before","mapping":{}},
		{"conversation_id":"synthetic-malformed-conversation","update_time":"corrupt","mapping":{}},
		{"conversation_id":"synthetic-readable-after","mapping":{}}
	]"##);
    assert_eq!(
        r.sessions.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        ["synthetic-readable-before", "synthetic-readable-after"]
    );
    assert_eq!(r.discards.len(), 1);
    let d = &r.discards[0];
    assert_eq!(d.record, 1);
    assert_eq!(d.category, "ChatGPT conversation is unreadable");
    assert!(
        !d.excluded
            && d.reason.contains("conversation 2 is unreadable")
            && d.reason.contains("cannot unmarshal string")
    );
}
#[test]
fn TestChatGPTWebSnorlaxBecomesVirtualProjectAndCustomGPTDoesNot() {
    let id = "g-p-syntheticorchard000000000000";
    for (kind, gizmo, scope, expected) in [
        ("snorlax", id, "project_enabled", id),
        ("gpt", "g-syntheticcustomgpt000000000000", "", ""),
        ("", "", "", ""),
        ("snorlax", "", "project", ""),
    ] {
        let mut raw=r##"[{
				"conversation_id":"synthetic-%s",
				"title":"Synthetic gizmo case",
				"gizmo_type":%q,
				"gizmo_id":%q,
				"conversation_template_id":%q,
				"memory_scope":%q,
				"mapping":{
					"root":{"id":"root","parent":null,"children":["user"],"message":null},
					"user":{"id":"user","parent":"root","children":["agent"],"message":{"author":{"role":"user"},"content":{"parts":["Synthetic prompt."]}}},
					"agent":{"id":"agent","parent":"user","children":[],"message":{"author":{"role":"assistant"},"content":{"parts":["Synthetic answer."]}}}
				}
			}]"##.replace("%s","synthetic-shape");
        for val in [kind, gizmo, gizmo, scope] {
            raw = raw.replacen("%q", &json!(val).to_string(), 1);
        }
        let r = gpt(&raw);
        let session = one(&r);
        assert_eq!(session.project, expected);
        for (k, val) in [
            ("gizmo_type", kind),
            ("gizmo_id", gizmo),
            ("conversation_template_id", gizmo),
            ("memory_scope", scope),
        ] {
            assert_eq!(s(&session.meta[k]), val);
        }
        for term in ["salud", "trabajo"] {
            assert!(!session.meta.to_string().contains(term));
        }
    }
}
#[test]
fn TestClaudeWebExportPairsEveryHonestBranch() {
    let r = anthropic();
    assert_eq!(r.sessions.len(), 2);
    let s = &r.sessions[0];
    assert_eq!(s.id, "10000000-0000-4000-8000-000000000001");
    assert!(s.project.is_empty());
    assert_eq!(s.title, "Synthetic orchard planning");
    assert_eq!(s.meta["name"], s.title);
    assert_eq!(
        s.meta["summary"],
        "A fictional plan for an indoor orchard sensor."
    );
    assert_eq!(
        s.exchanges
            .iter()
            .map(|e| e.source_id.as_str())
            .collect::<Vec<_>>(),
        [
            "20000000-0000-4000-8000-000000000002",
            "20000000-0000-4000-8000-000000000003",
            "20000000-0000-4000-8000-000000000005"
        ]
    );
    assert_eq!(s.exchanges[1].human, "Choose a synthetic sensor label.");
    assert_eq!(
        s.exchanges[1].agent,
        "The alternate branch calls it Copper Wren."
    );
    assert!(
        s.exchanges[0]
            .metadata
            .to_string()
            .contains("invented-sensors.txt")
    );
    assert!(
        s.exchanges[1]
            .metadata
            .to_string()
            .contains("fictional-labels.csv")
    );
}
#[test]
fn TestClaudeWebExportDoesNotDiscardUnpairedReadableMessages() {
    assert!(anthropic().discards.is_empty());
}
#[test]
fn TestClaudeWebDiscardedMessagesDoNotPoisonDescendants() {
    let r = fixture(
        "claude_web_conversations",
        "anthropic-export/discarded-ancestors.json",
    );
    assert_eq!(r.sessions.len(), 2);
    assert_eq!(
        ids(&r),
        [
            "root-recovered-assistant",
            "mid-existing-assistant",
            "mid-recovered-assistant"
        ]
    );
    assert_eq!(r.discards.len(), 2);
    for (d, index) in r.discards.iter().zip([1, 7]) {
        assert_eq!(d.record, index);
        assert_eq!(d.category, "human message has no text");
        assert!(d.reason.contains("has no text") && !d.reason.contains("parent chain"));
    }
}
#[test]
fn TestClaudeWebUnreadableMessagesKeepTheirOwnReasons() {
    let r = decode(
        "claude_web_conversations",
        "conversations.json",
        r#"[{"uuid":"synthetic-reasons","chat_messages":[{"text":"Readable but unidentified.","sender":"human"},{"uuid":"unsupported","sender":"system","text":"Synthetic unsupported record."},{"uuid":"empty","sender":"human"},{"uuid":"duplicate","sender":"human","text":"Original identity."},{"uuid":"duplicate","sender":"assistant","text":"Duplicate identity."}]}]"#,
    );
    assert_eq!(
        r.discards
            .iter()
            .map(|d| (d.record, d.reason.as_str()))
            .collect::<Vec<_>>(),
        [
            (1, "message has no uuid"),
            (
                2,
                r##"message unsupported has unsupported sender "system""##
            ),
            (3, "human message empty has no text"),
            (5, "message uuid duplicate is duplicated")
        ]
    );
}
#[test]
fn TestClaudeWebCyclesDiscardEveryMember() {
    for cycle in [
        vec!["cycle-human", "cycle-assistant"],
        vec!["cycle-a", "cycle-b", "cycle-c"],
    ] {
        let mut messages=cycle.iter().enumerate().map(|(i,id)|json!({"uuid":id,"text":"Synthetic cycle","sender":if i==1{"assistant"}else{"human"},"parent_message_uuid":cycle[(i+1)%cycle.len()]})).collect::<Vec<_>>();
        let mut expected = vec![];
        if cycle.len() == 3 {
            messages.push(json!({"uuid":"descendant-human","text":"Readable descendant question.","sender":"human","parent_message_uuid":"cycle-b"}));
            messages.push(json!({"uuid":"descendant-assistant","text":"Readable descendant answer.","sender":"assistant","parent_message_uuid":"descendant-human"}));
            expected.push("descendant-assistant");
        }
        let r = decode(
            "claude_web_conversations",
            "conversations.json",
            &json!([{"uuid":"synthetic-cycle","chat_messages":messages}]).to_string(),
        );
        assert_eq!(ids(&r), expected);
        assert_eq!(
            r.discards
                .iter()
                .map(|d| d.reason.clone())
                .collect::<Vec<_>>(),
            cycle
                .iter()
                .map(|id| format!("message {id} has a cyclic parent chain"))
                .collect::<Vec<_>>()
        );
    }
}
#[test]
fn TestClaudeWebExportParserIsDeterministic() {
    assert_eq!(anthropic(), anthropic());
}
#[test]
fn TestClaudeWebMemoriesLandInTheUserLayer() {
    let r = fixture("claude_web_memories", "anthropic-export/memories.json");
    assert_eq!(r.memories.len(), 1);
    let m = &r.memories[0];
    assert_eq!(m.layer, "user");
    assert_eq!(m.agent, "claude-web");
    assert_eq!(
        m.content,
        "The synthetic operator prefers explicit export paths."
    );
    assert_eq!(m.created, "2025-04-02T07:00:00.000Z");
}
#[test]
fn TestClaudeWebMemoryIdentityUsesUUIDOrScopedPosition() {
    for (entry, same) in [
        (
            r##"{"uuid":"synthetic-memory-1","memory":"Synthetic preference."}"##,
            true,
        ),
        (r##""Synthetic preference.""##, false),
    ] {
        let path = |file: &str| {
            decode("claude_web_memories",file,&format!("[{entry}]")).memories[0].metadata["file_path"].clone()
        };
        assert_eq!(
            path("first/memories.json") == path("second/memories.json"),
            same
        );
    }
}
#[test]
fn TestClaudeWebMemoriesReadEverySurfaceAndReportUnreadableOnes() {
    let file = (
        "Synthetic memory file.",
        "",
        "memory-file:memories/synthetic-atlas.md",
    );
    let project = (
        "Synthetic orchard project memory.",
        ORCHARD,
        "memory-project:aaaaaaaa-0000-4000-8000-000000000001",
    );
    let bad_files = "claude-web memory_files is unreadable";
    let bad_projects = "claude-web project_memories is unreadable";
    for (data, want, categories) in [
        (
            r##"["Synthetic legacy string memory."]"##,
            vec![("Synthetic legacy string memory.", "", "#memory=entry-1")],
            vec![],
        ),
        (
            r##"[{"uuid":"synthetic-memory-1","memory":"Synthetic preference.","created_at":"2025-04-02T07:00:00.000Z"}]"##,
            vec![(
                "Synthetic preference.",
                "",
                "memory-uuid:synthetic-memory-1",
            )],
            vec![],
        ),
        (
            r##"[
				{
					"account_uuid":"aaaaaaaa-0000-4000-8000-000000000099",
					"conversations_memory":"Synthetic account conversation memory.",
					"project_memories":{
						"aaaaaaaa-0000-4000-8000-000000000001":"Synthetic orchard project memory.",
						"aaaaaaaa-0000-4000-8000-000000000002":"Synthetic atlas project memory."
					},
					"memory_files":[
						{"content":"Synthetic memory file.","path":"memories/synthetic-atlas.md","updated_at":"2026-08-01T16:31:00Z"}
					]
				}
			]"##,
            vec![
                (
                    "Synthetic account conversation memory.",
                    "",
                    "memory-account:aaaaaaaa-0000-4000-8000-000000000099",
                ),
                project,
                (
                    "Synthetic atlas project memory.",
                    ATLAS,
                    "memory-project:aaaaaaaa-0000-4000-8000-000000000002",
                ),
                file,
            ],
            vec![],
        ),
        (
            r##"[{"account_uuid":"aaaaaaaa-0000-4000-8000-000000000099",
				"project_memories":"not-an-object",
				"memory_files":[{"content":"Synthetic memory file.","path":"memories/synthetic-atlas.md"}]}]"##,
            vec![file],
            vec![bad_projects],
        ),
        (
            r##"[{"account_uuid":"aaaaaaaa-0000-4000-8000-000000000099",
				"project_memories":{"aaaaaaaa-0000-4000-8000-000000000001":"Synthetic orchard project memory."},
				"memory_files":["not-an-object"]}]"##,
            vec![project],
            vec![bad_files],
        ),
        (
            r##"[{"account_uuid":"aaaaaaaa-0000-4000-8000-000000000099",
				"project_memories":42,
				"memory_files":{"content":"not-an-array"}}]"##,
            vec![],
            vec![bad_projects, bad_files],
        ),
    ] {
        let r = decode(
            "claude_web_memories",
            "/declared/export/memories.json",
            data,
        );
        assert_eq!(r.memories.len(), want.len());
        for (m, (content, project, suffix)) in r.memories.iter().zip(want) {
            assert_eq!(m.content, content);
            assert_eq!(m.project, project);
            assert_eq!(m.layer, "user");
            assert!(s(&m.metadata["file_path"]).contains(suffix));
        }
        assert_eq!(
            r.discards
                .iter()
                .map(|d| d.category.as_str())
                .collect::<Vec<_>>(),
            categories
        );
        assert!(
            r.discards
                .iter()
                .all(|d| !d.excluded && d.reason.contains("is unreadable"))
        );
    }
}
#[test]
fn TestClaudeWebProjectEntitiesAndDocsBecomeStoreRows() {
    let r = fixture(
        "claude_web_projects",
        &format!("anthropic-export-projects/projects/{ORCHARD}.json"),
    );
    assert!(r.sessions.is_empty());
    assert_eq!(r.memories.len(), 3);
    let m = &r.memories[0];
    assert_eq!(m.layer, "project");
    assert_eq!(m.project, ORCHARD);
    assert_eq!(m.content, "A fictional indoor orchard sensor programme.");
    assert_eq!(m.metadata["name"], "Synthetic orchard");
    assert_eq!(
        m.metadata["prompt_template"],
        "Answer only about the invented orchard."
    );
    assert_eq!(
        r.memories[1].content,
        "The invented sensor is called Amber Finch."
    );
    assert_eq!(r.memories[1].project, ORCHARD);
    assert_eq!(r.memories[1].layer, "project");
    assert_eq!(r.memories[2].metadata["filename"], "synthetic-wiring.md");
}
#[test]
fn TestClaudeWebNamelessProjectUsesNameAsContentAndKeepsUnresolvedHonesty() {
    let r = fixture(
        "claude_web_projects",
        &format!("anthropic-export-projects/projects/{ATLAS}.json"),
    );
    assert_eq!(r.memories.len(), 1);
    assert_eq!(r.memories[0].content, "Synthetic atlas");
}
#[test]
fn TestClaudeWebDesignChatKeepsProjectUUIDAndOrdinaryConversationsStayUnprojected() {
    let r = fixture(
        "claude_web_design_chats",
        "anthropic-export-projects/design_chats/cccccccc-0000-4000-8000-000000000001.json",
    );
    let s = one(&r);
    assert_eq!(s.project, ORCHARD);
    assert_eq!(s.title, "Synthetic orchard canvas");
    assert_eq!(s.meta["project_name"], "Synthetic orchard");
    assert_eq!(turn(&r).human, "Sketch the invented sensor.");
    assert_eq!(turn(&r).agent, "A cobalt ring around an amber lens.");
    assert!(
        fixture(
            "claude_web_conversations",
            "anthropic-export-projects/conversations.json"
        )
        .sessions
        .iter()
        .all(|s| s.project.is_empty())
    );
}
