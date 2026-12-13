use super::*;
use crate::{port_home::paths, port_lab::Lab};
use std::cell::{Cell as Counter, RefCell};

fn layout(h: &Lab) -> Paths {
    let p = paths(h);
    for path in [&p.ops, &p.corpus, &p.cron] {
        mkdir(path.parent().unwrap()).unwrap();
    }
    p
}
fn seeded(h: &Lab) -> Paths {
    let p = layout(h);
    let core = connect(&p.db, false).unwrap();
    core.execute_batch(include_str!("../../src/db/schema/schema.sql"))
        .unwrap();
    core.execute_batch(
        r##"INSERT INTO memories
		(id, layer, content, origin) VALUES (17, 'project', 'Synthetic migration marker', 'agent');
		INSERT INTO sessions (session_id, source_agent, title) VALUES
		('synthetic-session', 'fixture', 'Synthetic archive marker');
		CREATE TABLE runs (id INTEGER PRIMARY KEY, name TEXT);
		INSERT INTO runs (id, name) VALUES (1, 'synthetic-run')"##,
    )
    .unwrap();
    for (f, b) in [
        (&p.ops, bundles::OPS),
        (&p.corpus, bundles::CORPUS),
        (&p.cron, bundles::CRON),
    ] {
        bundles::schema(f, b).unwrap();
    }
    p
}
fn query<T: rusqlite::types::FromSql>(p: &Path, q: &str) -> T {
    connect(p, true)
        .unwrap()
        .query_row(q, [], |r| r.get(0))
        .unwrap()
}
fn exec(p: &Path, q: &str) {
    connect(p, false).unwrap().execute_batch(q).unwrap();
}
fn migrate_ready(p: &Paths) {
    run_with(p, &|_| Ok(())).unwrap();
    require_ready(p, false).unwrap();
}
fn snapshots(p: &Paths) -> PathBuf {
    p.data.join("backups/data-split")
}
fn disconnect(path: &Path) {
    fs::rename(path, path.with_extension("offline")).unwrap();
}
#[test]
fn TestMigrateRunsEveryShadowCustodyMigrationBeforeCutover() {
    let h = Lab::new();
    let mut p = seeded(&h);
    assert!(require_ready(&p, false).unwrap_err().contains("DATA-2"));
    migrate_ready(&p);
    exec(
        &p.cron,
        r##"UPDATE plugin_migrations SET migration_state = 'batch-in-progress', verification_digest = '' WHERE migration = 'data4-legacy-runs'"##,
    );
    assert!(require_ready(&p, false).unwrap_err().contains("DATA-4"));
    migrate_ready(&p);
    disconnect(&snapshots(&p));
    disconnect(&p.db);
    migrate_ready(&p);
    p.cron = h.join("missing-cron.db");
    assert!(require_ready(&p, false).is_err());
    assert_eq!(
        query::<i64>(
            &p.ops,
            r##"SELECT COUNT(*) FROM memory_compatibility
		WHERE source_database = 'core' AND id = 17"##
        ),
        1
    );
    assert_eq!(
        query::<i64>(
            &p.corpus,
            r##"SELECT COUNT(*) FROM session_version_memberships
		WHERE source_database = 'core' AND source_session_id = 'synthetic-session'"##
        ),
        1
    );
    assert!(
        query::<i64>(
            &p.corpus,
            r##"SELECT source_row_id FROM session_version_memberships
		WHERE source_database = 'core' AND source_session_id = 'synthetic-session'"##
        ) > 0
    );
    assert_eq!(
        query::<i64>(
            &p.corpus,
            r##"SELECT COUNT(*) FROM sessions
		WHERE session_id = 'synthetic-session' AND title = 'Synthetic archive marker'"##
        ),
        1
    );
}
#[test]
fn TestMigrateMaterializesCurrentRowsAfterStorageUpgrade() {
    let h = Lab::new();
    let p = seeded(&h);
    migrate_ready(&p);
    exec(
        &p.corpus,
        r##"DELETE FROM sessions;
		ALTER TABLE session_versions ADD COLUMN title TEXT;
		UPDATE session_versions SET title = 'Synthetic archive marker';
		UPDATE plugin_schema SET schema_version = 4"##,
    );
    bundles::schema(&p.corpus, bundles::CORPUS).unwrap();
    assert!(require_ready(&p, false).unwrap_err().contains("DATA-3"));
    migrate_ready(&p);
    assert_eq!(
        query::<String>(
            &p.corpus,
            r##"SELECT title FROM sessions WHERE session_id = 'synthetic-session'"##
        ),
        "Synthetic archive marker"
    );
    disconnect(&snapshots(&p));
    migrate_ready(&p);
}
fn digests(p: &Paths) -> std::collections::BTreeMap<PathBuf, String> {
    fs::read_dir(snapshots(p))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "db"))
        .map(|p| {
            let digest = hash_file(&p).unwrap();
            (p, digest)
        })
        .collect()
}
#[test]
fn TestMigrateResumesEmptyMemoryCustodyAfterArchiveInterruption() {
    let h = Lab::new();
    let p = seeded(&h);
    exec(
        &p.db,
        r##"DELETE FROM memories;
		INSERT INTO exchanges(session_id, exchange_number, agent_text)
		VALUES ('synthetic-session', 1, 'resumable archive marker')"##,
    );
    exec(
        &p.corpus,
        r##"CREATE TRIGGER interrupt_archive BEFORE INSERT ON exchange_versions
		BEGIN SELECT RAISE(ABORT, 'synthetic archive interruption'); END"##,
    );
    let error = run_with(&p, &|_| Ok(())).unwrap_err();
    assert!(error.contains("synthetic archive interruption"), "{error}");
    assert_eq!(
        query::<i64>(
            &p.corpus,
            r##"SELECT COUNT(*) FROM corpus_source_snapshots"##
        ),
        2
    );
    let before = digests(&p);
    assert_eq!(before.len(), 3);
    exec(&p.corpus, r##"DROP TRIGGER interrupt_archive"##);
    migrate_ready(&p);
    assert_eq!(digests(&p), before);
    assert_eq!(
        query::<String>(
            &p.corpus,
            r##"SELECT agent_text FROM exchanges WHERE session_id = 'synthetic-session'"##
        ),
        "resumable archive marker"
    );
}
#[test]
fn TestMigrateReportsStageProgress() {
    let h = Lab::new();
    let p = seeded(&h);
    let steps = RefCell::new(Vec::new());
    run_with(&p, &|line| {
        steps.borrow_mut().push(line);
        Ok(())
    })
    .unwrap();
    let steps = steps.into_inner();
    for stage in [
        "data2-snapshot",
        "data2-import",
        "data2-fts-rebuild",
        "data2-verify",
        "data3-corpus",
        "data4-legacy",
    ] {
        assert!(
            steps
                .iter()
                .any(|s| s.starts_with(&format!("stage={stage} "))),
            "{stage} missing from {steps:?}"
        );
    }
    let mut count = 0;
    for s in steps
        .iter()
        .filter(|s| s.starts_with("stage=data2-import ") && s.contains("batch="))
    {
        let (_, batch) = s.split_once("batch=").unwrap();
        let (a, b) = batch.split_once('/').unwrap();
        let (n, rows) = b.split_once(" rows=").unwrap();
        assert!(a.parse::<u32>().unwrap() > 0 && n.parse::<u32>().unwrap() >= a.parse().unwrap());
        assert!(rows.parse::<u32>().unwrap() > 0);
        count += 1;
    }
    assert!(count > 0);
}
#[test]
fn TestMigrateProgressObserverCanStopTheRun() {
    let h = Lab::new();
    let p = seeded(&h);
    let attempts = Counter::new(0);
    let error = run_with(&p, &|line| {
        if line.starts_with("stage=data2-verify ") {
            attempts.set(attempts.get() + 1);
            return Err("observer stop".into());
        }
        Ok(())
    })
    .unwrap_err();
    assert!(error.ends_with("observer stop"));
    assert_eq!(attempts.get(), 1);
    assert!(state(&p.corpus, ARCHIVE).is_none());
}
fn receipts(p: &Paths) -> Vec<(i64, Vec<String>)> {
    [&p.ops, &p.corpus, &p.cron]
        .iter()
        .map(|f| {
            let db = connect(f, true).unwrap();
            let digests = db
                .prepare(
                    "SELECT canonical_digest FROM migration_batches ORDER BY migration,batch_id",
                )
                .unwrap()
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            (count(&db, "migration_batches").unwrap(), digests)
        })
        .collect()
}
fn assert_payload(db: &Connection, t: &str, id: i64, expected: Value) {
    let text: String = db
        .query_row(
            &format!("SELECT payload FROM {t} WHERE json_extract(payload,'$.id')=?"),
            [id],
            |r| r.get(0),
        )
        .unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    for (k, want) in expected.as_object().unwrap() {
        assert_eq!(&v[k], want);
    }
    if t == "legacy_runs" {
        for col in ["train", "ride", "gate_status"] {
            assert!(v.get(col).is_none());
        }
    }
}
#[test]
fn TestLegacyOrphansResumeIntoExplicitQuarantineWithoutChangingJourneys() {
    let h = Lab::new();
    let p = layout(&h);
    exec(
        &p.db,
        r##"
		CREATE TABLE runs (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, status TEXT NOT NULL,
			project TEXT, source_agent TEXT, metadata TEXT, started_at TEXT, completed_at TEXT,
			heartbeat_at TEXT, error TEXT, created_at TEXT, raw BLOB);
		CREATE TABLE run_logs (id INTEGER PRIMARY KEY AUTOINCREMENT, run_id INTEGER NOT NULL,
			level TEXT NOT NULL, message TEXT NOT NULL, metadata TEXT, created_at TEXT);
		CREATE TABLE garden_channels (id TEXT PRIMARY KEY, name TEXT, topic TEXT, kind TEXT, mode TEXT,
			project TEXT, created_at TEXT);
		CREATE TABLE garden_memberships (channel_id TEXT, nick TEXT, agent_type TEXT, parent_nick TEXT,
			role TEXT, joined_at TEXT, UNIQUE(channel_id, nick));
		CREATE TABLE garden_messages (id INTEGER PRIMARY KEY AUTOINCREMENT, channel_id TEXT, nick TEXT,
			type TEXT, content TEXT, reply_to INTEGER, created_at TEXT);
		CREATE TABLE garden_read_cursors (channel_id TEXT, nick TEXT, last_read_id INTEGER,
			updated_at TEXT, UNIQUE(channel_id, nick));
		CREATE TABLE garden_voice_leases (id INTEGER PRIMARY KEY AUTOINCREMENT, channel_id TEXT, nick TEXT,
			state TEXT, claimed_at TEXT, expires_at TEXT, heartbeat_at TEXT, yielded_at TEXT);
		CREATE TABLE proposals (id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT, summary TEXT, payload TEXT,
			metadata TEXT, origin TEXT, source_agent TEXT, project TEXT, status TEXT,
			resolution_reason TEXT, approved_payload TEXT, supersedes INTEGER, resolved_by TEXT,
			created_at TEXT, resolved_at TEXT);
		CREATE TABLE proposal_annotations (id INTEGER PRIMARY KEY AUTOINCREMENT, proposal_id INTEGER,
			author TEXT, kind TEXT, content TEXT, reply_to INTEGER, metadata TEXT, created_at TEXT);
		CREATE TABLE queryplan_teach_examples (id INTEGER PRIMARY KEY AUTOINCREMENT, template TEXT,
			question TEXT, normalized_question TEXT, source_agent TEXT, metadata TEXT,
			created_at TEXT, updated_at TEXT);
		CREATE TABLE flow_patterns (id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT,
			exchange_number INTEGER, pattern TEXT, tool_count INTEGER, text_count INTEGER);
		CREATE TABLE messages (id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT,
			sequence INTEGER, role TEXT, content TEXT, timestamp TEXT);
		CREATE TABLE search_state (key TEXT PRIMARY KEY, value TEXT, updated_at TEXT);
		INSERT INTO runs VALUES
			(1, 'first', 'completed', 'synthetic', 'fixture', '{}', '2026-08-14T08:00:00Z', '2026-08-14T08:01:00Z', NULL, NULL, '2026-08-14T08:00:00Z', X'01'),
			(2, 'second', 'failed', 'synthetic', 'fixture', '{}', '2026-08-14T09:00:00Z', '2026-08-14T09:01:00Z', NULL, 'synthetic timeout', '2026-08-14T09:00:00Z', X'00ff'),
			(3, CAST(x'7468ff7264' AS TEXT), 'cancelled', NULL, NULL, '{}', NULL, NULL, NULL, NULL, '2026-08-14T10:00:00Z', NULL);
		INSERT INTO run_logs VALUES
			(1, 1, 'info', 'started', '{}', '2026-08-14T08:00:01Z'),
			(2, 1, 'info', 'finished', '{}', '2026-08-14T08:00:59Z'),
			(3, 2, 'warn', 'slow', '{}', '2026-08-14T09:00:20Z'),
			(4, 2, 'error', 'synthetic failure', '{"code":"timeout"}', '2026-08-14T09:00:30Z');
		INSERT INTO garden_channels VALUES ('chan', 'Synthetic channel', '', 'project', 'open', 'synthetic', '2026-08-14');
		INSERT INTO garden_memberships VALUES ('chan', 'fixture-agent', 'agent', NULL, 'member', '2026-08-14');
		INSERT INTO garden_messages VALUES (1, 'chan', 'fixture-agent', 'say', 'Synthetic hello', NULL, '2026-08-14'),
			(2, 'chan', 'fixture-agent', 'note', 'Synthetic note', 1, '2026-08-14');
		INSERT INTO garden_read_cursors VALUES ('chan', 'fixture-agent', 2, '2026-08-14');
		INSERT INTO garden_voice_leases VALUES (1, 'chan', 'fixture-agent', 'yielded', '2026-08-14', '2026-08-15', NULL, '2026-08-14');
		INSERT INTO proposals VALUES
			(1, 'change', 'Synthetic proposal', '{}', '{}', 'agent', 'fixture', 'synthetic', 'pending', NULL, NULL, NULL, NULL, '2026-08-14', NULL),
			(2, 'change', 'Synthetic resolution', '{}', '{}', 'human', NULL, 'synthetic', 'approved', 'synthetic approval', '{}', 1, 'fixture-owner', '2026-08-14', '2026-08-15');
		INSERT INTO proposal_annotations VALUES (1, 1, 'fixture-agent', 'note', 'Synthetic annotation', NULL, '{}', '2026-08-14');
		INSERT INTO queryplan_teach_examples VALUES (1, 'lookup', 'Synthetic question?', 'synthetic question', 'fixture', '{}', '2026-08-14', '2026-08-14');
		INSERT INTO flow_patterns VALUES (1, 'session-a', 1, 'text', 0, 1),
			(2, 'session-a', 2, 'tool', 1, 0), (3, NULL, NULL, NULL, 0, 0);
		INSERT INTO search_state VALUES ('lexical_index', '1', '2026-08-14');"##,
    );
    let src = connect(&p.db, true).unwrap();
    bundles::schema(&p.cron, bundles::CRON).unwrap();
    exec(
        &p.cron,
        r##"INSERT INTO journeys
		(train, ride, plugin, started_at, ended_at, duration_ms, exit_code, error, gate_status)
		VALUES ('nightly', 'current-fixture', 'synthetic', 'start', 'end', 7, 0, '', 'ready')"##,
    );
    let e = legacy::transfer(&p, &src, 2, &|t, n| {
        if t == "runs" && n == 1 {
            Err("synthetic interruption between committed batches".into())
        } else {
            Ok(())
        }
    })
    .unwrap_err();
    assert_eq!(e, "synthetic interruption between committed batches");
    assert_ne!(state(&p.cron, LEGACY[2].0).as_deref(), Some("verified"));
    assert_eq!(
        query::<i64>(&p.cron, "SELECT count(*) FROM migration_batches"),
        1
    );
    assert_eq!(query::<i64>(&p.cron, "SELECT count(*) FROM legacy_runs"), 2);
    let replay = || legacy::transfer(&p, &src, 2, &|_, _| Ok(())).unwrap();
    replay();
    let before = receipts(&p);
    replay();
    assert_eq!(before, receipts(&p));
    let cron = connect(&p.cron, true).unwrap();
    let ops = connect(&p.ops, true).unwrap();
    let corpus = connect(&p.corpus, true).unwrap();
    assert_eq!(
        count(&cron, "journeys WHERE ride = 'current-fixture'").unwrap(),
        1
    );
    for (t, n) in [("legacy_runs", 3), ("legacy_run_logs", 4)] {
        assert_eq!(count(&cron, t).unwrap(), n);
    }
    assert_payload(
        &cron,
        "legacy_runs",
        2,
        json!({"error":"synthetic timeout","started_at":"2026-08-14T09:00:00Z","completed_at":"2026-08-14T09:01:00Z","raw":{"$blob":"00ff"}}),
    );
    assert_payload(
        &cron,
        "legacy_runs",
        3,
        json!({"name":{"$text_blob":"7468ff7264"}}),
    );
    assert_payload(
        &cron,
        "legacy_run_logs",
        4,
        json!({"run_id":2,"level":"error","created_at":"2026-08-14T09:00:30Z"}),
    );
    assert_eq!(count(&ops, "legacy_records").unwrap(), 10);
    assert_eq!(count(&corpus, "legacy_flow_patterns").unwrap(), 3);
    for (table, n) in [
        ("runs", 3),
        ("run_logs", 4),
        ("garden_channels", 1),
        ("garden_memberships", 1),
        ("garden_messages", 2),
        ("garden_read_cursors", 1),
        ("garden_voice_leases", 1),
        ("proposals", 2),
        ("proposal_annotations", 1),
        ("queryplan_teach_examples", 1),
        ("flow_patterns", 3),
        ("messages", 0),
        ("search_state", 1),
    ] {
        assert_eq!(count(&src, table).unwrap(), n);
        let target = match table {
            "runs" | "run_logs" => &cron,
            "messages" | "search_state" => continue,
            "flow_patterns" => &corpus,
            _ => {
                assert_eq!(
                    count(&ops, &format!("legacy_records WHERE record_type='{table}'")).unwrap(),
                    n
                );
                &ops
            }
        };
        assert_eq!(count(target,&format!("custody_memberships WHERE source_table='{table}' AND length(canonical_digest)=64")).unwrap(),n);
    }
    for (db, (migration, _)) in [&ops, &corpus, &cron, &cron].into_iter().zip(LEGACY) {
        assert_eq!(
            count(db, "sqlite_schema WHERE type='table' AND name='messages'").unwrap(),
            0
        );
        assert_eq!(
            state(Path::new(db.path().unwrap()), migration).as_deref(),
            Some("verified")
        );
    }
}
#[test]
fn TestLegacyImportRefusesAnUnratifiedDispositionBeforeCreatingDestinations() {
    for (schema, expected) in [
        (
            r##"CREATE TABLE forgotten_rows (id INTEGER PRIMARY KEY)"##,
            "undisposed tables: forgotten_rows",
        ),
        (
            r##"CREATE TABLE messages (id INTEGER PRIMARY KEY); INSERT INTO messages VALUES (1)"##,
            "messages has 1 source rows",
        ),
        (
            r##"CREATE TABLE garden_channels (id TEXT PRIMARY KEY, name TEXT);
			INSERT INTO garden_channels VALUES ('chan', 'Synthetic channel'), ('  ', 'Synthetic blank')"##,
            "garden_channels has 1 rows whose identity (id) is NULL or blank",
        ),
        (
            r##"CREATE TABLE garden_messages (id INTEGER, channel_id TEXT);
			INSERT INTO garden_messages VALUES (NULL, 'chan')"##,
            "garden_messages has 1 rows whose identity (id) is NULL or blank",
        ),
    ] {
        let h = Lab::new();
        let p = layout(&h);
        exec(&p.db, schema);
        let err = legacy::import(&p, &connect(&p.db, true).unwrap()).unwrap_err();
        assert!(err.contains(expected), "{err}");
        for dest in [p.cron, p.ops, p.corpus] {
            assert!(!dest.exists());
        }
    }
}
