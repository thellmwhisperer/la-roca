#![allow(non_snake_case)]
use super::*;
use crate::cli_contracts::Fixture;
const BEFORE: &str = "[features]\nplugins = true\nvector = false\n";
const ACK: &str = "#!/bin/sh\nprintf x >> calls\necho '{\"background\":true}'\n";
fn ready() -> Value {
    json!({"ready":true,"word":"history","matches":1})
}
fn settings() -> Policy {
    Policy {
        interactive: true,
        explicit: false,
        ci: false,
        fresh: true,
    }
}
fn home(text: &str) -> Fixture {
    let f = Fixture::new();
    fs::write(&f.0.config, text).unwrap();
    f
}
fn companion(p: &Paths, text: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = p.home.join("legacy/roca-vector");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    path
}
fn ask(p: &Paths, policy: &Policy, proof: &Value, answer: &str, body: Option<&str>) -> String {
    let mut output = vec![];
    let mut prompts = vec![];
    let mut input = answer.as_bytes();
    let mut ui = Ui {
        input: &mut input,
        out: &mut output,
        prompts: &mut prompts,
        command: |path, p| {
            assert!(path.starts_with(&p.home));
            let mut c = Command::new(path);
            c.current_dir(&p.home)
                .env_clear()
                .env("HOME", &p.home)
                .env("TMPDIR", &p.home)
                .env("PATH", "/usr/bin:/bin");
            c
        },
    };
    policy
        .offer(
            p,
            proof,
            &mut ui,
            || {
                body.map(|script| place(p, &p.home.join("managed-bin"), script.as_bytes().to_vec()))
                    .transpose()
            },
            || {
                let path = p.home.join("legacy/roca-vector");
                path.is_file().then_some(path)
            },
        )
        .unwrap();
    prompts.extend(output);
    String::from_utf8(prompts).unwrap()
}
fn consent(f: &Fixture, answer: &str) -> String {
    ask(&f.0, &settings(), &ready(), answer, None)
}
fn config(f: &Fixture) -> String {
    fs::read_to_string(&f.0.config).unwrap()
}
fn chosen(f: &Fixture) -> toml::Table {
    config(f).parse::<toml::Table>().unwrap()["features"]
        .as_table()
        .unwrap()
        .clone()
}
#[test]
fn TestInitPlacesBundledVectorBeforeConsentAndLegacyPath() {
    let f = home(BEFORE);
    companion(
        &f.0,
        "#!/bin/sh\necho legacy companion selected >&2\nexit 9\n",
    );
    let out = ask(
        &f.0,
        &settings(),
        &ready(),
        "yes\n",
        Some("#!/bin/sh\nprintf '%s' \"$*\" >args\necho '{\"background\":true}'\n"),
    );
    let args = fs::read_to_string(f.0.home.join("args")).unwrap();
    assert!(args.contains("install") && !args.contains("--stream-progress"));
    assert!(out.contains("setup continues in the background"), "{out}");
}
#[test]
fn TestBundledPluginInstallRefreshesLegacyVectorRegistry() {
    let f = home(BEFORE);
    fs::create_dir_all(&f.0.plugins).unwrap();
    let file = f.0.plugins.join("vector-registry.json");
    fs::write(&file, r#"{"schema":1,"databases":[],"routes":[]}"#).unwrap();
    place(&f.0, &f.0.home.join("bin"), b"#!/bin/sh\nexit 0\n".to_vec()).unwrap();
    let v: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    let corpus = v["databases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["database"] == "corpus")
        .unwrap();
    for (name, key) in [("memories", "source_session"), ("exchanges", "session_id")] {
        let join = &corpus["tables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == name)
            .unwrap()["time_join"];
        assert_eq!(join["table"], "sessions");
        assert_eq!(join["time_columns"], json!(["started_at"]));
        assert_eq!(join["local_column"], key);
        assert_eq!(join["foreign_column"], "session_id");
    }
}
#[test]
fn TestInitMachineDurationExcludesPromptWait() {
    let secs = Duration::from_secs;
    assert_eq!(machine_time(secs(9), secs(7)), secs(2));
    assert_eq!(machine_time(secs(7), secs(9)), Duration::ZERO);
}
#[test]
fn TestInitPreservesConfigCreatedDuringDatabasePrompt() {
    let f = Fixture::new();
    let p = &f.0;
    let operator = "[features]\nplugins = false\nroca_ops = false\ncron = false\nvector = true\n";
    struct Answer<'a>(&'a Path, &'a str);
    impl io::Read for Answer<'_> {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            fs::write(self.0, self.1)?;
            (&b"new\n"[..]).read(b)
        }
    }
    assert!(!p.config.exists());
    let mut input = io::BufReader::new(Answer(&p.config, operator));
    assert!(matches!(
        choose(p, false, true, &mut input, &mut Duration::default()),
        Ok(Choice::New)
    ));
    let err = create_config(p).unwrap_err();
    assert!(
        err.contains("appeared before it could be created")
            && err.contains("existing file was preserved"),
        "{err}"
    );
    assert_eq!(config(&f), operator);
}
#[test]
fn TestSemanticConsentConsumesStructuredWorkerResult() {
    let f = home(BEFORE);
    let script = "#!/bin/sh\necho '{\"background\":true,\"already_running\":true,\"pid\":4242,\"log_path\":\"/private/operator/path\"}'\necho 'raw worker detail' >&2\n";
    companion(&f.0, script);
    let out = ask(&f.0, &settings(), &ready(), "yes\n", Some(script));
    assert!(out.contains("setup continues in the background"), "{out}");
    for secret in ["4242", "/private/operator/path", "raw worker detail"] {
        assert!(!out.contains(secret));
    }
}
#[test]
fn TestSemanticConsentKeepsCompanionProgressOffTheInitSurface() {
    let f = home(BEFORE);
    let script = "#!/bin/sh\ncase \" $* \" in *\" --stream-progress \"*) exit 9;; esac\necho 'semantic index: 1/2 chunks · 1 added' >&2\necho '{\"background\":true}'\n";
    let out = ask(&f.0, &settings(), &ready(), "yes\n", Some(script));
    assert!(!out.contains("chunks") && !out.contains("semantic index"));
    assert!(out.contains("setup continues in the background"));
}
#[test]
fn TestSemanticConsentIsDurableForYesAndNo() {
    for body in [
        "[features]\nvector_consent = true\nvector = false\n",
        "[features]\nvector = true\n",
    ] {
        let f = home(body);
        assert_eq!(consent(&f, "yes\n"), "");
        assert_eq!(config(&f), body);
    }
}
#[test]
fn TestEnabledSemanticSearchDoesNotRestartDuringInit() {
    let body = "[features]\nvector_consent = true\nvector = true\n";
    let f = home(body);
    companion(&f.0, ACK);
    assert!(!consent(&f, "no\n").contains("[yes/no]"));
    assert!(!f.0.home.join("calls").exists());
    assert_eq!(config(&f), body);
}
#[test]
fn TestSemanticDeclinePersistsExplicitDecision() {
    let f = home(BEFORE);
    companion(&f.0, "#!/bin/sh\nexit 9\n");
    consent(&f, "no\n");
    assert_eq!(chosen(&f)["vector"].as_bool(), Some(false));
    assert_eq!(chosen(&f)["vector_consent"].as_bool(), Some(true));
}
#[test]
fn TestSemanticConsentReasksInvalidAnswersAndLeavesEOFUndecided() {
    let before = "[features]\nvector = false\n";
    let f = home(before);
    companion(&f.0, ACK);
    let out = consent(&f, "later\ny\n");
    assert_eq!(out.matches("[yes/no]").count(), 2);
    assert_eq!(chosen(&f)["vector"].as_bool(), Some(true));
    fs::write(&f.0.config, before).unwrap();
    consent(&f, "");
    assert_eq!(config(&f), before);
}
#[test]
fn TestSemanticSetupFailuresKeepConfigurationAndInitSuccessful() {
    for body in [
        "#!/bin/sh\nexit 7\n",
        "#!/bin/sh\necho '{\"background\":false}'\n",
    ] {
        let before = "# operator setting\n[features]\nplugins = true\nvector = false\n";
        let f = home(before);
        companion(&f.0, body);
        let out = consent(&f, "yes\n");
        assert_eq!(out.matches("next step:").count(), 1);
        assert!(
            out.contains("word search keeps answering")
                && out.contains("\x60roca vector install\x60"),
            "{out}"
        );
        assert_eq!(config(&f), before);
    }
}
fn failed_placement(with_external: bool) -> (Fixture, String) {
    let f = home("[features]\nvector = false\n");
    fs::write(f.0.home.join("managed-bin"), "occupied").unwrap();
    if with_external {
        companion(&f.0, ACK);
    }
    let out = ask(&f.0, &settings(), &ready(), "yes\n", Some(ACK));
    assert_eq!(config(&f), "[features]\nvector = false\n");
    assert_eq!(out.matches("next step:").count(), 1);
    (f, out)
}
#[test]
fn TestSemanticCompanionPlacementFailureKeepsConfigurationAndInitSuccessful() {
    let (f, out) = failed_placement(false);
    assert!(out.contains("\x60roca init\x60"), "{out}");
    assert!(!f.0.home.join("calls").exists());
}
#[test]
fn TestDevBinaryWithoutPayloadReachesQuestionAndDiscoversPathCompanion() {
    let f = home("[features]\nvector = false\n");
    companion(&f.0, ACK);
    let out = consent(&f, "yes\n");
    assert!(out.contains("[yes/no]"));
    assert_eq!(fs::read_to_string(f.0.home.join("calls")).unwrap(), "x");
    assert_eq!(chosen(&f)["vector"].as_bool(), Some(true));
}
#[test]
fn TestPayloadPlacementFailureNeverConsultsPathCompanion() {
    let (f, out) = failed_placement(true);
    assert!(!f.0.home.join("calls").exists());
    assert!(!out.contains("[yes/no]"));
}
#[test]
fn TestIneligibleInitNeverOffersOrPlacesSemanticSearch() {
    for case in [
        "non-interactive",
        "explicit",
        "CI",
        "empty",
        "no hit",
        "enabled",
        "worker",
    ] {
        let mut policy = settings();
        policy.interactive = case != "non-interactive";
        policy.explicit = case == "explicit";
        policy.ci = case == "CI";
        let f = home(if case == "enabled" {
            "[features]\nvector = true\n"
        } else {
            BEFORE
        });
        if case == "worker" {
            let state = f.0.plugins.join("roca-vector/state");
            fs::create_dir_all(&state).unwrap();
            fs::write(state.join(".worker"), std::process::id().to_string()).unwrap();
        }
        let proof = match case {
            "empty" => json!({"empty":true}),
            "no hit" => json!({"ready":true}),
            _ => ready(),
        };
        let out = ask(&f.0, &policy, &proof, "yes\n", Some(ACK));
        assert!(!out.contains("[yes/no]"), "{case}");
        assert!(
            !f.0.plugins.join("roca-vector/plugin.json").exists(),
            "{case}"
        );
        assert!(!f.0.home.join("calls").exists(), "{case}");
    }
}
#[test]
fn TestRocaOpsServedFollowsTheRoute() {
    for (content, expected) in [
        ("[features]\nvector = true\n", false),
        (
            "[features]\nroca_ops = false\n[layout]\nserving = \"legacy-serving\"\n",
            false,
        ),
        ("[features]\nroca_ops = true\n", true),
        (
            "[features]\nroca_ops = false\n[layout]\nserving = \"cutover\"\n",
            true,
        ),
    ] {
        let f = home(content);
        let cfg = config_toml(&f.0).unwrap();
        assert_eq!(ops_served(&f.0, &cfg).unwrap(), expected, "{content}");
        assert!(!f.0.ops.exists());
    }
}
#[test]
fn TestBundledInstallAuthorizesSchemaUpgradeWithoutUpdaterOverride() {
    let f = home(BEFORE);
    let p = &f.0;
    bundles::ensure(p, bundles::OPS).unwrap();
    let version = || {
        connect(&p.ops, true)
            .unwrap()
            .query_row("SELECT schema_version FROM plugin_schema", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
    };
    let current = version();
    connect(&p.ops, false)
        .unwrap()
        .execute(
            "UPDATE plugin_schema SET schema_version=schema_version-1",
            [],
        )
        .unwrap();
    assert_eq!(version(), current - 1);
    let before = std::env::var_os("ROCA_ALLOW_HOME_MIGRATE");
    place(p, &p.home.join("bin"), b"#!/bin/sh\nexit 0\n".to_vec()).unwrap();
    assert_eq!(version(), current);
    assert_eq!(std::env::var_os("ROCA_ALLOW_HOME_MIGRATE"), before);
}
