use super::*;
// Executable scenarios from features/store, excluding @journey.
const LEGACY: &str = "[features]\nplugins = true\nroca_ops = false\ncron = true\nvector = false\n";
fn legacy() -> Home {
    let h = Home::new();
    h.config(LEGACY);
    h
}
fn store(h: &Home, layer: &str, content: &str) -> i64 {
    h.json(&[
        "store",
        "--layer",
        layer,
        "--content",
        content,
        "--db-path",
        h.db().to_str().unwrap(),
    ])["id"]
        .as_i64()
        .unwrap()
}
fn configure(h: &Home, from: &str, to: &str) {
    let cfg = fs::read_to_string(h.data("config.toml")).unwrap();
    assert!(cfg.contains(from), "{cfg}");
    h.config(&cfg.replacen(from, to, 1))
}
fn cutover(h: &Home) {
    h.config(&format!(
        "{}\n[layout]\nserving = \"cutover\"\n",
        fs::read_to_string(h.data("config.toml")).unwrap()
    ))
}
fn bootstrap_and_backup() {
    let h = Home::empty();
    let message = h.ok(&["init", "--db-path", h.db().to_str().unwrap()]);
    assert!(serde_json::from_str::<V>(&message).is_err());
    has(&message, &["word search:"]);
    for bad in ["did not answer", "deep search: reading"] {
        assert!(!message.contains(bad), "{message}")
    }
    has(
        &fs::read_to_string(h.data("config.toml")).unwrap(),
        &["vector = false"],
    );
    let core = h.core();
    for name in [
        "sessions",
        "memories",
        "layers",
        "exchanges",
        "tool_uses",
        "thinking_blocks",
        "ingest_file_state",
    ] {
        assert_eq!(
            count(
                &core,
                &format!("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='{name}'")
            ),
            1,
            "{name}"
        )
    }
    let h = legacy();
    let survivor = "the survivor note about kites";
    store(&h, "project", survivor);
    h.init();
    assert_eq!(
        scalar::<String>(&h.core(), "SELECT content FROM memories"),
        survivor
    );
    let h = legacy();
    let saved = "the repair fixture memory about anchors";
    store(&h, "project", saved);
    h.core()
        .execute_batch("DROP INDEX idx_memories_status")
        .unwrap();
    // VACUUM copies a row that breaks its CHECK; integrity_check rejects it.
    h.core()
        .execute_batch("PRAGMA ignore_check_constraints=ON;CREATE TABLE garden(n INTEGER CHECK(n>0));INSERT INTO garden VALUES(-1)")
        .unwrap();
    has(
        &h.bad(&["init", "--db-path", h.db().to_str().unwrap()]),
        &[
            "backup before the repair",
            "is not whole: CHECK constraint failed in garden",
        ],
    );
    assert_eq!(fs::read_dir(h.data("backups")).unwrap().count(), 0);
    assert_eq!(
        count(
            &h.core(),
            "SELECT (SELECT COUNT(*) FROM garden)*10+(SELECT COUNT(*) FROM memories)+(SELECT COUNT(*) FROM sqlite_master WHERE name='idx_memories_status')"
        ),
        11
    );
    h.core().execute_batch("DROP TABLE garden").unwrap();
    h.init();
    assert_eq!(h.json(&["schema", "status"])["verdict"], "current");
    let files = fs::read_dir(h.data("backups"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(".backup.db"))
        .collect::<Vec<_>>();
    assert_eq!(files.len(), 1);
    assert_eq!(fs::read_dir(h.data("backups")).unwrap().count(), 1);
    let copy = Connection::open(&files[0]).unwrap();
    let index = "SELECT COUNT(*) FROM sqlite_master WHERE name='idx_memories_status'";
    assert_eq!(count(&copy, index), 0);
    assert_eq!(count(&h.core(), index), 1);
    assert_eq!(
        count(&copy, "SELECT COUNT(*) FROM memories"),
        count(&h.core(), "SELECT COUNT(*) FROM memories")
    );
    assert_eq!(
        scalar::<String>(&copy, "SELECT content FROM memories"),
        saved
    );
}
fn databases() {
    let h = legacy();
    store(&h, "project", "home-only albatross");
    let other = h.path("other/roca.db");
    let path = other.to_str().unwrap();
    h.json(&["init", "--db-path", path]);
    h.write("other/config.toml", LEGACY);
    h.json(&[
        "store",
        "--layer",
        "project",
        "--content",
        "other-only narwhal",
        "--db-path",
        path,
    ]);
    for (args, content) in [
        (
            vec!["query", "narwhal", "--db-path", path],
            "other-only narwhal",
        ),
        (vec!["query", "albatross"], "home-only albatross"),
    ] {
        let v = h.json(&args);
        assert_eq!(v["hits"][0]["database"], "core", "{v}");
        has(&v["hits"][0].to_string(), &[content])
    }
    has(
        &h.bad(&[
            "query",
            "anything",
            "--db-path",
            h.path("missing/roca.db").to_str().unwrap(),
        ]),
        &["roca init"],
    );
}
fn corrupt() -> Home {
    let h = Home::empty();
    h.write(".roca/roca.db", "not a database, only bytes");
    h
}
fn resilience() {
    let foreign = Home::empty();
    fs::create_dir(foreign.data("")).unwrap();
    Connection::open(foreign.db())
        .unwrap()
        .execute_batch("CREATE TABLE unrelated(payload TEXT)")
        .unwrap();
    for (h, reason) in [
        (corrupt(), "file is not a database"),
        (foreign, "not a Roca database"),
    ] {
        has(
            &h.bad(&["init", "--db-path", h.db().to_str().unwrap(), "--json"]),
            &[reason],
        );
    }
    let h = legacy();
    let inputs = [
        "concurrent alpha memory about lions",
        "concurrent beta memory about tigers",
        "concurrent gamma memory about bears",
        "concurrent delta memory about wolves",
    ];
    let writers = inputs.map(|s| {
        h.cmd(&[
            "store",
            "--layer",
            "project",
            "--content",
            s,
            "--origin",
            "human",
            "--db-path",
            h.db().to_str().unwrap(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
    });
    let results = writers.map(|c| c.wait_with_output().unwrap());
    for o in results {
        passed(o);
    }
    let con = h.core();
    assert_eq!(scalar::<String>(&con, "PRAGMA integrity_check"), "ok");
    for s in inputs {
        assert_eq!(
            count(
                &con,
                &format!("SELECT count(*) FROM memories WHERE content='{s}'")
            ),
            1
        )
    }
}
fn literal(h: &Home, term: &str) -> V {
    h.json(&["query", "--db-path", h.db().to_str().unwrap(), term])
}
fn only(h: &Home, needle: &str, want: &str, absent: &str) {
    let v = literal(h, needle);
    assert_eq!(v["hits"].as_array().unwrap().len(), 1, "{v}");
    has(&v["hits"][0].to_string(), &[want]);
    assert!(!v["hits"].to_string().contains(absent))
}
fn writes() {
    let h = legacy();
    for (layer, origin, project, content) in [
        ("project", "human", "demo", "the canonical deployment note"),
        (
            "discovery",
            "plugin:demo",
            "synthetic-plugin",
            "the neighbor binary wrote this fixture",
        ),
    ] {
        let result = h.json(&[
            "store",
            "--layer",
            layer,
            "--content",
            content,
            "--origin",
            origin,
            "--project",
            project,
        ]);
        let row:String=h.core().query_row("SELECT layer || ':' || origin || ':' || project FROM memories WHERE id=? AND content=?",params![result["id"].as_i64().unwrap(),content],|r|r.get(0)).unwrap();
        assert_eq!(row, format!("{layer}:{origin}:{project}"))
    }
    store(&h, "discovery", "the pineapple signal is unique");
    has(
        &literal(&h, "pineapple")["hits"][0].to_string(),
        &["pineapple"],
    );
    has(
        &h.bad(&["store", "--layer", "project", "--content", ""]),
        &["content"],
    );
    let old = store(&h, "project", "the original answer holds forty two");
    h.json(&[
        "store",
        "--layer",
        "project",
        "--content",
        "the corrected answer holds thirteen",
        "--supersedes",
        &old.to_string(),
    ]);
    only(&h, "answer", "thirteen", "forty two");
    has(
        &h.bad(&[
            "store",
            "--layer",
            "project",
            "--content",
            "points at a ghost",
            "--supersedes",
            "999999",
        ])
        .to_lowercase(),
        &["foreign key"],
    );
    let id = store(&h, "project", "disposable");
    assert_eq!(
        h.core()
            .execute("DELETE FROM memories WHERE id=?", [id])
            .unwrap(),
        1
    );
    assert!(store(&h, "project", "successor") > id);
}
fn search() {
    let h = legacy();
    store(&h, "project", "the category list needs review");
    store(&h, "project", "please feed the cat before you leave");
    only(&h, "cat", "feed the cat", "category");
    for (s, query, word) in [
        ("the naïve façade is ready", "naive", "naïve"),
        ("das portal läuft über das netz", "uber", "über"),
    ] {
        store(&h, "discovery", s);
        has(&literal(&h, query)["hits"][0].to_string(), &[word])
    }
    store(
        &h,
        "project",
        "release release release the canonical zebra marker",
    );
    store(
        &h,
        "project",
        "the release came up once during a long talk about mountains and rivers",
    );
    has(&literal(&h, "release")["hits"][0].to_string(), &["zebra"]);
    let empty = literal(&h, "zzzzz");
    assert_eq!(empty["row_count"], 0);
    assert_eq!(empty["hits"], json!([]));
}
fn migrated_search() {
    let h = Home::empty();
    h.write(".claude/projects/-w-orchard/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee.jsonl",r#"{"type":"user","timestamp":"2026-08-01T10:00:00Z","cwd":"/w/orchard","message":{"content":"where is the orchard plan"}}
{"type":"assistant","timestamp":"2026-08-01T10:00:02Z","message":{"content":[{"type":"thinking","thinking":"the orchard plan lives in docs"},{"type":"text","text":"in docs"}]}}
"#);
    h.init();
    store(&h, "discovery", "orchard note");
    h.json(&["migrate", "--db-path", h.db().to_str().unwrap()]);
    cutover(&h);
    let query = literal(&h, "orchard");
    assert!(!query.to_string().contains("no such column"));
    let rows = query["hits"].as_array().unwrap();
    for table in ["exchanges", "thinking_blocks", "memories"] {
        assert!(
            rows.iter()
                .any(|r| r["table"] == table && r["snippet"].to_string().contains("orchard")),
            "{table}: {query}"
        )
    }
    let mut keys = std::collections::HashSet::new();
    for row in rows {
        assert!(keys.insert((&row["table"], &row["id"])), "{row}")
    }
    let n=h.json(&["exec","SELECT
        (SELECT COUNT(*) FROM plugin_roca_corpus.sessions WHERE title LIKE '%orchard%' OR project LIKE '%orchard%') +
        (SELECT COUNT(*) FROM plugin_roca_corpus.exchanges WHERE human_text LIKE '%orchard%' OR agent_text LIKE '%orchard%') +
        (SELECT COUNT(*) FROM plugin_roca_corpus.thinking_blocks WHERE full_text LIKE '%orchard%') +
        (SELECT COUNT(*) FROM plugin_roca_corpus.memories WHERE content LIKE '%orchard%') +
        (SELECT COUNT(*) FROM plugin_roca_ops.memories WHERE content LIKE '%orchard%') AS mentions"]);
    assert_eq!(n["rows"][0]["mentions"], keys.len())
}
#[test]
fn TestStoreDomainSuite() {
    std::thread::scope(|jobs| {
        jobs.spawn(scopes_and_limits);
        #[cfg(unix)]
        jobs.spawn(residents);
        bootstrap_and_backup();
        databases();
        resilience();
        writes();
        search();
        migrated_search();
        doctor_counts();
        query_help();
        #[cfg(unix)]
        vectors::run();
    });
}
#[cfg(unix)]
#[path = "domain_vectors.rs"]
mod vectors;

const FIXTURE: &str =
    ".claude/projects/-unknown-absolute-project/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee.jsonl";
fn history(words: &str) -> Home {
    let h = Home::empty();
    let mut session = String::new();
    for (i, line) in [
        "opening exchange",
        &format!("where is the {words}"),
        "closing exchange",
    ]
    .iter()
    .enumerate()
    {
        session += &format!(
            r#"{{"type":"user","timestamp":"2026-08-01T10:00:0{}Z","message":{{"content":"{line}"}}}}
{{"type":"assistant","timestamp":"2026-08-01T10:00:0{}Z","message":{{"content":[{{"type":"text","text":"answer to {line}"}}]}}}}
"#,
            2 * i,
            2 * i + 1
        )
    }
    h.write(FIXTURE, session);
    h.init();
    h
}
fn orchard(h: &Home, project: bool) {
    for (day, project_name) in [("2026-10-01", "alpha"), ("2026-10-20", "beta")] {
        let (label, dir, cwd) = if project {
            (
                project_name,
                format!("-workspace-{project_name}"),
                format!(",\"cwd\":\"/workspace/{project_name}\""),
            )
        } else {
            (day, "-unknown-absolute-project".into(), String::new())
        };
        h.write(&format!(".claude/projects/{dir}/{}-0000-0000-0000-000000000000.jsonl",day.replace('-',"")),format!(r#"{{"type":"user"{cwd},"timestamp":"{day}T00:00:00Z","message":{{"content":"orchard {label}"}}}}
{{"type":"assistant","timestamp":"{day}T00:00:01Z","message":{{"content":[{{"type":"text","text":"answer"}}]}}}}
"#))
    }
    h.ok(&["ingest"]);
}
fn doctor_counts() {
    fn insert(conn: &Connection, content: &str) {
        conn.execute(
            "INSERT INTO memories (layer,content,origin) VALUES ('discovery',?,'cron')",
            [content],
        )
        .unwrap();
    }
    fn write(h: &Home, content: &str, origin: &str) {
        h.ok(&[
            "store",
            "--content",
            content,
            "--origin",
            origin,
            "--layer",
            "discovery",
        ]);
    }
    fn check(h: &Home, n: usize) {
        has(
            &h.ok(&["doctor", "--read-only"]),
            &[&format!("· {n} memories")],
        )
    }
    fn migrate(h: &Home) {
        has(&h.ok(&["migrate"]), &["migration: verified"])
    }
    let fixture = || history("harbor lantern");
    let h = fixture();
    write(&h, "count check", "human");
    check(&h, 1);
    let h = fixture();
    for text in ["shared with ops", "shared with ops", "shared with corpus"] {
        insert(&h.core(), text)
    }
    for text in ["shared with corpus", "shared with ops"] {
        insert(&h.corpus(), text)
    }
    for origin in ["human", "agent"] {
        write(&h, "shared with ops", origin)
    }
    migrate(&h);
    check(&h, 4);
    let h = fixture();
    for _ in 0..2 {
        insert(&h.core(), "core-only memory")
    }
    check(&h, 1);
    migrate(&h);
    check(&h, 1);
    cutover(&h);
    fs::rename(h.db(), h.path("offline.db")).unwrap();
    check(&h, 1);
    let h = fixture();
    configure(&h, "roca_ops = true", "roca_ops = false");
    for conn in [h.core(), h.core(), h.corpus()] {
        insert(&conn, "same content")
    }
    check(&h, 3);
}
fn query_help() {
    let h = history("orchard");
    for when in ["2026-02-30", "yesterday", "24h", ""] {
        let o = h.output(&["query", "orchard", &format!("--since={when}")]);
        assert_eq!(o.status.code(), Some(1));
        has(&failed(o), &["--since must be a date in YYYY-MM-DD format"])
    }
    let render = || h.ok(&["query", "orchard"]);
    let answer = render();
    let sql = answer
        .lines()
        .find_map(|line| {
            let line = line.trim().trim_start_matches("- ");
            let raw = serde_json::from_str::<String>(line).unwrap_or_else(|_| line.to_owned());
            let cmd = raw.split_once("roca exec \"")?.1;
            Some(cmd.split_once("\" --max-chars 2000")?.0.to_owned())
        })
        .unwrap_or_else(|| panic!("{answer}"));
    let id = scalar::<i64>(
        &h.corpus(),
        "SELECT id FROM exchanges WHERE human_text LIKE '%orchard%'",
    );
    has(
        &sql,
        &[
            "SELECT exchange_number, human_text, agent_text FROM plugin_roca_corpus.exchanges",
            &format!(
                "WHERE session_id = (SELECT session_id FROM plugin_roca_corpus.exchanges WHERE id = '{id}')"
            ),
            "ORDER BY exchange_number",
        ],
    );
    let s = h.ok(&["exec", &sql, "--max-chars", "2000"]);
    has(&s, &["rows[3]"]);
    let offsets = [
        "opening exchange",
        "where is the orchard",
        "closing exchange",
    ]
    .map(|w| s.find(w).unwrap());
    assert!(offsets.is_sorted(), "{s}");
    orchard(&h, false);
    let full = render();
    has(&full, &["rows[3]"]);
    assert_eq!(full.matches("read the whole session").count(), 1);
    let (rank, rest) = full
        .lines()
        .find_map(|l| l.trim().split_once(",corpus.exchanges."))
        .unwrap();
    let id = rest.split_once(',').unwrap().0;
    has(
        &full,
        &[
            &format!("WHERE id = '{id}'"),
            &format!("to read the whole session of hit {rank}"),
        ],
    );
}

fn refuse_limits(h: &Home) {
    for (command, value, flag, n, reason) in [
        (
            "query",
            "orchard",
            "--databases",
            "",
            "empty database name in --databases",
        ),
        (
            "query",
            "orchard",
            "--databases",
            " ",
            "empty database name in --databases",
        ),
        (
            "query",
            "orchard",
            "--project",
            "",
            "--project must not be empty",
        ),
        (
            "query",
            "orchard",
            "--top",
            "-5",
            "--top must be zero or greater",
        ),
        (
            "query",
            "orchard",
            "--max-chars",
            "-3",
            "--max-chars must be zero or greater",
        ),
        (
            "exec",
            "SELECT 1",
            "--max-chars",
            "-3",
            "--max-chars must be zero or greater",
        ),
        (
            "exec",
            "SELECT 1",
            "--timeout-ms",
            "-5",
            "--timeout-ms must be zero or greater",
        ),
    ] {
        let o = h.output(&[command, value, flag, n]);
        assert_eq!(o.status.code(), Some(1), "{flag} {n}: {o:?}");
        let msg = failed(o);
        has(&msg, &[reason]);
        for forbidden in ["rows[", "search fts", "not a database"] {
            assert!(!msg.contains(forbidden), "{msg}")
        }
    }
}
fn healthy_limits(h: &Home) {
    has(
        &h.ok(&["query", "orchard"]),
        &[
            "databases: core, ops, corpus",
            "rows[",
            "orchard alpha",
            "orchard beta",
        ],
    );
    refuse_limits(h);
    const COSTLY: &str = "WITH RECURSIVE costly(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM costly WHERE n < 100000000) SELECT sum(n) FROM costly";
    for flags in [vec![], vec!["--timeout-ms", "0"]] {
        let cmd = |s| h.cmd(&["exec", s]).args(&flags).output().unwrap();
        has(&passed(cmd("SELECT 1")), &["rows[1]"]);
        let failed_query = cmd(COSTLY);
        assert_eq!(failed_query.status.code(), Some(1));
        has(
            &failed(failed_query),
            &["the validated SQL exceeded the time limit after 5s"],
        );
    }
}
fn scopes_and_limits() {
    let h = history("orchard");
    orchard(&h, true);
    healthy_limits(&h);
    #[cfg(unix)]
    {
        let _server = mcp::owned_resident(&h);
        let session = agent(&h, "orchard");
        has(&h.ok(&["doctor"]), &["resident: pid="]);
        healthy_limits(&h);
        session.close()
    }
    refuse_limits(&corrupt());
}
#[cfg(unix)]
fn query_rpc(id: i64, query: &str) -> V {
    mcp::rpc(id, "roca_query", json!({"query":query}))
}
#[cfg(unix)]
fn success(response: &V) -> &str {
    assert!(
        response["error"].is_null() && response["result"]["isError"] != true,
        "{response}"
    );
    mcp::render(&response["result"])
}
#[cfg(unix)]
fn agent(h: &Home, words: &str) -> mcp::StdioSession {
    let mut client = mcp::StdioSession::open(h);
    client.send(&query_rpc(2, words));
    has(success(&client.reply()), &[words]);
    client
}
#[cfg(unix)]
fn residents() {
    for occupied in [false, true] {
        change_with_session(occupied);
    }
    let h = vectors::harbor();
    vectors::enable(&h);
    let _server = mcp::owned_resident(&h);
    let session = agent(&h, "harbor lantern");
    let build = h.ok(&["--version"]);
    let mut fields = build.split_whitespace().skip(1);
    let version = fields.next().unwrap();
    let commit = fields.next().unwrap().trim_matches(['(', ')']);
    let plain = h.ok(&["doctor"]);
    let line = plain
        .lines()
        .find(|l| l.starts_with("resident: pid="))
        .unwrap();
    has(
        line,
        &[
            &format!("version {version} "),
            "vector true",
            "serving legacy-serving",
        ],
    );
    let status = h.json(&["doctor"]);
    let info = &status["resident"];
    assert_eq!(info["version"], version);
    assert_eq!(info["commit"], commit);
    assert_eq!(info["config_path"], json!(h.data("config.toml")));
    assert_eq!(info["vector"], true);
    assert_eq!(info["roca_ops"], true);
    assert_eq!(info["serving"], "legacy-serving");
    configure(&h, "vector = true", "vector = false");
    let changed = h.json(&["doctor"]);
    assert!(
        changed["resident"].is_null() || changed["resident"]["vector"] == false,
        "{changed}"
    );
    session.close()
}
#[cfg(unix)]
fn change_with_session(occupied: bool) {
    let h = vectors::harbor();
    vectors::stub(&h, true);
    if occupied {
        // This query holds the old connection across replacement. Slow
        // debug builds must still finish all five million rows. The default
        // five-second deadline is exercised separately by healthy_limits.
        let cfg = fs::read_to_string(h.data("config.toml")).unwrap();
        h.config(&format!("{cfg}\n[query]\ntimeout_ms = 25000\n"));
    }
    let _initial = mcp::owned_resident(&h);
    let mut session = agent(&h, "harbor lantern");
    let query = || {
        let v = h.json(&["query", "harbor lantern"]);
        assert_eq!(v["engines"], json!(["fts", "vector"]), "{v}");
        assert!(
            !v["notices"]
                .to_string()
                .contains("vector index is not installed")
        );
    };
    let pause = || std::thread::sleep(std::time::Duration::from_millis(100));
    if occupied {
        session.send(&mcp::rpc(3,"roca_exec",json!({"sql":"WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i + 1 FROM n WHERE i < 5000000) SELECT count(*) FROM n"})));
        pause()
    }
    vectors::enable(&h);
    // A fresh admission retires the old socket. Owning the replacement
    // process keeps its lifecycle under the same guard as the initial one.
    if occupied {
        h.json(&["doctor"]);
    } else {
        query()
    }
    assert!(!h.socket("resident/r.sock").exists());
    let _replacement = mcp::owned_resident(&h);
    let mut expected = if occupied { vec![3, 4, 5] } else { vec![5] };
    if occupied {
        session.send(&query_rpc(4, "harbor lantern"));
        pause();
    }
    session.send(&query_rpc(5, "harbor lantern"));
    while !expected.is_empty() {
        let reply = if occupied {
            session.reply_within(std::time::Duration::from_secs(30))
        } else {
            session.reply()
        };
        let id = reply["id"].as_i64().unwrap();
        assert!(expected.contains(&id), "{reply}");
        expected.retain(|n| *n != id);
        let rendered = success(&reply);
        if id == 3 {
            assert!(
                rendered.lines().any(|line| line.trim() == "5000000,core"),
                "{reply}"
            );
        }
        if id == 5 {
            has(rendered, &["engines fts,vector"])
        }
    }
    query();
    let now = h.json(&["doctor"]);
    assert!(
        now["resident"].is_null() || now["resident"]["vector"] == true,
        "{now}"
    );
    session.close()
}
