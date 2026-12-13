use super::*;
#[test]
fn merge_and_cancel() {
    let names = ["east".into()];
    let sets = [
        json!({"columns":["id"],"rows":[{"id":42}]}),
        json!({"columns":["title"],"rows":[{"title":"blue"}]}),
    ];
    let report = gather(&names, &sets, || false).unwrap();
    assert_eq!(report["columns"], json!(["origin", "id", "title"]));
    assert_eq!(
        report["rows"][1],
        json!({"origin":"east","id":null,"title":"blue"})
    );
    assert_eq!(
        gather(&names, &sets, || true).unwrap_err().1,
        "context canceled"
    );
    for columns in [json!(["Origin"]), json!(["a", "A"])] {
        assert!(gather(&[], &[json!({"columns":columns})], || false).is_err());
    }
}
