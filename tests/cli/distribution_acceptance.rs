//! Native equivalent of the distribution suite excluding @journey. Test
//! homes, executable copies, databases, scripts, and processes live under
//! the same disposable root as the CLI contracts. No installed agent is used.
//!
//! The 35 distribution scenarios expand into 54 examples across cli, cron,
//! lifecycle, mcp and skill. Release names are also checked on all four
//! platforms in update::published_names. The Unix test uses the platform
//! tools Python 3 and OpenSSL for the loopback channel and the offline
//! Cargo cache for an earlier version stamp. No published build is needed.
//! The bundled companion is inert. No model is provisioned or downloaded.
use super::*;
use std::{collections::BTreeMap, os::unix::fs::MetadataExt};
#[path = "distribution/lifecycle.rs"]
mod lifecycle;
#[path = "distribution/mcp.rs"]
mod mcp_contract;
#[path = "distribution/release.rs"]
mod release;

fn prepared() -> Home {
    let h = Home::ready();
    h.file(
        CONFIG,
        format!("[models]\norder = [\"none\"]\n\n{}", init::DEFAULTS),
    );
    h
}

#[test]
fn TestDistributionAcceptance() {
    // mcp.feature (3) and both budgets from lifecycle.feature.
    mcp_contract::stdio();
    // lifecycle.feature and skill.feature (4 and 7, including two upgrade flows)
    lifecycle::unreachable();
    lifecycle::installer();
    lifecycle::skill_installs();
    lifecycle::uninstall();
    lifecycle::prompt();
    lifecycle::hooks();
    // cli.feature (18 scenarios, including four help and nine output forms)
    project_and_pills();
    cli_help();
    output_forms();
    plugins();
    session_context();
    // cron.feature (3)
    cron();
    // Installation with and without an MCP resident running.
    install_without_resident();
    install_with_open_session();
    release::update_examples();
    release::upgrades();
}

