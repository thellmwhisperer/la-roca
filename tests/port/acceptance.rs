#![allow(non_snake_case)]
use super::*;
use std::time::{Duration, Instant};
const BIN: &str = env!("CARGO_BIN_EXE_roca");
fn new_home() -> Lab {
    let d = Lab::new();
    init(&d);
    d
}
fn fails(o: Output, s: &str) {
    assert!(
        !o.status.success() && String::from_utf8_lossy(&o.stderr).contains(s),
        "expected {s}: {}",
        streams(&o)
    )
}
fn copied(d: &Lab, name: &str) -> std::path::PathBuf {
    let p = d.join(name);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::copy(BIN, &p).unwrap();
    p
}
#[test]
fn TestRealBinaryRejectsInvalidCLIArguments() {
    let d = new_home();
    let p = copied(&d, "bin/roca");
    for cmd in std::iter::once("").chain(include_str!("fixtures/commands.txt").lines()) {
        let o = isolated(&d, &p)
            .args(cmd.split_whitespace())
            .arg("stray-argument")
            .output()
            .unwrap();
        assert!(o.stdout.is_empty(), "{cmd} {}", streams(&o));
        fails(o, "unknown command \"stray-argument\"")
    }
    for cmd in ["memory", "mcp", "remote", "remote vector"] {
        assert!(
            ok(run(&d, &cmd.split_whitespace().collect::<Vec<_>>()))
                .contains("Available Commands:")
        )
    }
    assert!(ok(run(&d, &["health"])).starts_with("health: "));
    for (args, msg) in [
        (&["quer"][..], "Did you mean this?\n\tquery"),
        (&["qury"][..], "Did you mean this?\n\tquery"),
        (
            &["--json", "quer", "--help"][..],
            "Did you mean this?\n\tquery",
        ),
        (
            &["stray-argument", "--help"][..],
            r#"unknown command "stray-argument""#,
        ),
        (
            &["--json", "stray-argument", "--help"][..],
            r#"unknown command "stray-argument""#,
        ),
        (&["exec"][..], "requires at least 1 arg(s)"),
        (
            &["exec", "SELECT 1", "--max-chars", "-1"][..],
            "--max-chars must be zero or greater",
        ),
        (
            &["query", "orchard", "--top", "-1"][..],
            "--top must be zero or greater",
        ),
        (
            &["query", "orchard", "--databases", " "][..],
            "empty database name in --databases",
        ),
        (
            &["handoff", "latest", "--limit", "-1"][..],
            "--limit must be zero or greater",
        ),
        (
            &["query", "orchard", "--project", " \t"][..],
            "--project must not be empty or whitespace",
        ),
        (
            &["query", "orchard", "--databases", "ops,,corpus"][..],
            "empty database name in --databases",
        ),
        (
            &[
                "store",
                "--layer",
                "discovery",
                "--content",
                "orchard",
                "stray-argument",
            ][..],
            r#"unknown command "stray-argument""#,
        ),
        (
            &[
                "store",
                "--layer",
                "discovery",
                "--content",
                "orchard",
                "--metadata",
                "null",
            ][..],
            "metadata",
        ),
    ] {
        fails(run(&d, args), msg)
    }
}
const HOOKS: &str = ".gemini/config/hooks.json";
const INSTALL: &[&str] = &["hooks", "install", "antigravity", "--read-only"];
const REMOVE: &[&str] = &["hooks", "uninstall", "antigravity", "--read-only"];
const SKILL: &str = ".gemini/config/skills/roca/SKILL.md";
#[test]
fn TestAntigravityHooksTeachTheBinary() {
    let d = Lab::new();
    let bin = copied(&d, "agent's bin/roca");
    let foreign = r#""work-log" : { "SessionStart": [{"type":"command", "command":"work-log", "timeout":5}] }"#;
    let before = format!("{{\n  {foreign}\n}}\n");
    let h = d.put(HOOKS, &before);
    let operator = [
        ".gemini/config/mcp_config.json",
        ".gemini/config/config.json",
        ".gemini/config/skills/operator/SKILL.md",
        ".gemini/antigravity-cli/settings.json",
    ];
    for p in operator {
        d.put(p, r#"{"custom":true}"#);
    }
    assert!(
        ok(run(&d, &["hooks", "install", "--help"])).contains("Supported runtimes: antigravity,")
    );
    let install = || {
        ok(isolated(&d, &bin).args(&INSTALL[..3]).output().unwrap());
        fs::read_to_string(&h).unwrap()
    };
    let first = install();
    assert_eq!(first, install());
    assert!(first.contains(foreign));
    let v: Value = serde_json::from_str(&first).unwrap();
    assert_eq!(v.as_object().unwrap().len(), 2);
    let a = &v["roca"]["SessionStart"];
    assert_eq!(a.as_array().unwrap().len(), 1);
    assert_eq!(a[0]["type"], "command");
    assert_eq!(a[0]["timeout"], 30);
    let names = ["roca", "roca-operations", "roca-vector", "roca-semantica"];
    let dir = |name: &str| d.join(".gemini/config/skills").join(name);
    for name in names {
        let body = fs::read_to_string(dir(name).join("SKILL.md")).unwrap();
        let (front, _) = body
            .strip_prefix("---\n")
            .unwrap()
            .split_once("\n---\n")
            .unwrap();
        assert!(front.contains(&format!("name: {name}\n")) && front.contains("description: "));
    }
    assert!(!d.join(".gemini/antigravity-cli/skills").exists());
    let o = isolated(&d, "/bin/sh")
        .current_dir(h.parent().unwrap())
        .args(["-c", a[0]["command"].as_str().unwrap()])
        .output()
        .unwrap();
    let v: Value = serde_json::from_str(&ok(o)).unwrap();
    assert_eq!(v["injectSteps"].as_array().unwrap().len(), 1);
    assert!(
        v["injectSteps"][0]["systemMessage"]["systemMessage"]
            .as_str()
            .unwrap()
            .contains("roca vector query ")
    );
    ok(run(&d, REMOVE));
    assert_eq!(fs::read_to_string(h).unwrap(), before);
    for name in names {
        assert!(!dir(name).exists());
    }
    for p in operator {
        assert_eq!(fs::read_to_string(d.join(p)).unwrap(), r#"{"custom":true}"#);
    }
    let p = d.put(SKILL, "replacement");
    ok(run(&d, REMOVE));
    assert_eq!(fs::read_to_string(p).unwrap(), "replacement");
}
#[test]
fn TestAntigravityHooksRetrySkillWithdrawal() {
    let d = Lab::new();
    ok(run(&d, INSTALL));
    let r = d.join(".roca/artifacts.json");
    let saved = fs::read(&r).unwrap();
    fs::write(&r, "{").unwrap();
    fails(run(&d, REMOVE), "read artifact registry");
    fs::write(r, saved).unwrap();
    let p = d.join(SKILL);
    let old = d.join("saved");
    fs::rename(&p, &old).unwrap();
    fs::create_dir(&p).unwrap();
    fails(run(&d, REMOVE), &format!("read {}", p.display()));
    assert!(!d.join(".gemini/config/skills/roca-semantica").exists());
    fs::remove_dir(&p).unwrap();
    fs::rename(old, &p).unwrap();
    ok(run(&d, REMOVE));
    assert!(!p.parent().unwrap().exists());
}

#[test]
fn TestAntigravityHooksNeedAHomeAndReadableCatalogConfig() {
    let d = Lab::new();
    fails(
        isolated(&d, BIN)
            .env("HOME", "")
            .env("USERPROFILE", "")
            .env("ROCA_DB_PATH", d.join("roca.db"))
            .args(INSTALL)
            .output()
            .unwrap(),
        "I do not know where your HOME is",
    );
    d.put(".roca/config.toml", "[invalid\n");
    fails(run(&d, INSTALL), "config.toml");
    assert!(!d.join(".gemini").exists());
}

#[test]
fn TestAntigravityHooksPreserveUnreadableConfig() {
    for raw in [
        "{",
        r#"{"roca":false}"#,
        r#"{"roca":{"SessionStart":false}}"#,
    ] {
        let d = Lab::new();
        let p = d.put(HOOKS, raw);
        assert!(!run(&d, INSTALL).status.success());
        assert!(ok(run(&d, REMOVE)).contains("roca.SessionStart"));
        assert_eq!(fs::read_to_string(p).unwrap(), raw);
        assert!(!d.join(".gemini/config/skills").exists());
    }
}

#[test]
fn TestWordSearchSkipsMemoriesThatAreNotCurrent() {
    let d = new_home();
    for (word, extra) in [
        ("resolved", vec!["--status", "resolved"]),
        (
            "expired",
            vec!["--metadata", r#"{"expires_at":"2020-01-01T00:00:00Z"}"#],
        ),
        ("current", vec![]),
    ] {
        let s = format!("zircon lantern {word}");
        let mut args = vec!["store", "--layer", "discovery", "--content", &s];
        args.extend(extra);
        ok(run(&d, &args));
    }
    let a = ok(run(&d, &["query", "zircon lantern"]));
    assert!(
        a.contains("zircon lantern current")
            && !a.contains("zircon lantern expired")
            && !a.contains("zircon lantern resolved"),
        "{a}"
    );
}

fn init(d: &Lab) -> Value {
    cli(
        d,
        &[
            "init",
            "--json",
            "--db-path",
            d.join(".roca/roca.db").to_str().unwrap(),
        ],
    )
}
fn journey(d: &Lab) {
    d.put(".claude/projects/-w-demo/99999999-8888-7777-6666-555555555555.jsonl",format!("{}\n{}\n",json!({"type":"user","timestamp":"2026-08-01T10:00:00Z","cwd":"/w/demo","message":{"content":"the ingest matrix"}}),json!({"type":"assistant","timestamp":"2026-08-01T10:00:01Z","message":{"content":[{"type":"text","text":"first answer"}]}})));
    let v = init(d);
    assert!(v["ingest"]["files_read"].as_u64().unwrap_or(0) > 0, "{v}");
    let a = cli(
        d,
        &["query", "what do we know about the ingest matrix", "--json"],
    );
    assert!(!a["engines"].as_array().unwrap().is_empty());
}
#[test]
fn TestTheMagicMinute() {
    let d = Lab::new();
    let now = Instant::now();
    journey(&d);
    assert!(now.elapsed() < Duration::from_secs(60));
}

fn reader(d: &Lab, calls: &[Value]) -> Vec<Value> {
    use std::{io::Write, process::Stdio};
    let mut p = isolated(d, BIN)
        .args(["_vector-reader", "--read-only"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut input = p.stdin.take().unwrap();
        for q in calls {
            writeln!(input, "{q}").unwrap();
        }
    }
    let o = p.wait_with_output().unwrap();
    assert!(o.status.success());
    let replies: Vec<_> = serde_json::Deserializer::from_slice(&o.stdout)
        .into_iter::<Value>()
        .map(Result::unwrap)
        .collect();
    assert_eq!(replies.len(), calls.len());
    replies
}
#[test]
fn TestRealBinaryVectorReaderRecoversAfterRejectedRequests() {
    let d = new_home();
    let r = reader(
        &d,
        &[
            json!({"scope":true,"databases":"ops"}),
            json!({"scope":true,"databases":"not-installed"}),
            json!({"sql":"DELETE FROM plugin_roca_ops.memories"}),
            json!({"sql":"WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<100000000) SELECT sum(x) FROM n","timeout_ms":1}),
            json!({"sql":"SELECT 42 AS answer"}),
        ],
    );
    assert!(r[0]["result"].is_object());
    for a in &r[1..4] {
        assert!(!a["error"].as_str().unwrap().is_empty())
    }
    assert_eq!(
        r[4]["result"]["rows"],
        json!([{"answer":42,"database":"core"}])
    );
}

fn digests(d: &Lab) -> std::collections::BTreeMap<std::path::PathBuf, String> {
    use sha2::{Digest, Sha256};
    fn visit(p: &Path, files: &mut Vec<std::path::PathBuf>) {
        for e in fs::read_dir(p).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                visit(&p, files)
            } else if matches!(
                p.extension().and_then(|s| s.to_str()),
                Some("db" | "db-wal" | "toml")
            ) {
                if !p.to_string_lossy().ends_with("-wal") || fs::metadata(&p).unwrap().len() != 0 {
                    files.push(p);
                }
            }
        }
    }
    let mut paths = vec![];
    visit(&d.join(".roca"), &mut paths);
    assert!(paths.len() >= 3);
    paths
        .into_iter()
        .map(|p| {
            let s = format!("{:x}", Sha256::digest(fs::read(&p).unwrap()));
            (p, s)
        })
        .collect()
}
fn audit(d: &Lab) -> Vec<Value> {
    let mut rows = vec![];
    for e in fs::read_dir(d.join(".roca/logs")).unwrap() {
        let p = e.unwrap().path();
        if p.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("executions-")
        {
            for l in fs::read_to_string(p).unwrap().lines() {
                rows.push(serde_json::from_str(l).unwrap())
            }
        }
    }
    rows
}
#[test]
fn TestCostAuditDestination() {
    let d = new_home();
    ok(run(&d, &["exec", "SELECT 1"]));
    let before = digests(&d);
    for (q, good) in [
        ("SELECT 353 AS synthetic_audit", true),
        ("DELETE FROM plugin_roca_ops.memories", false),
    ] {
        let a = audit(&d);
        let o = run(&d, &["exec", q, "--json"]);
        assert_eq!(o.status.success(), good);
        if good {
            assert!(streams(&o).contains("353"))
        }
        let b = audit(&d);
        assert_eq!(b.len(), a.len() + 1);
        assert!(a.iter().all(|x| b.contains(x)));
        let last = b.iter().find(|x| !a.contains(x)).unwrap();
        assert_eq!(last["command"], "exec");
        assert_eq!(last["args"], json!([q]));
        assert_eq!(last["ok"], good);
        if !good {
            assert!(!last["error"].as_str().unwrap().is_empty())
        }
        assert_eq!(digests(&d), before);
    }
    let now = chrono::Utc::now();
    d.put(&format!(".roca/logs/executions-{}-1.jsonl",now.date_naive()),format!("{}\n",json!({"timestamp":now.to_rfc3339(),"source":"cli","command":"query","ok":false,"error":"synthetic failure","correlation_id":"qf_synthetic"})));
    let v = cli(&d, &["doctor", "--json"]);
    assert_eq!(v["query_failures"]["count"], 1);
    assert!(v.to_string().contains("qf_synthetic"));
    let a = audit(&d);
    ok(run(&d, &["doctor", "--report", "--json"]));
    assert_eq!(audit(&d), a);
    assert_eq!(digests(&d), before);
    let db = rusqlite::Connection::open(d.join(".roca/plugins/roca-ops/roca-ops.db")).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name GLOB '*call_history*'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}
#[test]
fn TestCostTerminalObserver() {
    let path = "internal/distribution/toolcallobserver";
    assert!(
        include_str!("../../.slop/dragons/S3-terminal-observer.yaml")
            .contains(&format!("{path}/**"))
    );
    assert!(!Path::new(path).exists());
    let d = Lab::new();
    assert!(!ok(run(&d, &["--help"])).contains("tool-call-observer"));
    fails(
        run(&d, &["tool-call-observer", "--help"]),
        "unknown command \"tool-call-observer\"",
    );
}

#[test]
fn TestCostReadOnly() {
    let d = new_home();
    ok(run(
        &d,
        &[
            "store",
            "--layer",
            "discovery",
            "--content",
            "the cost-lab memory about harbor lanterns",
        ],
    ));
    let t = d.join("tmp");
    fs::create_dir(&t).unwrap();
    fs::set_permissions(&t, fs::Permissions::from_mode(0o500)).unwrap();
    let before = digests(&d);
    let out = isolated(&d, BIN)
        .env("TMPDIR", &t)
        .args([
            "--read-only",
            "exec",
            "SELECT content FROM plugin_roca_ops.memories WHERE content LIKE '%harbor lanterns%'",
            "--json",
            "--timeout-ms",
            "5000",
        ])
        .output()
        .unwrap();
    fs::set_permissions(t, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(ok(out).contains("the cost-lab memory about harbor lanterns"));
    assert_eq!(digests(&d), before);
}

fn ledger(d: &Lab, version: &str) {
    d.put("src/plugin.json",json!({"schema":1,"name":"harbor-ledger","version":version,"binary":"roca","databases":[{"name":"records","path":"ledger.db","alias":"harbor_ledger","attachment":"on-demand","retention":"Synthetic rows."}],"semantic":{"databases":[{"database":"records","description":"Synthetic ledger rows.","questions":["Which ledger rows exist?"],"tables":[{"name":"entries","description":"Synthetic rows.","columns":["id","title"]}]}]}}).to_string());
    let db = rusqlite::Connection::open(d.join("src/ledger.db")).unwrap();
    db.execute_batch("DROP TABLE IF EXISTS entries; CREATE TABLE entries(id INTEGER PRIMARY KEY,title TEXT);INSERT INTO entries VALUES(1,'beacon');").unwrap();
    drop(db);
    use sha2::{Digest, Sha256};
    let mut sums = String::new();
    for f in ["ledger.db", "plugin.json"] {
        sums += &format!(
            "{:x}  {f}\n",
            Sha256::digest(fs::read(d.join("src").join(f)).unwrap())
        );
    }
    d.put("src/checksums.txt", sums);
}
#[test]
fn TestRealBinaryDisposableHomeSmoke() {
    let d = Lab::new();
    d.put(".roca/config.toml", "[features]\nplugins = true\n");
    journey(&d);
    assert_eq!(cli(&d, &["ingest", "--json"])["errors"], 0);
    for (action, ver, arg) in [
        ("install", "1.0.0", d.join("src").to_str().unwrap()),
        ("update", "1.1.0", "harbor-ledger"),
    ] {
        ledger(&d, ver);
        let v = cli(&d, &["plugin", action, "--yes", "--json", arg]);
        assert_eq!(
            v["action"],
            if action == "install" {
                "installed"
            } else {
                "updated"
            }
        );
        assert_eq!(v["version"], ver);
        assert_eq!(v["name"], "harbor-ledger");
        assert!(d.join(".roca/plugins/harbor-ledger").is_dir())
    }
}

fn core(d: &Lab) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(d.join(".roca/roca.db")).unwrap();
    roca::payload::sqlite_functions(&db).unwrap();
    db
}
#[test]
fn TestIssue432ExecTimeLimitOnInstalledBinary() {
    let d = new_home();
    let db = core(&d);
    db.execute_batch("INSERT INTO memories(layer,content,origin) VALUES ('discovery','exec timeout lock probe','agent');").unwrap();
    let sql = "WITH RECURSIVE costly(n) AS (SELECT min(id) FROM main.memories UNION ALL SELECT n + 1 FROM costly CROSS JOIN main.memories WHERE n < 100000000) SELECT sum(n), (SELECT count(*) FROM plugin_roca_corpus.exchanges) AS exchanges FROM costly";
    let msg = "the validated SQL exceeded the time limit after 5s";
    let now = Instant::now();
    fails(run(&d, &["exec", sql]), msg);
    assert!(now.elapsed() < Duration::from_secs(6));
    std::thread::scope(|s| {
        let child = s.spawn(|| run(&d, &["exec", sql]));
        std::thread::sleep(Duration::from_millis(600));
        assert!(!child.is_finished());
        db.execute_batch("DROP INDEX idx_memories_layer").unwrap();
        assert!(!ok(run(&d, &["doctor"])).contains("SQLITE_BUSY"));
        fails(child.join().unwrap(), msg);
    });
}
fn answer(d: &Lab, typed: &str) -> String {
    use std::{io::Write, os::fd::FromRawFd, ptr::null_mut};
    let (mut m, mut s) = (-1, -1);
    // SAFETY: openpty creates fresh descriptors, each transferred to exactly one File.
    let (mut master, slave) = unsafe {
        assert_eq!(
            libc::openpty(&mut m, &mut s, null_mut(), null_mut(), null_mut()),
            0
        );
        (fs::File::from_raw_fd(m), fs::File::from_raw_fd(s))
    };
    master.write_all(typed.as_bytes()).unwrap();
    ok(isolated(d, BIN)
        .arg("doctor")
        .stdin(slave)
        .output()
        .unwrap())
}
#[test]
fn TestDoctorCapabilityPromptOnATerminal() {
    let d = new_home();
    script(
        &d,
        ".roca/plugins/roca-playground/roca-playground",
        r#"case "$1" in
 capabilities) echo '[{"ID":"acceptance-prompt","Proposal":{"Alert":"synthetic prompt capability","Prompt":"Enable the synthetic capability?","Changes":[{"Kind":"set","Table":"models.acceptance","Key":"model","Value":"prompt-accepted"}]}}]' ;;
 probe) echo '{}' ;;
 *) exit 2 ;;
esac"#,
    );
    let path = d.join(".roca/config.toml");
    let before = fs::read(&path).unwrap();
    for input in ["\x04", "n\n"] {
        let text = answer(&d, input);
        assert!(
            text.contains("Enable the synthetic capability? [y/N]: ")
                && !text.contains("configuration updated"),
            "{text}"
        );
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    let out = answer(&d, "yes\n");
    assert!(
        out.contains(&format!("configuration updated: {}", path.display())),
        "{out}"
    );
    let v: toml::Value = toml::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(
        v["models"]["acceptance"]["model"].as_str(),
        Some("prompt-accepted")
    );
}
#[test]
fn TestTheStoredClockDoesNotMoveWithTheOperatorsTimezone() {
    let d = new_home();
    for zone in ["Pacific/Kiritimati", "Etc/GMT+12"] {
        ok(isolated(&d, BIN)
            .env("TZ", zone)
            .env("LC_ALL", "tr_TR.UTF-8")
            .args([
                "store",
                "--layer",
                "project",
                "--content",
                &format!("the note for timezone {zone} has sufficient length"),
            ])
            .output()
            .unwrap());
    }
    let v = cli(
        &d,
        &[
            "exec",
            "SELECT created_at FROM plugin_roca_ops.memories",
            "--json",
        ],
    );
    let a = v["rows"].as_array().unwrap();
    assert_eq!(a.len(), 2);
    let hour = |i: usize| &a[i]["created_at"].as_str().unwrap()[..13];
    assert_eq!(hour(0), hour(1));
}
#[test]
fn TestCostPlayground() {
    let rule = include_str!("../../.slop/dragons/S1-playground.yaml");
    assert!(rule.contains("status: removed"));
    let mut n = 0;
    for p in rule
        .lines()
        .filter_map(|s| s.trim().strip_prefix("- \"internal/"))
    {
        n += 1;
        assert!(
            !Path::new("internal")
                .join(p.trim_end_matches('"').trim_end_matches("/**"))
                .exists()
        )
    }
    assert!(n > 0);
    fails(
        run(&Lab::new(), &["playground", "synthetic question"]),
        "roca plugin install thellmwhisperer/roca-playground",
    );
}

