#![allow(non_snake_case)]
use super::*;
use serde_json::Value;

use std::sync::atomic::AtomicUsize;

#[test]
fn TestSelectedBackendReflectsActualAcceleration() {
    for (layers, gpu, expected) in [
        (99, true, ("metal", "")),
        (99, false, ("cpu", "accelerator unavailable")),
        (0, true, ("cpu", "")),
        (0, false, ("cpu", "")),
    ] {
        assert_eq!(selected(layers, gpu), expected);
    }
}
fn lab() -> PathBuf {
    PathBuf::from(std::env::var_os("ROCA_VECTOR_LAB_DATA_DIR").expect("use scripts/model-lab"))
}
#[test]
#[ignore = "requires the pinned local GGUF"]
fn zero_layers_and_public_equivalence() {
    let path = setup::local_model(&lab().join("roca.db")).unwrap();
    let e = Engine::open(&path, 1, 0).unwrap();
    assert_eq!(e.backend, "cpu");
    drop(e);
    let mut e = Engine::open(
        &path,
        thread::available_parallelism().unwrap().get() as i32,
        0,
    )
    .unwrap();
    let golden: Value =
        serde_json::from_str(include_str!("golden/public-golden-vectors.json")).unwrap();
    assert_eq!(golden["reference"], "previous-production-engine");
    let limit = golden["max_absolute_delta"].as_f64().unwrap();
    assert!(limit > 0.);
    let mut count = 0;
    for (file, key, prefix) in [
        (
            include_str!("golden/public-corpus.json"),
            "text",
            "search_document: ",
        ),
        (
            include_str!("golden/public-queries.json"),
            "query",
            "search_query: ",
        ),
    ] {
        for row in serde_json::from_str::<Vec<Value>>(file).unwrap() {
            let input = format!("{prefix}{}", row[key].as_str().unwrap());
            let reference = golden["vectors"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["input"] == input)
                .unwrap()["vector"]
                .as_array()
                .unwrap();
            let (actual, _) = e.one(&input).unwrap();
            assert_eq!(actual.len(), reference.len());
            for (a, b) in actual.iter().zip(reference) {
                assert!((a - b.as_f64().unwrap() as f32).abs() as f64 <= limit)
            }
            count += 1;
        }
    }
    assert_eq!(count, golden["vectors"].as_array().unwrap().len());
    assert_ne!(
        e.one("search_query: before").unwrap().0,
        e.one("search_query: before\0after").unwrap().0
    );
    assert_eq!(e.one(&"word ".repeat(1000)).unwrap().1, 512);
}
fn fake(timeout: u64, run: impl Fn(&str) + Send + 'static) -> Native {
    Native::start(PathBuf::new(), Duration::from_millis(timeout), move || {
        Ok(move |text: Option<&str>| {
            if let Some(t) = text {
                run(t)
            }
            Ok((vec![1., 0.], "cpu", ""))
        })
    })
}
#[test]
fn TestNativeEmbedBatchWatchdog() {
    for (stall, deadline) in [(false, false), (true, false), (false, true)] {
        let calls = Arc::new(AtomicUsize::new(0));
        let copy = calls.clone();
        let e = fake(200, move |_| {
            let i = copy.fetch_add(1, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(if stall && i == 1 {
                450
            } else {
                10
            }))
        });
        let mut texts = vec!["later".into(); 64];
        texts[0] = "first".into();
        let result = e.batch(
            &texts,
            "",
            deadline.then(|| Instant::now() + Duration::from_millis(80)),
            &AtomicBool::new(false),
        );
        if stall {
            assert_eq!(result.unwrap_err(), STALLED);
            assert_eq!(calls.load(Ordering::SeqCst), 2);
            assert_eq!(
                e.trapped.lock().unwrap().as_deref(),
                Some("sha256:1d9283d848ea941a")
            )
        } else if deadline {
            assert_eq!(result.unwrap_err(), "context deadline exceeded");
            assert!(e.trapped.lock().unwrap().is_none())
        } else {
            assert_eq!(result.unwrap().len(), 64)
        }
    }
}
#[test]
fn TestNativeEmbedFailsInsteadOfHanging() {
    let e = fake(50, |_| thread::sleep(Duration::from_secs(2)));
    let start = Instant::now();
    assert_eq!(
        e.embed(setup::MODEL, &["hello".into()], "").unwrap_err(),
        STALLED
    );
    assert!(start.elapsed() < Duration::from_secs(1));
}
#[test]
fn TestOpenPreferredRetainsOwnershipUntilLateOpenCompletes() {
    let (tx, rx) = mpsc::channel();
    let (signal, done) = mpsc::channel();
    struct Token(mpsc::Sender<()>);
    impl Drop for Token {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
    let e = Native::start(PathBuf::new(), Duration::from_millis(100), move || {
        let token = Token(signal);
        rx.recv().unwrap();
        Ok(move |_: Option<&str>| {
            let _ = &token;
            Ok((vec![], "cpu", ""))
        })
    });
    assert_eq!(
        e.batch(
            &[],
            "",
            Some(Instant::now() + Duration::from_millis(30)),
            &AtomicBool::new(false)
        )
        .unwrap_err(),
        "context deadline exceeded"
    );
    drop(e);
    assert!(done.recv_timeout(Duration::from_millis(20)).is_err());
    tx.send(()).unwrap();
    done.recv_timeout(Duration::from_secs(1)).unwrap();
}
#[test]
fn TestNativeEmbedPreservesWaitingCallerDeadline() {
    let (tx, rx) = mpsc::channel();
    let live = AtomicBool::new(false);
    let e = fake(1000, move |_| {
        assert!(!live.swap(true, Ordering::SeqCst));
        tx.send(()).unwrap();
        thread::sleep(Duration::from_millis(130));
        live.store(false, Ordering::SeqCst)
    });
    let cancel = AtomicBool::new(false);
    thread::scope(|s| {
        let first = s.spawn(|| e.batch(&["active".into()], "", None, &cancel));
        rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(
            e.batch(
                &["wait".into()],
                "",
                Some(Instant::now() + Duration::from_millis(30)),
                &AtomicBool::new(false)
            )
            .unwrap_err(),
            "context deadline exceeded"
        );
        cancel.store(true, Ordering::Release);
        assert_eq!(first.join().unwrap().unwrap_err(), "context canceled");
        let a = s.spawn(|| e.embed(setup::MODEL, &["a".into()], "").unwrap());
        let b = s.spawn(|| e.embed(setup::MODEL, &["b".into()], "").unwrap());
        assert_eq!(a.join().unwrap(), b.join().unwrap());
    })
}
#[test]
fn TestWriterPolicyForCommandPicksTheOccasion() {
    for (bulk, layers) in [(true, 99), (false, 0)] {
        let p = Policy::resolve(true, bulk, &[], "");
        assert_eq!(p.layers, layers);
        assert!(!p.reason.is_empty());
    }
}

#[test]
fn TestWorkerDefaultsToABulkBuild() {
    assert_eq!(
        Policy::resolve(true, true, &[], "").reason,
        "bulk build default"
    );
}

#[test]
fn TestPolicyDecidesByOccasionAndLever() {
    for bulk in [false, true] {
        for (lever, layers) in [("on", 99), ("off", 0)] {
            assert_eq!(Policy::resolve(true, bulk, &[], lever).layers, layers);
        }
    }
}

#[test]
fn TestPolicyWithoutAcceleratorStaysSilentOnTheCPU() {
    for bulk in [true, false] {
        let p = Policy::resolve(false, bulk, &["--accelerate".into()], "on");
        assert_eq!((p.layers, p.reason), (0, ""))
    }
}

#[test]
fn TestGPULayersFollowsThePlatform() {
    assert_eq!(
        Policy::reader().layers,
        if cfg!(target_os = "macos") { 99 } else { 0 }
    );
}

#[test]
fn TestLeverFromReadsOperatorIntent() {
    for (lever, layers) in [
        ("True", 99),
        (" yes ", 99),
        ("1", 99),
        ("false", 0),
        ("no", 0),
        ("0", 0),
    ] {
        assert_eq!(Policy::resolve(true, false, &[], lever).layers, layers)
    }
}

#[test]
fn TestLeverForTranslatesAFlag() {
    for (flag, env, want) in [
        ("--accelerate", "off", 99),
        ("--accelerate=false", "on", 0),
        ("--accelerate=true", "0", 99),
    ] {
        assert_eq!(
            Policy::resolve(true, false, &[flag.into()], env).layers,
            want
        )
    }
}

#[test]
fn TestWriterOccasionSeparatesDeltaFromBulk() {
    assert_ne!(
        Policy::resolve(true, true, &[], "").layers,
        Policy::resolve(true, false, &[], "").layers
    );
}

#[test]
fn TestNativeEmbedPreservesActiveCallerCancellation() {
    let (tx, rx) = mpsc::channel();
    let e = fake(1000, move |_| {
        tx.send(()).unwrap();
        thread::sleep(Duration::from_millis(150))
    });
    let stop = AtomicBool::new(false);
    thread::scope(|s| {
        let r = s.spawn(|| e.batch(&["hello".into()], "", None, &stop));
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        stop.store(true, Ordering::Release);
        assert_eq!(r.join().unwrap().unwrap_err(), "context canceled")
    });
}

#[test]
fn TestNativeEmbedDoesNotOverlapEngineCalls() {
    let n = Arc::new(AtomicUsize::new(0));
    let c = n.clone();
    let e = fake(1500, move |_| {
        assert_eq!(c.fetch_add(1, Ordering::SeqCst), 0);
        thread::sleep(Duration::from_millis(10));
        c.fetch_sub(1, Ordering::SeqCst);
    });
    thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| e.embed(setup::MODEL, &["input".into()], "").unwrap());
        }
    });
    assert_eq!(n.load(Ordering::SeqCst), 0);
}