fn project_and_pills() {
    let h = prepared();
    let project = h.0.file_name().unwrap().to_str().unwrap();
    let store = |layer: &str, project: &str, content: &str, slug: &str| {
        h.ok(&[
            "store",
            "--layer",
            layer,
            "--project",
            project,
            "--content",
            content,
            "--metadata",
            &json!({"pill_slug":slug}).to_string(),
            "--origin",
            "agent",
            "--agent",
            "codex",
            "--model",
            "gpt-6-astra",
        ]);
    };
    for mut command in [vec!["handoff", "latest"], vec!["pill"]] {
        let marker = format!("project flag fixture {}", command[0]);
        store(command[0], project, &marker, "project-flag");
        let positive = |args: &[&str]| has(&h.ok(args), &[&format!("project: {project}"), &marker]);
        positive(&command);
        command.push("--project");
        for value in ["", "   "] {
            let out = h.cmd(&command).arg(value).output().unwrap();
            has(&failure(&out), &["--project"]);
            lacks(&stderr(&out), &["project flag fixture"]);
            assert!(out.stdout.is_empty());
        }
        command.push(project);
        positive(&command);
    }
    store("pill", "control", "a\\b\"c\td\re\nf\x1bg", "every-escape");
    store("pill", "control", "red\x1bend", "only-esc");
    let doc = h.ok(&["pill", "--project", "control"]);
    has(&doc, &[r#""a\\b\"c\td\re\nf\u001bg""#, r#""red\u001bend""#]);
    assert!(!doc.contains(['\x1b', '\r', '\t']));
}

fn cli_help() {
    let h = prepared();
    for extra in [vec![], vec!["--json"]] {
        let out = h
            .cmd(&["health", "--max-rows", "-2"])
            .args(extra)
            .output()
            .unwrap();
        has(&failure(&out), &["--max-rows must be zero or greater"]);
        assert!(out.stdout.is_empty());
    }
    for args in [vec!["health"], vec!["health", "--max-rows", "0"]] {
        assert!(h.ok(&args).starts_with("health: "));
    }
    let help = Home::new().ok(&["--help"]);
    let expected = [
        ("doctor", "configuration"),
        ("ingest", "source"),
        ("init", "database"),
        ("hooks", "authorship"),
        ("layers", "layer"),
        ("model", "model"),
        ("query", "search"),
        ("explore", "concept"),
        ("playground", "sql"),
        ("remote", "ssh"),
        ("store", "memory"),
        ("pill", "pill"),
        ("handoff", "handoff"),
        ("uninstall", "remove"),
        ("update", "release"),
        ("plugin", "plugin"),
        ("plugins", "plugin"),
        ("migrate", "custody"),
        ("exec", "select"),
        ("vector", "vector"),
    ];
    let block = help
        .split_once("Available Commands:")
        .unwrap()
        .1
        .split_once("Flags:")
        .unwrap()
        .0;
    let mut listed = BTreeMap::new();
    for line in block.lines().filter(|s| !s.trim().is_empty()) {
        let (name, description) = line.trim().split_once(char::is_whitespace).unwrap();
        assert!(
            listed
                .insert(name, description.trim().to_lowercase())
                .is_none(),
            "duplicate {name}"
        );
    }
    assert_eq!(listed.len(), expected.len());
    for (name, meaning) in expected {
        has(&listed[name], &[meaning]);
    }
    for command in ["exec", "query", "store", "health"] {
        let out = h.run(&[command, "--help"]);
        let all = success(&out) + &stderr(&out);
        lacks(&all, &["Usage of"]);
        assert_eq!(all.lines().filter(|s| s.starts_with("Flags:")).count(), 1);
    }
    for command in ["exec", "vector"] {
        has(&help, &[&format!("\n  {command} ")]);
    }
    has(
        &h.err(&["vector", "query", "harbor"]),
        &["vector = true", "roca vector install"],
    );
    has(
        &h.err(&["playground", "synthetic question"]),
        &["roca plugin install thellmwhisperer/roca-playground"],
    );
}

fn paired(human: Output, machine: Output) -> (String, Value) {
    let human = success(&human);
    assert!(
        !human.trim().is_empty() && serde_json::from_str::<Value>(&human).is_err(),
        "{human}"
    );
    let doc = parse(&success(&machine));
    assert!(doc.as_object().is_some_and(|v| !v.is_empty()), "{doc}");
    (human, doc)
}
fn neighbors(h: &Home) {
    h.script(
        "bin/roca-demo",
        include_str!("../../testdata/plugins/roca-demo"),
    );
    h.script(
        "bin/roca-version",
        include_str!("../../testdata/plugins/roca-version"),
    );
}
fn output_forms() {
    for args in [
        vec!["init", "--db-path", "alternate/roca.db"],
        vec!["query", "count memories"],
        vec![
            "store",
            "--layer",
            "discovery",
            "--content",
            "distribution output marker",
            "--origin",
            "agent",
        ],
        vec!["ingest"],
        vec!["doctor"],
        vec!["remote", "add", "studio", "--ssh", "dev@studio.example"],
        vec!["uninstall", "--keep-data"],
        vec!["plugins"],
    ] {
        let run = |json_mode: bool| {
            let h = prepared();
            if args[0] == "plugins" {
                neighbors(&h)
            }
            let mut cmd = h.cmd(&args);
            if json_mode {
                cmd.arg("--json");
            }
            cmd.output().unwrap()
        };
        let (human, _) = paired(run(false), run(true));
        if args[0] == "init" {
            let headings = human
                .lines()
                .filter_map(|s| s.split_once(':').map(|(title, _)| title))
                .filter(|s| matches!(*s, "setup" | "ingest" | "index" | "total"))
                .collect::<Vec<_>>();
            assert_eq!(headings, ["setup", "ingest", "index", "total"]);
        }
    }
    let h = Home::new();
    h.script(
        "bin/claude",
        "#!/bin/sh\nprintf '{\"result\":\"SELECT 1\"}\\n'\n",
    );
    let out = h
        .cmd(&["init", "--db-path", h.path(CORE).to_str().unwrap()])
        .env("PATH", h.path("bin"))
        .env("ROCA_MODELS_ORDER", "claude")
        .output()
        .unwrap();
    let human = success(&out);
    has(
        &human,
        &[
            "configuration:",
            "roca plugin install thellmwhisperer/roca-playground",
        ],
    );
    assert!(!human.lines().any(|line| line.starts_with("answering:")));
    lacks(&(human + &stderr(&out)), &["Which model"]);
    assert_eq!(h.read(CONFIG), init::DEFAULTS);
    let h = prepared();
    let flag = h.run(&["--version"]);
    let human = h.run(&["version"]);
    let machine = h.run(&["version", "--json"]);
    for o in [&flag, &human, &machine] {
        assert!(o.stderr.is_empty(), "{o:?}")
    }
    let (human, doc) = paired(human, machine);
    assert_eq!(doc.as_object().unwrap().len(), 4);
    let field = |s: &str| doc[s].as_str().filter(|s| !s.is_empty()).unwrap();
    field("built_at");
    let expected = format!(
        "roca {} ({}) {}\n",
        field("version"),
        field("source_sha"),
        field("platform")
    );
    assert_eq!(human, expected);
    assert_eq!(success(&flag), expected);
    let (human, doc) = paired(
        h.run(&["doctor", "--report"]),
        h.run(&["doctor", "--report", "--json"]),
    );
    assert!(human.trim().starts_with("\x60\x60\x60text") && human.trim().ends_with("\x60\x60\x60"));
    has(
        &human,
        &["roca support report", "FEDERATION", "mode: fresh"],
    );
    assert_eq!(doc["kind"], "roca-support-report");
}

fn plugins() {
    let h = Home::new();
    neighbors(&h);
    let out = h.input(&["demo", "alpha", "two words"], "synthetic input\n");
    assert_eq!(out.status.code(), Some(23), "{out:?}");
    assert_eq!(stderr(&out), "fixture stderr\n");
    has(
        &String::from_utf8(out.stdout).unwrap(),
        &["args: <alpha> <two words>", "stdin: <synthetic input>"],
    );
    let built = h.run(&["version"]);
    lacks(
        &(success(&built) + &stderr(&built)),
        &["fixture built-in collision"],
    );
    has(&h.err(&["absent"]), &["roca-absent", "PATH"]);
    let list = h.ok(&["plugins"]);
    for name in ["demo", "version"] {
        has(
            &list,
            &[&format!(
                "{name}\t{}",
                h.path(&format!("bin/roca-{name}")).display()
            )],
        );
    }
    let h = prepared();
    disable_plugins(&h);
    has(
        &failure(&h.input(
            &["plugin", "install", "./source-that-does-not-exist"],
            "yes\n",
        )),
        &["features.plugins"],
    );
    for entry in fs::read_dir(h.path(".roca/plugins")).unwrap().flatten() {
        assert!(matches!(
            entry.file_name().to_str().unwrap(),
            "roca-ops" | "roca-corpus" | "roca-cron" | "roca-vector" | "vector-registry.json"
        ));
    }
}
fn disable_plugins(h: &Home) {
    h.file(
        CONFIG,
        h.read(CONFIG).replace("plugins = true", "plugins = false"),
    );
}

fn session_context() {
    let alias_pattern = regex::Regex::new(r"(\w+) \(([^)]*)\)").unwrap();
    for state in ["normal", "no database", "plugins off"] {
        let h = prepared();
        if state == "no database" {
            fs::remove_file(h.path(OPS)).unwrap();
        }
        if state == "plugins off" {
            h.sql("first-receipts/receipts.db","CREATE TABLE receipts (id INTEGER PRIMARY KEY,title TEXT,amount_cents INTEGER); INSERT INTO receipts(title,amount_cents) VALUES ('coffee',420)");
            let manifest = json!({"schema":1,"name":"first-receipts","version":"1.0.0","binary":"roca","databases":[{"name":"records","path":"receipts.db","alias":"first_receipts","attachment":"on-demand","retention":"Keep receipts until the operator removes them."}],"semantic":{"databases":[{"database":"records","description":"Purchase receipts and their totals.","questions":["Which receipts were recorded?"],"tables":[{"name":"receipts","description":"One row per purchase receipt.","columns":["id","title","amount_cents"]}]}]}});
            h.file("first-receipts/plugin.json", manifest.to_string());
            h.checksums("first-receipts", &["plugin.json", "receipts.db"]);
            h.ok(&[
                "plugin",
                "install",
                h.path("first-receipts").to_str().unwrap(),
                "--yes",
            ]);
            let query = [
                "exec",
                "SELECT title, amount_cents FROM first_receipts.receipts",
            ];
            has(&h.ok(&query), &["coffee"]);
            disable_plugins(&h);
            h.err(&query);
        }
        let envelope = parse(&h.ok(&["hooks", "run", "session", "--runtime", "codex"]));
        let body = envelope["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap();
        has(
            body,
            &[
                "## La Roca is this machine's agent memory",
                "an unqualified table name is refused with the qualified candidates",
            ],
        );
        lacks(body, &["returns 0 rows without a warning"]);
        let aliases = body
            .lines()
            .filter_map(|l| l.strip_prefix("- Attach aliases and their tables: "))
            .collect::<Vec<_>>();
        if state == "no database" {
            assert!(aliases.is_empty());
            continue;
        }
        assert_eq!(aliases.len(), 1);
        let mut map = BTreeMap::new();
        for m in alias_pattern.captures_iter(aliases[0]) {
            let tables = m[2].split(", ").map(str::to_owned).collect::<Vec<_>>();
            h.ok(&[
                "exec",
                &format!("SELECT count(*) FROM {}.{}", &m[1], tables[0]),
            ]);
            map.insert(m[1].to_owned(), tables);
        }
        for (alias, table) in [
            ("plugin_roca_ops", "memories"),
            ("plugin_roca_corpus", "sessions"),
            ("plugin_roca_corpus", "exchanges"),
        ] {
            assert!(map[alias].iter().any(|s| s == table));
        }
        assert!(!map.contains_key("first_receipts"));
    }
}

// A test-only inert companion provides the same checksummed trailer as a release.
// Neither dry-run nor the updater should ever execute this script.
fn bundle(h: &Home, path: &Path) {
    // The bundler writes in place, so it must never get Cargo's own binary.
    let inode = |p: &Path| fs::metadata(p).unwrap().ino();
    assert_ne!(inode(path), inode(Path::new(env!("CARGO_BIN_EXE_roca"))));
    let payload = h.file("inert-vector", "#!/bin/sh\nexit 91\n");
    let out = Command::new(crate::executable::tool("bundle-vector"))
        .env_clear()
        .current_dir(&h.0)
        .arg("--binary")
        .arg(path)
        .arg("--payload")
        .arg(payload)
        .output()
        .unwrap();
    success(&out);
}

fn cron() {
    let h = Home::new();
    crate::executable::copy_to(&h.exe());
    bundle(&h, &h.exe());
    h.init();
    h.file(CONFIG, "[features]\ncron = true\n");
    h.ok(&["_install-bundled-plugins", "--json"]);
    let name = "vector-rides";
    let dir = format!(".roca/plugins/{name}");
    let manifest = json!({"schema":1,"name":name,"version":"v1"}).to_string();
    let rides =
        "[ride.vector_delta]\ncommand = \"roca vector ingest --delta\"\ngate = \"after_ingest\"\n";
    h.file(&format!("{dir}/plugin.json"), &manifest);
    h.file(&format!("{dir}/rides.toml"), rides);
    h.checksums(&dir, &["plugin.json", "rides.toml"]);
    let files = json!({"plugin.json":digest(manifest),"rides.toml":digest(rides)});
    let checksum = digest(format!(
        "plugin.json\0{}\nrides.toml\0{}\n",
        files["plugin.json"].as_str().unwrap(),
        files["rides.toml"].as_str().unwrap()
    ));
    h.file(&format!("{dir}/.roca-plugin.json"),json!({"schema":1,"name":name,"version":"v1","kind":"executable","risk":"executable","files":files,"checksum":checksum}).to_string());
    let list = h.ok(&["cron", "list"]);
    assert!(
        list.find("core\tingest\tnightly").unwrap()
            < list
                .find("vector-rides\tvector_delta\tnightly\tafter_ingest")
                .unwrap()
    );
    has(
        &h.ok(&["cron", "run", "--dry-run"]),
        &[
            "core\tingest\tready",
            "vector-rides\tvector_delta\tdeferred_after_ingest",
        ],
    );
    assert_eq!(h.count(CRON, "SELECT count(*) FROM journeys"), 0);
    let h = prepared();
    h.file(CONFIG,h.read(CONFIG)+"\n[ride.vector_delta]\ncommand = \"echo operator-vector-delta\"\ngate = \"after_ingest\"\n");
    has(
        &h.ok(&["cron", "run", "nightly"]),
        &[
            "train nightly: 2 rides",
            "operator\tvector_delta",
            "echo operator-vector-delta",
        ],
    );
    let h = Home::new();
    for home in [h.0.as_path(), Path::new("")] {
        lacks(
            &success(&h.cmd(&[]).env("HOME", home).output().unwrap()),
            &["warning: nightly "],
        );
    }
    let h = prepared();
    let config = h.read(CONFIG);
    h.file(CONFIG,config.clone()+"\n[ride.nightly_check]\ncommand = \"echo nightly-check-log >&2; exit 1\"\n\n[ride.nightly_cleanup]\ncommand = \"exit 0\"\n");
    let started = chrono::Utc::now().date_naive();
    let out = h.run(&["cron", "run", "nightly"]);
    let ended = chrono::Utc::now().date_naive();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let body = String::from_utf8(out.stdout).unwrap();
    assert!(
        body.find("operator\tnightly_check\tready\texit=1").unwrap()
            < body
                .find("operator\tnightly_cleanup\tready\texit=0")
                .unwrap()
    );
    let menu = h.ok(&[]);
    assert_eq!(menu.matches("warning: nightly ").count(), 1);
    let m=regex::Regex::new("(?m)^warning: nightly ride \"nightly_check\" failed on (\\d{4}-\\d{2}-\\d{2})\\. See \x60roca exec \"([^\"]+)\"\x60$").unwrap().captures(&menu).unwrap();
    assert!([started, ended].iter().any(|date| date.to_string() == m[1]));
    has(&h.ok(&["exec", &m[2]]), &["nightly-check-log"]);
    h.file(
        CONFIG,
        config + "\n[ride.nightly_check]\ncommand = \"exit 0\"\n",
    );
    has(
        &h.ok(&["cron", "run", "nightly"]),
        &["operator\tnightly_check\tready\texit=0"],
    );
    lacks(&h.ok(&[]), &["warning: nightly "]);
}

// A home ready to be installed again, with its MCP socket in a short private path.
fn installable() -> (Home, PathBuf) {
    let h = Home::new();
    crate::executable::copy_to(&h.exe());
    bundle(&h, &h.exe());
    h.init();
    let socket = resident::socket(&h);
    (h, socket)
}
fn install(h: &Home, socket: &Path, vector: &Path) -> Output {
    h.cmd(&["_install-bundled-plugins", "--json"])
        .env("ROCA_RESIDENT_SOCKET", socket)
        .env("ROCA_VECTOR_RESIDENT_SOCKET", vector)
        .output()
        .unwrap()
}

fn install_without_resident() {
    use std::os::unix::fs::PermissionsExt;
    // The shared helper listens on resident::socket; here that is the model
    // socket, so the MCP one is its neighbour.
    let (h, vector) = installable();
    let socket = vector.with_file_name("m");
    let absent = || std::os::unix::net::UnixStream::connect(&socket).is_err();
    success(&install(&h, &socket, &vector));
    assert!(absent() && !socket.exists());
    // Neither a stale socket nor a stopped model resident is a running MCP
    // resident. The peer on the model socket is a real process to stop.
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    let _detached = Detached(socket.clone());
    let (mut model, probe) = resident::start(&h);
    drop(probe);
    success(&install(&h, &socket, &vector));
    model.0.wait().unwrap();
    assert!(absent());
}

// Stops the detached resident of a test home, and waits until it is gone.
struct Detached(PathBuf);
impl Drop for Detached {
    fn drop(&mut self) {
        use std::io::{BufRead, BufReader, Read, Write};
        let Ok(probe) = std::os::unix::net::UnixStream::connect(&self.0) else {
            return;
        };
        let held = std::os::unix::net::UnixStream::connect(&self.0);
        let mut conn = BufReader::new(probe);
        let mut line = String::new();
        let _ = writeln!(conn.get_mut(), "{}", json!({"op":"status"}));
        let _ = conn.read_line(&mut line);
        let pid = serde_json::from_str::<Value>(&line)
            .ok()
            .and_then(|v| v["result"]["pid"].as_u64());
        if let (Some(pid), Ok(mut held)) = (pid, held) {
            let _ = Command::new("kill").arg(pid.to_string()).status();
            let _ = held.read_to_end(&mut vec![]);
        }
    }
}

fn install_with_open_session() {
    use std::io::{BufRead, BufReader, Write};
    for blocked in [false, true] {
        let (h, socket) = installable();
        let _detached = Detached(socket.clone());
        let mut session = resident::Process(
            h.cmd(&["mcp", "serve"])
                .env("ROCA_RESIDENT_SOCKET", &socket)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut input = session.0.stdin.take().unwrap();
        let mut output = BufReader::new(session.0.stdout.take().unwrap());
        let mut ask = |request: Value| {
            writeln!(input, "{request}").unwrap();
            let mut line = String::new();
            output.read_line(&mut line).unwrap();
            line
        };
        let hello = parse(&ask(
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"open-session","version":"1"}}}),
        ));
        assert_eq!(hello["result"]["serverInfo"]["name"], "roca");
        // Replace the executable as an update does: a new inode at the same path.
        let next = h.path("bin/next");
        crate::executable::copy_from(&h.exe(), &next);
        fs::rename(next, h.exe()).unwrap();
        let logs = socket.parent().unwrap().with_file_name("logs");
        if blocked {
            fs::remove_dir_all(&logs).unwrap();
            fs::write(&logs, "not a directory").unwrap();
        }
        let out = install(&h, &socket, &socket.with_file_name("v"));
        assert_eq!(parse(&success(&out))["installed"], true);
        if blocked {
            // The files are in place, so a failed restart warns and does not
            // make the updater roll the binary back.
            if cfg!(target_os = "linux") {
                has(
                    &stderr(&out),
                    &[
                        "warning: restart MCP resident: ",
                        "reopen any MCP session that was open",
                    ],
                );
            }
            continue;
        }
        lacks(&stderr(&out), &["warning: restart MCP resident"]);
        // The installer has already returned, and its replacement still listens.
        if cfg!(target_os = "linux") {
            std::os::unix::net::UnixStream::connect(&socket).unwrap();
        }
        let reply = parse(&ask(
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"roca_exec","arguments":{"sql":"SELECT 'jade sextant' AS token"}}}),
        ));
        assert_eq!(reply["id"], 2);
        assert_ne!(reply["result"]["isError"], true, "{reply}");
        has(
            reply["result"]["content"][0]["text"].as_str().unwrap(),
            &["jade sextant"],
        );
    }
}
