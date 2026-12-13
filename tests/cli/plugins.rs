use super::*;

#[test]
fn TestPluginInstallerIsInertBeforeTheExperimentalFlag() {
    let h = Home::new();
    let o = h.input(
        &["plugin", "install", h.path("absent").to_str().unwrap()],
        "yes\n",
    );
    has(&failure(&o), &["features.plugins"]);
    assert!(!h.path(".roca/plugins").exists());
}
fn installed(h: &Home, only_exe: bool) -> (PathBuf, PathBuf) {
    let name = if only_exe {
        "synthetic-exec"
    } else {
        "synthetic"
    };
    let program = format!("roca-{name}");
    let dir = format!(".roca/plugins/{name}");
    let payload = "#!/bin/sh\nexit 0\n";
    let exe = h.file(&format!(".local/bin/{program}"), payload);
    let mut plugin = json!({"schema":1,"name":name,"version":"1.0.0"});
    let mut m = json!({"schema":1,"name":name,"source":format!("owner/{name}"),"version":"1.0.0","risk":"executable","executable":exe,"executable_file":program});
    let mut files = std::collections::BTreeMap::new();
    if only_exe {
        for manifest in [&mut plugin, &mut m] {
            manifest["kind"] = json!("executable");
            manifest["state_directory"] = json!("state");
        }
    } else {
        let db = format!("{name}.sqlite");
        m["database"] = json!(db);
        files.insert(db, "synthetic database bytes".to_owned());
        files.insert("semantic.yaml".into(), "version: 1\n".into());
    }
    files.insert("plugin.json".into(), plugin.to_string());
    files.insert(program, payload.to_owned());
    // Use the manifest checksum calculated over the sorted file ledger, as
    // required by the installed-package ownership check.
    let mut ledger = String::new();
    for (file, bytes) in files {
        h.file(&format!("{dir}/{file}"), &bytes);
        let checksum = digest(bytes);
        ledger += &format!("{file}\0{checksum}\n");
        m["files"][&file] = json!(checksum);
    }
    m["checksum"] = json!(digest(ledger));
    h.file(&format!("{dir}/.roca-plugin.json"), m.to_string());
    h.file(&format!("{dir}/checksums.txt"), "listed in the manifest");
    (h.path(&dir), exe)
}
#[test]
fn TestThePurgeOwnsInstalledPluginPackagesAndNothingBesideThem() {
    let h = Home::new();
    let (dir, exe) = installed(&h, false);
    let other = ".roca/plugins/handmade/notes.txt";
    h.file(other, "mine");
    let out = h.json(&["uninstall", "--purge"]);
    assert_eq!(out["purged"], true);
    assert!(!dir.exists() && !exe.exists());
    assert_eq!(h.read(other), "mine");
}
#[test]
fn TestThePurgeOwnsExecutableOnlyStateDeclaredByTheManifest() {
    let h = Home::new();
    let (dir, exe) = installed(&h, true);
    let state = h.file(
        ".roca/plugins/synthetic-exec/state/nested/index.db",
        "derived index",
    );
    let out = h.json(&["uninstall", "--purge"]);
    assert_eq!(out["purged"], true);
    for path in [state, dir, exe] {
        assert!(!path.exists(), "{path:?}");
    }
}
#[test]
fn TestArchivedPluginDataLeavesOnlyOnItsOwnYes() {
    for (input, json, removed) in [
        ("y\n", false, true),
        ("\n", false, false),
        ("", false, false),
        ("y\n", true, false),
    ] {
        let h = Home::new();
        let dir = ".roca/plugin-custody/custodial-20260813T210500Z";
        let file = h.file(&format!("{dir}/custodial.sqlite"), "user data");
        let mut args = vec!["uninstall", "--purge"];
        if json {
            args.push("--json");
        }
        let output = h.input(&args, input);
        let out = success(&output);
        assert_eq!(!file.exists(), removed);
        if json {
            assert!(
                parse(&out)["kept"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|k| k["path"] == json!(h.path(dir))
                        && k["reason"].as_str().unwrap().contains("9 bytes"))
            );
            lacks(&stderr(&output), &["Delete this archived plugin data"]);
        } else {
            has(
                &stderr(&output),
                &[&format!("{} (9 bytes)", h.path(dir).display())],
            );
        }
    }
}
#[test]
fn TestUninstallConsentDescribesTheInstalledPackageItWouldRemove() {
    let h = Home::new();
    let (dir, exe) = installed(&h, false);
    h.file(CONFIG, "[features]\nplugins=true\n");
    let o = h.input(&["plugin", "uninstall", "synthetic"], "no\n");
    success(&o);
    has(
        &stderr(&o),
        &["EXECUTABLE: FULL TRUST; it runs code with your user privileges"],
    );
    assert!(dir.is_dir() && exe.is_file());
}
fn package(h: &Home, dir: &str, v: &str) -> String {
    let manifest = json!({"schema":1,"name":"synthetic-release","version":v,"binary":"roca","databases":[{"name":"records","path":"records.db","alias":"synthetic_records","attachment":"resident","custody":true,"retention":"Keep operator records until the plugin is uninstalled."}],"semantic":{"databases":[{"database":"records","description":"Synthetic custodial records.","questions":["Which synthetic records exist?"],"tables":[{"name":"entries","description":"One synthetic row.","columns":["id","value"]}]}]},"verbs":[],"capabilities":[]});
    h.file(&format!("{dir}/plugin.json"), manifest.to_string());
    h.sql(
        &format!("{dir}/records.db"),
        "CREATE TABLE entries(id INTEGER PRIMARY KEY,value TEXT NOT NULL)",
    );
    h.checksums(dir, &["plugin.json", "records.db"]);
    h.path(dir).display().to_string()
}
fn first() -> (Home, String) {
    let h = Home::new();
    h.file(CONFIG, "[features]\nplugins=true\n");
    let first = package(&h, "first", "1.0.0");
    h.ok(&["plugin", "--yes", "install", &first]);
    let second = package(&h, "second", "2.0.0");
    (h, second)
}
#[test]
fn TestPluginUpdateAcceptsAnExplicitSourceToRebase() {
    let (h, second) = first();
    h.ok(&["plugin", "--yes", "update", "synthetic-release", &second]);
    let v = parse(&h.read(".roca/plugins/synthetic-release/.roca-plugin.json"));
    assert_eq!(v["version"], "2.0.0");
    assert_eq!(v["source"], second);
}
#[test]
fn TestPluginInstallOverAnExistingPluginNamesTheUpdateWithThatSource() {
    let (h, second) = first();
    has(
        &h.err(&["plugin", "--yes", "install", &second]),
        &[&format!(
            "run \x60roca plugin update synthetic-release {second}\x60"
        )],
    );
}
#[cfg(unix)]
#[test]
fn TestPluginsResolveFromAControlledPathAndNeverTheCurrentDirectory() {
    let h = Home::new();
    h.script("roca-local", "#!/bin/sh\necho wrong\n");
    let demo = h.script("fixtures/roca-demo", "#!/bin/sh\necho demo\n");
    h.script("fixtures/roca-version", "#!/bin/sh\nexit 0\n");
    let run = |args: &[&str]| {
        h.cmd(args)
            .env(
                "PATH",
                std::env::join_paths([h.0.clone(), h.path("fixtures")]).unwrap(),
            )
            .output()
            .unwrap()
    };
    failure(&run(&["local"]));
    assert_eq!(success(&run(&["demo"])), "demo\n");
    let v = parse(&success(&run(&["plugins", "--json"])));
    let rows = v["plugins"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["name"], "demo");
    assert_eq!(rows[0]["path"], json!(demo));
    assert_eq!(rows[1]["name"], "version");
}
#[cfg(unix)]
fn synthetic(script: &str) -> Home {
    let h = Home::new();
    h.script(
        "bin/roca-synthetic-plugin",
        &format!("#!/bin/sh\n{script}\n"),
    );
    h
}
#[cfg(unix)]
#[test]
fn TestPluginHelpDoesNotCreateExecutionLogs() {
    let h = synthetic("exit 0");
    h.ok(&["synthetic-plugin", "--help"]);
    assert!(!h.path(".roca/logs").exists());
}
#[cfg(unix)]
#[test]
fn TestVectorExecutableLifecycleRemainsReachableWhenSearchIsDisabled() {
    let h = Home::new();
    h.script("managed/roca-vector", "#!/bin/sh\necho invoked\nexit 0\n");
    let run = |args: &[&str]| {
        h.cmd(args)
            .env("PATH", "")
            .env("ROCA_PREFIX", h.path("managed"))
            .output()
            .unwrap()
    };
    failure(&run(&["vector"]));
    failure(&run(&["vector", "query"]));
    for args in [
        vec!["vector", "install"],
        vec!["vector", "status"],
        vec!["vector", "--json", "status"],
        vec!["vector", "--db-path", "another.db", "install"],
    ] {
        assert_eq!(success(&run(&args)), "invoked\n");
    }
    assert_eq!(
        parse(&success(&run(&["plugins", "--json"])))["plugins"],
        json!([])
    );
    h.file(CONFIG, "[features]\nvector=true\n");
    assert_eq!(success(&run(&["vector"])), "invoked\n");
    assert_eq!(
        parse(&success(&run(&["plugins", "--json"])))["plugins"],
        json!([])
    );
}
#[cfg(unix)]
#[test]
fn TestPluginCallsAreAuditedWithoutCredentialArguments() {
    let h = synthetic("echo plugin-failed >&2\nexit 23");
    let o = h.run(&["synthetic-plugin", "--api-token", "not-a-real-credential"]);
    assert_eq!(o.status.code(), Some(23));
    assert_eq!(stderr(&o), "plugin-failed\n");
    let logs = h.logs("executions");
    assert_eq!(logs.len(), 1);
    let row = &logs[0];
    assert_eq!(row["command"], "synthetic-plugin");
    assert_eq!(row["ok"], false);
    assert_eq!(row["exit_code"], 23);
    assert_eq!(row["error_type"], "command_failure");
    assert_eq!(row["args"], json!(["--api-token", "[REDACTED]"]));
    assert!(!row["correlation_id"].as_str().unwrap().is_empty());
    assert!(!row.to_string().contains("not-a-real-credential"));
}
#[cfg(unix)]
#[test]
fn TestVectorIngestProgressThenExitNamesTheFailure() {
    let h = Home::new();
    h.script(
        "bin/roca-vector",
        "#!/bin/sh\necho 'vector delta: 6/6954 sources' >&2\nexit 1\n",
    );
    h.file(CONFIG, "[features]\nvector=true\n");
    let o = h.run(&["vector", "ingest", "--delta"]);
    assert_eq!(o.status.code(), Some(1));
    let err = stderr(&o);
    has(&err, &["plugin vector exited with code 1"]);
    lacks(&err, &["without writing a reason"]);
    let row = &h.logs("executions")[0];
    assert_eq!(row["error_type"], "command_failure");
    has(
        row["error"].as_str().unwrap(),
        &["plugin vector exited with code 1"],
    );
}
#[cfg(unix)]
#[test]
fn TestSilentPluginExitNamesTheFailure() {
    let h = Home::new();
    h.script("bin/roca-silent-plugin", "#!/bin/sh\nexit 1\n");
    let o = h.run(&["silent-plugin"]);
    assert_eq!(o.status.code(), Some(1));
    has(&stderr(&o), &["without writing a reason"]);
    let row = &h.logs("executions")[0];
    assert_eq!(row["error_type"], "command_failure");
    has(
        row["error"].as_str().unwrap(),
        &["without writing a reason"],
    );
}
#[cfg(unix)]
#[test]
fn TestASuccessfulRunIsNotCorrelated() {
    let h = synthetic("exit 0");
    let o = h.run(&["synthetic-plugin"]);
    success(&o);
    lacks(&stderr(&o), &["correlation_id"]);
    assert!(h.logs("executions")[0].get("correlation_id").is_none());
}
