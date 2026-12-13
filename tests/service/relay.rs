#![allow(non_snake_case)]
use super::*;
fn pair() -> (Stream, Stream) {
    let (a, b) = UnixStream::pair().unwrap();
    let stream = |s: UnixStream| {
        s.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
        BufReader::new(s)
    };
    (stream(a), stream(b))
}
struct Proxy {
    tx: mpsc::Sender<Stream>,
    agent: Stream,
    worker: thread::JoinHandle<Result<()>>,
}
fn proxy() -> Proxy {
    let (input, agent) = pair();
    let (tx, rx) = mpsc::channel::<Stream>();
    let output = input.get_ref().try_clone().unwrap();
    let worker = thread::spawn(move || {
        forward(input, output, || {
            rx.recv_timeout(Duration::from_secs(5)).map_err(err)
        })
    });
    Proxy { tx, agent, worker }
}
fn post(stream: &Stream, v: Value) {
    send(stream, &v).unwrap()
}
fn get(stream: &mut Stream) -> Value {
    read(stream).unwrap()
}
fn result(id: i32, answer: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":{"answered":answer}})
}
fn request(id: i32) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":if matches!(id,4|6){"tools/list"}else{"tools/call"}})
}
fn cancel(id: i32) -> Value {
    json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}})
}
impl Proxy {
    fn accept(&self) -> Stream {
        let (a, b) = pair();
        self.tx.send(a).unwrap();
        b
    }
    fn close(self) {
        self.agent.get_ref().shutdown(Shutdown::Write).unwrap();
        self.worker.join().unwrap().unwrap()
    }
    fn started_request(&mut self, id: i32) -> Stream {
        let mut first = self.handshake(true);
        post(&self.agent, request(id));
        assert_eq!(get(&mut first), request(id));
        first
    }
    fn handshake(&mut self, first: bool) -> Stream {
        let mut peer = self.accept();
        let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize"});
        let ready = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        if first {
            post(&self.agent, init.clone())
        }
        assert_eq!(get(&mut peer), init);
        post(&peer, result(1, "hello"));
        if first {
            assert_eq!(get(&mut self.agent), result(1, "hello"));
            post(&self.agent, ready.clone())
        }
        assert_eq!(get(&mut peer), ready);
        peer
    }
}
#[test]
fn TestProxyForwardsCancellationAndEOFWhileRequestIsPending() {
    let p = proxy();
    let mut peer = p.accept();
    post(&p.agent, request(1));
    post(&p.agent, cancel(1));
    assert_eq!(get(&mut peer), request(1));
    assert_eq!(get(&mut peer), cancel(1));
    p.agent.get_ref().shutdown(Shutdown::Write).unwrap();
    assert_eq!(peer.read_line(&mut String::new()).unwrap(), 0);
    drop(peer);
    p.worker.join().unwrap().unwrap()
}
#[test]
fn TestProxyReconnectsWithoutReplayingAnUncertainWrite() {
    let mut p = proxy();
    let first = p.started_request(2);
    drop(first);
    let v = get(&mut p.agent);
    assert_eq!(v["id"], 2);
    assert_eq!(
        v["error"]["message"],
        "resident disconnected; request outcome is unknown"
    );
    post(&p.agent, request(4));
    let mut second = p.handshake(false);
    assert_eq!(get(&mut second), request(4));
    post(&second, result(4, "second"));
    assert_eq!(get(&mut p.agent), result(4, "second"));
    p.close()
}
fn refusal(id: i32) -> Value {
    protocol_error(&json!(id), -32000, "resident retired; request not run")
}
#[test]
fn TestProxyResendsARequestARetiredResidentRefused() {
    let mut p = proxy();
    let first = p.started_request(2);
    post(&first, refusal(2));
    let mut next = p.handshake(false);
    assert_eq!(get(&mut next), request(2));
    post(&next, result(2, "new"));
    assert_eq!(get(&mut p.agent), result(2, "new"));
    p.close()
}
#[test]
fn TestProxyUnavailableStartupReturnsWithoutRetryingForever() {
    let input = io::Cursor::new(request(1).to_string());
    let mut attempts = 0;
    let start = Instant::now();
    let err = forward(input, io::sink(), || {
        attempts += 1;
        Err("resident is not running".into())
    })
    .unwrap_err();
    assert_eq!(err, "resident is not running");
    assert_eq!(attempts, 1);
    assert!(start.elapsed() < Duration::from_millis(500))
}
#[test]
fn TestProxyDrainsPendingRequestsBeforeReplayingRetiredRefusals() {
    for disconnect in [false, true] {
        let mut p = proxy();
        let mut first = p.handshake(true);
        for id in 2..=4 {
            post(&p.agent, request(id))
        }
        for id in 2..=4 {
            assert_eq!(get(&mut first), request(id))
        }
        post(&first, refusal(3));
        let draining = json!({"jsonrpc":"2.0","method":"test/draining"});
        post(&first, draining.clone());
        assert_eq!(get(&mut p.agent), draining);
        let queued = [request(5), cancel(5), request(6)];
        for req in queued.clone() {
            post(&p.agent, req)
        }
        post(&first, refusal(4));
        if disconnect {
            drop(first)
        } else {
            post(&first, result(2, "old"));
            assert_eq!(first.read_line(&mut String::new()).unwrap(), 0)
        }
        let old = get(&mut p.agent);
        if disconnect {
            assert_eq!(old, protocol_error(&json!(2), -32000, DISCONNECTED))
        } else {
            assert_eq!(old, result(2, "old"))
        }
        let mut next = p.handshake(false);
        for msg in [request(3), request(4)].into_iter().chain(queued) {
            assert_eq!(get(&mut next), msg);
            if let Some(id) = msg["id"].as_i64() {
                post(&next, result(id as i32, "new"))
            }
        }
        for id in 3..=6 {
            assert_eq!(get(&mut p.agent), result(id, "new"))
        }
        p.close()
    }
}
