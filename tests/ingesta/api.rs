use roca::parser_registry::*;
#[test]
fn TestPublicContract() {
    let mut names = registered().into_iter().map(|r| r.name).collect::<Vec<_>>();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "antigravity_session",
            "chatgpt_codex",
            "chatgpt_web_conversations",
            "claude_memory",
            "claude_session",
            "claude_web_conversations",
            "claude_web_design_chats",
            "claude_web_memories",
            "claude_web_projects",
            "codex_file",
            "codex_history",
            "codex_memory_aggregate",
            "codex_session",
            "cowork_audit",
            "cursor_database",
            "cursor_store",
            "glm_skill",
            "grok_memory",
            "grok_session",
            "grok_session_metadata",
            "hermes_memory",
            "pi_session",
            "qwen_code",
            "session_metadata",
            "subagent",
            "zcode_memory"
        ]
    );
}
#[test]
fn TestPublicRegistryCopiesMutableRouting() {
    for harvest in [true, false] {
        fn paths(r: &mut Registration, harvest: bool) -> &mut Vec<String> {
            if harvest {
                &mut r.harvest_locations
            } else {
                &mut r.locations
            }
        }
        let mut original = registered()
            .into_iter()
            .find(|r| {
                !(if harvest {
                    &r.harvest_locations
                } else {
                    &r.locations
                })
                .is_empty()
            })
            .unwrap();
        let wanted = paths(&mut original, harvest).clone();
        let name = original.name;
        let getters: [fn(&str) -> Option<Registration>; 2] = [lookup, |name| {
            registered().into_iter().find(|r| r.name == name)
        }];
        for get in getters {
            let mut returned = get(name).unwrap();
            paths(&mut returned, harvest)[0] = ".foreign/store".into();
            for second in getters {
                assert_eq!(*paths(&mut second(name).unwrap(), harvest), wanted);
            }
        }
    }
}
#[test]
fn TestLargeRealStoreCannotPassWithNearZeroYield() {
    for (bytes, turns, memories, expect) in [
        (1 << 20, 9, 0, true),
        (1 << 20, 10, 0, false),
        (2 << 20, 0, 12, false),
        ((1 << 20) - 1, 0, 0, false),
    ] {
        assert_eq!(near_zero_yield(bytes, turns, memories), expect);
    }
}
#[test]
fn TestDestinationsRejectCrossSurfaceRecords() {
    for (dest, turns, memories, expect) in [
        (CORPUS, 1, 0, ""),
        (CORPUS, 0, 1, "corpus parser produced store memories"),
        (STORE, 0, 1, ""),
        (STORE, 1, 0, "store parser produced corpus sessions"),
        (BOTH, 1, 0, ""),
        (BOTH, 0, 1, ""),
        (
            Destination(0),
            1,
            0,
            "parser declares invalid destination 0",
        ),
        (
            Destination(19),
            0,
            1,
            "parser declares invalid destination 19",
        ),
    ] {
        assert_eq!(
            dest.conforms(turns, memories).err().unwrap_or_default(),
            expect
        );
    }
}
