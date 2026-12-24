#![allow(non_snake_case)]
use super::*;
#[test]
fn prewarm_only_once() {
    let dir = Directories {
        root: "plugins".into(),
        state: "state".into(),
    };
    let mut count = 0;
    let session = Session::new(
        &dir,
        "fixture",
        || {
            count += 1;
            Ok(Some("pending".into()))
        },
        || None,
    )
    .unwrap();
    for _ in 0..2 {
        let mut out = vec![];
        session.serve(&b""[..], &mut out).unwrap();
        let ready: Value =
            serde_json::from_slice(out.split(|b| *b == b'\n').nth(1).unwrap()).unwrap();
        assert_eq!(ready["stage"], "prewarm");
        assert_eq!(ready["kind"], "result");
        assert_eq!(ready["extra"]["accelerated"], false);
    }
    assert_eq!(count, 1);
}
use crate::port_lab::Lab;
fn temp(d: &Lab) -> Directories {
    Directories {
        root: d.join("plugins"),
        state: d.join("state"),
    }
}
#[test]
fn TestResidentSessionRejectsFailedPrewarmAndAllowsFreshStart() {
    let d = Lab::new();
    let dir = temp(&d);
    assert!(Session::new(&dir, "", || Err("damaged".into()), || None).is_err());
    let fresh = Session::new(&dir, "", || Ok(None), || None).unwrap();
    let mut out = vec![];
    fresh.serve(&b""[..], &mut out).unwrap();
    assert!(
        String::from_utf8(out)
            .unwrap()
            .contains("semantic search: ready")
    );
}

#[test]
fn TestListeningResidentRetiresAfterPrewarmFailure() {
    let d = Lab::new();
    let socket = d.socket("s");
    let r = listener::listen(
        &socket,
        None,
        |_| false,
        || Err::<(), _>("warmup failed".to_string()),
        |_, _, _| false,
    );
    assert_eq!(r.unwrap_err(), "warmup failed");
    assert!(!socket.exists());
}

#[test]
fn TestListeningResidentRetiresAfterTerminalQueryFailure() {
    use std::{io::Read, os::unix::net::UnixStream, thread, time::Duration};
    let d = Lab::new();
    let socket = d.socket("s");
    thread::scope(|s| {
        let h = s.spawn(|| {
            listener::listen(
                &socket,
                Some("5s".into()),
                |_| false,
                || Ok(()),
                |_, mut r, mut out| {
                    writeln!(out, "ready").unwrap();
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    line == "trap\n"
                },
            )
        });
        let dial = || {
            let now = Instant::now();
            loop {
                if let Ok(mut c) = UnixStream::connect(&socket) {
                    c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                    let mut b = [0; 6];
                    c.read_exact(&mut b).unwrap();
                    return c;
                }
                assert!(now.elapsed() < Duration::from_secs(3));
                thread::sleep(Duration::from_millis(10));
            }
        };
        let mut peer = dial();
        let mut failing = dial();
        writeln!(failing, "trap").unwrap();
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        assert!(h.join().unwrap().unwrap_err().contains("unusable"))
    });
    assert!(!socket.exists());
}
#[test]
fn TestEventEnvelopeCarriesEveryKind() {
    let d = Lab::new();
    let directory = temp(&d);
    let session = Session::new(&directory, "", || Ok(None), || None).unwrap();
    let mut out = vec![];
    session.serve(&b"bad json\n"[..], &mut out).unwrap();
    let events: Vec<_> = serde_json::Deserializer::from_slice(&out)
        .into_iter::<Value>()
        .map(std::result::Result::unwrap)
        .collect();
    assert_eq!(
        events.iter().map(|v| s(&v["kind"])).collect::<Vec<_>>(),
        ["progress", "result", "error"]
    );
    for event in events {
        assert!(!s(&event["stage"]).is_empty() && !s(&event["message"]).is_empty())
    }
}
