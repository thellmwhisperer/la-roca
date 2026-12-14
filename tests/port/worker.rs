#![allow(non_snake_case)]
use super::*;
use crate::port_lab::Lab;
fn dirs(lab: &Lab) -> Directories {
    Directories {
        root: lab.join("plugins"),
        state: lab.join("state"),
    }
}
#[test]
fn TestInstallForwardsTheAcceleratorLeverToTheWorker() {
    for (args, want) in [
        (vec![], None),
        (vec!["--accelerate".into()], Some("1")),
        (vec!["--accelerate=false".into()], Some("0")),
    ] {
        let cmd = worker_command("worker".into(), &args);
        assert_eq!(
            cmd.get_envs()
                .find(|v| v.0 == "ROCA_VECTOR_WRITER_GPU")
                .and_then(|v| v.1)
                .and_then(|v| v.to_str()),
            want
        )
    }
}

#[test]
fn TestInstallLaunchesThePluginBinaryIntoManifestOwnedState() {
    let d = Lab::new();
    let dir = dirs(&d);
    install(&dir, "selected.db", MODEL, true, |req| {
        assert_eq!(req.exe, env::current_exe().unwrap());
        assert_eq!(req.state, dir.state);
        assert_eq!(req.root, dir.root);
        assert!(req.args.contains(&"_worker".to_string()));
        Ok(false)
    })
    .unwrap();
}

#[test]
fn TestQueryStartsBackgroundModelDownloadWithoutWaiting() {
    let d = Lab::new();
    let dir = dirs(&d);
    let db = d.join("core.db");
    let mut launched = false;
    background(&dir, db.to_str().unwrap(), |req| {
        launched = true;
        assert!(req.args.contains(&MODEL.to_string()));
        Ok(false)
    })
    .unwrap();
    assert!(launched && !db.exists());
}

#[test]
fn TestDeltaIngestRefusesALiveWorkerClaim() {
    let d = Lab::new();
    let p = d.put(".worker", std::process::id().to_string());
    let file = fs::File::open(p).unwrap();
    file.lock().unwrap();
    assert!(check_claim(&d).unwrap_err().contains("already running"));
}

#[test]
fn TestIngestProgressFormatsCountsRateAndETA() {
    assert_eq!(
        progress(11, 20, 40, 3.25, 125000, "latest"),
        "vector ingest: 11/20 sources · 40 chunks · 3.2/s · ETA 2m5s · latest"
    );
    assert_eq!(
        progress(0, 0, 0, 0., 0, ""),
        "vector ingest: 0 sources · 0 chunks"
    );
}

#[test]
fn TestDefaultStateDirUsesThePluginIdentity() {
    let d = Directories::resolve("test.db", "").unwrap();
    assert_eq!(
        d.state,
        roca::home().join(".roca/plugins/roca-vector/state")
    );
}

#[test]
fn TestVectorRegistryRemainsHomeScopedForACustomCoreDatabase() {
    let lab = Lab::new();
    let d = Directories::resolve(lab.join("other.db").to_str().unwrap(), "").unwrap();
    assert_eq!(d.root, roca::home().join(".roca/plugins"));
}

#[test]
fn TestWorkerCarriesExplicitCoreAndStatePaths() {
    let d = Lab::new();
    let state = d.join("custom");
    let db = d.join("alt.db");
    let db = db.to_str().unwrap();
    let req = Directories::resolve(db, state.to_str().unwrap())
        .unwrap()
        .request(db, "test")
        .unwrap();
    assert_eq!(
        req.args,
        [
            "--state-dir",
            state.to_str().unwrap(),
            "--db-path",
            db,
            "_worker",
            "--model",
            "test"
        ]
    );
}

#[test]
fn TestPathIsRelativeToSelectedDataDirectory() {
    let d = Lab::new();
    assert_eq!(
        model_path(&d.join("core.db")),
        d.join("models").join(MODEL).join(format!("{SHA}.gguf"))
    );
}

