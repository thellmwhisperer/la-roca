use super::*;
fn run(h: &Home, requests: &[Value]) -> Vec<Value> {
    let mut input = String::new();
    for req in requests {
        input += &req.to_string();
        input.push('\n');
    }
    let out = success(&h.input(&["_vector-reader"], &input));
    let replies = out.lines().map(parse).collect::<Vec<_>>();
    assert_eq!(replies.len(), requests.len());
    replies
}
#[test]
fn TestDoctorAndVectorReaderSurviveMissingMachineColumns() {
    let h = Home::ready();
    let drop_columns = || {
        for table in ["sessions", "exchanges", "thinking_blocks", "tool_uses"] {
            h.sql(CORE, &format!("ALTER TABLE {table} DROP COLUMN machine"));
        }
    };
    drop_columns();
    lacks(&h.ok(&["doctor"]), &["requires adoption"]);
    drop_columns();
    let items = run(&h, &[json!({"sql":"SELECT 1 AS ok"})]);
    lacks(&items[0].to_string(), &["requires adoption"]);
    assert_eq!(items[0]["result"]["rows"][0]["ok"], 1, "{}", items[0]);
}
#[test]
fn TestVectorReaderReadsDeclaredColumnTypeThroughMetadataOperation() {
    let h = Home::ready();
    let items = run(
        &h,
        &[
            json!({"column_type":{"database":"plugin_roca_corpus","table":"sessions","column":"session_id"}}),
        ],
    );
    assert_eq!(items[0]["result"]["type"], "TEXT", "{}", items[0]);
}
const WIDE: &str =
    "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<1501) SELECT x FROM n";
const SLOW: &str = "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<100000000) SELECT sum(x) FROM n";
fn assert_page(reply: &Value, col: &str, length: usize, first: usize) {
    let rows = reply["result"]["rows"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    assert_eq!(rows.len(), length, "error: {}", reply["error"]);
    for (n, row) in rows.iter().enumerate() {
        if first > 0 {
            assert_eq!(row[col], first + n);
        }
    }
}
#[test]
fn TestVectorReaderKeepsGateScopeAndRecoversAfterRejectedRequests() {
    let h = Home::ready();
    h.ok(&[
        "store",
        "--layer",
        "discovery",
        "--content",
        "synthetic reader marker",
        "--origin",
        "agent",
    ]);
    let requests = [
        json!({"scope":true,"databases":"ops"}),
        json!({"scope":true,"databases":"not-installed"}),
        json!({"sql":"DELETE FROM plugin_roca_ops.memories"}),
        json!({"sql":"SELECT content FROM memories"}),
        json!({"sql":"SELECT content FROM plugin_roca_ops.memories WHERE content='synthetic reader marker'"}),
        json!({"sql":SLOW,"timeout_ms":1}),
        json!({"sql":"SELECT 42 AS answer"}),
        json!({"cursor":"bad","sql":"DELETE FROM plugin_roca_ops.memories"}),
        json!({"cursor":"hidden","sql":"SELECT name FROM sqlite_master"}),
        json!({"cursor":"sweep","sql":WIDE}),
        json!({"cursor":"sweep"}),
        json!({"cursor":"sweep"}),
        json!({"cursor":"sweep"}),
        json!({"sql":WIDE}),
    ];
    let out = run(&h, &requests);
    for (i, v) in out.iter().enumerate() {
        let rejected = matches!(i, 1 | 2 | 3 | 5 | 7 | 8);
        assert_eq!(
            v["error"].as_str().is_some_and(|e| !e.is_empty()),
            rejected,
            "{i}: {}",
            v["error"]
        );
        match i {
            0 => assert_eq!(v["result"]["databases"], json!(["ops"])),
            4 => {
                assert_page(v, "", 1, 0);
                assert_eq!(v["result"]["rows"][0]["content"], "synthetic reader marker");
            }
            6 => assert_page(v, "answer", 1, 42),
            9..=11 => assert_page(v, "x", 500, (i - 9) * 500 + 1),
            12 => assert_page(v, "x", 1, 1501),
            13 => assert_page(v, "x", 1000, 1),
            _ => {}
        }
    }
}
#[test]
fn TestVectorReaderInterleavesCutoverCursorsAndRequests() {
    let h = Home::new();
    h.file(CONFIG, "[layout]\nserving=\"cutover\"\n");
    h.ok(&["exec", "SELECT 1"]);
    assert!(!h.path(CORE).exists());
    h.sql(OPS,"INSERT INTO memories(layer, content, origin) VALUES('discovery', 'synthetic neighbour', 'agent')");
    h.sql(CORPUS,"WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<1001)
   INSERT INTO sessions(session_id, title) SELECT CAST(x AS TEXT), 'synthetic session ' || x FROM n;
 INSERT INTO exchanges(session_id, exchange_number, human_text)
   SELECT session_id, CAST(session_id AS INTEGER), 'synthetic exchange ' || session_id FROM sessions;");
    let items = run(
        &h,
        &[
            json!({"cursor":"sessions","sql":"SELECT CAST(session_id AS INTEGER) AS position FROM plugin_roca_corpus.sessions ORDER BY position"}),
            json!({"cursor":"exchanges","sql":"SELECT exchange_number AS position FROM plugin_roca_corpus.exchanges ORDER BY position"}),
            json!({"sql":"SELECT content FROM plugin_roca_ops.memories WHERE content='synthetic neighbour'"}),
            json!({"sql":"DELETE FROM plugin_roca_corpus.sessions"}),
            json!({"cursor":"sessions"}),
            json!({"cursor":"exchanges"}),
            json!({"cursor":"sessions"}),
            json!({"cursor":"exchanges"}),
            json!({"sql":SLOW,"timeout_ms":1}),
            json!({"sql":"SELECT COUNT(*) AS position FROM plugin_roca_corpus.sessions"}),
        ],
    );
    for (i, (len, first)) in [
        (500, 1),
        (500, 1),
        (1, 0),
        (0, 0),
        (500, 501),
        (500, 501),
        (1, 1001),
        (1, 1001),
        (0, 0),
        (1, 1001),
    ]
    .into_iter()
    .enumerate()
    {
        let reply = &items[i];
        assert_eq!(
            reply["error"].as_str().is_some_and(|e| !e.is_empty()),
            len == 0,
            "{i}: {}",
            reply["error"]
        );
        assert_page(reply, "position", len, first);
    }
    assert_eq!(
        items[2]["result"]["rows"][0]["content"],
        "synthetic neighbour"
    );
    assert!(!h.path(CORE).exists());
}
