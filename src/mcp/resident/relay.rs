//! Multiplex agent input and replies. Only an explicit refusal from a
//! retiring resident proves that a request is safe to send a second time.
use super::*;
use std::{
    collections::{BTreeMap, VecDeque},
    net::Shutdown,
    sync::mpsc,
};

enum Event {
    Request(Result<Option<Value>>),
    Reply(u64, Result<Value>),
}
struct Peer(Stream);
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.0.get_ref().shutdown(Shutdown::Both);
    }
}
struct Link {
    serial: u64,
    tx: mpsc::SyncSender<Event>,
    peer: Option<Peer>,
    init: Option<Value>,
    ready: Option<Value>,
    pending: BTreeMap<String, Value>,
}
impl Link {
    fn connect(&mut self, mut conn: Stream, replay: bool) -> Result<()> {
        if replay && let Some(init) = &self.init {
            conn.get_ref()
                .set_read_timeout(Some(Duration::from_secs(10)))
                .map_err(err)?;
            send(&conn, init)?;
            read(&mut conn)?;
            if let Some(ready) = &self.ready {
                send(&conn, ready)?
            }
            conn.get_ref().set_read_timeout(None).map_err(err)?;
        }
        let writer = conn.get_ref().try_clone().map_err(err)?;
        self.serial += 1;
        let epoch = self.serial;
        let tx = self.tx.clone();
        thread::spawn(move || {
            loop {
                let result = read(&mut conn);
                let finished = result.is_err();
                if tx.send(Event::Reply(epoch, result)).is_err() || finished {
                    break;
                }
            }
        });
        self.peer = Some(Peer(BufReader::new(writer)));
        Ok(())
    }
    fn disconnect(&mut self, out: &mut impl Write) -> Result<()> {
        self.peer = None;
        for req in std::mem::take(&mut self.pending).into_values() {
            write_frame(&mut *out, &protocol_error(&req["id"], -32000, DISCONNECTED))?;
        }
        out.flush().map_err(err)
    }
}
fn read_input(mut input: impl BufRead, tx: mpsc::SyncSender<Event>) {
    loop {
        let mut line = String::new();
        let result = match input.read_line(&mut line) {
            Err(e) => Err(e.to_string()),
            Ok(0) => Ok(None),
            Ok(_) if line.trim().is_empty() => continue,
            Ok(_) => serde_json::from_str(&line).map(Some).map_err(err),
        };
        let done = !matches!(result, Ok(Some(_)));
        if tx.send(Event::Request(result)).is_err() || done {
            return;
        }
    }
}
pub(super) fn forward(
    input: impl BufRead + Send + 'static,
    mut out: impl Write,
    mut start: impl FnMut() -> Result<Stream>,
) -> Result<()> {
    let (tx, rx) = mpsc::sync_channel(1);
    let agent = tx.clone();
    thread::spawn(move || read_input(input, agent));
    let mut link = Link {
        tx,
        serial: 0,
        peer: None,
        init: None,
        ready: None,
        pending: BTreeMap::new(),
    };
    let mut held = VecDeque::new();
    let mut refused = VecDeque::new();
    let mut eof = false;
    loop {
        if !refused.is_empty() && link.pending.is_empty() {
            link.peer = None;
            refused.append(&mut held);
            held = std::mem::take(&mut refused);
        }
        if eof && held.is_empty() {
            if link.pending.is_empty() {
                return Ok(());
            }
            // Let the server see EOF immediately. Keep the read half alive
            // for agents which pipe a batch and close stdin before reading.
            if let Some(peer) = &link.peer {
                let _ = peer.0.get_ref().shutdown(Shutdown::Write);
            }
        }
        let event = if refused.is_empty() && !held.is_empty() {
            held.pop_front().unwrap()
        } else {
            rx.recv().map_err(err)?
        };
        match event {
            Event::Request(_) if !refused.is_empty() => held.push_back(event),
            Event::Request(Ok(None)) => eof = true,
            Event::Request(Err(e)) => return Err(e),
            Event::Request(Ok(Some(req))) => {
                let method = string(&req["method"]);
                if link.pending.is_empty() && link.peer.as_ref().is_some_and(|p| disconnected(&p.0))
                {
                    link.peer = None;
                }
                if link.peer.is_none() {
                    link.connect(start()?, method != "initialize")?
                }
                match method {
                    "initialize" => link.init = Some(req.clone()),
                    "notifications/initialized" => link.ready = Some(req.clone()),
                    _ => (),
                }
                if !method.is_empty()
                    && let Some(id) = req.get("id")
                {
                    link.pending.insert(id.to_string(), req.clone());
                }
                if send(&link.peer.as_ref().unwrap().0, &req).is_err() {
                    link.disconnect(&mut out)?
                }
            }
            Event::Reply(epoch, _) if epoch != link.serial || link.peer.is_none() => continue,
            Event::Reply(_, Err(_)) => link.disconnect(&mut out)?,
            Event::Reply(_, Ok(v)) => {
                if string(&v["method"]).is_empty()
                    && let Some(id) = v.get("id")
                    && let Some(req) = link.pending.remove(&id.to_string())
                    && v["error"]["message"] == RETIRED
                {
                    refused.push_back(Event::Request(Ok(Some(req))));
                    continue;
                }
                write_frame(&mut out, &v)?;
                out.flush().map_err(err)?;
            }
        }
    }
}

#[cfg(all(test, unix))]
#[path = "../../../tests/service/relay.rs"]
mod tests;
