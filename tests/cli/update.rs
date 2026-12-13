#![allow(non_snake_case)]
use super::*;
fn selected(repo: &str, api: &str, default: &str) -> Result<Source> {
    let args = ["update", "--repo", repo, "--api", api].map(str::to_owned);
    source(&Invocation::parse(&args), &toml::Table::new(), |key| {
        (key == "ROCA_REPO").then(|| default.into())
    })
}
#[test]
fn TestUpdateResultNamesPendingCapabilityCount() {
    assert_eq!(
        pending_line(2),
        "2 new capabilities need a look: run \x60roca doctor\x60"
    );
}
#[test]
fn TestUpdateRefusesAnInsecureOrMalformedMirror() {
    for api in [
        "http://mirror.example",
        "https://mirror.example?repo=other",
        "https://mirror.example/api/../other",
    ] {
        assert!(selected("owner/repo", api, "").is_err());
    }
    for repo in ["not-a-repo", "owner/%2Frepo"] {
        assert!(
            selected(repo, "https://mirror.example/api/v3", "")
                .err()
                .unwrap()
                .contains("owner/name")
        );
    }
}
#[test]
fn TestUpdateAcceptsATrustedHTTPSMirrorShape() {
    for api in ["https://mirror.example/api/v3", "https://mirror.example"] {
        assert_eq!(selected("owner/repo", api, "").unwrap().api, api);
    }
}
#[test]
fn TestReleaseRedirectBoundFollowsItsDefaultOffFeature() {
    for enabled in [false, true] {
        let f = crate::cli_contracts::Fixture::new();
        if enabled {
            fs::write(&f.0.config, "[features]\nrelease_redirects = true\n").unwrap();
        }
        let cfg = crate::db::config_toml(&f.0).unwrap();
        let choice = source(&Invocation::parse(&["update".into()]), &cfg, |_| None).unwrap();
        assert_eq!(choice.bounded, enabled);
    }
}
#[test]
fn TestUpdateFallsBackToTheRepositoryThisProductPublishesFrom() {
    assert_eq!(
        selected("", "", "").unwrap().repo,
        "thellmwhisperer/la-roca"
    );
}
#[test]
fn TestAnOperatorsOwnRepositoryStillWins() {
    assert_eq!(
        selected("from/the-flag", "", "from/the-environment")
            .unwrap()
            .repo,
        "from/the-flag"
    );
    assert_eq!(
        selected("", "", "from/the-environment").unwrap().repo,
        "from/the-environment"
    );
}
#[test]
fn TestUpdateRefusesToReplaceABuildThatIsNotAReleaseTag() {
    for version in ["v0.1.0", "0.1.0"] {
        assert!(release_build(version));
    }
    for version in ["v0.1.0-5-gabc1234", "v0.1.0-dirty", "abc1234", "dev", ""] {
        assert!(!release_build(version));
    }
}
#[test]
fn TestTheRefusalToSelfReplaceSaysWhatToDoInstead() {
    let e = replacement_allowed("v0.1.0-dirty", "v0.2.0").unwrap_err();
    for text in ["v0.1.0-dirty", "v0.2.0", "install.sh"] {
        assert!(e.contains(text));
    }
}
#[test]
fn TestCapabilityCountRequiresThePendingField() {
    assert!(count(&json!({})).unwrap_err().contains("missing pending"));
    assert_eq!(count(&json!({"pending":2})).unwrap(), 2);
}
#[test]
fn TestCapabilityCountUsesTheSelectedDatabase() {
    let cmd = capability_command(Path::new("/installed/roca"), Path::new("/custom/roca.db"));
    assert_eq!(cmd.get_program(), "/installed/roca");
    assert_eq!(
        cmd.get_args().collect::<Vec<_>>(),
        ["_capabilities", "--json", "--db-path", "/custom/roca.db"]
    );
}
#[cfg(unix)]
fn swap(fail: bool) {
    let f = crate::cli_contracts::Fixture::new();
    let home = &f.0.home;
    let dir = home.join("bin");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("roca");
    let before = "#!/bin/sh\necho 'roca v1.0.0'\n";
    fs::write(&path, before).unwrap();
    let handler = if fail {
        "echo 'synthetic plugin placement failure' >&2; exit 1"
    } else {
        "printf '%s' \"$ROCA_PREFIX\" > \"$ROCA_PREFIX_CAPTURE\"; exit 0"
    };
    let script = format!(
        "#!/bin/sh\ncase \"$1\" in\n--version) echo 'roca v2.0.0'; exit 0 ;;\n_install-bundled-plugins) {handler} ;;\nesac\nexit 1\n"
    );
    let capture = home.join("prefix");
    let result = replace_with(&path, script.as_bytes(), "roca", "v2.0.0", |program| {
        let mut c = Command::new(program);
        c.env_clear()
            .env("HOME", home)
            .env("TMPDIR", home)
            .env("ROCA_PREFIX_CAPTURE", &capture)
            .current_dir(home);
        c
    });
    if fail {
        assert!(result.unwrap_err().contains("bundled plugins"));
        assert_eq!(fs::read_to_string(path).unwrap(), before);
    } else {
        result.unwrap();
        assert_eq!(fs::read_to_string(capture).unwrap(), dir.to_str().unwrap());
        assert_eq!(fs::read_to_string(path).unwrap(), script);
    }
}
#[cfg(unix)]
#[test]
fn TestBundledPluginFailureRestoresThePreviousUpdatedBinary() {
    swap(true);
}
#[cfg(unix)]
#[test]
fn TestBundledPluginRefreshUsesTheCoreInstallationDirectory() {
    swap(false);
}
