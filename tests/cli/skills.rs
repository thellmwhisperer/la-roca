use super::*;
pub(super) const SKILL: &str = ".claude/skills/roca/SKILL.md";
const CATALOG: &str = ".claude/skills/roca-semantica/SKILL.md";
const INSTALL: &[&str] = &["skill", "install", "claude"];
const FORCE: &[&str] = &["skill", "install", "claude", "--force"];
pub(super) const REG: &str = ".roca/artifacts.json";
const REFRESH: &[&str] = &["_artifacts", "--executable", "roca"];
pub(super) const PAYLOAD: &str = include_str!("../../src/ingest/skills/agents.md");
const OPERATIONS: &str = include_str!("../../src/ingest/skills/OPERATIONS.md");
const VECTOR: &str = include_str!("../../src/ingest/skills/VECTOR.md");
const LEGACY: &str = "---\nname: roca\ndescription: what v1 shipped\n---\n\nolder body\n";
pub(super) const SEATS: [(&str, &str, &str); 10] = [
    ("antigravity", ".gemini/config", ""),
    ("claude", ".claude", "CLAUDE_CONFIG_DIR"),
    ("codex", ".codex", "CODEX_HOME"),
    ("cursor", ".cursor", "CURSOR_HOME"),
    ("grok", ".grok", "GROK_HOME"),
    ("hermes", ".hermes", "HERMES_HOME"),
    ("opencode", ".config/opencode", "OPENCODE_CONFIG"),
    ("pi", ".pi/agent", "PI_CODING_AGENT_DIR"),
    ("qwen", ".qwen", "QWEN_HOME"),
    ("zcode", ".zcode", "ZCODE_HOME"),
];
const NAMES: [&str; 4] = ["roca", "roca-operations", "roca-vector", "roca-semantica"];
pub(super) fn zoned(system: &str, user: &str) -> String {
    let header = if system.starts_with("---\n") {
        system.replacen("---\n", "---\n# ROCA SYSTEM BEGIN\n", 1)
    } else {
        format!("<!-- ROCA SYSTEM BEGIN -->\n{system}")
    };
    format!(
        "{header}<!-- ROCA SYSTEM END -->\n<!-- ROCA USER BEGIN -->\n{user}<!-- ROCA USER END -->\n"
    )
}
fn register(h: &Home, system: &str) {
    h.file(REG,json!({"schema":1,"artifacts":[{"kind":"skill","runtime":"claude","path":h.path(SKILL),"system_sha256":digest(system),"installed_version":"v1.2.3","available_version":"v1.2.3","format":"zoned-v1"}]}).to_string());
}
fn refreshable() -> Home {
    let h = Home::new();
    h.file(".roca/config.toml", "[features]\nartifact_refresh=true\n");
    h
}
#[test]
fn TestRefreshPreservesTheUserZoneAndGuardsTheSystemZone() {
    let h = refreshable();
    let user = "operator line one\n<!-- ROCA USER END --> is what closes my zone\n";
    let initial = zoned("shipped-v1\n", user);
    h.file(SKILL, &initial);
    register(&h, "shipped-v1\n");
    let out = h.json(REFRESH);
    assert_eq!(out["refreshed"], 1);
    assert_eq!(out["diverged"], json!([]));
    assert_eq!(h.read(SKILL), zoned(PAYLOAD, user));
    assert_eq!(
        fs::read_to_string(out["backups"][0].as_str().unwrap()).unwrap(),
        initial
    );
    let changed = zoned("operator edited the system\n", user);
    h.file(SKILL, &changed);
    let out = h.json(REFRESH);
    assert_eq!(out["diverged"][0]["path"], json!(h.path(SKILL)));
    assert_eq!(h.read(SKILL), changed);
    let out = h.json(&["_artifacts", "--executable", "roca", "--force"]);
    assert_eq!(out["refreshed"], 1);
    assert_eq!(h.read(SKILL), zoned(PAYLOAD, user));
}
#[test]
fn TestLegacyAdoptionAndDisabledRefreshAreNonDestructive() {
    for (old, user) in [
        (PAYLOAD, ""),
        (LEGACY, ""),
        ("operator legacy bytes\n", "operator legacy bytes\n"),
    ] {
        let h = Home::new();
        register(&h, "");
        h.file(SKILL, old);
        let out = h.json(REFRESH);
        assert_eq!(out["enabled"], false);
        assert_eq!(out["refreshed"], 0);
        assert_eq!(h.read(SKILL), old);
        h.file(".roca/config.toml", "[features]\nartifact_refresh=true\n");
        h.ok(REFRESH);
        assert_eq!(h.read(SKILL), zoned(PAYLOAD, user));
    }
}
#[test]
fn TestRegistryIsVersionedAndFeedsSafeOwnedPaths() {
    for notes in ["", "mine\n"] {
        let h = Home::new();
        h.file(SKILL, zoned("system\n", notes));
        register(&h, "system\n");
        let res = h.json(REFRESH);
        assert_eq!(res["failed"], json!([]));
        let reg = parse(&h.read(REG));
        assert_eq!(reg["schema"], 1);
        assert_eq!(reg["artifacts"].as_array().unwrap().len(), 1);
        assert_eq!(reg["artifacts"][0]["system_sha256"], digest("system\n"));
        h.ok(&["uninstall", "--keep-data"]);
        assert!(!h.path(SKILL).exists());
        if !notes.is_empty() {
            assert_eq!(
                h.read(&format!("{SKILL}.roca.bak")),
                zoned("system\n", notes)
            );
        }
    }
}
#[test]
fn TestDivergenceClassesAreToldApart() {
    for (initial, missing, unregistered) in [
        ("", true, false),
        ("someone else's system\n", false, true),
        ("edited\n", false, false),
    ] {
        let h = refreshable();
        register(&h, "old\n");
        let user = if missing { "" } else { "mine\n" };
        if !missing {
            h.file(SKILL, zoned(initial, user));
        }
        if unregistered {
            let mut r = parse(&h.read(REG));
            r["artifacts"][0]["system_sha256"] = "".into();
            h.file(REG, r.to_string());
        }
        let out = h.json(REFRESH);
        let d = &out["diverged"][0];
        assert_eq!(d["path"], json!(h.path(SKILL)));
        assert_eq!(d["missing"] == true, missing);
        assert_eq!(d["unregistered"] == true, unregistered);
        let row = &h.json(FORCE)["runtimes"][0];
        assert_eq!(row["changed"], true);
        assert_ne!(row["diverged"], true);
        assert_eq!(h.read(SKILL), zoned(PAYLOAD, user));
    }
}
#[test]
fn TestARestoredMissingArtifactNeedsNoForce() {
    let h = refreshable();
    register(&h, "old\n");
    let row = &h.json(INSTALL)["runtimes"][0];
    assert_eq!(row["changed"], true);
    assert_ne!(row["diverged"], true);
    assert_eq!(h.read(SKILL), zoned(PAYLOAD, ""));
}
#[test]
fn TestMalformedZoneMarkersAreNeverAdoptedAsUserContent() {
    for bad in [
        "<!-- ROCA SYSTEM BEGIN -->\nmissing the remaining markers\n",
        "---\n# ROCA SYSTEM BEGIN\nmissing the remaining markers\n",
        "<!-- ROCA SYSTEM BEGIN -->\nsystem\n<!-- ROCA SYSTEM END -->\nunowned bytes\n<!-- ROCA USER BEGIN -->\nuser\n<!-- ROCA USER END -->\n",
    ] {
        let h = Home::new();
        h.file(SKILL, bad);
        has(&h.err(INSTALL), &["zone markers are broken"]);
        assert_eq!(h.read(SKILL), bad);
    }
}
#[test]
fn TestForceRepairsAFileWhoseMarkersAreBroken() {
    let h = Home::new();
    let bad = zoned("shipped-v1\n", "mine\n") + "appended after the last marker\n";
    h.file(SKILL, &bad);
    let row = &h.json(FORCE)["runtimes"][0];
    assert_eq!(row["changed"], true);
    assert_eq!(h.read(SKILL), zoned(PAYLOAD, ""));
    assert_eq!(
        fs::read_to_string(row["backup"].as_str().unwrap()).unwrap(),
        bad
    );
}
#[test]
fn TestRocaSkillIsGeneratedFromTheAgentsPayload() {
    assert!(PAYLOAD.starts_with("---\nname: roca\n"));
    assert_eq!(
        PAYLOAD.split_once("\n---\n\n").unwrap().1,
        include_str!("../../AGENTS.md")
    );
}
#[test]
fn TestContentIsANamedRocaSkill() {
    assert!(PAYLOAD.starts_with("---\n"));
    has(
        PAYLOAD,
        &[
            "name: roca",
            "Must-read on install",
            "roca init",
            "roca query",
            "roca exec",
            "La Roca is an AI agent memory",
        ],
    );
}
#[test]
fn TestContentTeachesCLIAuthorshipFlags() {
    has(OPERATIONS, &["--agent", "--model", "automatic", "MCP"]);
}
#[test]
fn TestOnlyThePreviouslyShippedSkillHasALegacySignature() {
    let h = Home::new();
    for name in NAMES {
        h.file(
            &SKILL.replace("/roca/", &format!("/{name}/")),
            LEGACY.replace("name: roca", &format!("name: {name}")),
        );
    }
    h.ok(INSTALL);
    for name in NAMES {
        let v = h.read(&SKILL.replace("/roca/", &format!("/{name}/")));
        assert_eq!(v.contains("what v1 shipped"), name != "roca", "{name}");
    }
}
fn installed(h: &Home) -> Vec<&'static str> {
    SEATS
        .iter()
        .filter_map(|(r, d, _)| {
            h.path(&format!("{d}/skills/roca/SKILL.md"))
                .exists()
                .then_some(*r)
        })
        .collect()
}
#[test]
fn TestDetectedNamesOnlyExistingRoots() {
    let h = Home::new();
    h.init();
    assert!(installed(&h).is_empty());
    h.mkdir(".claude");
    h.mkdir(".codex");
    h.ok(&["ingest"]);
    assert_eq!(installed(&h), ["claude", "codex"]);
}
#[test]
fn TestDetectedFindsCursorFromTheConfigRootWithoutASkillsDir() {
    let h = Home::new();
    h.mkdir(".cursor");
    assert!(!h.path(".cursor/skills").exists());
    h.init();
    assert_eq!(installed(&h), ["cursor"]);
    assert!(!h.path(".cursor/rules").exists());
}
#[test]
fn TestRuntimesAreTheSkillSeatsThisProductMeasured() {
    let h = Home::new();
    let data = h.json(&["skill"]);
    let rows = data["runtimes"].as_array().unwrap();
    let mut runtimes = rows
        .iter()
        .map(|r| r["runtime"].as_str().unwrap())
        .collect::<Vec<_>>();
    runtimes.dedup();
    assert_eq!(runtimes, SEATS.map(|s| s.0));
}
fn paths(overrides: bool) {
    let h = Home::new();
    let mut cmd = h.cmd(&["skill", "--json"]);
    if overrides {
        for (_, _, key) in SEATS {
            if !key.is_empty() {
                cmd.env(
                    key,
                    h.path(if key == "OPENCODE_CONFIG" {
                        "elsewhere/opencode.json"
                    } else {
                        "elsewhere"
                    }),
                );
            }
        }
    }
    let data = parse(&success(&cmd.output().unwrap()));
    let rows = data["runtimes"].as_array().unwrap();
    assert_eq!(rows.len(), 40);
    for (r, d, key) in SEATS {
        let root = if overrides && !key.is_empty() {
            "elsewhere"
        } else {
            d
        };
        for name in NAMES {
            let path = h.path(&format!("{root}/skills/{name}/SKILL.md"));
            assert!(
                rows.contains(&json!({"runtime":r,"skill":name,"path":path})),
                "{path:?}"
            );
        }
    }
}
#[test]
fn TestPathResolvesEachRuntimeUnderATempHome() {
    paths(false)
}
#[test]
fn TestPathHonoursRuntimeEnvOverrides() {
    paths(true)
}
#[test]
fn TestInstallWritesTheSkillAndIsIdempotent() {
    let h = Home::new();
    for changed in [true, false] {
        let data = h.json(INSTALL);
        for (i, name) in NAMES.iter().enumerate() {
            let row = &data["runtimes"][i];
            assert_eq!(row["changed"], changed);
            let path = format!(".claude/skills/{name}/SKILL.md");
            let bytes = h.read(&path);
            assert!(bytes.starts_with("---\n# ROCA SYSTEM BEGIN\n"));
            assert!(bytes.ends_with("<!-- ROCA USER BEGIN -->\n<!-- ROCA USER END -->\n"));
            if i < 3 {
                assert_eq!(bytes, zoned([PAYLOAD, OPERATIONS, VECTOR][i], ""));
            }
        }
    }
    h.ok(&["uninstall", "--keep-data"]);
    for name in NAMES {
        assert!(!h.path(&format!(".claude/skills/{name}")).exists());
    }
}
#[test]
fn TestInstallRefusesAnUnknownRuntime() {
    has(
        &Home::new().err(&["skill", "install", "windsurf"]),
        &["windsurf"],
    );
}
#[test]
fn TestInstallMigratesPreZoneContentByWhoWroteIt() {
    for (old, user) in [("stale\n", "stale\n"), (LEGACY, "")] {
        let h = Home::new();
        let p = ".codex/skills/roca/SKILL.md";
        h.file(p, old);
        h.ok(&["skill", "install", "codex"]);
        assert_eq!(h.read(p), zoned(PAYLOAD, user));
    }
}
#[test]
fn TestInstallRewritesARegisteredSkillThatIsGone() {
    let h = Home::new();
    h.ok(INSTALL);
    fs::remove_file(h.path(SKILL)).unwrap();
    let out = h.json(INSTALL);
    assert_eq!(out["runtimes"][0]["changed"], true);
    assert_eq!(h.read(SKILL), zoned(PAYLOAD, ""));
}
#[test]
fn TestUninstallWithdrawsWhatItRecognizesAndNothingElse() {
    for (bytes, withdraw, backup) in [
        (LEGACY.to_owned(), true, true),
        (PAYLOAD.to_owned(), true, false),
        (zoned(PAYLOAD, ""), true, false),
        (zoned(PAYLOAD, "my own note\n"), true, true),
        ("not roca content".to_owned(), false, false),
    ] {
        let h = Home::new();
        register(&h, PAYLOAD);
        h.file(SKILL, &bytes);
        h.ok(&["uninstall", "--keep-data"]);
        assert_eq!(h.path(SKILL).exists(), !withdraw);
        assert_eq!(h.path(&format!("{SKILL}.roca.bak")).exists(), backup);
        if backup {
            assert_eq!(h.read(&format!("{SKILL}.roca.bak")), bytes);
        }
    }
}
#[test]
fn TestUninstallDoesNotApplyRocaLegacyOwnershipToNewSkills() {
    let h = Home::new();
    for name in ["roca-operations", "roca-vector"] {
        h.file(
            &format!(".claude/skills/{name}/SKILL.md"),
            LEGACY.replace("name: roca", &format!("name: {name}")),
        );
    }
    h.ok(&["uninstall", "--keep-data"]);
    for name in ["roca-operations", "roca-vector"] {
        let s = format!(".claude/skills/{name}/SKILL.md");
        assert!(h.path(&s).is_file());
        assert!(!h.path(&format!("{s}.roca.bak")).exists());
    }
}
#[test]
fn TestWithdrawingASkillLeavesTheOperatorsOwnFilesAlone() {
    let h = Home::new();
    h.ok(INSTALL);
    let own = ".claude/skills/roca/notes-of-mine.md";
    h.file(own, "my own notes");
    h.ok(&["uninstall", "--keep-data"]);
    assert_eq!(h.read(own), "my own notes");
    assert!(!h.path(SKILL).exists());
}
#[test]
fn TestDetectedDoesNotAutoInstallTheOptInZcodeSkills() {
    let h = Home::new();
    h.mkdir(".zcode");
    h.init();
    assert!(installed(&h).is_empty());
    h.ok(&["skill", "install", "zcode"]);
    assert!(h.path(".zcode/skills/roca/SKILL.md").is_file());
}
#[test]
fn TestSkillBareListsEveryRuntimePath() {
    let text = Home::new().ok(&["skill"]);
    assert!(text.starts_with("rows[40]{runtime,skill,path}:\n"));
    for (r, _, _) in SEATS {
        has(&text, &[&format!("\n  {r},")]);
    }
}
#[test]
fn TestSkillInstallWritesUnderTempHome() {
    let h = Home::new();
    let out = h.ok(INSTALL);
    has(&out, &[&format!("wrote {}", h.path(SKILL).display())]);
    let doc = h.read(SKILL);
    assert_eq!(doc, zoned(PAYLOAD, ""));
    has(
        &doc,
        &[
            "curl -fsSL",
            "roca init",
            "roca query",
            "roca mcp install",
            "roca vector status",
        ],
    );
    lacks(
        &doc,
        &["plugins = true", "roca_ops = true", "roca init --vectors"],
    );
    has(&h.read(CATALOG), &["name: roca-semantica"]);
    has(&h.read(REG), &["skill-catalog", "skill", &digest(PAYLOAD)]);
    has(
        &h.ok(INSTALL),
        &[&format!("unchanged {}", h.path(SKILL).display())],
    );
}
#[test]
fn TestSkillInstallRestoresARemovedFileAndRefusesAnUnregisteredOne() {
    let h = Home::new();
    h.ok(INSTALL);
    fs::remove_file(h.path(SKILL)).unwrap();
    let o = h.run(INSTALL);
    has(&success(&o), &["claude: wrote"]);
    assert_eq!(stderr(&o), "");
    fs::remove_file(h.path(REG)).unwrap();
    let old = zoned("an older release's system\n", "mine\n");
    h.file(SKILL, &old);
    has(
        &h.warning(INSTALL),
        &[
            "no record in La Roca's artifact registry",
            "skill install claude --force",
        ],
    );
    assert_eq!(h.read(SKILL), old);
    h.ok(FORCE);
    assert_eq!(h.read(SKILL), zoned(PAYLOAD, "mine\n"));
}
#[test]
fn TestSkillInstallAllSurvivesOneUnreadableRuntimeAndNamesTheBackup() {
    let h = Home::new();
    h.file(
        ".codex/skills/roca/SKILL.md",
        zoned(PAYLOAD, "") + "appended after the last marker\n",
    );
    let p = h.file(".hermes/skills/roca/SKILL.md", "an older release's skill\n");
    let o = h.run(&["skill", "install", "--all"]);
    has(&failure(&o), &["skill install codex --force"]);
    let stdout = String::from_utf8(o.stdout).unwrap();
    for runtime in ["claude", "hermes", "opencode", "pi"] {
        has(&stdout, &[&format!("{runtime}: wrote ")]);
    }
    has(
        &stdout,
        &[&format!("{} (replaced content kept at ", p.display())],
    );
}
#[test]
fn TestSkillInstallAllNarratesEveryPath() {
    let h = Home::new();
    let s = h.ok(&["skill", "install", "--all"]);
    for (runtime, _, _) in SEATS {
        has(&s, &[&format!("{runtime}: wrote ")]);
    }
}
#[test]
fn TestInitAnnouncesTheMustReadSkills() {
    has(
        &Home::new().init(),
        &[
            "must-read:",
            "\x60roca\x60",
            "\x60roca-operations\x60",
            "installed into every detected agent runtime",
        ],
    );
}
#[test]
fn TestInitInstallsEmbeddedSkillsIntoDetectedRuntimes() {
    let h = Home::new();
    h.mkdir(".claude");
    h.mkdir(".cursor");
    has(
        &h.init(),
        &["must-read:", "\x60roca\x60", "\x60roca-operations\x60"],
    );
    assert_eq!(installed(&h), ["claude", "cursor"]);
    for (r, d, _) in SEATS {
        for n in NAMES {
            assert_eq!(
                h.path(&format!("{d}/skills/{n}/SKILL.md")).is_file(),
                matches!(r, "claude" | "cursor")
            );
        }
    }
}
#[test]
fn TestIngestReseedsEmbeddedSkillsForANewRuntime() {
    let h = Home::new();
    h.mkdir(".claude");
    h.init();
    fs::remove_file(h.path(SKILL)).unwrap();
    h.mkdir(".grok");
    h.ok(&["ingest"]);
    for n in &NAMES[..3] {
        assert!(h.path(&format!(".grok/skills/{n}/SKILL.md")).is_file());
    }
    assert!(!h.path(SKILL).exists());
}
fn semantic(h: &Home, plugin: &str, doc: Value) {
    h.file(
        &format!(".roca/plugins/{plugin}/plugin.json"),
        doc.to_string(),
    );
}
#[test]
fn TestCatalogBodyComposesFragmentsAndStatesTheHierarchy() {
    let h = Home::new();
    h.ok(INSTALL);
    has(
        &h.read(CATALOG),
        &[
            "name: roca-semantica",
            "This catalog is for authors of \x60roca exec\x60 SELECTs",
            "No plugin databases installed",
        ],
    );
    semantic(
        &h,
        "synth-corpus",
        json!({"name":"synth-corpus","databases":[{"name":"corpus","alias":"plugin_synth_corpus"}],"semantic":{"databases":[{"database":"corpus","description":"Synthetic perennial harvest for the catalog fixture.","questions":["What did the synthetic corpus record?"],"tables":[{"name":"sessions","description":"Synthetic conversation sessions.","columns":["session_id","title"],"questions":["Which synthetic sessions exist?"]}]}]},"vector":{"databases":[{"database":"corpus","tables":[{"name":"sessions","id_column":"session_id","text_columns":["title"]}]}]}}),
    );
    h.ok(INSTALL);
    has(
        &h.read(CATALOG),
        &[
            "Load it only when you\n  need to know which tables or domains exist",
            "\x60roca query\x60 is the zero-inference hybrid search. \x60roca explore\x60 is last resort",
            "\x60roca vector query --databases ...\x60\ndiscovers nearby rows across the selected federated databases",
            "then FTS\ncounts and SQL frames the claim in each hit's database",
            "## synth-corpus — corpus (alias plugin_synth_corpus)",
            "Synthetic perennial harvest for the catalog fixture.",
            "- What did the synthetic corpus record?",
            "### sessions · plugin_synth_corpus.sessions",
            "Synthetic conversation sessions.",
            "Columns: session_id, title",
            "Vector coverage: declared below",
            "Vector: source id \x60session_id\x60; opt-in text columns: \x60title\x60.",
            "- Which synthetic sessions exist?",
        ],
    );
    semantic(
        &h,
        "synth-broken",
        json!({"name":"synth-broken","databases":[{"name":"a","alias":"plugin_missing"}],"semantic":{"databases":[{"database":"b"}]}}),
    );
    h.ok(INSTALL);
    has(
        &h.read(CATALOG),
        &[
            "## Not currently queryable",
            "- plugin synth-broken is unavailable: semantic layer does not match its database",
        ],
    );
}
#[test]
fn TestCatalogHeadingsNameDatabasesAndAliases() {
    let h = Home::new();
    semantic(
        &h,
        "synth-twin",
        json!({"name":"synth-twin","databases":[{"name":"alpha","alias":"plugin_synth_alpha"},{"name":"beta","alias":"plugin_synth_beta"}],"semantic":{"databases":[{"database":"alpha","description":"Alpha synthetic database."},{"database":"beta","description":"Beta synthetic database."}]}}),
    );
    semantic(
        &h,
        "synth-solo",
        json!({"name":"synth-solo","databases":[{"name":"solo","alias":"plugin_synth_solo"}],"semantic":{"databases":[{"database":"solo","description":"A synthetic single-database plugin."}]}}),
    );
    h.ok(INSTALL);
    let body = h.read(CATALOG);
    has(
        &body,
        &[
            "## synth-twin — alpha (alias plugin_synth_alpha)",
            "## synth-twin — beta (alias plugin_synth_beta)",
            "## synth-solo — solo (alias plugin_synth_solo)",
        ],
    );
    assert_eq!(body.matches("Vector coverage: not declared; this database keeps exactly its existing FTS/SQL behavior.").count(),3);
}
#[test]
fn TestEverySkillExampleIsValidAgainstTheRealCLI() {
    let h = Home::new();
    h.init();
    let mut executed = 0;
    let arg = regex::Regex::new(r#""([^"]*)"|'([^']*)'|([^\s#]+)"#).unwrap();
    for body in [OPERATIONS, VECTOR] {
        let mut fence = false;
        for line in body.lines() {
            if line.trim().starts_with("\x60\x60\x60") {
                fence = !fence;
                continue;
            }
            if !fence || !line.starts_with("roca ") {
                continue;
            }
            let s = line.split(" #").next().unwrap();
            let args = arg
                .captures_iter(s)
                .skip(1)
                .map(|m| m.iter().skip(1).flatten().next().unwrap().as_str())
                .collect::<Vec<_>>();
            if matches!(
                args.first(),
                Some(&"vector" | &"explore" | &"playground" | &"init")
            ) {
                continue;
            }
            // Permit only the read examples and local writes in the operations manual.
            assert!(
                matches!(
                    args[0],
                    "store" | "exec" | "query" | "ingest" | "doctor" | "pill" | "handoff"
                ),
                "unexpected example {line}"
            );
            h.ok(&args);
            executed += 1;
        }
    }
    assert!(executed >= 10);
}
#[test]
fn TestSkillDiagnosisCommandIsDoctor() {
    has(OPERATIONS, &["roca doctor"]);
    lacks(OPERATIONS, &["\x60roca health", "\nroca health"]);
}
#[test]
fn TestTheSkillLayersSectionNamesOnlyRealLayers() {
    let h = Home::new();
    h.init();
    let db = h.db(".roca/plugins/roca-ops/roca-ops.db");
    let body = OPERATIONS
        .split_once("## Layers")
        .unwrap()
        .1
        .split("\n## ")
        .next()
        .unwrap();
    let mut n = 0;
    for layer in body
        .split('\x60')
        .skip(1)
        .step_by(2)
        .filter(|s| !s.starts_with("roca "))
    {
        let exists: bool = db
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM layers WHERE name=?1)",
                [layer],
                |r| r.get(0),
            )
            .unwrap();
        assert!(exists, "{layer}");
        n += 1;
    }
    assert!(n > 0);
}
fn local(h: &Home) -> PathBuf {
    h.file(".roca/config.toml", "[features]\nplugins=true\n");
    let src = h.mkdir("source");
    h.sql("source/records.db","CREATE TABLE records(id INTEGER PRIMARY KEY,title TEXT,body TEXT,telemetry TEXT,occurred_at TEXT)");
    h.file("source/plugin.json",r#"
{
  "schema": 1,
  "name": "synthetic-vector",
  "version": "1.0.0",
  "binary": "roca",
  "databases": [{
    "name": "records",
    "path": "records.db",
    "alias": "plugin_synthetic_vector",
    "attachment": "resident",
    "retention": "The plugin retains synthetic records."
  }],
  "semantic": {"databases": [{
    "database": "records",
    "description": "Synthetic prose records.",
    "questions": ["Which synthetic records exist?"],
    "tables": [{
      "name": "records",
      "description": "One synthetic record.",
      "columns": ["id", "title", "body", "telemetry", "occurred_at"]
    }]
  }]},
  "vector": {"databases": [{
    "database": "records",
    "tables": [{"name": "records", "id_column": "id", "text_columns": ["title", "body"], "time_columns": ["occurred_at"]}]
  }]},
  "verbs": [],
  "capabilities": []
}"#);
    h.checksums("source", &["plugin.json", "records.db"]);
    src
}
fn install_local(h: &Home) -> Output {
    let dir = local(h);
    h.run(&["plugin", "--yes", "install", dir.to_str().unwrap()])
}
#[test]
fn TestPluginLifecycleRefreshesTheInstalledCatalogSkill() {
    let h = Home::new();
    h.ok(INSTALL);
    lacks(&h.read(CATALOG), &["synthetic-refresh"]);
    h.file(".roca/plugins/synthetic-refresh/semantic.yaml","version: 1\ndescription: Synthetic records refreshed into the catalog.\nquestions: [\"Which synthetic records exist?\"]\ntables:\n  - name: records\n    description: Synthetic records.\n    columns: [id, value]\n");
    h.sql(
        ".roca/plugins/synthetic-refresh/plugin.db",
        "CREATE TABLE records(id INTEGER PRIMARY KEY,value TEXT)",
    );
    success(&install_local(&h));
    has(
        &h.read(CATALOG),
        &[
            "## synthetic-refresh (alias plugin_synthetic_refresh)",
            "Synthetic records refreshed into the catalog.",
            "### records · plugin_synthetic_refresh.records",
            "Columns: id, value",
        ],
    );
    assert!(!h.path(".codex/skills/roca-semantica/SKILL.md").exists());
}
#[test]
fn TestPluginContractRefreshRegistersUpdatesAndUnregistersVectorSurfaces() {
    let h = Home::new();
    success(&install_local(&h));
    let registry = || parse(&h.read(".roca/plugins/vector-registry.json"))["databases"].clone();
    let v = registry();
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(v[0]["path"], "records.db");
    assert_eq!(v[0]["tables"][0]["text_columns"], json!(["title", "body"]));
    let changed = h
        .read("source/plugin.json")
        .replace("[\"title\", \"body\"]", "[\"body\"]")
        .replace("1.0.0", "1.1.0");
    h.file("source/plugin.json", changed);
    h.checksums("source", &["plugin.json", "records.db"]);
    h.ok(&["plugin", "--yes", "update", "synthetic-vector"]);
    assert_eq!(registry()[0]["tables"][0]["text_columns"], json!(["body"]));
    h.ok(&["plugin", "--yes", "uninstall", "synthetic-vector"]);
    assert_eq!(registry(), json!([]));
}
#[test]
fn TestPluginRefreshWarnsWhenTheRegistryCannotBeRead() {
    let h = Home::new();
    h.ok(INSTALL);
    h.file(REG, "{not json");
    let result = install_local(&h);
    success(&result);
    has(
        &stderr(&result),
        &["the semantic catalog skill was not refreshed"],
    );
}

#[path = "../../src/update/summary.rs"]
mod update_summary;
const PROMPT: &str = ".roca/prompt.md";
const SHIPPED: &str = include_str!("../../src/db/schema/prompt.md");
const CODEX: &str = ".codex/skills/roca/SKILL.md";
fn entry(h: &Home, runtime: &str, path: &str, system: &str) -> Value {
    json!({"kind":"skill","runtime":runtime,"path":h.path(path),"system_sha256":digest(system),"installed_version":"v1.0.0"})
}
fn registry(h: &Home, entries: &[Value]) {
    h.file(REG, json!({"schema":1,"artifacts":entries}).to_string());
}
fn find(h: &Home, path: &str) -> Option<Value> {
    parse(&h.read(REG))["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["path"] == json!(h.path(path)))
        .cloned()
}
fn purged(h: &Home) -> Value {
    let v = h.json(&["uninstall", "--purge"]);
    assert_eq!(v["purged"], true, "{v}");
    v
}
#[test]
fn TestThePurgeOwnsTheGeneratedAgentPrompt() {
    let h = Home::new();
    let path = h.file(PROMPT, SHIPPED);
    let report = purged(&h);
    assert!(!path.exists());
    assert!(report["deleted"].as_array().unwrap().contains(&json!(path)));
}
#[test]
fn TestThePurgeOwnsAnEarlierReleasesPrompt() {
    let old = "## La Roca — local semantic memory\nwhat an older release said\n";
    for body in [old.to_owned(), zoned(old, "")] {
        let h = Home::new();
        let path = h.file(PROMPT, body);
        purged(&h);
        assert!(!path.exists());
    }
}
#[test]
fn TestThePurgeDoesNotClaimAnOperatorPromptZone() {
    let h = Home::new();
    let text = zoned(SHIPPED, "keep me\n");
    h.file(PROMPT, &text);
    purged(&h);
    assert_eq!(h.read(PROMPT), text);
}
#[test]
fn TestThePurgeOwnsTheRecoveryCopiesItsOwnRefreshesLeft() {
    let h = Home::new();
    h.file(PROMPT, zoned(SHIPPED, ""));
    let bak = h.file(".roca/prompt.md.roca.bak", "what the migration replaced\n");
    purged(&h);
    assert!(!bak.exists());
}
#[test]
fn TestSkillWithdrawalAccountsForItsRecoveryCopies() {
    for (purge, user) in [(false, ""), (true, ""), (true, "my own note\n")] {
        let h = Home::new();
        let path = h.file(SKILL, zoned(PAYLOAD, user));
        let old = h.file(
            &format!("{SKILL}.roca.bak"),
            "what an earlier refresh replaced\n",
        );
        let report = if purge {
            purged(&h)
        } else {
            h.json(&["uninstall", "--keep-data"])
        };
        assert_eq!(old.exists(), !purge);
        if purge && user.is_empty() {
            assert!(!path.parent().unwrap().exists());
            continue;
        }
        let survivor = if user.is_empty() {
            old
        } else {
            let rescue = h.path(&format!("{SKILL}.roca.bak.1"));
            assert!(fs::read_to_string(&rescue).unwrap().contains(user));
            rescue
        };
        assert!(
            report["kept"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["path"] == json!(survivor)),
            "{report}"
        );
    }
}
#[test]
fn TestCentralOwnershipIncludesSafeRegistryArtifacts() {
    let h = Home::new();
    h.file(CODEX, zoned("system\n", ""));
    registry(&h, &[entry(&h, "codex", CODEX, "system\n")]);
    let report = purged(&h);
    for name in [REG, CODEX] {
        assert!(!h.path(name).exists());
        assert!(
            report["deleted"]
                .as_array()
                .unwrap()
                .contains(&json!(h.path(name))),
            "{report}"
        );
    }
}
#[test]
fn TestInitRegistersTheVersionedPrompt() {
    let h = Home::ready();
    let e = find(&h, PROMPT).unwrap();
    assert_eq!(e["kind"], "prompt");
    assert_eq!(e["installed_version"], VERSION);
}
fn summary(r: &Value) -> (String, String) {
    let (messages, warnings) = update_summary::artifacts(r);
    (messages.join("\n"), warnings.join("\n"))
}
#[test]
fn TestArtifactRefreshHonoursTheDefaultOffGateAndSystemDivergence() {
    let off = "agent artifacts: automatic refresh is off (features.artifact_refresh); 1 outdated";
    let changed = "agent artifacts: 1 refreshed; 0 outdated";
    for (enabled, current, force, changed_now, edited, line) in [
        (false, "shipped-v1\n", false, false, false, off),
        (true, "shipped-v1\n", false, true, false, changed),
        (
            true,
            PAYLOAD,
            false,
            false,
            false,
            "agent artifacts: 0 refreshed; 0 outdated",
        ),
        (
            true,
            "operator edit\n",
            false,
            false,
            true,
            "agent artifacts: 0 refreshed; 1 outdated",
        ),
        (true, "operator edit\n", true, true, false, changed),
    ] {
        let h = if enabled { refreshable() } else { Home::new() };
        let mut before = zoned(current, "operator bytes\n");
        if current == PAYLOAD {
            before.pop();
        }
        h.file(CODEX, &before);
        registry(&h, &[entry(&h, "codex", CODEX, "shipped-v1\n")]);
        let report = if force {
            h.json(&["_artifacts", "--executable", "roca", "--force"])
        } else {
            h.json(REFRESH)
        };
        let (lines, warnings) = summary(&report);
        has(&lines, &[line]);
        assert_eq!(warnings.contains("has edits in its SYSTEM zone"), edited);
        assert_eq!(warnings.is_empty(), !edited);
        if changed_now {
            assert_eq!(h.read(CODEX), zoned(PAYLOAD, "operator bytes\n"));
        } else {
            assert_eq!(h.read(CODEX), before);
        }
        let item = find(&h, CODEX).unwrap();
        assert_eq!(item["available_version"], VERSION);
        if changed_now || current == PAYLOAD {
            assert_eq!(item["installed_version"], VERSION);
            assert_eq!(item["system_sha256"], digest(PAYLOAD));
        } else {
            assert_eq!(item["installed_version"], "v1.0.0");
        }
    }
}
#[test]
fn TestLegacyAdoptionRequiresProofOfSkillOwnership() {
    let h = Home::new();
    let foreign = [
        ".codex/skills/roca-operations/SKILL.md",
        ".codex/skills/roca-vector/SKILL.md",
        ".zcode/skills/roca/SKILL.md",
    ];
    for (path, name) in foreign
        .iter()
        .zip(["roca-operations", "roca-vector", "roca"])
    {
        h.file(path, format!("---\nname: {name}\n---\nforeign\n"));
    }
    h.file(CODEX, "---\nname: roca\n---\nlegacy\n");
    let owned = [
        ".claude/skills/roca-operations/SKILL.md",
        ".zcode/skills/roca-operations/SKILL.md",
    ];
    for path in owned {
        h.file(path, zoned(OPERATIONS, ""));
    }
    h.json(REFRESH);
    for path in foreign {
        assert!(find(&h, path).is_none(), "{path}");
    }
    for path in owned.into_iter().chain([CODEX]) {
        assert!(find(&h, path).is_some(), "{path}");
    }
}
#[test]
fn TestArtifactRefreshReportsDeletedAndUnreadableApartFromEdits() {
    let h = refreshable();
    let bad = ".hermes/skills/roca/SKILL.md";
    h.file(bad, zoned(PAYLOAD, "") + "appended after the last marker\n");
    h.file(SKILL, zoned(PAYLOAD, ""));
    registry(
        &h,
        &[
            entry(&h, "codex", CODEX, PAYLOAD),
            entry(&h, "hermes", bad, PAYLOAD),
            entry(&h, "claude", SKILL, PAYLOAD),
        ],
    );
    let report = h.json(REFRESH);
    assert_eq!(
        report["diverged"],
        json!([{"path":h.path(CODEX),"missing":true}])
    );
    assert_eq!(report["failed"].as_array().unwrap().len(), 1);
    assert_eq!(report["failed"][0]["path"], json!(h.path(bad)));
    assert_eq!(report["failed"][0]["repairable"], true);
    assert_eq!(find(&h, SKILL).unwrap()["installed_version"], VERSION);
    let (_, warn) = summary(&report);
    has(
        &warn,
        &[
            "was removed after La Roca registered it",
            bad,
            "roca update --force-artifacts",
        ],
    );
    let h = refreshable();
    let deleted = "deleted-worktree/prompt.md";
    let settings = ".claude/settings.json";
    let keep = "{\"hooks\":{\"PreToolUse\":[{\"hooks\":[{\"type\":\"command\",\"command\":\"other-tool\"}]}]}}\n";
    h.file(settings, keep);
    h.file(CODEX, zoned("operator edit\n", ""));
    registry(
        &h,
        &[
            json!({"kind":"prompt","path":h.path(deleted),"system_sha256":digest(SHIPPED)}),
            json!({"kind":"hook","runtime":"claude","path":h.path(settings),"system_sha256":"old"}),
            entry(&h, "codex", CODEX, PAYLOAD),
            entry(&h, "claude", SKILL, PAYLOAD),
        ],
    );
    for first in [true, false] {
        let (proposals, warn) = summary(&h.json(REFRESH));
        for name in [deleted, settings, SKILL] {
            let full = h.path(name).display().to_string();
            assert_eq!(warn.matches(&full).count(), usize::from(first), "{warn}");
            if first {
                has(
                    &warn,
                    &[&format!(
                        "{full} was removed after La Roca registered it and is no longer tracked"
                    )],
                );
            }
        }
        has(&warn, &["has edits in its SYSTEM zone"]);
        assert_eq!(warn.matches("roca update --force-artifacts").count(), 1);
        lacks(
            &proposals,
            &["roca hooks install claude", "roca skill install claude"],
        );
        assert!(find(&h, deleted).is_none());
        for removed in [settings, SKILL] {
            assert_eq!(find(&h, removed).unwrap()["withdrawn"], true, "{removed}");
        }
        assert_ne!(find(&h, CODEX).unwrap()["withdrawn"], true);
        assert!(!h.path(deleted).exists() && !h.path(SKILL).exists());
        assert_eq!(h.read(settings), keep);
    }
}
#[cfg(unix)]
#[test]
fn TestARefreshFailureForceCannotFixIsNotAnsweredWithForce() {
    use std::os::unix::fs::PermissionsExt;
    let h = refreshable();
    let path = h.file(CODEX, zoned("shipped-v1\n", ""));
    let dir = path.parent().unwrap();
    registry(&h, &[entry(&h, "codex", CODEX, "shipped-v1\n")]);
    fs::set_permissions(dir, fs::Permissions::from_mode(0o500)).unwrap();
    let report = h.json(REFRESH);
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(report["failed"].as_array().unwrap().len(), 1, "{report}");
    assert_ne!(report["failed"][0]["repairable"], true);
    let (_, warnings) = summary(&report);
    has(&warnings, &[path.to_str().unwrap()]);
    lacks(&warnings, &["roca update --force-artifacts"]);
}
#[test]
fn TestRefreshLeavesScriptSessionHooksUntouched() {
    let h = refreshable();
    let name = ".pi/agent/extensions/roca-session.ts";
    let body = "export default function (pi) {}\n";
    h.file(name, body);
    registry(
        &h,
        &[
            json!({"kind":"hook","runtime":"pi","path":h.path(name),"installed_version":"v1.0.0","system_sha256":digest(body)}),
        ],
    );
    let report = h.json(REFRESH);
    assert_eq!(report["failed"], json!([]));
    assert_eq!(report["outdated"], 0);
    assert_eq!(h.read(name), body);
}

#[test]
fn deleted_claude_settings_stay_withdrawn_even_on_forced_refresh() {
    let h = refreshable();
    let settings = ".claude/settings.json";
    let install = ["hooks", "install", "claude"];
    h.ok(&install);
    let registered = find(&h, settings).unwrap();
    fs::remove_file(h.path(settings)).unwrap();
    for first in [true, false] {
        let report = h.json(&["_artifacts", "--executable", "roca", "--force"]);
        let (messages, warnings) = summary(&report);
        assert_eq!(
            warnings.matches("was removed").count(),
            usize::from(first),
            "{report}"
        );
        lacks(&messages, &["roca hooks install claude"]);
        assert!(!h.path(settings).exists());
    }
    assert_eq!(find(&h, settings).unwrap()["withdrawn"], true);
    h.ok(&install);
    assert_eq!(find(&h, settings).unwrap(), registered);
    has(&h.read(settings), &["hooks run claude"]);
}
