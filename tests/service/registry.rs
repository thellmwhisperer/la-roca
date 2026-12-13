#![allow(non_snake_case)]
use super::*;
#[test]
fn TestLoadVectorRegistryAcceptsSchemaOneHomes() {
    let home = crate::port_lab::Lab::new();
    let first = json!({"plugin":"synthetic","database":"records","path":"records.db","alias":"synthetic_records","tables":[{"name":"records","id_column":"id","text_columns":["value"]}]});
    let legacy = json!({"schema":1,"databases":[first]});
    let path = home.put("vector-registry.json", legacy.to_string());
    let dbs = registry(&path).unwrap();
    assert_eq!(dbs, vec![first]);
    assert_eq!(owner(&dbs[0]), "synthetic/records");
    assert_eq!(dbs[0]["tables"][0]["text_columns"], json!(["value"]));
    let mut invalid = legacy;
    invalid["databases"][0]["path"] = json!("/outside.db");
    fs::write(&path, invalid.to_string()).unwrap();
    assert!(registry(&path).unwrap_err().contains("unsafe path"))
}
