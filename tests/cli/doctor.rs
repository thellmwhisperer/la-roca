use super::*;
fn legacy() -> Home {
    let h = Home::legacy("Ismael decided secret handshake about tulips");
    h.sql(CORE,"INSERT INTO sessions(session_id,project,started_at,title) VALUES('legacy-1','Nortada','2026-01-02T00:00:00Z','secret handshake about tulips');
 INSERT INTO exchanges(session_id,exchange_number,human_text,agent_text) VALUES('legacy-1',1,'Ismael told Ana secret handshake about tulips','I remember Nortada');
 INSERT INTO ingest_file_state(path,source_kind,source_agent,last_synced_at) VALUES('secret-chat.json','claude_jsonl','claude','2026-08-01T12:00:00Z')");
    h
}
fn support(h: &Home, keys: &[&str]) {
    let text = h.ok(&[
        "doctor",
        "--report",
        "--db-path",
        h.path(CORE).to_str().unwrap(),
    ]);
    assert!(text.starts_with("\x60\x60\x60text") && text.trim().ends_with("\x60\x60\x60"));
    has(&text, keys);
    lacks(
        &text,
        &[
            "Ismael",
            "Ana",
            "Nortada",
            "secret handshake about tulips",
            "secret-chat.json",
            h.0.to_str().unwrap(),
        ],
    );
}
fn verified(h: &Home, file: &str, steps: &[(&str, &str)]) {
    for (name, table) in steps {
        h.db(file).execute("INSERT INTO plugin_migrations(migration,destination_table,migration_state,verification_digest) VALUES(?,?,'verified',?)",[*name,*table,&"a".repeat(64)]).unwrap();
    }
}
fn populate(h: &Home) {
    h.sql(CORE,"INSERT INTO sessions(session_id,project,started_at) VALUES('rollback-1','Nortada','2026-02-01T00:00:00Z');
 INSERT INTO exchanges(session_id,exchange_number,human_text) VALUES('rollback-1',1,'secret handshake about tulips');
 INSERT INTO memories(layer,content,origin,source_agent) VALUES('handoff','secret handshake about tulips','agent','test');
 CREATE TABLE runs(id INTEGER PRIMARY KEY,name TEXT); INSERT INTO runs VALUES(1,'synthetic-run')");
    h.sql(CORPUS,"PRAGMA foreign_keys=OFF;
 INSERT INTO sessions(session_id,project) VALUES('federated-1','Nortada');
 INSERT INTO exchanges(session_id,exchange_number,human_text) VALUES('federated-1',1,'secret handshake about tulips');
 INSERT INTO ingest_file_state(path,source_kind,source_agent,last_synced_at) VALUES('secret-chat.json','claude_jsonl','claude','2026-08-17T09:00:00Z');
 INSERT INTO memories(layer,content,origin,supersedes) VALUES('handoff','secret handshake about tulips','agent',999999)");
    h.db(CORPUS).execute("INSERT INTO session_versions(version_digest,session_id,project,started_at) VALUES(?,'rollback-1','Nortada','2026-02-01T00:00:00Z')",["a".repeat(64)]).unwrap();
    h.sql(CRON, include_str!("../../src/db/schema/cron.sql"));
    h.sql(CRON, include_str!("../../src/db/schema/ledger.sql"));
    verified(
        h,
        CORPUS,
        &[
            ("corpus-archive-sessions", "session_versions"),
            ("corpus-archive-exchanges", "exchange_versions"),
            ("corpus-archive-tool-uses", "tool_use_versions"),
            ("corpus-archive-thinking-blocks", "thinking_block_versions"),
            (
                "corpus-archive-ingest-file-state",
                "ingest_file_state_versions",
            ),
            ("corpus-archive-reconciliation-v1", "session_versions"),
        ],
    );
    verified(h, OPS, &[("data2-memory-custody", "memory_records")]);
}
#[test]
fn TestDoctorReport() {
    let h = Home::ready();
    support(
        &h,
        &[
            "roca support report",
            "FEDERATION",
            "mode: fresh",
            "serving: legacy-serving",
            "corpus_custody: empty",
            "plugin-corpus: present",
            "plugin-ops: present",
            "core: present",
        ],
    );
    let v = h.json(&["doctor", "--report"]);
    assert_eq!(v["kind"], "roca-support-report");
    assert_eq!(v["federation"]["mode"], "fresh");
    support(
        &legacy(),
        &[
            "mode: legacy-only",
            "corpus_custody: legacy-core",
            "plugin-corpus: absent",
            "plugin-ops: absent",
            "PLUGINS\nnone",
        ],
    );
    let bad = Home::new();
    bad.file(CORE, "not a sqlite database");
    support(
        &bad,
        &[
            "mode: legacy-only",
            "corpus_custody: unknown",
            "core: unreadable",
        ],
    );
    h.file(CONFIG, "[layout]\nserving=\"cutover\"\n");
    let migrating = [
        "mode: migrating",
        "serving: cutover",
        "cutover_eligible: false",
    ];
    support(&h, &migrating);
    populate(&h);
    support(&h, &migrating);
    verified(
        &h,
        CRON,
        &[
            ("data4-legacy-runs", "legacy_runs"),
            ("data4-legacy-run-logs", "legacy_run_logs"),
        ],
    );
    verified(&h, OPS, &[("data4-legacy-records", "legacy_records")]);
    verified(
        &h,
        CORPUS,
        &[("data4-legacy-flow-patterns", "legacy_flow_patterns")],
    );
    h.sql(".roca/plugins/roca-vector/state/vector.db","CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT);CREATE TABLE chunks(id INTEGER PRIMARY KEY,source_kind TEXT);
 INSERT INTO meta VALUES('model','nomic-embed-text'),('dimensions','768');
 INSERT INTO chunks(source_kind) VALUES('sessions'),('sessions'),('sessions')");
    h.file(".roca/plugins/roca-vector/state/completion.json",r#"{"exit_status":0,"counts":{"added":3,"updated":0,"removed":0,"unchanged":1,"chunks":3},"finished_at":"2026-08-17T10:00:00Z"}"#);
    support(
        &h,
        &[
            "mode: federated",
            "serving: cutover",
            "corpus_custody: plugin-corpus",
            "cutover_eligible: true",
            "plugin-corpus: present",
            "migrations:",
            "data2-memory-custody: verified",
            "runtime_layers_not_in_registry: pass",
            "orphan_supersedes: fail",
            "test_source_agent_rows: fail",
            "ghost_sessions: warn",
            "VECTOR",
            "model: nomic-embed-text",
            "chunks: sessions=3",
            "last_delta: exit=0 added=3",
        ],
    );
}
#[test]
fn TestDoctorReportLeavesALegacyInstallUntouched() {
    let h = legacy();
    let untouched = || {
        for name in [
            ".roca/plugins",
            ".roca/logs",
            ".roca/roca.db-wal",
            ".roca/roca.db-shm",
        ] {
            assert!(!h.path(name).exists(), "{name}");
        }
    };
    untouched();
    support(&h, &["mode: legacy-only"]);
    untouched();
}
#[test]
fn TestDoctorReportDoesNotAppendOpsAudit() {
    let h = Home::ready();
    let before = fs::read(h.path(OPS)).unwrap();
    support(&h, &["plugin-ops: present"]);
    assert!(before == fs::read(h.path(OPS)).unwrap());
}
#[cfg(unix)]
#[test]
fn TestRenderVectorDoctorSurfacesCompactAndHeldLock() {
    let h = Home::ready();
    let value = json!({"databases":[{"plugin":"roca-corpus","database":"corpus","embedded_chunks":2,"sidecar_bytes":300000,"state":"complete","index_lock":"held","compact_recommended":true}],"help":["Run \x60roca vector compact\x60 to reclaim empty embedding pages on roca-corpus/corpus","index.lock is held on roca-corpus/corpus"]});
    h.script(
        ".local/bin/roca-vector",
        &format!("#!/bin/sh\nprintf '%s\\n' '{value}'\n"),
    );
    has(
        &h.ok(&["doctor"]),
        &[
            "vector sidecars:",
            "roca-corpus/corpus",
            "compact recommended",
            "lock held",
            "Run \x60roca vector compact\x60",
            "index.lock is held",
        ],
    );
}