#[test]
fn TestAPurgeWithServeAliveDoesNotFailAndConverges() {
    use std::process::Stdio;
    let d = new_home();
    let mut serve = isolated(&d, BIN)
        .args(["mcp", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let purge = || {
        isolated(&d, copied(&d, "bin/roca"))
            .args(["uninstall", "--purge"])
            .output()
            .unwrap()
    };
    std::thread::sleep(Duration::from_millis(300));
    let first = purge();
    drop(serve.stdin.take());
    serve.wait().unwrap();
    ok(first);
    let out = ok(purge());
    assert!(!out.contains("unrecognized"), "{out}");
    assert!(!d.join(".roca").exists(), "{out}")
}
#[test]
fn TestLegacyWatermarkCompatibility() {
    let d = new_home();
    let id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let turn = |text: &str, min: u8| {
        let t = format!("2026-09-20T10:0{min}:00Z");
        format!(
            "{}\n{}\n",
            json!({"type":"user","sessionId":id,"timestamp":t,"cwd":"/synthetic/delta","message":{"content":text}}),
            json!({"type":"assistant","sessionId":id,"timestamp":t,"message":{"model":"fixture-model","content":[{"type":"text","text":format!("answer {min}")}]}})
        )
    };
    let first = turn("first question", 0);
    let p = d.put(
        &format!(".claude/projects/-synthetic-delta/{id}.jsonl"),
        &first,
    );
    assert_eq!(cli(&d, &["ingest", "--json"])["files_read"], 1);
    let db =
        rusqlite::Connection::open(d.join(".roca/plugins/roca-corpus/roca-corpus.db")).unwrap();
    let original: String = db
        .query_row(
            "SELECT fingerprint FROM ingest_file_state WHERE path=?",
            [p.to_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    let legacy = format!(
        "{}{}",
        &original[..original.find(":machine:").unwrap()],
        &original[original.find(":parser:").unwrap()..]
    );
    db.execute("UPDATE ingest_file_state SET fingerprint=?,metadata=json_remove(metadata,'$.machine') WHERE path=?",[legacy.as_str(),p.to_str().unwrap()]).unwrap();
    drop(db);
    let before = digests(&d);
    assert_eq!(cli(&d, &["ingest", "--json"])["files_read"], 0);
    assert_eq!(digests(&d), before);
    fs::write(p, first + &turn("second question", 1)).unwrap();
    let v = cli(&d, &["ingest", "--json"]);
    assert_eq!(v["files_read"], 1);
    assert_eq!(v["delta"]["exchanges"], 1)
}
#[test]
fn TestCoreCLIResolvesDatabaseScopeThroughRoca() {
    let d = new_home();
    let replies = reader(
        &d,
        &[
            json!({"scope":true,"databases":"ops,corpus,ops"}),
            json!({"scope":true,"databases":"unknown"}),
        ],
    );
    assert_eq!(replies[0]["result"]["databases"], json!(["ops", "corpus"]));
    assert!(
        replies[1]["error"]
            .as_str()
            .unwrap()
            .contains("unknown database")
    )
}

#[test]
fn TestCoreReaderOperations() {
    let d = new_home();
    let sql = "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<1001) SELECT i FROM n ORDER BY i";
    let r = reader(
        &d,
        &[
            json!({"sql":sql,"cursor":"a"}),
            json!({"sql":"SELECT 2 AS answer"}),
            json!({"cursor":"a"}),
            json!({"cursor":"a"}),
        ],
    );
    assert_eq!(r[1]["result"]["rows"][0]["answer"], 2);
    let values = [0, 2, 3]
        .into_iter()
        .flat_map(|i| {
            r[i]["result"]["rows"]
                .as_array()
                .unwrap_or_else(|| panic!("{:?}", r[i]))
        })
        .map(|v| v["i"].as_i64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(values, (1..=1001).collect::<Vec<_>>());
}
#[test]
fn TestCoreCLIWalksEverySourceThroughRocaExec() {
    let d = Lab::new();
    journey(&d);
    for table in [
        "sessions",
        "exchanges",
        "tool_uses",
        "thinking_blocks",
        "memories",
    ] {
        let q = format!("SELECT COUNT(*) AS n FROM plugin_roca_corpus.{table}");
        let r = reader(&d, &[json!({"sql":q})]);
        assert_eq!(
            r[0]["result"]["rows"],
            cli(&d, &["exec", &q, "--json"])["rows"]
        )
    }
}