#[test]
fn TestTrappedNativeRejectsNewCallersWithoutRestartingOneShotProcess() {
    let e = fake(50, |_| thread::sleep(Duration::from_millis(250)));
    let call = || e.embed(setup::MODEL, &["item".into()], "").unwrap_err();
    assert_eq!(call(), STALLED);
    assert!(e.trapped.lock().unwrap().is_some());
    assert_eq!(call(), STALLED);
}

#[test]
fn TestNativeEmbedderRejectsUnsupportedModelBeforeLoading() {
    let e = fake(500, |_| panic!("unsupported model executed"));
    assert!(
        e.embed("unsupported", &["text".into()], "")
            .unwrap_err()
            .contains("not supported")
    );
}

#[test]
fn TestWriterFallbackReasonReportsThePolicyUnlessTheEngineKnowsBetter() {
    assert_eq!(
        Policy::resolve(true, false, &[], "off").reason,
        "operator requested cpu"
    );
    assert_eq!(selected(99, false).1, "accelerator unavailable");
}

#[test]
fn TestNativeOwnershipDropsExpiredWaiters() {
    let e = fake(1000, |_| {});
    let guard = e.owner.lock().unwrap();
    assert_eq!(
        e.batch(
            &[],
            "",
            Some(Instant::now() + Duration::from_millis(5)),
            &AtomicBool::new(false)
        )
        .unwrap_err(),
        "context deadline exceeded"
    );
    drop(guard);
    assert!(e.embed(setup::MODEL, &["next".into()], "").is_ok());
}