#[test]
fn TestAcquireIngestClaimRefusesALiveWorker() {
    let d = Lab::new();
    d.put(".worker", format!("{} run", std::process::id()));
    assert!(check_claim(&d).is_err());
    fs::remove_file(d.join(".worker")).unwrap();
    check_claim(&d).unwrap();
}

#[test]
fn TestManagedStateUsageLocksTheStablePluginRoot() {
    let d = Lab::new();
    check_claim(&d).unwrap();
    let file = fs::File::open(d.join(".relocation.lock")).unwrap();
    file.try_lock().unwrap();
    assert!(
        fs::File::open(d.join(".relocation.lock"))
            .unwrap()
            .try_lock_shared()
            .is_err()
    );
}

#[test]
fn TestIngestProgressReportsRemainingETA() {
    assert!(progress(12, 24, 16, 1.5, 3661000, "").ends_with("ETA 1h1m1s"));
    assert!(!progress(24, 24, 32, 0., 0, "").contains("ETA"));
}
#[test]
fn TestProductLinesOmitEngineInternals() {
    for line in [
        progress(64, 1000, 64, 2., 3000, "2026-08"),
        "semantic search: ready".to_owned(),
        local_model(&Lab::new().join("roca.db")).unwrap_err(),
    ] {
        for word in [
            "ollama",
            "gguf",
            "llama.cpp",
            "metal",
            "cgo",
            "/users/",
            "/volumes/",
        ] {
            assert!(!line.to_lowercase().contains(word), "{line}")
        }
    }
}

#[test]
fn TestIngestReportsProgressWithETA() {
    let text = progress(2, 10, 4, 2., 4000, "2026-08");
    for field in ["2/10 sources", "4 chunks", "2.0/s", "ETA 4s", "2026-08"] {
        assert!(text.contains(field), "{text}")
    }
    assert!(!progress(10, 10, 10, 0., 0, "").contains("ETA"));
}
#[test]
fn TestLockWorkerClaimRequiresActivityInvalidation() {
    let d = Lab::new();
    d.put(".worker-status.json/blocked", "stale");
    assert!(invalidate_activity(&d).is_err());
    fs::remove_dir_all(d.join(".worker-status.json")).unwrap();
    d.put(".worker-status.json", "stale");
    invalidate_activity(&d).unwrap();
    assert!(!d.join(".worker-status.json").exists());
}

