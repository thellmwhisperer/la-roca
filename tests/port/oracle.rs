#![allow(non_snake_case)]
use super::*;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::{io::Write, process::Stdio};
fn verify(root: &Path) -> Result<(), String> {
    let raw = fs::read(root.join("manifest.json")).map_err(|e| e.to_string())?;
    let m: Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    if m["schema"] != "la-roca.data-split-oracle-manifest/v1" {
        return Err("manifest schema".into());
    }
    for part in ["fixture", "golden"] {
        let file = format!("{part}.json");
        assert_eq!(m[part]["path"], file);
        let bytes = fs::read(root.join(file)).map_err(|e| e.to_string())?;
        if m[part]["sha256"] != format!("{:x}", Sha256::digest(bytes)) {
            return Err(format!("wrong {part} digest"));
        }
    }
    Ok(())
}
fn clean(raw: &str, home: &Path) -> String {
    let value = raw.replace(home.to_str().unwrap(), "<home>");
    let value = Regex::new(r"\bqf_[a-zA-Z0-9]+\b")
        .unwrap()
        .replace_all(&value, "<correlation_id>");
    Regex::new(r"\b\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:\d\d)?\b")
        .unwrap()
        .replace_all(&value, "<timestamp>")
        .into_owned()
}
fn normalize(key: &str, v: &mut Value, home: &Path) {
    match v {
        Value::Object(map) => {
            for (key, x) in map.iter_mut() {
                normalize(key, x, home)
            }
            map.sort_keys();
        }
        Value::Array(a) => {
            for x in a {
                normalize(key, x, home)
            }
        }
        Value::String(s) => {
            *s = match key {
                "created_at" | "updated_at" | "timestamp" => "<timestamp>".into(),
                "correlation_id" | "version" | "source_sha" => format!("<{key}>"),
                _ => clean(s, home),
            }
        }
        _ if key.ends_with("_ms") => *v = json!("<duration_ms>"),
        _ => {}
    }
}
fn normalized(s: &str, home: &Path) -> String {
    if let Ok(mut v) = serde_json::from_str::<Value>(s) {
        normalize("", &mut v, home);
        return format!("{v:#}\n");
    }
    let raw = clean(&s.replace("\r\n", "\n"), home);
    if raw.trim().is_empty() {
        return String::new();
    }
    let raw = Regex::new(r"\b[0-9]+(?:\.[0-9]+)?\s*(?:ms|µs|s)\b")
        .unwrap()
        .replace_all(&raw, "<duration>");
    let raw = Regex::new(r"(?m)^(version|source_sha): .+$")
        .unwrap()
        .replace_all(&raw, "$1: <$1>");
    format!("{}\n", raw.trim())
}
const BASE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/data-split-oracle");
#[test]
fn TestVerifyBundleAcceptsItsDigestsAndRejectsChangedGolden() {
    let d = Lab::new();
    for file in ["manifest.json", "fixture.json", "golden.json"] {
        d.put(file, fs::read(Path::new(BASE).join(file)).unwrap());
    }
    verify(&d).unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(d.join("golden.json"))
        .unwrap()
        .write_all(b"x")
        .unwrap();
    assert!(verify(&d).unwrap_err().contains("digest"));
}

#[test]
fn TestNormalizeJSONKeepsBehaviorAndMasksOnlyRunNoise() {
    let d = Lab::new();
    let mut v = json!({"id":17,"source":"memory","database":"core","rank":-1.25,"copies":3.0,"large_id":9007199254740993i64,"warnings":["synthetic warning"],"created_at":"2026-08-15T12:34:56Z","latency_ms":9,"database_path":d.join(".roca/roca.db"),"correlation_id":"qf_0123456789abcdef"});
    let before = v.clone();
    normalize("", &mut v, &d);
    for key in [
        "id", "source", "database", "rank", "copies", "large_id", "warnings",
    ] {
        assert_eq!(v[key], before[key])
    }
    assert_eq!(v["created_at"], "<timestamp>");
    assert_eq!(v["latency_ms"], "<duration_ms>");
    assert_eq!(v["database_path"], "<home>/.roca/roca.db");
    assert_eq!(v["correlation_id"], "<correlation_id>");
}

#[test]
fn TestNormalizeTextKeepsTOONShapeAndMasksOnlyRunNoise() {
    let d = Lab::new();
    let rows = "rows[1]{source,id,database,rank}:\n  memory,17,core,-1.25";
    let raw = format!(
        "SQL · 17 ms\n{rows}\ndatabase: {}/file\ncorrelation_id: qf_0123456789abcdef\n",
        d.display()
    );
    assert_eq!(
        normalized(&raw, &d),
        format!(
            "SQL · <duration>\n{rows}\ndatabase: <home>/file\ncorrelation_id: <correlation_id>\n"
        )
    );
}

#[test]
fn TestNormalizeTextKeepsAnEmptyStreamEmpty() {
    assert_eq!(normalized("", Path::new("sample")), "");
}

