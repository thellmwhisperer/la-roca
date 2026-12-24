use super::*;
use crate::ingest::test_home::Home;
use roca::parser_registry::{Registration, lookup, registered};
fn catalogue() -> Vec<(Value, Vec<u8>)> {
    let dir =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/parsers/testdata/conformance");
    let mut data = vec![];
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let manifest = path.join("fixture.json");
        if !manifest.is_file() {
            continue;
        }
        let record: Value = serde_json::from_slice(&fs::read(manifest).unwrap()).unwrap();
        let content = fs::read(path.join(s(&record["source"]))).unwrap();
        data.push((record, content));
    }
    assert_eq!(data.len(), 26);
    data
}
fn detect(reg: &Registration, m: &Value, bytes: &[u8]) -> bool {
    reg.detects(
        Path::new(s(&m["Path"])),
        s(&m["SourceAgent"]),
        s(&m["SourceType"]),
        bytes,
    )
}
#[test]
fn TestRegisteredDetectorsRejectEveryForeignFixture() {
    let all = catalogue();
    for route in registered() {
        for (file, bytes) in &all {
            if file["parser"] != route.name {
                assert!(
                    !detect(&route, &file["meta"], bytes),
                    "{} claimed {}",
                    route.name,
                    file["parser"]
                );
            }
        }
    }
}
fn optional_text(v: &mut Value, key: &str, value: &str) {
    if !value.is_empty() {
        v[key] = json!(value);
    }
}
fn project_tools(input: Option<&[Tool]>) -> Value {
    let Some(tools) = input else {
        return Value::Null;
    };
    let rows = tools
        .iter()
        .map(|tool| {
            let mut x = json!({"name":tool.name});
            optional_text(&mut x, "params_summary", &tool.params);
            optional_text(&mut x, "error_message", &tool.error);
            optional_text(&mut x, "initiative_type", &tool.initiative);
            if tool.failed {
                x["had_error"] = json!(true);
            }
            x
        })
        .collect();
    Value::Array(rows)
}
fn projection(records: &Records) -> Value {
    let mut data = json!({"sessions":[],"memories":[]});
    for session in &records.sessions {
        let mut item = json!({"id":session.id,"source_agent":session.agent,"exchanges":[]});
        optional_text(&mut item, "project", &session.project);
        optional_text(&mut item, "title", &session.title);
        optional_text(
            &mut item,
            "parent_id",
            s(&session.meta["parent_session_id"]),
        );
        if !session.orphans.is_empty() {
            item["orphaned_tools"] = project_tools(Some(&session.orphans));
        }
        for e in &session.exchanges {
            let mut turn = json!({"human_text":e.human,"agent_text":e.agent});
            if !e.tools.is_empty() {
                turn["tools"] = project_tools(Some(&e.tools));
            }
            push(&mut item["exchanges"], turn);
        }
        push(&mut data["sessions"], item);
    }
    for m in &records.memories {
        let mut memory = json!({"source_agent":m.agent,"layer":m.layer,"content":m.content});
        optional_text(&mut memory, "project", &m.project);
        push(&mut data["memories"], memory);
    }
    data
}
#[test]
fn TestConformanceProjectionExposesToolTelemetry() {
    assert_eq!(project_tools(None), Value::Null);
    assert_eq!(project_tools(Some(&[])), json!([]));
    for (name, scope, initiative) in [
        ("orphan", "session", "proactive"),
        ("attached", "exchange", "reactive"),
    ] {
        let tool = Tool {
            name: name.into(),
            params: format!("{scope} params"),
            error: format!("{scope} failure"),
            failed: true,
            initiative: initiative.into(),
            id: "not-exposed".into(),
        };
        assert_eq!(
            project_tools(Some(&[tool])),
            json!([{"name":name,"params_summary":format!("{scope} params"),"had_error":true,"error_message":format!("{scope} failure"),"initiative_type":initiative}])
        );
    }
}
fn parse_contribution(home: &Home, f: &Value, bytes: &[u8], reg: &Registration) -> Records {
    let meta = &f["meta"];
    let path = s(&meta["Path"]).trim_start_matches('/');
    let mut path = home.file(path, bytes);
    if reg.name == "claude_session" {
        path.set_file_name(format!("{}.jsonl", s(&meta["SessionID"])));
    }
    let target = Target {
        agent: reg.agent,
        kind: reg.name,
        project: s(&meta["Project"]).into(),
        path,
        ..Default::default()
    };
    let mut records = reg
        .parse_if(
            bytes,
            |data| detect(reg, meta, data),
            |data| match reg.agent {
                "cursor" => {
                    let connection = Connection::open_with_flags(
                        &target.path,
                        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                    )
                    .map_err(str_err)?;
                    cursor::parse(&connection, &target).map_err(str_err)
                }
                "claude-web" | "chatgpt-web" | "codex-cloud" => export::parse(&target, data),
                _ => local::parse(&target, data),
            },
        )
        .unwrap()
        .unwrap_or_else(|| panic!("not detected {}", reg.name));
    for session in &mut records.sessions {
        if !target.project.is_empty() {
            session.project.clone_from(&target.project);
        }
    }
    records
}
#[test]
fn TestRegisteredParsersConform() {
    let home = Home::new();
    let mut covered = HashSet::new();
    let mut mismatches = vec![];
    for (file, bytes) in catalogue() {
        let reg = lookup(s(&file["parser"])).unwrap();
        assert!(covered.insert(reg.name));
        assert!(!reg.name.is_empty() && !reg.harness.is_empty());
        for harvest in [true, false] {
            assert!(reg.resolve(&home.0, harvest).1.is_empty());
        }
        assert_eq!(reg.destination.name(), file["destination"]);
        assert!(!reg.detects(
            Path::new(""),
            "synthetic-foreign",
            "",
            br#"{"synthetic_foreign_fixture":true}"#
        ));
        let records = parse_contribution(&home, &file, &bytes, &reg);
        reg.destination
            .conforms(records.sessions.len(), records.memories.len())
            .unwrap();
        for source in records
            .sessions
            .iter()
            .map(|s| &s.agent)
            .chain(records.memories.iter().map(|m| &m.agent))
        {
            assert_eq!(write::surface(source), reg.harness, "{}", reg.name);
        }
        let got = projection(&records);
        if got != file["want"] {
            mismatches.push(format!("{} got {got} expected {}", reg.name, file["want"]));
        }
    }
    assert_eq!(covered.len(), registered().len());
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}
