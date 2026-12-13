use super::*;
use rusqlite::params;

fn discovery(body: &str) -> V {
    json!({"layer":"discovery","content":body})
}
fn handoff(body: &str, project: &str) -> V {
    json!({"layer":"handoff","content":format!("{body}\nbranch: fixture\ndone: recorded\nstate: stored\nnext: continue"),"project":project,"authorship":{"agent":"claude","surface":"cli","model":"sonnet"}})
}
fn author(p: &Lab, id: &V) -> String {
    p.string(&format!(
        "SELECT source_agent||'/'||source_model||'/'||source_surface FROM memories WHERE id={id}"
    ))
}
#[test]
fn TestStoreWritesOneMemoryAndReturnsItsIdentity() {
    let p = Lab::new();
    let v = p.store(discovery(
        " adoption compares structure, never the text of the DDL \n",
    ));
    assert!(v["id"].as_i64().unwrap() > 0);
    assert_ne!(v["skipped_duplicate"], true);
    assert_eq!(
        p.string(&format!(
            "SELECT layer||':'||origin||':'||content FROM memories WHERE id={}",
            v["id"]
        )),
        "discovery:agent:adoption compares structure, never the text of the DDL"
    );
}
#[test]
fn TestStoreRecordsWhichSurfaceWroteIt() {
    let p = Lab::new();
    for s in ["mcp", "cli"] {
        let mut v = discovery(s);
        v["authorship"] = json!({"surface":s});
        let id = &p.store(v)["id"];
        assert_eq!(author(&p, id), format!("unknown/unknown/{s}"));
    }
}
#[test]
fn TestEveryNewMemoryCarriesSystemStampedAuthorship() {
    let p = Lab::new();
    let mut v = discovery("synthetic detected identity");
    v["authorship"] = json!({"agent":"codex","model":"gpt-5","surface":"cli"});
    assert_eq!(author(&p, &p.store(v)["id"]), "codex/gpt-5/cli");
    assert_eq!(
        author(&p, &p.store(discovery("synthetic honest unknown"))["id"]),
        "unknown/unknown/unknown"
    );
}
#[test]
fn TestAuthorshipNormalizationNeverGuesses() {
    let p = Lab::new();
    let mut v = discovery("unknown author");
    v["authorship"] = json!({"agent":" ","model":"","surface":"\t"});
    assert_eq!(author(&p, &p.store(v)["id"]), "unknown/unknown/unknown");
}
#[test]
fn TestStoreKeepsTheCallerMetadataAndRefusesTheReservedKeys() {
    let p = Lab::new();
    let mut v = discovery("a memory with its own notes");
    v["metadata"] = json!({"session_id":"abc-123","trigger":"session_end"});
    p.store(v.clone());
    assert_eq!(
        serde_json::from_str::<V>(&p.string("SELECT metadata FROM memories")).unwrap(),
        v["metadata"]
    );
    for k in ["agent", "model", "surface"] {
        let mut bad = v.clone();
        bad["metadata"][k] = json!("forged");
        has(
            &store_resident(&p, &bad).unwrap_err(),
            &[k, "--agent", "--model"],
        );
    }
    assert_eq!(p.num("SELECT count(*) FROM memories"), 1);
}
#[test]
fn TestStoreDeduplicatesTheSameContentInTheSameScope() {
    let p = Lab::new();
    let a = p.store(discovery("the same thing twice"));
    let b = p.store(discovery(" the same thing twice\n"));
    assert_eq!(b["id"], a["id"]);
    assert_eq!(b["skipped_duplicate"], true);
}
#[test]
fn TestStoreDeduplicatesAcrossHistoricalSessionAgentAliases() {
    let p = Lab::new();
    let input = discovery("historical alias");
    let a = p.mcp(input.clone(), "claude");
    p.core()
        .execute("UPDATE memories SET source_agent='Claude Code'", [])
        .unwrap();
    let b = p.mcp(input, "claude");
    assert_eq!(a["id"], b["id"]);
    assert_eq!(b["skipped_duplicate"], true);
}
#[test]
fn TestStoreDoesNotDeduplicateAcrossProjects() {
    let p = Lab::new();
    let mut input = discovery("same text, another project");
    input["project"] = json!("one");
    let a = p.store(input.clone());
    input["project"] = json!("another");
    let b = p.store(input);
    assert_ne!(a["id"], b["id"]);
    assert_ne!(b["skipped_duplicate"], true);
}
#[test]
fn TestTwentyIdenticalStoreAttemptsReturnOneCanonicalRow() {
    let p = Lab::new();
    drop(db::open(&p, false, true).unwrap());
    let request = json!({"layer":"discovery","content":"twenty concurrent exact retries","metadata":{"fixture":"dedup"}});
    let values = std::thread::scope(|scope| {
        let jobs = (0..20)
            .map(|_| scope.spawn(|| p.mcp(request.clone(), "fixture")))
            .collect::<Vec<_>>();
        jobs.into_iter()
            .map(|j| j.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert!(values.iter().all(|v| v["id"] == values[0]["id"]));
    assert_eq!(
        values
            .iter()
            .filter(|v| v["skipped_duplicate"] == false)
            .count(),
        1
    );
    assert_eq!(p.num("SELECT count(*) FROM memories"), 1);
    assert_eq!(
        p.num("SELECT count(*) FROM memories_fts WHERE memories_fts MATCH 'concurrent'"),
        1
    );
}
#[test]
fn TestNearDuplicateMemoryPayloadsNeverCoalesce() {
    let p = Lab::new();
    let anchor = p.store(discovery("anchor"));
    let base = json!({"layer":"project","content":"near duplicate fixture"});
    let id = &p.store(base.clone())["id"];
    for (key, value) in [
        ("metadata", json!({"different":true})),
        ("origin", json!("cron")),
        ("project", json!("different-project")),
        ("status", json!("pending")),
        ("supersedes", anchor["id"].clone()),
        (
            "authorship",
            json!({"agent":"different","model":"different","surface":"cli"}),
        ),
    ] {
        let mut v = base.clone();
        v[key] = value;
        assert_ne!(&p.store(v)["id"], id, "{key}");
    }
    p.core().execute_batch(&format!("ALTER TABLE memories ADD COLUMN provenance TEXT; UPDATE memories SET provenance='historical' WHERE id={id}")).unwrap();
    assert_ne!(&p.store(base)["id"], id);
}
#[test]
fn TestStoreTreatsSupersedesAsPartOfTheExactPayload() {
    let p = Lab::new();
    let old = p.store(discovery("original"));
    let mut v = discovery("replacement");
    v["supersedes"] = old["id"].clone();
    let r = p.store(v);
    assert_ne!(p.store(discovery("replacement"))["id"], r["id"]);
    let retry = p.store(discovery("original"));
    assert_eq!(retry["id"], old["id"]);
    assert_eq!(retry["skipped_duplicate"], true);
}
#[test]
fn TestStoreNormalizesTheLayerThroughTheRegistryAliases() {
    let p = Lab::new();
    let mut v = handoff("an alias of handoff", "");
    v["layer"] = json!("handover");
    assert_eq!(p.store(v)["layer"], "handoff");
    assert_eq!(p.string("SELECT layer FROM memories"), "handoff");
}
#[test]
fn TestStoreValidatesTheLiveLayerRegistry() {
    let p = Lab::new();
    assert_eq!(p.store(discovery("registered"))["layer"], "discovery");
    has(
        &store_resident(&p, &json!({"layer":"nonsense","content":"unregistered"})).unwrap_err(),
        &[
            "layer \"nonsense\" is not registered",
            "registered layers:",
            "feedback",
            "discovery",
        ],
    );
}
#[test]
fn TestStoreRefusesWhatTheSchemaWouldRefuseAnyway() {
    let p = Lab::new();
    for (k, value) in [
        ("layer", ""),
        ("content", "  "),
        ("origin", "robot"),
        ("origin", "plugin:"),
        ("origin", "plugin:bad/name"),
        ("status", "half"),
    ] {
        let mut v = discovery("something");
        v[k] = json!(value);
        has(&store_resident(&p, &v).unwrap_err(), &[k]);
    }
    assert_eq!(p.num("SELECT count(*) FROM memories"), 0);
}
#[test]
fn TestStoreRoundTripsAPluginOrigin() {
    for old in [true, false] {
        let p = Lab::empty();
        let mut schema = include_str!("../../src/db/schema/schema.sql").to_string();
        if old {
            schema = schema.replace(" OR origin GLOB 'plugin:?*'", "")
        }
        p.core().execute_batch(&schema).unwrap();
        let mut v = discovery("synthetic plugin");
        v["origin"] = json!("plugin:demo");
        let a = p.store(v.clone());
        let b = p.store(v);
        assert_eq!(a["id"], b["id"]);
        assert_eq!(b["skipped_duplicate"], true);
        assert_eq!(p.string("SELECT origin FROM memories"), "plugin:demo");
    }
}
#[test]
fn TestStoreRefusesBeforeAnyDatabaseIOWhenReadOnly() {
    let p = Lab::empty();
    has(
        &store_mcp(&p, &discovery("this must not land"), "agent", "", true).unwrap_err(),
        &["read-only", "store"],
    );
    assert!(!p.db.exists());
    assert!(!p.ops.exists());
}
#[test]
fn TestStoreRefusesAHandoffFromANonSessionWriter() {
    let p = Lab::new();
    for (agent, surface, origin) in [
        ("claude", "cli", "cron"),
        ("claude", "cli", "plugin:demo"),
        ("claude", "unknown", "agent"),
        ("glm-5.2 (codex/slopslint-detector-a1)", "cli", "agent"),
    ] {
        let mut v = handoff("the session closed", "");
        v["authorship"]["agent"] = json!(agent);
        v["authorship"]["surface"] = json!(surface);
        v["origin"] = json!(origin);
        has(
            &store_resident(&p, &v).unwrap_err(),
            &[
                &format!("handoff refused: agent={agent:?} surface={surface:?} origin={origin:?}"),
                "session writers are",
                "tasks-axi",
                "pr",
                "decision",
                "expires_at",
                "accepted layers",
                "layer=discovery",
                "branch/scope:",
                "done:",
                "state:",
                "next:",
                "layer=handoff",
            ],
        );
    }
}
#[test]
fn TestStoreAcceptsAStructuredSessionHandoff() {
    let p = Lab::new();
    let got = p.store(handoff("the session closed on this branch", ""));
    assert_eq!(got["layer"], "handoff");
    assert!(got["id"].as_i64().unwrap() > 0);
}
#[test]
fn TestStoreHandoffAntigravity() {
    let p = Lab::new();
    for agent in ["antigravity", "agy"] {
        let mut v = handoff(agent, "");
        v["authorship"]["agent"] = json!(agent);
        assert_eq!(p.store(v.clone())["layer"], "handoff");
        assert_eq!(p.mcp(v, agent)["layer"], "handoff");
    }
}
#[test]
fn TestCanonicalSessionAgentMapsRuntimeAliases() {
    for (raw, want) in [
        ("claude-desktop", "claude"),
        ("cowork", "claude"),
        ("Claude Code", "claude"),
        ("claude-ai", "claude"),
        ("claude-code", "claude"),
        ("codex", "codex"),
        ("Codex CLI", "codex"),
        ("hermes-agent", "hermes"),
        ("ZCode", "zcode"),
        ("cursor-ide", "cursor"),
        ("qwen-code", "qwen"),
        (
            "glm-5.2 (codex/slopslint-detector-a1)",
            "glm-5.2 (codex/slopslint-detector-a1)",
        ),
    ] {
        assert_eq!(canonical(raw), want);
    }
}
#[test]
fn TestStoreAcceptsHandoffsFromAliasedSessionWriters() {
    let p = Lab::new();
    for agent in [
        "claude-desktop",
        "cowork",
        "Claude Code",
        "claude-ai",
        "codex",
        "ZCode",
        "zcode",
        "opencode",
        "hermes",
        "pi",
        "cursor",
        "grok",
        "qwen",
    ] {
        let r = p.mcp(handoff(agent, ""), agent);
        assert_eq!(r["layer"], "handoff");
        assert!(r["id"].as_i64().unwrap() > 0);
    }
}
#[test]
fn TestMCPLegacyAliasRetryIsTheSameMemory() {
    let p = Lab::new();
    let v = discovery("legacy MCP alias retry fixture");
    let first = p.mcp(v.clone(), "Claude Code");
    let retry = p.mcp(v, "claude");
    assert_eq!(retry["id"], first["id"]);
    assert_eq!(retry["skipped_duplicate"], true);
}
#[test]
fn TestCLIHarnessNamesStayDistinctAuthors() {
    let p = Lab::new();
    let mut v = discovery("cli harness names stay distinct");
    v["authorship"] = json!({"agent":"claude-code","model":"sonnet","surface":"cli"});
    let a = p.store(v.clone());
    v["authorship"]["agent"] = json!("claude");
    assert_ne!(p.store(v)["id"], a["id"]);
}
#[test]
fn TestStoreAppliesTheHandoffPolicyThroughTheHandoverAlias() {
    let p = Lab::new();
    has(
        &store_resident(&p, &json!({"layer":"handover","content":"an alias"})).unwrap_err(),
        &["handoff refused"],
    );
}
#[test]
fn TestRocaOpsExactStoreGuardIncludesExpiry() {
    let p = Lab::new();
    fs::write(&p.config, "[features]\nroca_ops=true\n").unwrap();
    let mut v = json!({"layer":"discovery","content":"expiration","metadata":{"expires_at":"2026-08-18T00:00:00Z"}});
    let a = p.store(v.clone());
    let retry = p.store(v.clone());
    assert_eq!(a["id"], retry["id"]);
    assert_eq!(retry["skipped_duplicate"], true);
    v["metadata"]["expires_at"] = json!("2026-08-19T00:00:00Z");
    assert_ne!(p.store(v)["id"], a["id"]);
}

#[test]
fn TestStoreAutoSupersedesThePreviousCurrentHandoffForAProject() {
    let p = Lab::new();
    let previous =
        |id: &V| p.get::<Option<i64>>(&format!("SELECT supersedes FROM memories WHERE id={id}"));
    let current = |project: &str| {
        p.num(&format!("SELECT count(*) FROM memories WHERE coalesce(project,'')='{project}' AND layer='handoff' AND status='active' AND id NOT IN (SELECT supersedes FROM memories WHERE supersedes IS NOT NULL)"))
    };
    let insert = |project: &str, body: &str, date: &str, prev: i64| {
        let db = p.core();
        db.execute("INSERT INTO memories(layer,content,origin,source_agent,source_model,source_surface,project,supersedes,created_at) VALUES('handoff',?,'agent','claude','sonnet','cli',?,nullif(?,0),?)",params![handoff(body,project)["content"].as_str().unwrap(),project,prev,date]).unwrap();
        db.last_insert_rowid()
    };
    let a = p.store(handoff("A", "auto"));
    let b = p.store(handoff("B", "auto"));
    assert_eq!(previous(&b["id"]), a["id"].as_i64());
    assert_eq!(current("auto"), 1);
    for (project, retry) in [("repair", false), ("retry-repair", true), ("fork", false)] {
        let (pa, pb) = if project == "fork" {
            (
                insert(project, "ancestor A", "2026-06-01 00:00:00", 0),
                insert(project, "ancestor B", "2026-06-02 00:00:00", 0),
            )
        } else {
            (0, 0)
        };
        let left = insert(project, "first", "2026-08-01 00:00:00", pa);
        let right = insert(project, "second", "2026-08-02 00:00:00", pb);
        let third = p.store(handoff(if retry { "second" } else { "third" }, project));
        if retry {
            assert_eq!(third["id"], right);
            assert_eq!(third["skipped_duplicate"], true)
        } else {
            assert_eq!(previous(&third["id"]), Some(right))
        }
        assert_eq!(current(project), 1);
        for (id, parent) in [(left, pa), (right, pb)] {
            assert_eq!(previous(&json!(id)), (parent != 0).then_some(parent));
        }
        assert!(
            p.num(&format!(
                "SELECT count(*) FROM memories WHERE supersedes={left}"
            )) > 0
        );
    }
    for status in ["pending", "resolved"] {
        let active = p.store(handoff("active", status));
        let mut v = handoff("inactive", status);
        v["status"] = json!(status);
        assert_eq!(previous(&p.store(v)["id"]), None);
        assert_eq!(previous(&active["id"]), None);
        assert_eq!(current(status), 1);
    }
    for project in ["one", " one ", "two"] {
        assert_eq!(previous(&p.store(handoff(project, project))["id"]), None);
        assert_eq!(current(project), 1);
    }
    let mut explicit = handoff("C", "auto");
    explicit["supersedes"] = a["id"].clone();
    assert_eq!(previous(&p.store(explicit)["id"]), a["id"].as_i64());
    assert_eq!(current("auto"), 1);
    let late = insert("time", "late", "2026-01-01 00:30:00", 0);
    insert("time", "earlier", "2026-01-01T01:00:00+02:00", 0);
    assert_eq!(previous(&p.store(handoff("new", "time"))["id"]), Some(late));
    for body in ["A", "B"] {
        let mut v = discovery(body);
        v["project"] = json!("other");
        assert_eq!(previous(&p.store(v)["id"]), None);
        assert_eq!(previous(&p.store(handoff(body, ""))["id"]), None);
    }
    assert_eq!(current(""), 2);
    let mut alias = handoff("a", "alias");
    alias["layer"] = json!("handover");
    let a = p.store(alias.clone());
    alias["content"] = json!("b");
    let b = p.store(alias.clone());
    assert_eq!(previous(&b["id"]), a["id"].as_i64());
    let retry = p.store(alias);
    assert_eq!(retry["id"], b["id"]);
    assert_eq!(retry["skipped_duplicate"], true);
}
#[test]
fn TestTheRegistryCarriesTheThirteenLayers() {
    let p = Lab::new();
    assert_eq!(
        p.string("SELECT group_concat(name,',') FROM (SELECT name FROM layers ORDER BY rowid)"),
        "user,feedback,project,pattern,pill,discovery,handoff,handoff-retirement,handover,question,review,issue,protocol"
    );
}
#[test]
fn TestTheCoordinationLayersAreTheFive() {
    let p = Lab::new();
    assert_eq!(p.string("SELECT group_concat(name,',') FROM (SELECT name FROM layers WHERE is_coordination ORDER BY name)"),"handoff,handover,issue,question,review");
}
#[test]
fn TestSearchExcludesMessagingNotHandoff() {
    let p = Lab::new();
    assert_eq!(p.string("SELECT group_concat(name,',') FROM (SELECT name FROM layers WHERE search_excluded ORDER BY name)"),"handoff-retirement,issue,question,review");
    assert_eq!(p.num("SELECT count(*) FROM layers WHERE is_coordination AND NOT search_excluded AND name IN ('handoff','handover')"),2);
}
#[test]
fn TestResolveFollowsTheDeclaredAliases() {
    let p = Lab::new();
    for (name, want) in [
        ("feedback", "feedback"),
        ("handover", "handoff"),
        ("protocol", "pattern"),
    ] {
        assert_eq!(crate::memory::registered(&p, name).unwrap(), want)
    }
}

#[test]
fn TestRocaOpsDrainOnlyRemovesExplicitlyExpiredRows() {
    let p = Lab::new();
    fs::write(&p.config, "[features]\nroca_ops=true\n").unwrap();
    for (name, when) in [
        ("expired", "2026-08-12T00:00:00Z"),
        ("future", "2026-08-14T00:00:00Z"),
        ("immortal", ""),
    ] {
        let mut metadata = json!({});
        if !when.is_empty() {
            metadata["expires_at"] = json!(when);
        }
        p.store(json!({"layer":"discovery","content":format!("synthetic {name} handoff"),"metadata":metadata}));
    }
    let mut ops = db::connect(&p.ops, false).unwrap();
    let removed =
        roca::service::drain_roca_ops(&mut ops, "2026-08-13T00:00:00Z".parse().unwrap()).unwrap();
    assert_eq!(removed, 1);
    let mut q = ops
        .prepare("SELECT content FROM memories ORDER BY id")
        .unwrap();
    let remaining: Vec<String> = q
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        remaining,
        ["synthetic future handoff", "synthetic immortal handoff"]
    );
}