#[test]
fn TestNativeContextErrorPreservesCallerCancellation() {
    let e = fake(500, |_| panic!());
    assert_eq!(
        e.batch(&["a".into()], "", None, &AtomicBool::new(true))
            .unwrap_err(),
        "context canceled"
    );
}
fn telemetry(d: &crate::port_lab::Lab) -> Native {
    Native::start(d.to_path_buf(), Duration::from_secs(2), || {
        Ok(|_: Option<&str>| Ok((vec![1., 0.], "cpu", "operator requested cpu")))
    })
}
fn logged(d: &std::path::Path) -> Vec<Value> {
    std::fs::read_dir(d)
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .flat_map(|e| {
            std::fs::read_to_string(e.path())
                .unwrap()
                .lines()
                .map(|s| serde_json::from_str(s).unwrap())
                .collect::<Vec<Value>>()
        })
        .collect()
}
#[test]
fn TestStoreRecordsJSONLWithoutContentOrDatabase() {
    let d = crate::port_lab::Lab::new();
    let engine = telemetry(&d);
    engine
        .embed(setup::MODEL, &["sensitive text".into()], "query")
        .unwrap();
    let events = logged(&d);
    assert_eq!(events.len(), 2);
    assert!(!format!("{events:?}").contains("sensitive text"));
    assert!(
        std::fs::read_dir(&*d)
            .unwrap()
            .flatten()
            .all(|f| f.path().extension().unwrap() != "db")
    );
}

