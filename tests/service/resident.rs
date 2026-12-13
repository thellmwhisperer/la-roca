use super::*;

fn write(s: &Server, input: V) -> V {
    let v = s.raw().exchange(json!({"op":"store","args":input}));
    assert!(v["result"].is_object(), "{v}");
    v["result"].clone()
}
#[test]
fn TestResidentPreservesTheMCPHandshakeWhileSniffingTheProtocol() {
    let h = fixture();
    let s = server(&h);
    let v = s.raw().initialize("codex");
    assert_eq!(v["serverInfo"]["name"], "roca");
    drop(s);
    assert!(!socket(&h).exists())
}
#[test]
fn TestResidentServesCLIStatusAlongsideMCPClients() {
    let h = fixture();
    let s = server(&h);
    let mut c = s.client();
    let status = s.status();
    assert_eq!(status["pid"], s.child.id());
    assert_eq!(status["open_connections"], 3);
    assert!(status["attached_clients"].as_u64().unwrap() >= 2);
    assert!(!c.list().is_empty())
}
#[test]
fn TestResidentRejectsAnotherDatabaseBeforeDispatch() {
    let h = Home::new();
    let s = server(&h);
    let db = h.data("other.db");
    for attempt in [true, false] {
        let mut c = s.raw();
        let request = json!({"op":"connect","db_path":db});
        if attempt {
            let store =
                json!({"op":"store","args":{"Layer":"discovery","Content":"wrong database"}});
            writeln!(c.0.get_mut(), "{request}\n{store}").unwrap();
        } else {
            c.send(&request)
        }
        assert_eq!(
            c.receive()["error"],
            "resident is serving a different database"
        );
    }
    assert!(!db.exists());
    assert_eq!(count(&h.ops(), "SELECT count(*) FROM memories"), 0)
}
#[test]
fn TestResidentReadOnlySessionCannotWriteToWritableService() {
    let h = Home::new();
    let s = server(&h);
    let mut c = s.session("codex", true);
    let msg = c.error(
        "roca_store",
        json!({"layer":"discovery","content":"must not write"}),
    );
    assert!(msg.contains("read-only"));
    let rows = || count(&h.ops(), "SELECT COUNT(*) FROM memories");
    assert_eq!(rows(), 0);
    write(
        &s,
        json!({"Layer":"discovery","Content":"writable session survives"}),
    );
    assert_eq!(rows(), 1)
}
#[test]
fn TestResidentStorePreservesNumericMetadata() {
    let h = Home::new();
    let s = server(&h);
    write(
        &s,
        json!({"Layer":"discovery","Content":"precise number","Metadata":{"number":9_007_199_254_740_993u64}}),
    );
    let raw: String = scalar(
        &h.ops(),
        "SELECT metadata FROM memories WHERE content='precise number'",
    );
    let v: V = serde_json::from_str(&raw).unwrap();
    assert_eq!(v["number"].to_string(), "9007199254740993")
}
#[test]
fn TestResidentCountsPhysicalPoolConnections() {
    let h = fixture();
    let s = server(&h);
    let query = |q: &str| {
        let v = s.raw().exchange(json!({"op":"query","args":{"Query":q}}));
        assert!(v["result"].is_object(), "{v}")
    };
    query("nevereverfoundinhere");
    let count = || s.status()["open_connections"].as_u64().unwrap();
    let baseline = count();
    query("dashes");
    assert_eq!(count(), baseline + 1);
    query("dashes");
    assert_eq!(count(), baseline + 1)
}
#[test]
fn TestResidentSocketIsNeverVisibleWithBroaderPermissionsThan0600() {
    use std::sync::atomic::AtomicBool;
    let h = fixture();
    let path = socket(&h);
    let ready = AtomicBool::new(false);
    thread::scope(|scope| {
        let monitor = scope.spawn(|| {
            let mut seen = 0;
            while !ready.load(Ordering::Acquire) {
                if let Ok(m) = fs::symlink_metadata(&path) {
                    assert_eq!(m.permissions().mode() & 0o777, 0o600);
                    seen += 1;
                }
                thread::sleep(Duration::from_micros(100));
            }
            seen
        });
        struct Finish<'a>(&'a AtomicBool);
        impl Drop for Finish<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release)
            }
        }
        let finish = Finish(&ready);
        for _ in 0..4 {
            let s = server(&h);
            assert_eq!(s.status()["pid"], s.child.id());
            drop(s);
            assert!(!path.exists())
        }
        drop(finish);
        assert!(monitor.join().unwrap() > 0)
    })
}
fn retire(s: &mut Server, c: Session) {
    assert!(!socket(s.h).exists());
    assert!(s.child.try_wait().unwrap().is_none());
    drop(c);
    until("retired process closes", || {
        s.child
            .try_wait()
            .unwrap()
            .is_some_and(|status| status.success())
    })
}
#[test]
fn TestResidentRetiresWhenConfigChanges() {
    let h = Home::new();
    let mut s = server(&h);
    let mut c = s.client();
    // Finish processing the asynchronous initialized notification before
    // changing the configuration the next connection will see.
    assert!(!c.list().is_empty());
    let mut other = s.raw();
    h.config("[features]\nvector=false\n");
    let err = other.exchange(json!({"op":"connect","db_path":h.db()}));
    assert_eq!(err["error"], "resident retired; request not run");
    let v = c.exchange(rpc(
        4,
        "roca_store",
        json!({"layer":"discovery","content":"refuse me"}),
    ));
    assert_eq!(v["error"]["code"], -32000);
    assert_eq!(count(&h.ops(), "SELECT count(*) FROM memories"), 0);
    retire(&mut s, c)
}
#[test]
fn TestRetiredResidentRefusesQueuedRequestsUntilClientCloses() {
    let h = fixture();
    let mut s = server(&h);
    let mut c = s.client();
    h.config("[features]\nvector=false\n");
    for id in [2, 3] {
        c.send(&json!({"jsonrpc":"2.0","id":id,"method":"tools/list"}))
    }
    for id in [2, 3] {
        let r = c.receive();
        assert_eq!(r["id"], id);
        assert_eq!(
            r["error"],
            json!({"code":-32000,"message":"resident retired; request not run"})
        )
    }
    retire(&mut s, c)
}