#[test]
fn TestOllamaPullAndBatchEmbeddingContract() {
    use crate::ollama::*;
    if env::var_os("TEST_OLLAMA_WIRE").is_some() {
        let _ = Policy::writer(true, &[]);
        let model = "sample";
        available(model).unwrap();
        pull(model).unwrap();
        let n = Native::new("", Policy::reader());
        assert!(!n.accelerated());
        assert_eq!(
            n.embed(model, &["first".into(), "second".into()], "query")
                .unwrap(),
            [vec![1., 0.], vec![0., 1.]]
        );
        assert_eq!(available(model).unwrap_err(), "HTTP status 302");
        return;
    }
    use std::io::{BufRead, BufReader, Read, Write};
    let d = Lab::new();
    // A real HTTP server on loopback: the client under test is in process.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let dir = d.to_path_buf();
    let server = std::thread::spawn(move || {
        for request in 0..4 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let route = line.split_whitespace().nth(1).unwrap().to_owned();
            let mut length = 0;
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            if request == 3 {
                assert_eq!(route, "/api/show");
                stream.write_all(
                    b"HTTP/1.1 302 Found\r\nLocation: /api/pull\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                ).unwrap();
                continue;
            }
            let (name, answer) = match route.as_str() {
                "/api/show" => ("show", "{}"),
                "/api/pull" => ("pull", "{}"),
                "/api/embed" => ("embed", r#"{"embeddings":[[1,0],[0,1]]}"#),
                other => panic!("unexpected route {other}"),
            };
            fs::write(dir.join(name), body).unwrap();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            )
            .unwrap();
        }
    });
    let o = Command::new(env::current_exe().unwrap())
        .env_clear()
        .current_dir(&*d)
        .env("HOME", &*d)
        .env("OLLAMA_HOST", format!("127.0.0.1:{port}/"))
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("SSL_CERT_FILE", d.join("missing.pem"))
        .env("TEST_OLLAMA_WIRE", "1")
        .args([
            "--exact",
            "setup::contract::TestOllamaPullAndBatchEmbeddingContract",
        ])
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
    server.join().unwrap();
    let doc = |name: &str| {
        serde_json::from_slice::<serde_json::Value>(&fs::read(d.join(name)).unwrap()).unwrap()
    };
    assert_eq!(
        doc("pull"),
        serde_json::json!({"name":"sample","stream":false})
    );
    assert_eq!(
        doc("embed")["input"],
        serde_json::json!(["first", "second"])
    );
    assert_eq!(doc("embed")["model"], "sample");
}
#[test]
fn TestWorkerRecordsAndNotifiesSuccessfulCompletion() {
    let d = Lab::new();
    let dir = dirs(&d);
    fs::create_dir_all(&dir.state).unwrap();
    let doc =
        serde_json::json!({"exit_status":0,"counts":crate::federation::counts([8,8,0,0,0,8,8])});
    let mut called = false;
    completion(&dir, "run", &doc, || {
        let v: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.state.join("completion.json")).unwrap()).unwrap();
        assert_eq!(v["exit_status"], 0);
        assert_eq!(v["counts"]["added"], 8);
        called = true;
    })
    .unwrap();
    assert!(called);
    assert!(!dir.state.join(".completion.run").exists());
}
fn shell(d: &Lab, script: &str) -> Request {
    let mut r = dirs(d).request("db", MODEL).unwrap();
    r.exe = "/bin/sh".into();
    r.args = vec![
        "-c".into(),
        script.into(),
        "worker".into(),
        r.state.display().to_string(),
    ];
    r
}
#[test]
fn TestLaunchReportsTheClaimedWorkerPID() {
    let d = Lab::new();
    let mut child = launch(shell(&d, r#"echo $$ > "$1/.worker""#), false, &[])
        .unwrap()
        .unwrap();
    let pid = child.id();
    assert!(pid > 0);
    assert!(child.wait().unwrap().success());
    assert_eq!(
        fs::read_to_string(d.join("state/.worker")).unwrap().trim(),
        pid.to_string()
    )
}

#[test]
fn TestLaunchKeepsLiveProgressConnectedAfterLauncherReturns() {
    if env::var_os("TEST_PROGRESS_PIPE").is_some() {
        let d = Lab::new();
        let mut child = launch(
            shell(&d, "sleep 0.1; echo 'semantic index: 1/2 chunks' >&3"),
            true,
            &[],
        )
        .unwrap()
        .unwrap();
        assert!(child.try_wait().unwrap().is_none());
        assert!(child.wait().unwrap().success());
        return;
    }
    let out = Command::new(env::current_exe().unwrap())
        .env("TEST_PROGRESS_PIPE", "yes")
        .args([
            "--exact",
            "setup::contract::TestLaunchKeepsLiveProgressConnectedAfterLauncherReturns",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success()
            && String::from_utf8_lossy(&out.stderr).contains("semantic index: 1/2 chunks"),
        "{out:?}"
    );
}
#[test]
fn TestPercentAndByteFormatting() {
    for (done, want) in [(0, 0), (50, 50), (100, 100), (140, 100)] {
        assert!(transfer(done, 100).starts_with(&format!("{want}% ")));
    }
    assert_eq!(transfer(10, 0), "0% (10 B of 0 B)");
    assert_eq!(transfer(1024, MODEL_BYTES), "0% (1 KB of 913 MB)");
    assert_eq!(transfer(1 << 30, 1 << 30), "100% (1.0 GB of 1.0 GB)");
}
