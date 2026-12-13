#![allow(non_snake_case)]
use super::*;
use crate::memory::service_tests::Lab;

fn load(p: &Lab, s: &str) -> toml::Table {
    fs::write(&p.config, s).unwrap();
    config_toml(p).unwrap()
}
fn named(p: &Lab) -> Paths {
    Paths::from_inputs(None, p.home.clone(), None, None).unwrap()
}
#[test]
fn TestTheDefaultDatabaseLivesUnderTheHome() {
    let p = Lab::empty();
    let paths = named(&p);
    assert_eq!(paths.db, p.home.join(".roca/roca.db"));
    assert_eq!(paths.data, p.home.join(".roca"));
    assert_eq!(paths.plugins, p.home.join(".roca/plugins"))
}
#[test]
fn TestTheFlagBeatsTheEnvironmentAndTheHome() {
    let p = Lab::empty();
    let other = p.home.join("other.db");
    let paths = Paths::from_inputs(
        Some(other.to_str().unwrap()),
        p.home.clone(),
        Some(p.home.join("environment.db")),
        None,
    )
    .unwrap();
    assert_eq!(paths.db, other)
}
#[test]
fn TestTheEnvironmentBeatsTheHome() {
    let p = Lab::empty();
    let env = p.home.join("environment.db");
    assert_eq!(
        Paths::from_inputs(None, p.home.clone(), Some(env.clone()), None)
            .unwrap()
            .db,
        env
    )
}
#[test]
fn TestWithoutAHomeNoPathIsGuessed() {
    let e = Paths::from_inputs(None, PathBuf::new(), None, None).unwrap_err();
    assert!(e.contains("HOME") && e.contains("--db-path"))
}
#[test]
fn TestANamedDatabaseWithoutAHomeKeepsTheRegistryBesideIt() {
    let p = Lab::empty();
    let dir = p.home.join("custom");
    let paths =
        Paths::from_inputs(None, PathBuf::new(), Some(dir.join("selected.db")), None).unwrap();
    assert!(paths.data.is_absolute());
    assert_eq!(paths.data, dir);
    assert_eq!(paths.plugins, dir.join("plugins"))
}
#[test]
fn TestResolveNamesAPathWithoutCreatingOrSelectingADatabase() {
    let p = Lab::empty();
    let home = p.home.join("fresh");
    let paths = Paths::from_inputs(None, home.clone(), None, None).unwrap();
    assert_eq!(paths.db, home.join(".roca/roca.db"));
    assert!(!paths.db.exists() && !home.exists())
}
#[test]
fn TestReadOnlyIsOffUnlessTheOperatorTurnsItOn() {
    for s in ["", "0", "false", "no", "off"] {
        assert!(!read_only_value(s), "{s}")
    }
    for s in ["1", "true", "TRUE", "yes", "on"] {
        assert!(read_only_value(s), "{s}")
    }
}
#[test]
fn TestReadOnlyTreatsAnUnreadableValueAsOn() {
    assert!(read_only_value("solo-lectura"))
}
#[test]
fn TestAMissingFileIsNotAFailure() {
    let p = Lab::empty();
    let cfg = config_toml(&p).unwrap();
    assert!(cfg.is_empty());
    assert!(!p.config.exists())
}
#[test]
fn TestTheConfigPathHangsOffTheDataDirectoryAndTheEnvironmentWins() {
    let p = Lab::empty();
    assert_eq!(named(&p).config, p.home.join(".roca/config.toml"));
    let elsewhere = p.home.join("elsewhere.toml");
    let paths = Paths::from_inputs(None, p.home.clone(), None, Some(elsewhere.clone())).unwrap();
    assert_eq!(paths.config, elsewhere)
}
#[test]
fn TestDefaultListReadsEveryShapeFromDefaults() {
    for (literal, want) in [
        (r#"["/w","/x"]"#, vec!["/w", "/x"]),
        (r#""/w""#, vec!["/w"]),
        (r#""[\"/w\", \"/x\"]""#, vec!["/w", "/x"]),
    ] {
        let cfg: toml::Value =
            toml::from_str(&format!("[defaults]\nworkspace_roots={literal}")).unwrap();
        assert_eq!(default_list(&cfg, "workspace_roots"), want)
    }
}
#[test]
fn TestLooseKeysAreReadOnlyFromDefaults() {
    for (data, want) in [
        (
            "model='ignored-root'\n[defaults]\nmodel='configured'",
            vec!["configured"],
        ),
        ("model='ignored-root'", vec![]),
    ] {
        let cfg: toml::Value = toml::from_str(data).unwrap();
        assert_eq!(default_list(&cfg, "model"), want)
    }
}
#[test]
fn TestBrokenTOMLNamesTheFile() {
    let p = Lab::empty();
    fs::write(&p.config, "[models\norder = 3\n").unwrap();
    let e = config_toml(&p).unwrap_err();
    assert!(
        e.contains(p.config.to_str().unwrap()) && e.contains("not valid TOML"),
        "{e}"
    )
}
#[test]
fn TestTheQueryCostBudgetIsReadFromConfig() {
    let p = Lab::empty();
    assert_eq!(
        load(&p, "[query]\ntimeout_ms=2750")["query"]["timeout_ms"].as_integer(),
        Some(2750)
    )
}
#[test]
fn TestQueryTimeoutDistinguishesAbsentFromExplicitZero() {
    let p = Lab::empty();
    assert!(load(&p, "[query]")["query"].get("timeout_ms").is_none());
    assert_eq!(
        load(&p, "[query]\ntimeout_ms=0")["query"]["timeout_ms"].as_integer(),
        Some(0)
    )
}
#[test]
fn TestInvalidQueryTemplatesAreConfigErrors() {
    let p = Lab::empty();
    for v in ["true", "[]", "['about']"] {
        fs::write(&p.config, format!("[query]\ntemplates={v}")).unwrap();
        let e = config_toml(&p).unwrap_err();
        for s in [
            "query.templates",
            p.config.to_str().unwrap(),
            "non-empty",
            "%s",
        ] {
            assert!(e.contains(s), "{e}")
        }
    }
}
#[test]
fn TestUnsafeRRFKValuesAreConfigErrors() {
    let p = Lab::empty();
    for v in ["0", "60.1", "4503599627370497"] {
        fs::write(&p.config, format!("[query]\nrrf_k={v}")).unwrap();
        let e = config_toml(&p).unwrap_err();
        for s in ["query.rrf_k", p.config.to_str().unwrap(), "whole number"] {
            assert!(e.contains(s), "{e}")
        }
    }
}
#[test]
fn TestSetServingLayoutPreservesUnrelatedConfigurationBytes() {
    let original =
        "# operator note\n[models]\norder = [\"ollama\"]\n\n[layout]\nserving = \"shadow-equal\"\n";
    let changed = set(original, "layout", "serving", "legacy-serving".into()).unwrap();
    assert_eq!(changed, original.replace("shadow-equal", "legacy-serving"))
}
#[test]
fn TestVectorConsentRoundTripsThroughThePublicConfigAPI() {
    let p = Lab::empty();
    let s = set("", "features", "vector_consent", true.into()).unwrap();
    assert!(feature(&load(&p, &s), "vector_consent"))
}
#[test]
fn TestProviderSecretRedactionHandlesEveryValidTOMLShape() {
    assert_eq!(field("model.name = \"nested\"").unwrap().1, 11);
    for data in [
        "[models.fixture]\n\"api_key\" = \"legacy-secret\"\nmodel = \"fixture\"\n",
        "models.fixture.api_key = \"legacy-secret\"\nmodels.fixture.model = \"fixture\"\n",
        "models = { fixture = { api_key = \"legacy-secret\", model = \"fixture\" } }\n",
    ] {
        let redacted = redact_provider_secrets(data).unwrap();
        assert!(!redacted.contains("legacy-secret") && !redacted.contains("api_key"));
        assert_eq!(
            parse(&redacted).unwrap()["models"]["fixture"]["model"].as_str(),
            Some("fixture")
        )
    }
}
fn edit(p: &Lab, text: &str, table: &str, key: &str, value: toml::Value) -> String {
    fs::write(&p.config, text).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&p.config, fs::Permissions::from_mode(0o644)).unwrap();
    save(&p.config, set(text, table, key, value).unwrap()).unwrap();
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(&p.config).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::read_to_string(&p.config).unwrap()
}
#[test]
fn TestSetProviderModelCreatesAndSurgicallyEditsTheConfiguration() {
    let p = Lab::empty();
    let make = |text: &str, model: &str| edit(&p, text, "models.xai", "model", model.into());
    assert!(make("", "grok-first").contains("[models.xai]\nmodel = \"grok-first\""));
    let after = make("[models.xai]", "grok-after-header");
    assert_eq!(
        parse(&after).unwrap()["models"]["xai"]["model"].as_str(),
        Some("grok-after-header")
    );
    let before = "# operator note\nworkspace_roots = [\"/work\"]\n\n[models]\norder = [\"xai\"]\n\n[models.xai]\nbase_url = \"https://example.invalid/v1\" # keep me\nmodel = \"old\" # chosen here\napi_key_env = \"XAI_KEY\"\n";
    assert_eq!(
        make(before, "grok-operator"),
        before.replace("\"old\"", "\"grok-operator\"")
    )
}
#[test]
fn TestEditingAConfigurationWithAnInlineKeyTightensItsPermissions() {
    let p = Lab::empty();
    let before = "[models.xai]\nmodel = \"old\"\napi_key = \"fixture\"\n";
    let after = edit(&p, before, "models.xai", "model", "new".into());
    assert_eq!(after, before.replace("old", "new"))
}
#[test]
fn TestSetModelOrderCreatesAndSurgicallyEditsTheConfiguration() {
    let p = Lab::empty();
    let before = "# operator note\nworkspace_roots = [\"/work\"]\n\n[models]\n# keep this too\norder = [\"codex\", \"ollama\"] # chosen here\nprobe_ms = 75\n\n[models.codex]\nmodel = \"gpt-operator\"\n";
    let update = |input: &str, v: &[&str]| {
        edit(
            &p,
            input,
            "models",
            "order",
            toml::Value::Array(v.iter().map(|s| (*s).into()).collect()),
        )
    };
    assert_eq!(
        update(before, &["xai", "codex", "ollama"]),
        before.replace("[\"codex\",", "[\"xai\", \"codex\",")
    );
    let child = "[models.xai]\nmodel = \"grok-4\"\n";
    assert_eq!(
        update(child, &["xai", "ollama"]),
        format!("[models]\norder = [\"xai\", \"ollama\"]\n\n{child}")
    );
    let multiline = "[models]\norder = [\n  \"codex\", # keep valid comments\n  \"ollama\",\n]\nprobe_ms = 75\n";
    assert_eq!(
        update(multiline, &["xai", "ollama"]),
        "[models]\norder = [\"xai\", \"ollama\"]\nprobe_ms = 75\n"
    )
}
#[test]
fn TestAnEquivalentTableHeaderIsEditedAndNotDuplicated() {
    let p = Lab::empty();
    for header in ["[models.\"xai\"]", "[ models.xai ]", "[models.xai]"] {
        let before = format!("{header}\nmodel = \"old\"\napi_key_env = \"XAI_KEY\"\n");
        let after = edit(&p, &before, "models.xai", "model", "grok-new".into());
        assert_eq!(after, before.replace("\"old\"", "\"grok-new\""));
        assert_eq!(
            parse(&after).unwrap()["models"]["xai"]["model"].as_str(),
            Some("grok-new")
        )
    }
}

fn diagnostics(p: &Lab, data: &str) -> (toml::Table, Vec<String>) {
    fs::write(&p.config, data).unwrap();
    super::load(p).unwrap()
}
#[test]
fn TestTheModelsSectionIsReadWhole() {
    let p = Lab::empty();
    let (cfg, w) = diagnostics(
        &p,
        "[models]\norder=['codex','ollama']\ninterpret_order=['ollama']\nexplore_order=['codex']\ntimeout_ms=15000\n[models.ollama]\nbase_url='http://localhost:11434'\nmodel='qwen3.5:4b'\nkeep_alive='10m'\nthink=true\n[models.codex]\nmodel='gpt-test'",
    );
    assert!(w.is_empty(), "{w:?}");
    let m = json!(cfg)["models"].clone();
    assert_eq!(m["order"], json!(["codex", "ollama"]));
    assert_eq!(m["interpret_order"], json!(["ollama"]));
    assert_eq!(m["explore_order"], json!(["codex"]));
    assert_eq!(m["timeout_ms"], 15000);
    assert_eq!(m["codex"]["model"], "gpt-test");
    assert_eq!(
        m["ollama"],
        json!({"base_url":"http://localhost:11434","model":"qwen3.5:4b","keep_alive":"10m","think":true})
    )
}
#[test]
fn TestABinaryProviderConfigurationIsReadWhole() {
    let p = Lab::empty();
    let (cfg, w) = diagnostics(
        &p,
        "[models.claude]\ncommand=['claude','-p','{prompt}','--model','{model}','--effort','{effort}']\nmodel='sonnet'\neffort='high'\nresponse_format='json'\ntimeout_seconds=45",
    );
    assert!(w.is_empty());
    assert_eq!(
        json!(cfg)["models"]["claude"],
        json!({"command":["claude","-p","{prompt}","--model","{model}","--effort","{effort}"],"model":"sonnet","effort":"high","response_format":"json","timeout_seconds":45})
    )
}
#[test]
fn TestAnExplicitCommandKeepsPresetAsCommandConfiguration() {
    let p = Lab::empty();
    let (cfg, w) = diagnostics(
        &p,
        "[models.fixture]\ncommand=['fixture','--profile','{preset}','{prompt}']\npreset='operator-profile'\nmodel='fixture-model'",
    );
    assert!(w.is_empty());
    assert_eq!(
        cfg["models"]["fixture"]["preset"].as_str(),
        Some("operator-profile")
    )
}
#[test]
fn TestProviderMigrationDeduplicatesWithResolverNormalization() {
    let updated=change("[models]\norder = [\"xai\", \"Codex\", \"codex\"]\n",&json!({"Kind":"replace-list-value","Table":"models","Key":"order","Old":"xai","Value":"codex"})).unwrap();
    assert!(updated.contains("order = [\"codex\"]"));
    let removed = change(
        "[models]\norder = [\"xai\"]\n",
        &json!({"Kind":"remove-list-value","Table":"models","Key":"order","Old":"xai"}),
    )
    .unwrap();
    assert_eq!(removed, "[models]\n")
}
#[test]
fn TestCredentialRetirementEditsEveryEquivalentKeyShape() {
    for before in [
        "# operator note\n[models]\norder = [\"xai\", \"ollama\"]\n\n[models.\"xai\"]\napi_key = \"legacy-secret\"\nmodel = \"grok-legacy\"\n",
        "# operator note\nmodels.order = [\"xai\", \"ollama\"]\nmodels.xai.api_key = \"legacy-secret\"\nmodels.xai.model = \"grok-legacy\"\n",
    ] {
        let mut updated = before.to_string();
        for op in [
            json!({"Kind":"replace-list-value","Table":"models","Key":"order","Old":"xai","Value":"codex"}),
            json!({"Kind":"replace-list-value","Table":"models","Key":"interpret_order","Old":"xai","Value":"codex"}),
            json!({"Kind":"delete-table","Table":"models.xai"}),
            json!({"Kind":"prepend-unique","Table":"models","Key":"order","Value":"claude","Default":["codex"]}),
            json!({"Kind":"replace-table","Table":"models.claude","Fields":[{"Key":"command","Value":["claude"]}]}),
        ] {
            updated = change(&updated, &op).unwrap()
        }
        assert!(!updated.contains("legacy-secret"));
        assert!(updated.contains("# operator note"));
        let cfg = json!(parse(&updated).unwrap());
        assert_eq!(cfg["models"]["order"], json!(["claude", "codex", "ollama"]));
        assert!(cfg["models"].get("xai").is_none());
        assert_eq!(cfg["models"]["claude"]["command"], json!(["claude"]))
    }
}
#[test]
fn TestALegacyHTTPAndKeyConfigIsToleratedButIgnored() {
    let p = Lab::empty();
    let (cfg, w) = diagnostics(
        &p,
        "[models.fixture]\nbase_url='https://example.invalid/v1'\ncommand=['fixture','{prompt}']\napi_key='legacy-secret'",
    );
    let v = json!(cfg);
    assert_eq!(
        v["models"]["fixture"],
        json!({"command":["fixture","{prompt}"]})
    );
    for key in [
        "models.fixture.base_url",
        "models.fixture.api_key",
        p.config.to_str().unwrap(),
    ] {
        assert!(w.join("\n").contains(key))
    }
    assert!(!w.join("\n").contains("legacy-secret"))
}
#[test]
fn TestAnUnknownCommandPlaceholderNamesTheProviderKeyAndFile() {
    let p = Lab::empty();
    fs::write(
        &p.config,
        "[models.fixture]\ncommand=['fixture','--effort','{effort}']\nmodel='fixture-model'\n",
    )
    .unwrap();
    let e = config_toml(&p).unwrap_err();
    for needle in [
        "fixture",
        "{effort}",
        "models.fixture",
        p.config.to_str().unwrap(),
    ] {
        assert!(e.contains(needle), "{e}")
    }
}
#[test]
fn TestEachSecurityFeatureDefaultsOnAndIsDisabledAlone() {
    let p = Lab::empty();
    let keys = ["strict_input", "ask_missing_referent"];
    for key in keys {
        assert!(feature(&config_toml(&p).unwrap(), key));
        let (cfg, w) = diagnostics(&p, &format!("[features]\n{key}=false"));
        assert!(w.is_empty());
        for other in keys {
            assert_eq!(feature(&cfg, other), key != other)
        }
        fs::remove_file(&p.config).unwrap()
    }
}
#[test]
fn TestAValueOfTheWrongTypeKeepsTheDefaultAndWarns() {
    let p = Lab::empty();
    for (key, val) in [
        ("query.timeout_ms", "'5000'"),
        ("query.timeout_ms", "-5000"),
        ("features.ask_missing_referent", "'false'"),
        ("features.strict_input", "'false'"),
        ("features.strict_input", "0"),
        ("query.oversample", "'30'"),
        ("query.oversample", "200"),
        ("query.oversample", "30.9"),
        ("query.max_rare_terms", "5.5"),
        ("query.min_vector_score", "nan"),
        ("query.parallel_legs", "'true'"),
    ] {
        let (cfg, w) = diagnostics(&p, &format!("{key}={val}"));
        assert_eq!(w.len(), 1);
        assert!(w[0].contains(key));
        let (table, k) = key.split_once('.').unwrap();
        assert!(cfg[table].get(k).is_none());
        if table == "features" {
            assert!(feature(&cfg, k))
        }
    }
}
#[test]
fn TestExperimentalFeaturesDefaultOffAndAreEnabledAlone() {
    let p = Lab::empty();
    let keys = [
        "plugins",
        "roca_ops",
        "vector",
        "vector_consent",
        "cron",
        "artifact_refresh",
        "release_redirects",
    ];
    let defaults = config_toml(&p).unwrap();
    for key in keys {
        assert!(!feature(&defaults, key));
        let (cfg, w) = diagnostics(&p, &format!("features.{key}=true"));
        assert!(w.is_empty(), "{w:?}");
        for other in keys {
            assert_eq!(feature(&cfg, other), other == key)
        }
    }
}
#[test]
fn TestServingLayoutIsOneValidatedMarkerAndDefaultsToLegacy() {
    let p = Lab::empty();
    assert_eq!(layout(&config_toml(&p).unwrap()), "legacy-serving");
    let (cfg, w) = diagnostics(&p, "[layout]\nserving='cutover'");
    assert_eq!(layout(&cfg), "cutover");
    assert!(w.is_empty());
    let (cfg, w) = diagnostics(&p, "[layout]\nserving='invented'");
    assert_eq!(layout(&cfg), "legacy-serving");
    assert_eq!(w.len(), 1);
    assert!(w[0].contains("layout.serving"))
}
#[test]
fn TestAnUnknownKeyIsAWarningThatNamesTheKeyTheFileAndTheRemedy() {
    let p = Lab::empty();
    let (cfg, w) = diagnostics(&p, "[models]\norder=['ollama']\nturbo_mode=true");
    assert_eq!(w.len(), 1);
    for word in ["turbo_mode", p.config.to_str().unwrap(), "Remove that line"] {
        assert!(w[0].contains(word))
    }
    assert_eq!(json!(cfg)["models"]["order"], json!(["ollama"]))
}
#[test]
fn TestAProviderSpecificKeyBecomesATemplateValue() {
    let p = Lab::empty();
    let (cfg, w) = diagnostics(
        &p,
        "[models.ollama]\nmodel='qwen3.5:4b'\nteleport=3\ncommand=['fixture','{teleport}']",
    );
    assert!(w.is_empty());
    let v = &cfg["models"]["ollama"];
    assert_eq!(v["model"].as_str(), Some("qwen3.5:4b"));
    assert_eq!(v["teleport"].to_string(), "3")
}
#[test]
fn TestRemoteSourcesAreReadFromArrayOfTables() {
    let p = Lab::empty();
    let (cfg, w) = diagnostics(
        &p,
        "[[sources.remote]]\nmachine='mini'\nroot='~/.roca-sources/mini'\n[[sources.remote]]\nmachine='studio'\nroot='/mirrors/studio'",
    );
    assert!(w.is_empty());
    assert_eq!(
        json!(cfg)["sources"]["remote"],
        json!([{"machine":"mini","root":"~/.roca-sources/mini"},{"machine":"studio","root":"/mirrors/studio"}])
    );
    for (input, n) in [
        (
            "[[sources.remote]]\nmachine=''\nroot='/mirrors/empty'\n[sources.other]\nroot='/nope'",
            2,
        ),
        ("[sources.remote]\nmachine='mini'\nroot='/mirrors/mini'", 1),
    ] {
        let (cfg, w) = diagnostics(&p, input);
        assert_eq!(json!(cfg)["sources"]["remote"], json!([]));
        assert!(w.len() >= n)
    }
}
