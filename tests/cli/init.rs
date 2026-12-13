use super::*;
pub(super) const DEFAULTS: &str =
    "[features]\nplugins = true\nroca_ops = true\ncron = true\nvector = false\n";

// Exercise the real terminal check without inheriting the test runner's stdin.
#[cfg(unix)]
pub(super) fn terminal(cmd: &mut Command, input: &str) -> Output {
    use std::{io::Write, os::fd::FromRawFd, process::Stdio, ptr::null_mut};
    let (mut master, mut slave) = (-1, -1);
    // Both descriptor slots are initialized on success and each is owned once.
    assert_eq!(
        unsafe { libc::openpty(&mut master, &mut slave, null_mut(), null_mut(), null_mut()) },
        0
    );
    let mut writer = unsafe { fs::File::from_raw_fd(master) };
    let slave = unsafe { fs::File::from_raw_fd(slave) };
    let child = cmd
        .stdin(slave)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writer.write_all(input.as_bytes()).unwrap();
    writer.write_all(b"\x04").unwrap();
    child.wait_with_output().unwrap()
}
#[cfg(unix)]
fn choose(h: &Home, input: &str) -> String {
    let o = terminal(&mut h.cmd(&["init"]), input);
    stderr(&o) + &success(&o)
}
fn schema(s: &str, line: &str) {
    let got: Vec<_> = s
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("schema:"))
        .collect();
    assert_eq!(got, vec![line], "{s}");
}
#[cfg(unix)]
#[test]
fn TestInitAsksForNewOrAUserSuppliedAdoptionPath() {
    let h = Home::new();
    let out = choose(&h, "new\n");
    has(
        &out,
        &[
            &format!("no database at {}", h.path(CORE).display()),
            "new: create an empty database here, then index the agent history found on this machine",
            "adopt: if you already have a La Roca database elsewhere, type its path and a copy is brought here; the original is never touched",
            "[new/adopt]",
            "created a fresh database",
            "index",
        ],
    );
    schema(&out, "schema: 17 required structures created");
    let h = Home::new();
    h.sql("import/candidate.db", SCHEMA);
    h.sql(
        "import/candidate.db",
        "INSERT INTO memories(layer,content,origin) VALUES('fact','private copy','agent')",
    );
    let source = h.path("import/candidate.db");
    let before = fs::read(&source).unwrap();
    let out = choose(&h, &format!("adopt\n{}\n", source.display()));
    has(
        &out,
        &[
            "[new/adopt]",
            "Path to the database to adopt",
            source.to_str().unwrap(),
            "bytes",
            "original stays untouched",
            "adopted by copy",
            h.path(CORE).to_str().unwrap(),
        ],
    );
    assert_eq!(fs::read(source).unwrap(), before);
    assert_eq!(
        h.count(
            CORE,
            "SELECT count(*) FROM memories WHERE content='private copy'"
        ),
        1
    );
}
#[cfg(unix)]
#[test]
fn TestInitOffersToKeepOrReinitializeItsHomeDatabase() {
    let h = Home::ready();
    let out = choose(&h, "keep\n");
    has(
        &out,
        &[
            "[keep/reinitialize]",
            "kept the existing home database",
            "keep: use the current database here, then index the agent history found on this machine",
            "reinitialize: permanently replace the current database with an empty one, then index the agent history found on this machine",
        ],
    );
    schema(&out, "schema: 17 required structures verified");
}
#[cfg(unix)]
#[test]
fn TestReadOnlyInitRefusesBeforeTouchingTheDatabase() {
    let h = Home::new();
    h.file(CONFIG, "[features]\nplugins = false\n");
    h.init();
    // The install.feature journey also reads its anchor through the CLI.
    h.ok(&[
        "store",
        "--layer",
        "discovery",
        "--content",
        "the installation cycle anchor",
    ]);
    let body = "memory to keep during read-only init";
    h.ok(&["store", "--layer", "discovery", "--content", body]);
    let data = fs::read(h.path(CORE)).unwrap();
    let o = terminal(&mut h.cmd(&["--read-only", "init"]), "reinitialize\n");
    has(&failure(&o), &["read-only mode"]);
    assert_eq!(fs::read(h.path(CORE)).unwrap(), data);
    let v = h.json(&[
        "exec",
        "SELECT count(*) AS n FROM main.memories WHERE content = 'the installation cycle anchor'",
    ]);
    assert_eq!(v["rows"][0]["n"], 1);
    assert_eq!(
        h.count(
            CORE,
            "SELECT COUNT(*) FROM memories WHERE content='memory to keep during read-only init'"
        ),
        1
    );
}
#[test]
fn TestInitLeavesAnExistingConfigByteExact() {
    let h = Home::new();
    let text = "# operator choice\n[features]\nplugins = false\nroca_ops = false\ncron = false\nvector = true\n";
    h.file(CONFIG, text);
    h.init();
    assert_eq!(h.read(CONFIG), text);
}
#[cfg(unix)]
#[test]
fn TestReinitializeRemovesTheRollbackJournal() {
    let h = Home::ready();
    let journal = h.file(".roca/roca.db-journal", "old data");
    choose(&h, "reinitialize\n");
    assert!(!journal.exists());
}
#[cfg(unix)]
#[test]
fn TestInitNamesAnActualSchemaRepair() {
    let h = Home::legacy("repair candidate");
    h.sql(CORE, "DROP INDEX idx_memories_layer");
    schema(
        &choose(&h, "keep\n"),
        "schema: 17 required structures verified; repairs applied (1): the index is missing: idx_memories_layer",
    );
}
fn empty(h: &Home) {
    for path in [
        CORE,
        CONFIG,
        ".local/bin/roca-vector",
        ".roca/plugins/roca-vector/plugin.json",
    ] {
        assert!(!h.path(path).exists(), "{path}");
    }
}
#[test]
fn TestInitRefusesWithoutATerminalOrAnExplicitLocation() {
    let h = Home::new();
    let o = h.input(&["init"], "new\n");
    has(&failure(&o), &["interactive", "--db-path", "new or adopt"]);
    empty(&h);
}
#[test]
fn TestACommandWithoutADatabaseSaysToRunInitAndCreatesNothing() {
    let h = Home::new();
    has(
        &h.err(&["query", "who", "is", "Ana"]),
        &["run \x60roca init\x60"],
    );
    empty(&h);
}
#[cfg(unix)]
#[test]
fn TestTTYInitPreservesExistingConfigByteExact() {
    let h = Home::new();
    let before = "# operator note\n[models]\nprobe_ms = 500\norder = [\"ollama\"]\n";
    h.file(CONFIG, before);
    let o = terminal(
        &mut h.cmd(&["init", "--db-path", h.path(CORE).to_str().unwrap()]),
        "sonnet\n\n",
    );
    lacks(
        &(stderr(&o) + &success(&o)),
        &["Which model", "configuration updated", "[yes/no]"],
    );
    assert_eq!(h.read(CONFIG), before);
    assert!(!h.path(".roca/config.toml.roca.bak").exists());
}
#[test]
fn TestInitIgnoresConfigOverrideWhenCreatingExplicitDatabaseConfig() {
    let h = Home::new();
    let text = "# shared operator config\n[features]\nvector = true\n";
    let other = h.file("override/config.toml", text);
    let out = success(
        &h.cmd(&["init", "--db-path", h.path(CORE).to_str().unwrap()])
            .env("ROCA_CONFIG", &other)
            .output()
            .unwrap(),
    );
    has(
        &out,
        &[&format!("configuration: {}", h.path(CONFIG).display())],
    );
    assert_eq!(fs::read_to_string(other).unwrap(), text);
    assert_eq!(h.read(CONFIG), DEFAULTS);
}
#[cfg(unix)]
#[test]
fn TestInitCreatesConfigBesideEnvironmentDatabase() {
    let h = Home::new();
    h.script("bin/claude", "#!/bin/sh\nexit 0\n");
    let o = terminal(
        h.cmd(&["init"])
            .env("ROCA_DB_PATH", h.path("environment/roca.db")),
        "new\n\n\n",
    );
    let cfg = "environment/config.toml";
    has(
        &success(&o),
        &[&format!("configuration: {}", h.path(cfg).display())],
    );
    assert_eq!(h.read(cfg), DEFAULTS);
    assert!(!h.path(CONFIG).exists());
}
#[cfg(unix)]
#[test]
fn TestInitPreservesExistingDatabaseDirectoryMode() {
    use std::os::unix::fs::PermissionsExt;
    let h = Home::new();
    let d = h.mkdir("shared-data");
    fs::set_permissions(&d, fs::Permissions::from_mode(0o750)).unwrap();
    h.ok(&["init", "--db-path", d.join("roca.db").to_str().unwrap()]);
    assert_eq!(d.metadata().unwrap().permissions().mode() & 0o777, 0o750);
    assert_eq!(
        d.join("config.toml")
            .metadata()
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}
#[test]
fn TestInitNarratesItsPhasesAndPointsToThePromptLast() {
    let h = Home::new();
    let out = h.init();
    has(
        &out,
        &[
            "setup:",
            "agents: checking known sources",
            "agents detected:",
            "agents not found:",
            "database: inspecting",
            "database outcome: created",
            "rows: memories=",
            "ingest:",
            "delta:",
            "index: full-text index ready",
            "search: ready",
            "total:",
            "next steps:",
            "data directory:",
            "configuration:",
            "agent prompt:",
            "Paste its contents into the agent instructions you choose.",
        ],
    );
    lacks(
        &out,
        &[
            "## La Roca — local semantic memory",
            "La Roca never edits agent instruction files",
        ],
    );
    assert!(out.find("agent prompt:") > out.find("next steps:"));
}
fn history() -> Home {
    let h = Home::new();
    h.file(
        CONFIG,
        format!(
            "[defaults]\nclaude_projects_root = {:?}\nworkspace_roots = [{:?}]\n",
            h.path("sources/claude"),
            h.path("workspace")
        ),
    );
    h.file("sources/claude/-synthetic-demo/66666666-6666-6666-6666-666666666666.jsonl",r#"{"type":"user","timestamp":"2026-08-01T10:00:00Z","cwd":"/synthetic/demo","message":{"content":"how did we settle the harbour lighting question"}}
{"type":"assistant","timestamp":"2026-08-01T10:00:01Z","message":{"content":[{"type":"text","text":"we kept the harbour lighting on a separate circuit"}]}}
"#);
    h
}
fn erase(h: &Home, refuse: bool) {
    assert!(h.count(CORPUS, "SELECT count(*) FROM sessions") > 0);
    for t in [
        "memories_fts",
        "exchanges_fts",
        "thinking_fts",
        "sessions_fts",
    ] {
        h.sql(
            CORPUS,
            &format!("INSERT INTO {t}({t}) VALUES('delete-all')"),
        );
    }
    if refuse {
        h.sql(CORPUS,"CREATE TRIGGER refuse_word_index_repair BEFORE DELETE ON search_state BEGIN SELECT RAISE(ABORT,'synthetic repair refusal'); END");
    }
}
fn failed_repair(h: &Home) {
    erase(h, true);
    let err = h.err(&["init", "--db-path", h.path(CORE).to_str().unwrap()]);
    has(&err, &["word search is not working after one rebuild"]);
    assert_eq!(err.matches("next step:").count(), 1);
}
#[test]
fn TestInitProvesWordSearchOnHistoryItJustRead() {
    has(
        &history().init(),
        &["word search: ready ·", "and found it in"],
    );
}
#[test]
fn TestInitRejectsRemovedVectorsFlagWithoutInitializationSideEffects() {
    let h = Home::new();
    has(&h.err(&["init", "--vectors"]), &["unknown flag: --vectors"]);
    empty(&h);
}
#[test]
fn TestInitSaysNothingToSearchYetRatherThanBroken() {
    let out = Home::new().init();
    has(&out, &["word search: nothing to search yet"]);
    lacks(&out, &["word search: did not answer"]);
}
#[test]
fn TestInitRepairsAnEmptiedWordIndexBeforeReturning() {
    let h = history();
    h.init();
    erase(&h, false);
    has(&h.init(), &["word search: ready ·"]);
    assert!(
        h.count(
            CORPUS,
            "SELECT count(*) FROM exchanges_fts WHERE exchanges_fts MATCH 'harbour'"
        ) > 0
    );
}
#[test]
fn TestInitFailsWithOneNextStepWhenWordIndexRepairFails() {
    let h = history();
    h.init();
    failed_repair(&h);
}
#[test]
fn TestHealthyCoreDoesNotMaskBrokenCorpusWordIndex() {
    let h = history();
    h.init();
    h.sql(CORE,"INSERT INTO memories (layer,content,origin) VALUES('fact','healthy core lighthouse','agent')");
    failed_repair(&h);
}

// install.feature exercises both the normal and forced installer before
// any release download. Only the unrelated executable is on the target path.
#[cfg(unix)]
#[test]
fn installer_preserves_foreign_roca_even_with_force() {
    for force in [false, true] {
        let h = Home::new();
        let bytes = "#!/bin/sh\necho unrelated\n";
        let foreign = h.script("foreign/roca", bytes);
        let mut cmd = Command::new("/bin/sh");
        cmd.env_clear()
            .env("HOME", &h.0)
            .env("TMPDIR", h.path("tmp"))
            .env("PATH", "/usr/bin:/bin")
            .env("ROCA_GITHUB_API", "https://127.0.0.1:1")
            .current_dir(&h.0)
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/install.sh"))
            .arg("--prefix")
            .arg(h.path("foreign"));
        if force {
            cmd.arg("--force");
        }
        let error = failure(&cmd.output().unwrap());
        has(&error, &[foreign.to_str().unwrap(), "not a La Roca binary"]);
        assert_eq!(fs::read(foreign).unwrap(), bytes.as_bytes());
    }
}
