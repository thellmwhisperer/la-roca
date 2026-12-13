use super::*;
#[test]
fn TestNoArgumentCommandsRejectStrayArguments() {
    let h = Home::new();
    for name in [
        "version",
        "doctor",
        "init",
        "migrate",
        "schema",
        "schema status",
        "index",
        "store",
        "health",
        "memory",
        "layers",
        "pill",
        "handoff",
        "handoff latest",
        "mcp",
        "mcp serve",
        "skill",
        "hooks",
        "update",
        "uninstall",
        "plugins",
        "plugin",
        "remote",
        "remote list",
        "remote vector",
        "_artifacts",
        "_capabilities",
        "_database-scope",
        "_vector-reader",
        "_install-bundled-plugins",
    ] {
        let args = name
            .split_whitespace()
            .chain(["stray-argument"])
            .collect::<Vec<_>>();
        let message = h.err(&args);
        assert!(message.contains("\"stray-argument\""), "{name}: {message}");
    }
}
#[cfg(unix)]
fn fake_parent(h: &Home, ancestor: &str) {
    h.script("bin/ps",&format!("#!/bin/sh\ncase \"$8\" in\n9378135) printf '1 {ancestor}\\n' ;;\n*) printf '9378135 roca roca\\n' ;;\nesac\n"));
}
#[cfg(unix)]
fn writer(h: &Home, v: &Value) -> (String, String, String) {
    h.db(OPS)
        .query_row(
            "SELECT source_agent,source_model,source_surface FROM memories WHERE id=?",
            [v["id"].as_i64().unwrap()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
}
#[cfg(unix)]
#[test]
fn TestCLIAuthorshipDetectionIsConservative() {
    let h = Home::ready();
    let hermes = vec![
        ("HERMES_SESSION_ID", "session-1"),
        ("HERMES_INFERENCE_MODEL", "qwen3"),
    ];
    for (n, (env, parent, agent, model)) in [
        (vec![("CLAUDECODE", "1")], "shell", "claude", "unknown"),
        (
            vec![("CODEX_THREAD_ID", "thread-1")],
            "shell",
            "codex",
            "unknown",
        ),
        (vec![], "/opt/bin/opencode", "opencode", "unknown"),
        (vec![], "pi --model=openai/gpt-5", "pi", "openai/gpt-5"),
        (hermes.clone(), "shell", "hermes", "qwen3"),
        (vec![], "claude --model sonnet", "claude", "sonnet"),
        (hermes, "hermes --model llama", "hermes", "unknown"),
        (vec![], "shell", "unknown", "unknown"),
        (
            vec![("CODEX_THREAD_ID", "thread-1")],
            "pi --model gpt-5",
            "unknown",
            "unknown",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        fake_parent(&h, parent);
        let out = h
            .cmd(&[
                "store",
                "--layer",
                "discovery",
                "--content",
                &format!("authorship {n}"),
                "--json",
            ])
            .envs(env)
            .output()
            .unwrap();
        assert_eq!(
            writer(&h, &parse(&success(&out))),
            (agent.into(), model.into(), "cli".into()),
            "case {n}"
        );
    }
}
#[cfg(unix)]
#[test]
fn TestCLIAuthorshipFlagsOverrideDetection() {
    let h = Home::ready();
    h.script(
        "bin/ps",
        "#!/bin/sh\nprintf x >> \"$HOME/probes\"\nprintf '1 shell\\n'\n",
    );
    let mut cmd = h.cmd(&[
        "store",
        "--layer",
        "discovery",
        "--agent",
        "opencode",
        "--content",
        "explicit flags",
        "--json",
    ]);
    cmd.env("CODEX_THREAD_ID", "thread-1");
    let single = writer(&h, &parse(&success(&cmd.output().unwrap())));
    assert_eq!(single, ("opencode".into(), "unknown".into(), "cli".into()));
    assert_eq!(h.read("probes"), "x");
    let second = writer(
        &h,
        &parse(&success(
            &cmd.args(["--model", "chosen-model"]).output().unwrap(),
        )),
    );
    assert_eq!(
        second,
        ("opencode".into(), "chosen-model".into(), "cli".into())
    );
    assert_eq!(h.read("probes"), "x");
    has(&h.ok(&["store", "--help"]), &["--agent", "--model"]);
}
#[test]
fn TestCompactRefusesEveryReadOnlyControlBeforeOpeningTheTarget() {
    let h = Home::new();
    let db = h.path("missing.db");
    let target = db.to_str().unwrap();
    has(&h.err(&["--read-only", "compact", target]), &["read-only"]);
    has(
        &failure(
            &h.cmd(&["compact", target])
                .env("ROCA_READ_ONLY", "1")
                .output()
                .unwrap(),
        ),
        &["read-only"],
    );
    assert!(!db.exists());
}
#[test]
fn TestCompactOutputReportsTheMeasuredVacuumFreelist() {
    let h = Home::ready();
    let db = h.path(CORPUS);
    let args = ["compact", db.to_str().unwrap()];
    has(&h.ok(&args), &["VACUUM freelist 0"]);
    assert_eq!(h.json(&args)["vacuum_freelist"], 0);
    assert_eq!(h.count(CORPUS, "PRAGMA freelist_count"), 0);
}
const REGISTRY: &str = ".roca/plugins/vector-registry.json";
fn check_registry(h: &Home, file: &str, visible: bool) {
    let reg = parse(&h.read(file));
    let ops = reg["databases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["plugin"] == "roca-ops")
        .unwrap();
    let tables = ops["tables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        tables,
        if visible {
            vec!["memories", "core_memories"]
        } else {
            vec!["memories"]
        }
    );
}
fn layout(h: &Home, layout: &str) {
    h.file(
        CONFIG,
        format!("[features]\nroca_ops=true\nvector=true\n[layout]\nserving=\"{layout}\"\n"),
    );
}
#[test]
fn TestCoreMemoriesFollowServingLayout() {
    let h = Home::legacy("Synthetic orchard compass note");
    for (i, mode) in [
        "legacy-serving",
        "legacy-serving",
        "cutover",
        "legacy-serving",
    ]
    .into_iter()
    .enumerate()
    {
        if i == 1 {
            h.ok(&["migrate"]);
        }
        layout(&h, mode);
        let visible = mode == "cutover";
        for ro in [false, true] {
            let query = |table: &str| {
                h.cmd(&[
                    "exec",
                    "--json",
                    &format!("SELECT content FROM plugin_roca_ops.{table}"),
                ])
                .env("ROCA_READ_ONLY", if ro { "1" } else { "0" })
                .output()
                .unwrap()
            };
            success(&query("memories"));
            let o = query("core_memories");
            if visible {
                let v = parse(&success(&o));
                assert_eq!(v["row_count"], 1);
                assert_eq!(v["rows"][0]["content"], "Synthetic orchard compass note");
            } else {
                has(&failure(&o), &["core_memories"]);
            }
        }
        check_registry(&h, REGISTRY, visible);
        h.ok(&["skill", "install", "claude", "--force"]);
        assert_eq!(
            h.read(".claude/skills/roca-semantica/SKILL.md")
                .contains("plugin_roca_ops.core_memories"),
            visible
        );
    }
}
#[cfg(unix)]
#[test]
fn TestVectorDispatchReadsCurrentServingLayout() {
    let h = Home::legacy("Synthetic orchard compass note");
    h.ok(&["migrate"]);
    h.ok(&["exec", "SELECT 1"]);
    h.script(
        "bin/roca-vector",
        "#!/bin/sh\ncat \"$HOME/.roca/plugins/vector-registry.json\" > \"$HOME/observed.json\"\n",
    );
    for (mode, verb) in [
        ("cutover", "install"),
        ("legacy-serving", "status"),
        ("cutover", "query"),
    ] {
        layout(&h, mode);
        let mut cmd = h.cmd(&["vector", verb]);
        cmd.env("ROCA_PREFIX", h.path("bin"))
            .env("ROCA_VECTOR_RESIDENT_SOCKET", h.path("v.sock"));
        if verb == "query" {
            cmd.args(["orchard compass note", "--databases", "ops"]);
        }
        success(&cmd.output().unwrap());
        check_registry(&h, "observed.json", mode == "cutover");
    }
}
const ENABLE: &str = "[features]\ncron=true\n";
#[test]
fn TestCronListsAndPreviewsTheBundledCoreRide() {
    let h = Home::new();
    h.file(CONFIG, ENABLE);
    has(
        &h.ok(&["cron", "list"]),
        &["core", "ingest", "nightly", h.exe().to_str().unwrap()],
    );
    has(&h.ok(&["cron", "run", "--dry-run"]), &["ready"]);
    assert!(h.path(CRON).metadata().unwrap().len() > 0);
    h.file(CONFIG,format!("{ENABLE}\n[ride.vector_delta]\ncommand = \"echo operator-vector-delta\"\ngate = \"after_ingest\"\n"));
    has(
        &h.ok(&["cron", "run", "nightly", "--dry-run"]),
        &["train nightly: 2 rides", "operator", "vector_delta"],
    );
}
#[test]
fn TestCronListAndDryRunRemainAvailableInReadOnlyMode() {
    let h = Home::new();
    h.file(CONFIG, ENABLE);
    for args in [vec!["cron", "list"], vec!["cron", "run", "--dry-run"]] {
        let o = h.cmd(&args).env("ROCA_READ_ONLY", "1").output().unwrap();
        has(&success(&o), &["ingest"]);
        assert!(!h.path(".roca/plugins/roca-cron").exists());
    }
}
#[cfg(unix)]
#[test]
fn TestCronHourlyVectorDeltaRecordsAFailedShellRide() {
    let h = Home::new();
    h.file(CONFIG,format!("{ENABLE}\n[ride.vector_delta]\ntrain=\"hourly\"\ncommand=\"echo vector-delta-progress >&2; exit 1\"\n"));
    let o = h.run(&["cron", "run", "hourly"]);
    assert_eq!(o.status.code(), Some(1));
    has(&failure(&o), &["vector-delta-progress"]);
    has(
        &String::from_utf8(o.stdout).unwrap(),
        &["vector_delta", "exit=1"],
    );
    assert_eq!(h.count(CRON,"SELECT count(*) FROM journeys WHERE train='hourly' AND ride='vector_delta' AND exit_code=1"),1);
}
#[test]
fn TestCronRunRejectsAnUnusableOperatorRideFile() {
    let h = Home::new();
    h.file(CONFIG, ENABLE);
    h.file(
        ".roca/rides.d/broken.toml",
        "[ride.backup]\ncommand = \"echo backup\"\nsurprise = true\n",
    );
    has(&h.err(&["cron", "run", "--dry-run"]), &["unknown field"]);
}
#[test]
fn TestCronCommandDoesNotExistUntilItsFeatureIsEnabled() {
    let h = Home::new();
    for data in ["", "[features]\ncron=false\n"] {
        h.file(CONFIG, data);
        has(&h.err(&["cron", "list"]), &["unknown command"]);
    }
}
#[test]
fn TestQueryFindsSystemPromptWithStrictInputEnabled() {
    let h = Home::ready();
    h.file(CONFIG, "[features]\nstrict_input=true\nvector=false\n");
    h.ok(&[
        "store",
        "--layer",
        "discovery",
        "--content",
        "system prompt lab marker",
        "--origin",
        "agent",
    ]);
    let v = h.json(&["query", "system prompt"]);
    assert!(v["row_count"].as_u64().unwrap() > 0);
    has(&v.to_string(), &["system prompt lab marker"]);
}
