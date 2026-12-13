#![allow(non_snake_case)]
use super::*;
use std::thread;
fn batch(t: &str) -> Batch {
    Batch {
        when: t.into(),
        kind: "notes".into(),
        texts: vec![t.into()],
        positions: vec![Some(0)],
    }
}
fn short() -> Queue {
    Queue {
        stall: Duration::from_millis(250),
        gather: Duration::from_millis(20),
    }
}
fn ready(tx: &Sender<Event>) -> Receiver<Vectors> {
    let (reply, result) = channel();
    tx.send(Event::Ready(0, batch("ready"), reply)).unwrap();
    result
}
#[test]
fn TestEmbeddingSchedulerMergesDatabaseHeadsNewestFirst() {
    let mut inputs = vec![];
    let out = run(
        &[json!(["2026", "2024"]), json!(["2025"])],
        |v, j| {
            for t in items(v) {
                j.send(batch(s(t)))?;
            }
            Ok([0; 7])
        },
        |_, b| {
            inputs.push(b.when);
            Ok(vec![])
        },
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(out.len(), 2);
    assert_eq!(inputs, ["2026", "2025", "2024"]);
}

#[test]
fn TestEmbeddingSchedulerFailsWhenAJobNeverProducesWork() {
    let (tx, rx) = channel();
    let output = ready(&tx);
    Job(1, tx.clone()).finish(Ok([0; 7]));
    let err = short()
        .run(
            rx,
            &[V::Null, V::Null, V::Null],
            |_, _| Ok(vec![]),
            |_| Ok(()),
        )
        .unwrap_err();
    assert!(err.to_string().contains("stalled"));
    output.recv().unwrap();
}

#[test]
fn TestEmbeddingSchedulerAllowsAProgressingUnchangedScan() {
    let (tx, rx) = channel();
    let handle = thread::spawn(move || {
        let job = Job(0, tx);
        for _ in 0..7 {
            thread::sleep(Duration::from_millis(50));
            job.pulse().unwrap();
        }
        job.finish(Ok([7, 0, 0, 0, 7, 7, 7]));
    });
    let stats = short()
        .run(
            rx,
            &[V::Null],
            |_, _| panic!("unexpected reembedding"),
            |_| Ok(()),
        )
        .unwrap();
    handle.join().unwrap();
    assert_eq!(stats[0][4], 7);
}

#[test]
fn TestEmbeddingSchedulerEmbedsReadyWorkWithoutWaitingForeverForAPeer() {
    let (tx, rx) = channel();
    let output = ready(&tx);
    let run = thread::spawn(move || {
        short()
            .run(
                rx,
                &[V::Null, V::Null],
                |_, b| {
                    assert_eq!(b.texts, ["ready"]);
                    Ok(vec![vec![1.]])
                },
                |_| Ok(()),
            )
            .unwrap()
    });
    assert_eq!(
        output.recv_timeout(Duration::from_millis(500)).unwrap(),
        [vec![1.]]
    );
    for i in 0..2 {
        Job(i, tx.clone()).finish(Ok([0; 7]))
    }
    assert_eq!(run.join().unwrap().len(), 2);
}

#[test]
fn TestEmbeddingSchedulerCompletionDoesNotBlockAfterCancellation() {
    let (tx, rx) = channel();
    let output = ready(&tx);
    let res = short().run(rx, &[V::Null], |_, _| Err("cancelled".into()), |_| Ok(()));
    assert!(res.is_err());
    assert!(output.recv().is_err());
    let (done, wait) = channel();
    thread::spawn(move || {
        Job(0, tx).finish(Ok([0; 7]));
        done.send(()).unwrap()
    });
    wait.recv_timeout(Duration::from_secs(1)).unwrap();
}

#[test]
fn TestEmbeddingSchedulerStopsWhenDatabaseClearFails() {
    let (tx, rx) = channel();
    let output = ready(&tx);
    let mut active = vec![];
    let error = short()
        .run(
            rx,
            &[json!({"plugin":"ops"})],
            |_, _| Ok(vec![]),
            |name| {
                active.push(name.to_owned());
                if name.is_empty() {
                    return Err("disk full".into());
                }
                Ok(())
            },
        )
        .unwrap_err();
    assert_eq!(active, ["ops", ""]);
    assert!(
        error
            .to_string()
            .contains("clear current vector database: disk full")
    );
    assert!(output.recv().is_err())
}