#[test]
fn TestStoreIsAnalyzableByReadingTheLogFiles() {
    let d = crate::port_lab::Lab::new();
    telemetry(&d)
        .embed(setup::MODEL, &["a".into(), "b".into()], "ingest")
        .unwrap();
    let events = logged(&d);
    assert_eq!(events[0]["kind"], "load");
    assert_eq!(events[1]["kind"], "batch");
    assert_eq!(events[1]["batch_size"], 2);
    assert!(events[1]["duration_ms"].is_number());
}

#[test]
fn TestStoreRotatesOversizedLogs() {
    let d = crate::port_lab::Lab::new();
    for i in 0..8 {
        roca::log_stream::append(&d, "engine", &"x".repeat((5 << 20) - 2), true).unwrap();
        roca::log_stream::append(&d, "engine", &i.to_string(), true).unwrap();
    }
    let files: Vec<_> = std::fs::read_dir(&*d)
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().unwrap() == "jsonl")
        .collect();
    assert_eq!(files.len(), 6);
    assert!(files.iter().all(|e| e.metadata().unwrap().len() <= 5 << 20));
}

#[test]
fn TestIndependentStoresSerializeRotationAndAppend() {
    let d = crate::port_lab::Lab::new();
    thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                let e = telemetry(&d);
                for _ in 0..8 {
                    e.embed(setup::MODEL, &["x".into()], "query").unwrap();
                }
            });
        }
    });
    assert_eq!(logged(&d).len(), 72);
}

#[test]
fn TestNativeWriterPolicyDrivesTheRecordedReason() {
    let d = crate::port_lab::Lab::new();
    telemetry(&d)
        .embed(setup::MODEL, &["x".into()], "ingest")
        .unwrap();
    assert!(
        logged(&d)
            .iter()
            .all(|r| r["fallback_reason"] == "operator requested cpu" && r["backend"] == "cpu")
    );
}

#[test]
fn TestLockCreatesPrivateFileAndExcludesSecondHolder() {
    use std::os::unix::fs::PermissionsExt;
    let d = crate::port_lab::Lab::new();
    roca::log_stream::append(&d, "engine", "{}", true).unwrap();
    let path = d.join("engine.lock");
    let f = std::fs::File::open(&path).unwrap();
    assert_eq!(f.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    f.lock().unwrap();
    assert!(std::fs::File::open(path).unwrap().try_lock().is_err());
}
fn replacement() -> std::io::Error {
    std::io::Error::other("replacement requested")
}
#[test]
fn TestWorkerNativeTrapRequestsCancellationBeforeRestart() {
    let order = std::cell::Cell::new(0);
    let error = Stall("sha256:worker".into()).restart(
        "",
        || order.set(1),
        |_| {
            assert_eq!(order.get(), 1);
            order.set(2);
            replacement()
        },
    );
    assert!(error.contains("replacement requested"));
    assert_eq!(order.get(), 2);
}

#[test]
fn TestWorkerNativeTrapLedgerRemembersNonconsecutiveElements() {
    let mut ledger = String::new();
    for key in ["A", "B"] {
        let old = ledger.clone();
        Stall(format!("sha256:{key}")).restart(
            &old,
            || {},
            |env| {
                ledger = env;
                replacement()
            },
        );
    }
    let e = Stall("sha256:A".into()).restart(
        &ledger,
        || panic!("cancelled twice"),
        |_| panic!("restarted twice"),
    );
    assert!(e.contains("sha256:A") && e.contains("after 1 worker restart"));
}

#[test]
fn TestNativeEmbedTrapRestartsAndFreesFutureCallers() {
    let e = fake(100, |_| thread::sleep(Duration::from_millis(350)));
    assert!(
        e.embed(setup::MODEL, &["trapped".into()], "ingest")
            .unwrap_err()
            .contains("stalled")
    );
    let trap = e.trap().unwrap();
    assert!(trap.0.starts_with("sha256:"));
    let called = std::cell::Cell::new(false);
    trap.restart(
        "",
        || {},
        |_| {
            called.set(true);
            replacement()
        },
    );
    assert!(called.get());
    let began = Instant::now();
    assert!(e.embed(setup::MODEL, &["again".into()], "ingest").is_err());
    assert!(began.elapsed() < Duration::from_millis(80));
}
