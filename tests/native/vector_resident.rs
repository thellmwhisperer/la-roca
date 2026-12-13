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
