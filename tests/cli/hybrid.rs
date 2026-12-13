use super::*;
const ROSTER: &str =
    "claude, claude-desktop, cowork, codex, opencode, zcode, pi, hermes, grok, cursor";
fn all() -> Home {
    let h = Home::new();
    for d in [
        ".claude/projects",
        ".codex",
        ".pi",
        ".zcode/cli/memories/projects",
        ".grok/memory-v2",
    ] {
        h.mkdir(d);
    }
    let base = if cfg!(target_os = "macos") {
        "Library/Application Support"
    } else if cfg!(windows) {
        "AppData/Roaming"
    } else {
        ".config"
    };
    for d in ["claude-code-sessions", "local-agent-mode-sessions"] {
        h.mkdir(&format!("{base}/Claude/{d}"));
    }
    h.file(".hermes/memories/MEMORY.md", "active");
    let data = if cfg!(windows) {
        "AppData/Local"
    } else {
        ".local/share"
    };
    h.sql(
        &format!("{data}/opencode/opencode.db"),
        "CREATE TABLE session(id TEXT PRIMARY KEY)",
    );
    h.sql(
        ".cursor/ai-tracking/ai-code-tracking.db",
        "CREATE TABLE ai_code_hashes (hash TEXT)",
    );
    h
}
fn agents(t: &str, detected: &str, missing: &str) {
    has(
        t,
        &[
            &format!("agents detected: {detected}"),
            &format!("agents not found: {missing}"),
        ],
    );
}
#[test]
fn TestInitNamesDetectedAgents() {
    agents(&all().init(), ROSTER, "none");
    agents(&Home::new().init(), "none", ROSTER);
}
#[test]
fn TestDoctorNamesDetectedAgents() {
    let h = all();
    h.init();
    agents(&h.ok(&["doctor"]), ROSTER, "none");
    agents(&Home::ready().ok(&["doctor"]), "none", ROSTER);
}
#[test]
fn TestPlaygroundHelpTeachesHumanSQLModes() {
    has(
        &Home::new().warning(&["playground", "--help"]),
        &["--full", "--sql-only", "humans"],
    );
}
#[test]
fn TestQueryHelpNamesTheHybridKnobs() {
    let text = Home::new().ok(&["query", "--help"]);
    has(
        &text,
        &[
            "--oversample",
            "--no-templates",
            "--top",
            "--since",
            "--project",
            "YYYY-MM-DD",
        ],
    );
    lacks(
        &text,
        &[
            "--rrf-k",
            "--min-vector-score",
            "--max-rare-terms",
            "--parallel-legs",
        ],
    );
}
#[test]
fn TestQueryRejectsInvalidOversampleBeforeOpeningTheService() {
    let h = Home::new();
    for n in ["0", "101"] {
        has(
            &h.err(&["query", "--oversample", n, "question"]),
            &["oversample must be between 1 and 100"],
        );
        assert!(!h.path(CORE).exists());
    }
}
#[test]
fn TestQueryRejectsUnsafeConfig() {
    let h = Home::ready();
    for option in [
        "templates = []",
        "templates = [\"about\"]",
        "rrf_k = 4503599627370497",
    ] {
        h.file(CONFIG, format!("[query]\n{option}\n"));
        has(
            &h.err(&["query", "lighthouse retention"]),
            &[&format!(
                "query.{}",
                option.split_ascii_whitespace().next().unwrap()
            )],
        );
    }
}
#[test]
fn TestDoctorPrintsConfiguredQueryKnobs() {
    let h = Home::ready();
    h.file(
        CONFIG,
        "[query]\noversample = 30\ntemplates = false\nparallel_legs = true\n",
    );
    has(
        &h.ok(&["doctor"]),
        &[
            "oversample 30",
            "templates false",
            "parallel_legs true",
            "rrf_k 60",
        ],
    );
}
#[test]
fn TestQueryFTSOnlyReturnsLabeledHits() {
    let h = Home::ready();
    h.ok(&[
        "store",
        "--layer",
        "discovery",
        "--content",
        "a private note about huerto urbano in gardening",
        "--origin",
        "agent",
    ]);
    let full = ["query", "--databases", "all", "huerto urbano"];
    for args in [&["query", "huerto urbano"][..], &full[..]] {
        has(
            &h.ok(args),
            &[
                "search fts",
                "engines fts",
                "private note about huerto urbano",
            ],
        );
    }
    assert!(h.json(&full)["row_count"].as_u64().unwrap() > 0);
}
#[test]
fn TestExecMaxCharsControlsTOONTextFields() {
    let h = Home::ready();
    let long = "0123456789".repeat(90);
    h.ok(&["store", "--layer", "discovery", "--content", &long]);
    let query = "SELECT content FROM plugin_roca_ops.memories WHERE layer='discovery' LIMIT 1";
    has(&h.ok(&["exec", query, "--max-chars", "900"]), &[&long]);
    let short = h.ok(&["exec", query, "--max-chars", "100"]);
    has(&short, &["…"]);
    lacks(&short, &[&long[..101]]);
    let medium = h.ok(&["exec", query]);
    has(&medium, &["…", &long[..490]]);
    lacks(&medium, &[&long[..501]]);
}
#[test]
fn TestTheVersionFlagAnswersWhatTheSubcommandAnswers() {
    let h = Home::new();
    let body = h.ok(&["version"]);
    assert!(body.starts_with("roca "));
    has(&body, &[VERSION, env!("ROCA_BUILD_COMMIT")]);
    assert_eq!(body, h.ok(&["--version"]));
}
