use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    process::Child,
    thread,
    time::{Duration, Instant},
};
pub(super) fn until(why: &str, test: impl FnMut() -> bool) {
    until_within(why, Duration::from_secs(15), test)
}
fn until_within(why: &str, limit: Duration, mut test: impl FnMut() -> bool) {
    let start = Instant::now();
    while !test() {
        assert!(start.elapsed() < limit, "timed out: {why}");
        thread::sleep(Duration::from_millis(10))
    }
}
fn fixture() -> Home {
    let h = Home::new();
    h.ops().execute_batch("INSERT INTO memories(layer,content,origin) VALUES('project','the team hates long dashes in the generated text','agent'),('discovery','adoption compares structure, never the text of the DDL','agent')").unwrap();
    h
}
struct Server<'a> {
    h: &'a Home,
    child: Child,
}
impl Drop for Server<'_> {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            // SAFETY: the PID belongs to this test's unreaped process.
            unsafe {
                libc::kill(self.child.id() as i32, libc::SIGTERM);
            }
            for _ in 0..100 {
                if self.child.try_wait().ok().flatten().is_some() {
                    return;
                }
                thread::sleep(Duration::from_millis(10))
            }
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}
fn socket(h: &Home) -> PathBuf {
    h.socket("resident/r.sock")
}
fn server(h: &Home) -> Server<'_> {
    server_with(h, &[])
}
fn server_with<'a>(h: &'a Home, vars: &[(&str, &str)]) -> Server<'a> {
    fs::set_permissions(&h.0, fs::Permissions::from_mode(0o700)).unwrap();
    let mut cmd = h.cmd(&["mcp", "serve", "--resident"]);
    for (key, value) in vars {
        cmd.env(key, value);
    }
    let child = cmd
        .stdout(Stdio::null())
        .stderr(fs::File::create(h.path("stderr")).unwrap())
        .spawn()
        .unwrap();
    let mut server = Server { h, child };
    until("resident socket", || {
        if let Some(status) = server.child.try_wait().unwrap() {
            panic!("resident exited {status}: {}", server.stderr())
        }
        socket(h).exists() && UnixStream::connect(socket(h)).is_ok()
    });
    server
}
struct Session(BufReader<UnixStream>);
impl Server<'_> {
    fn stderr(&self) -> String {
        fs::read_to_string(self.h.path("stderr")).unwrap()
    }
    fn raw(&self) -> Session {
        let conn = UnixStream::connect(socket(self.h)).unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(16)))
            .unwrap();
        Session(BufReader::new(conn))
    }
    fn session(&self, agent: &str, ro: bool) -> Session {
        let mut c = self.raw();
        let response = c.exchange(json!({"op":"connect","db_path":self.h.db(),"read_only":ro}));
        assert_eq!(response, json!({"result":{}}));
        let v = c.initialize(agent);
        assert!(v["serverInfo"].is_object(), "{v}");
        c.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        c
    }
    fn client(&self) -> Session {
        self.session("claude-code", false)
    }
    fn status(&self) -> V {
        self.raw().exchange(json!({"op":"status"}))["result"].clone()
    }
    fn logs(&self) -> Vec<V> {
        let mut files: Vec<_> = fs::read_dir(self.h.data("logs"))
            .unwrap()
            .map(|p| p.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("executions-")
            })
            .collect();
        files.sort();
        let mut entries = vec![];
        for f in files {
            for line in fs::read_to_string(f).unwrap().lines() {
                let v: V = serde_json::from_str(line).unwrap();
                if v["source"] == "mcp" {
                    entries.push(v)
                }
            }
        }
        entries
    }
}
fn init(agent: &str) -> V {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":agent,"version":"2.1.0"}}})
}
pub(super) fn rpc(id: i64, name: &str, args: V) -> V {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})
}
impl Session {
    fn send(&mut self, req: &V) {
        writeln!(self.0.get_mut(), "{req}").unwrap()
    }
    fn receive(&mut self) -> V {
        let mut s = String::new();
        assert_ne!(self.0.read_line(&mut s).unwrap(), 0, "socket closed");
        serde_json::from_str(&s).unwrap()
    }
    fn exchange(&mut self, req: V) -> V {
        self.send(&req);
        self.receive()
    }
    fn initialize(&mut self, name: &str) -> V {
        let v = self.exchange(init(name));
        assert_eq!(v["id"], 1);
        v["result"].clone()
    }
    fn list(&mut self) -> Vec<V> {
        let v = self.exchange(json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}));
        v["result"]["tools"].as_array().unwrap().clone()
    }
    fn schema(&mut self, name: &str) -> V {
        self.list().iter().find(|v| v["name"] == name).unwrap()["inputSchema"].clone()
    }
    fn invoke(&mut self, name: &str, args: V, failed: bool) -> V {
        let v = self.exchange(rpc(3, name, args));
        assert_eq!(v["id"], 3);
        let r = &v["result"];
        assert!(r["content"][0]["text"].is_string(), "{v}");
        assert_eq!(r["isError"] == true, failed, "{v}");
        r.clone()
    }
    fn call(&mut self, name: &str, args: V) -> V {
        self.invoke(name, args, false)
    }
    fn error(&mut self, name: &str, args: V) -> String {
        render(&self.invoke(name, args, true)).to_owned()
    }
    fn select(&mut self, sql: &str) -> V {
        self.call("roca_exec", json!({"sql":sql}))
    }
}
pub(super) fn render(v: &V) -> &str {
    v["content"][0]["text"].as_str().unwrap()
}
fn no_structured(v: &V) {
    assert!(v.get("structuredContent").is_none());
    let wire = v.to_string();
    for k in ["\"rows\":", "\"columns\":"] {
        assert!(!wire.contains(k), "{wire}")
    }
}
fn names(tools: &[V]) -> Vec<&str> {
    tools.iter().map(|t| t["name"].as_str().unwrap()).collect()
}
#[test]
fn TestDiscoveryReturnsExactlyTheDecidedSurface() {
    let h = fixture();
    let s = server(&h);
    let tools = s.client().list();
    for tool in &tools {
        assert!(!tool["description"].as_str().unwrap().is_empty());
        assert!(tool["inputSchema"].is_object());
        assert!(tool.get("outputSchema").is_none())
    }
    assert_eq!(
        names(&tools),
        [
            "roca_exec",
            "roca_handoff_latest",
            "roca_health",
            "roca_pill_show",
            "roca_query",
            "roca_store"
        ]
    )
}
#[test]
fn TestTheExecToolTakesOnlySQLAndTheCLIsTextBudget() {
    let h = fixture();
    let s = server(&h);
    let schema = s.client().schema("roca_exec");
    let mut keys: Vec<_> = schema["properties"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    keys.sort();
    assert_eq!(keys, ["max_chars", "sql"]);
    assert_eq!(schema["required"], json!(["sql"]));
    assert_eq!(schema["additionalProperties"], false);
    assert!(
        !schema["properties"]["max_chars"]["description"]
            .as_str()
            .unwrap()
            .contains("default=")
    )
}
#[test]
fn TestNoWithdrawnToolComesBackThroughTheBackDoor() {
    let h = fixture();
    let s = server(&h);
    let mut c = s.client();
    let tools = c.list();
    for name in [
        "roca_list_runs",
        "roca_inbox",
        "roca_proposals",
        "roca_video",
        "roca_vision",
    ] {
        assert!(!names(&tools).contains(&name));
        assert_eq!(c.exchange(rpc(3, name, json!({})))["error"]["code"], -32602)
    }
}
#[test]
fn TestTheHandshakeAnnouncesTheProductAndItsVersion() {
    let h = fixture();
    let s = server(&h);
    let init = s.raw().initialize("codex");
    assert_eq!(init["serverInfo"]["name"], "roca");
    assert_eq!(init["serverInfo"]["version"], s.status()["version"]);
    assert!(!init["serverInfo"]["version"].as_str().unwrap().is_empty());
    assert_eq!(init["protocolVersion"], "2025-06-18");
    has(
        init["instructions"].as_str().unwrap(),
        &[
            "Search with roca_vector_query (fast, semantic)",
            "roca_query",
            "roca_store",
        ],
    )
}
#[test]
fn TestTheExecToolRunsTheSameValidatedSelectAsTheService() {
    let h = fixture();
    let s = server(&h);
    let sql = "SELECT content FROM plugin_roca_ops.memories ORDER BY id LIMIT 1";
    let direct = h.json(&["exec", sql, "--max-chars", "12"]);
    let r = s
        .client()
        .call("roca_exec", json!({"sql":sql,"max_chars":12}));
    has(
        render(&r),
        &[
            direct["sql"].as_str().unwrap(),
            direct["rows"][0]["content"].as_str().unwrap(),
            "…",
        ],
    );
    no_structured(&r)
}
#[test]
fn TestTheSameQuestionThroughThePlugAndThroughTheServiceIsTheSameAnswer() {
    let h = fixture();
    let s = server(&h);
    let q = "how many memories are there";
    let v = h.json(&["query", q]);
    let r = s.client().call("roca_query", json!({"query":q}));
    assert_eq!(r["_meta"]["question"], v["question"]);
    assert_eq!(r["_meta"]["row_count"], v["row_count"]);
    assert_eq!(r["_meta"]["engines"], v["engines"]);
    for hit in v["hits"].as_array().unwrap() {
        has(render(&r), &[hit["source"].as_str().unwrap()])
    }
    assert!(!render(&r).is_empty())
}
#[test]
fn TestEveryToolCallWritesACredentialFreeAuditRecord() {
    let h = fixture();
    let s = server(&h);
    s.client().select("SELECT 'token=private-value' AS text");
    let logs = s.logs();
    assert_eq!(logs.len(), 1);
    let row = &logs[0];
    assert_eq!(row["tool"], "roca_exec");
    assert_eq!(row["ok"], true);
    assert_eq!(row["row_count"], 1);
    assert!(row["duration_ms"].is_number());
    assert!(!row.to_string().contains("private-value"))
}
#[test]
fn TestMalformedToolCallIsAuditedAsAFailure() {
    let h = fixture();
    let s = server(&h);
    s.client().error("roca_query", json!({}));
    let log = s.logs();
    assert_eq!(log[0]["tool"], "roca_query");
    assert_eq!(log[0]["ok"], false)
}
#[test]
fn TestTheExecToolHonorsTheQueryTimeLimit() {
    let h = fixture();
    h.config("[features]\nroca_ops=true\n[query]\ntimeout_ms=10");
    let s = server(&h);
    let mut c = s.client();
    let t = Instant::now();
    let e=c.error("roca_exec",json!({"sql":"WITH RECURSIVE costly(n) AS(SELECT 1 UNION ALL SELECT n+1 FROM costly WHERE n<100000000) SELECT sum(n) FROM costly"}));
    has(&e, &["the validated SQL exceeded the time limit after"]);
    assert!(t.elapsed() < Duration::from_secs(1))
}
#[test]
fn TestTheExecToolRefusesAWriteWithTheGatesVerdict() {
    let h = fixture();
    let sql = "DELETE FROM memories";
    let direct = h.bad(&["exec", sql]);
    let s = server(&h);
    let e = s.client().error("roca_exec", json!({"sql":sql}));
    for message in [direct, e] {
        has(
            &message,
            &["Only SELECT statements are allowed", "correlation_id"],
        )
    }
    assert_eq!(count(&h.ops(), "SELECT COUNT(*) FROM memories"), 2)
}
#[test]
fn TestTheExecToolNeverCarriesTheDatabasePath() {
    let h = fixture();
    let s = server(&h);
    let mut c = s.client();
    let path = h.db();
    let path = path.to_str().unwrap();
    assert!(
        !render(&c.select("SELECT content FROM plugin_roca_ops.memories LIMIT 1")).contains(path)
    );
    for sql in [
        "SELECT file FROM pragma_database_list".to_string(),
        format!("SELECT * FROM {path}"),
    ] {
        assert!(!c.error("roca_exec", json!({"sql":sql})).contains(path))
    }
}
#[test]
fn TestMCPToolErrorsMustNotCarryTheDatabasePath() {
    let h = fixture();
    let s = server(&h);
    let e = s
        .client()
        .error("roca_exec", json!({"sql":"SELECT * FROM nowhere"}));
    assert!(!e.contains(h.db().to_str().unwrap()));
    has(&e, &["nowhere"])
}
#[test]
fn TestPlugStripsThePathThatTheServiceStillCarries() {
    let h = fixture();
    let s = server(&h);
    let e = s.session("claude-code", true).error(
        "roca_store",
        json!({"layer":"discovery","content":"should be refused"}),
    );
    assert!(!e.contains(h.db().to_str().unwrap()));
    has(&e, &["read-only"])
}
#[test]
fn TestWritingThroughThePlugIsWritingThroughTheProduct() {
    let h = fixture();
    let s = server(&h);
    let mut c = s.client();
    let args = json!({"layer":"discovery","content":"written from a shell-less agent"});
    let first = c.call("roca_store", args.clone());
    let second = c.call("roca_store", args);
    assert_eq!(second["_meta"]["skipped_duplicate"], true);
    assert_eq!(second["_meta"]["duplicate_source"], "claude");
    assert_eq!(first["_meta"]["id"], second["_meta"]["id"]);
    has(
        &c.error(
            "roca_store",
            json!({"layer":"nonsense","content":"this layer is not registered"}),
        ),
        &[
            "layer \"nonsense\" is not registered",
            "registered layers:",
            "discovery",
        ],
    );
    assert_eq!(
        count(
            &h.ops(),
            "SELECT count(*) FROM memories WHERE content='written from a shell-less agent' AND source_agent='claude' AND source_model='unknown' AND source_surface='mcp'"
        ),
        1
    )
}
#[test]
fn TestMCPHandoffAcceptsSessionAliasesAndRefusesAWorkerNote() {
    let h = fixture();
    let s = server(&h);
    for (client, agent, accept) in [
        ("claude-code", "claude", true),
        ("claude-desktop", "claude", true),
        ("cowork", "claude", true),
        ("Claude Code", "claude", true),
        ("claude-ai", "claude", true),
        ("codex", "codex", true),
        ("ZCode", "zcode", true),
        (
            "glm-5.2 (codex/slopslint-detector-a1)",
            "glm-5.2 (codex/slopslint-detector-a1)",
            false,
        ),
    ] {
        let mut c = s.session(client, false);
        let args = json!({"layer":"handoff","content":format!("branch: fixture\ndone: recorded by {client}\nstate: stored\nnext: continue")});
        let v = c.invoke("roca_store", args, !accept);
        if accept {
            let id = v["_meta"]["id"].as_i64().unwrap();
            assert_eq!(
                h.ops()
                    .query_row(
                        "SELECT source_agent FROM memories WHERE id=? AND source_surface='mcp'",
                        [id],
                        |r| r.get::<_, String>(0)
                    )
                    .unwrap(),
                agent
            )
        } else {
            has(render(&v), &["handoff refused", agent, "mcp", "agent"])
        }
        let row = s.logs().pop().unwrap();
        assert_eq!(row["agent"], agent);
        assert_eq!(row["surface"], "mcp");
        assert_eq!(row["origin"], "agent");
        assert_eq!(row["ok"], accept)
    }
}
#[test]
fn TestHealthThroughThePlugIsTheSameDiagnosis() {
    let h = fixture();
    let direct = h.json(&["health"]);
    let s = server(&h);
    let v = s.client().call("roca_health", json!({}));
    has(
        render(&v),
        &[
            &format!("health: {}", direct["status"].as_str().unwrap()),
            "rows[",
        ],
    );
    for name in direct["checks"].as_object().unwrap().keys() {
        assert!(render(&v).contains(name))
    }
}
#[test]
fn TestReadOnlyModeIsRefusedThroughThePlugToo() {
    let h = fixture();
    let s = server_with(&h, &[("ROCA_READ_ONLY", "1")]);
    let e = s.client().error(
        "roca_store",
        json!({"layer":"discovery","content":"this must not land"}),
    );
    has(&e, &["read-only"]);
    assert_eq!(
        count(
            &h.ops(),
            "SELECT count(*) FROM memories WHERE content='this must not land'"
        ),
        0
    )
}
#[test]
fn TestSearchToolsAcceptQuestionAndLimitAliases() {
    let h = fixture();
    let s = server(&h);
    let v = s.client().call(
        "roca_query",
        json!({"question":"adoption compares structure","limit":3}),
    );
    assert_eq!(v["_meta"]["row_count"], 1);
    has(render(&v), &["adoption"])
}
#[test]
fn TestUnknownPillThroughMCPListsKnownSlugsAndWorkingDirectoryScope() {
    let h = fixture();
    let s = server(&h);
    let mut c = s.client();
    c.call("roca_store",json!({"layer":"pill","content":"build instructions","project":"demo","metadata":{"pill_slug":"build"}}));
    let e = c.error("roca_pill_show", json!({"slug":"missing"}));
    has(
        &e,
        &[
            "known slugs:",
            "build",
            "project scope came from the working directory",
        ],
    )
}
#[test]
fn TestStoreRefusalNamesAcceptedLayers() {
    let h = fixture();
    let s = server(&h);
    let e = s.session("unknown", false).error(
        "roca_store",
        json!({"layer":"handoff","content":"token refresh done"}),
    );
    has(&e, &["accepted layers for this surface", "layer=discovery"])
}
#[test]
fn TestStoreSchemaRefusalsNameAcceptedLayers() {
    let h = fixture();
    let s = server(&h);
    let mut c = s.client();
    for args in [
        json!({"content":"found that X"}),
        json!({"layer":"discovery"}),
        json!({}),
    ] {
        let e = c.error("roca_store", args);
        has(
            &e,
            &[
                "accepted layers for this surface",
                "layer=discovery content=\"found that X\"",
            ],
        )
    }
}
#[test]
fn TestTheServerKeepsNoStateBetweenSessions() {
    let h = fixture();
    let s = server(&h);
    let req = || {
        s.client()
            .call("roca_query", json!({"query":"adoption compares structure"}))
    };
    let first = req();
    let second = req();
    assert_eq!(first["_meta"], second["_meta"]);
    let body = |v: &V| {
        render(v)
            .lines()
            .filter(|l| !l.starts_with("route ") && !l.starts_with("search "))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert!(!body(&first).is_empty());
    assert_eq!(body(&first), body(&second))
}

#[test]
fn TestStoreMetadataUsesNumericOpsIDsAndAcceptsStringSupersedes() {
    let h = Home::new();
    let s = server(&h);
    let mut c = s.client();
    let id = c.call(
        "roca_store",
        json!({"layer":"discovery","content":"ops identifier through the plug"}),
    )["_meta"]["id"]
        .as_i64()
        .unwrap();
    assert!((1..1 << 53).contains(&id));
    assert!(
        render(&c.select("SELECT id FROM plugin_roca_ops.memories LIMIT 1"))
            .contains(&id.to_string())
    );
    let second=c.call("roca_store",json!({"layer":"discovery","content":"ops identifier replacement through the plug","supersedes":id.to_string()}));
    assert_ne!(second["_meta"]["id"].as_i64().unwrap(), id);
    assert_eq!(
        count(
            &h.ops(),
            &format!("SELECT count(*) FROM memories WHERE supersedes={id}")
        ),
        1
    );
    assert!(
        c.error(
            "roca_store",
            json!({"layer":"discovery","content":"numeric supersedes still works","supersedes":42})
        )
        .contains("42")
    )
}
#[test]
fn TestStoreSupersedesSchemaAdvertisesAString() {
    let h = fixture();
    let s = server(&h);
    let schema = s.client().schema("roca_store");
    let ty = &schema["properties"]["supersedes"]["type"];
    assert!(ty == "string" || ty.as_array().is_some_and(|a| a.contains(&json!("string"))))
}
fn check_toon(r: &V) {
    assert!(!render(r).trim_start().starts_with(['{', '[']));
    no_structured(r)
}
#[test]
fn TestRowShapedResultsRenderAsTOONNotAJSONDump() {
    let h = fixture();
    let s = server(&h);
    let r = s.client().select(
        "SELECT layer, COUNT(*) AS n FROM plugin_roca_ops.memories GROUP BY layer ORDER BY layer",
    );
    has(render(&r), &["rows[2]{layer,n,database}:", "rows ·"]);
    check_toon(&r)
}
#[test]
fn TestHealthThroughThePlugRendersTheStatusAndCheckTable() {
    let h = fixture();
    let s = server(&h);
    let r = s.client().call("roca_health", json!({}));
    assert!(render(&r).starts_with("health: "));
    has(render(&r), &["rows[", "{status,check,count,summary}"]);
    check_toon(&r)
}
#[test]
fn TestAWideResultBudgetsTOONAndShipsNoRowsEnvelope() {
    let h = fixture();
    let wide = "abcdefghij".repeat(250);
    let db = h.ops();
    for i in 0..40 {
        db.execute(
            "INSERT INTO memories(layer,content,origin) VALUES('discovery',?,'agent')",
            [format!("{wide} {i}")],
        )
        .unwrap();
    }
    drop(db);
    let s = server(&h);
    let mut c = s.client();
    for budget in [48, 3000] {
        let r=c.call("roca_exec",json!({"sql":"SELECT 'memory' AS source, id, content AS text FROM plugin_roca_ops.memories","max_chars":budget}));
        check_toon(&r);
        has(render(&r), &["rows["]);
        if budget == 48 {
            assert!(render(&r).contains('…') && !render(&r).contains(&wide[..50]))
        } else {
            assert!(render(&r).contains(&wide[..900]))
        }
    }
}
#[test]
fn TestAuditAppendFailureWarnsOnceWithoutFailingCalls() {
    let h = fixture();
    let s = server(&h);
    let mut c = s.client();
    fs::remove_dir_all(h.data("logs")).unwrap();
    h.write(".roca/logs", "not a directory");
    for _ in 0..2 {
        c.select("SELECT 1");
    }
    assert_eq!(s.stderr().matches("warning:").count(), 1)
}
#[test]
fn TestAuditDoesNotRecreateARemovedLogDirectory() {
    let h = fixture();
    let s = server(&h);
    let mut c = s.client();
    fs::remove_dir_all(h.data("logs")).unwrap();
    c.select("SELECT 1");
    assert!(!h.data("logs").exists())
}
#[path = "companion.rs"]
mod companion;
#[path = "playground.rs"]
mod playground;
#[path = "resident.rs"]
mod resident;
#[path = "vectors.rs"]
mod vectors;
pub(super) use vectors::StdioSession;
pub(super) fn owned_resident(h: &Home) -> impl Drop + '_ {
    server(h)
}
