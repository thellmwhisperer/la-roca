use super::*;
use serde_json::Value;

use std::sync::atomic::AtomicUsize;

#[test]
fn actual_backend() {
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
fn watchdog_per_item_and_deadline() {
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
fn fails_instead_of_hanging() {
    let e = fake(50, |_| thread::sleep(Duration::from_secs(2)));
    let start = Instant::now();
    assert_eq!(
        e.embed(setup::MODEL, &["hello".into()], "").unwrap_err(),
        STALLED
    );
    assert!(start.elapsed() < Duration::from_secs(1));
}
#[test]
fn late_open_retains_ownership() {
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
fn waiting_deadline_active_cancellation_and_serialization() {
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