fn command(d: &Lab, ro: bool) -> Command {
    let mut c = isolated(d, env!("CARGO_BIN_EXE_roca"));
    c.env("PATH", d.join("bin")).env_remove("ROCA_MODELS_ORDER");
    if ro {
        c.env("ROCA_READ_ONLY", "1");
    }
    c
}
pub(super) fn mcp(d: &Lab, ro: bool, calls: &[(&str, Value)]) -> Vec<Value> {
    let mut child = command(d, ro)
        .args(["mcp", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input,"{}",json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"data-split-oracle","version":"1"}}})).unwrap();
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    )
    .unwrap();
    for (i, (name, args)) in calls.iter().enumerate() {
        writeln!(input,"{}",json!({"jsonrpc":"2.0","id":i+2,"method":"tools/call","params":{"name":name,"arguments":args}})).unwrap()
    }
    drop(input);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", streams(&out));
    let mut replies = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .filter(|v| v["id"].as_u64().unwrap_or_default() >= 2)
        .collect::<Vec<_>>();
    replies.sort_by_key(|v| v["id"].as_u64());
    assert_eq!(replies.len(), calls.len());
    replies.into_iter().map(|v| v["result"].clone()).collect()
}
const FTS: &str = r#"SELECT 'memory' AS source, m.id, m.layer, m.content AS text, f.rank FROM (SELECT rowid AS fila, bm25(memories_fts) AS rank FROM main.memories_fts WHERE memories_fts MATCH '"quartz"') AS f JOIN main.memories AS m ON m.id = f.fila ORDER BY f.rank, m.id LIMIT 10"#;
fn seed(d: &Lab, fixture: &Value) {
    d.put(".roca/config.toml","[models]\norder = [\"ollama\"]\ntimeout_ms = 30000\nprobe_ms = 5000\n[models.ollama]\nbase_url = \"http://127.0.0.1:1\"\nmodel = \"oracle-model\"\n[features]\noracle_shadow = true\n");
    let path = d.join(".roca/roca.db");
    ok(command(d, false)
        .args(["init", "--json", "--db-path"])
        .arg(&path)
        .output()
        .unwrap());
    let db = rusqlite::Connection::open(path).unwrap();
    roca::payload::sqlite_functions(&db).unwrap();
    for row in fixture["memories"].as_array().unwrap() {
        let field = |key: &str| row[key].as_str().unwrap();
        db.execute("INSERT INTO memories (id,layer,content,metadata,origin,source_agent,source_model,source_surface,project,status,created_at) VALUES (?,?,?,'{}','agent',?,?,?,?,'active',?)",rusqlite::params![row["id"].as_i64().unwrap(),field("layer"),field("content"),field("source_agent"),field("source_model"),field("source_surface"),field("project"),field("created_at")]).unwrap();
    }
    drop(db);
    ok(command(d, false)
        .args(["index", "--json"])
        .output()
        .unwrap());
}
fn replay() {
    let d = Lab::new();
    let root = Path::new(BASE);
    verify(root).unwrap();
    let load =
        |name: &str| serde_json::from_slice::<Value>(&fs::read(root.join(name)).unwrap()).unwrap();
    let f = load("fixture.json");
    seed(&d, &f);
    let golden = load("golden.json");
    let mut checked = 0;
    let case = |n: &str| {
        golden["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == n)
            .unwrap()
    };
    let count = |text: &str| {
        format!(
            "SELECT COUNT(*) AS copies FROM main.memories WHERE content = '{}'",
            text.replace('\'', "''")
        )
    };
    let content = f["store_content"].as_str().unwrap();
    let store = |c| {
        vec![
            "store",
            "--layer",
            "discovery",
            "--content",
            c,
            "--origin",
            "agent",
        ]
    };
    let counts = count(content);
    let refused = "Synthetic refused write.";
    let empty = count(refused);
    for (name, args) in [
        (
            "cli.exec.generated",
            vec!["exec", f["model_sql"].as_str().unwrap()],
        ),
        ("cli.fts-ranking", vec!["exec", FTS]),
        ("cli.store.first", store(content)),
        ("cli.store.idempotent", store(content)),
        ("cli.store.count", vec!["exec", &counts]),
        (
            "cli.exec.write-refused",
            vec!["exec", "DELETE FROM memories"],
        ),
        ("cli.store.read-only", store(refused)),
        ("cli.store.read-only-count", vec!["exec", &empty]),
    ] {
        let expected = case(name);
        let out = command(&d, name == "cli.store.read-only")
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(
            out.status.code().unwrap() as i64,
            expected["exit_code"].as_i64().unwrap_or_default(),
            "{name}: {}",
            streams(&out)
        );
        for (key, raw) in [("output", &out.stdout), ("stderr", &out.stderr)] {
            assert_eq!(
                normalized(&String::from_utf8_lossy(raw), &d),
                expected[key].as_str().unwrap_or_default(),
                "{name} {key}"
            )
        }
        checked += 1;
    }
    let write = |v: &Value| json!({"layer":"discovery","content":v,"origin":"agent"});
    let put = write(&f["mcp_store_content"]);
    for (ro, requests) in [
        (
            false,
            vec![
                (
                    "mcp.query",
                    "roca_query",
                    json!({"query":f["model_question"]}),
                ),
                ("mcp.exec", "roca_exec", json!({"sql":FTS})),
                ("mcp.store.first", "roca_store", put.clone()),
                ("mcp.store.idempotent", "roca_store", put),
                ("mcp.query.missing-argument", "roca_query", json!({})),
            ],
        ),
        (
            true,
            vec![
                (
                    "mcp.store.read-only",
                    "roca_store",
                    write(&json!("Synthetic refused MCP write.")),
                ),
                (
                    "mcp.store.read-only-count",
                    "roca_exec",
                    json!({"sql":count("Synthetic refused MCP write.")}),
                ),
            ],
        ),
    ] {
        let calls = requests
            .iter()
            .map(|(_, tool, args)| (*tool, args.clone()))
            .collect::<Vec<_>>();
        for ((name, _, _), reply) in requests.into_iter().zip(mcp(&d, ro, &calls)) {
            let expected = case(name);
            assert_eq!(
                reply["isError"] == true,
                expected["is_error"] == true,
                "{name}: {reply}"
            );
            assert_eq!(
                normalized(reply["content"][0]["text"].as_str().unwrap(), &d),
                expected["output"].as_str().unwrap(),
                "{name}"
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 15);
}
#[test]
fn TestDataSplitCompatibilityOracle() {
    replay();
}
