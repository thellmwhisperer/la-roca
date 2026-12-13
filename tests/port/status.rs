#![allow(non_snake_case)]
use super::*;
use crate::port_lab::Lab;
use std::os::unix::fs::symlink;
struct Fixture {
    _lab: Lab,
    dir: Directories,
    db: V,
    source: PathBuf,
    side: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let d = Lab::new();
        let dir = Directories {
            root: d.join("plugins"),
            state: d.join("state"),
        };
        let db = json!({"database":"notes","plugin":"fixture","path":"a.db","alias":"fixture_notes","tables":[{"name":"notes","id_column":"id","text_columns":["body"]}]});
        let source = source_path(&dir, &db);
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        let side = sidecar(&source);
        let f = Self {
            _lab: d,
            dir,
            db,
            source,
            side,
        };
        f.source("CREATE TABLE notes(id INTEGER PRIMARY KEY,body TEXT);INSERT INTO notes VALUES(1,'initial')");
        f
    }
    fn source(&self, sql: &str) {
        Connection::open(&self.source)
            .unwrap()
            .execute_batch(sql)
            .unwrap();
    }
    fn index(&self, sql: &str) {
        Connection::open(&self.side)
            .unwrap()
            .execute_batch(sql)
            .unwrap();
    }
    fn seal(&self) {
        self.index("CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT);CREATE TABLE chunks(id INTEGER PRIMARY KEY);INSERT INTO chunks VALUES(1),(7);CREATE TABLE sources(source_kind TEXT,raw_source_id TEXT);INSERT INTO sources VALUES('notes','1')");
        let source = marker(&self.source).unwrap();
        let con = Connection::open(&self.side).unwrap();
        for (k, v) in [
            ("contract", contract(&self.db)),
            ("source_marker", source.clone()),
            ("source_fingerprint", "known".into()),
            ("completed_chunks", "2".into()),
            ("completed_generation", source),
            ("progress_identity", "source-v1".into()),
        ] {
            con.execute("INSERT INTO meta VALUES(?,?)", [k, &v])
                .unwrap();
        }
    }
    fn report(&self) -> V {
        inspect(&self.dir, &self.db, &V::Null)
    }
    fn append(&self) {
        self.source("INSERT INTO notes VALUES(2,'second')")
    }
}
#[test]
fn TestStatusCommandReportsAXIRowsWithoutWaitingForTheModel() {
    let f = Fixture::new();
    let row = f.report();
    let out = render(&json!({"running":false}), &[row], &[]);
    assert!(
        out.contains("databases[1]")
            && out.contains("fixture,notes")
            && out.contains("not running")
    );
}

#[test]
fn TestStatusRendererShowsNotCountedCandidateRows() {
    let row = json!({"database":"notes","candidates":"not counted","candidate_chunks":null});
    let out = render(&V::Null, &[row], &[]);
    assert!(out.contains("not counted"));
}

#[test]
fn TestStatusHelpSuggestsInstallOnlyWhenChunksAreMissing() {
    for (state, n, running, want) in [
        ("missing", 0, false, true),
        ("empty", 0, false, true),
        ("empty", 0, true, false),
        ("complete", 0, false, false),
        ("outdated", 1, false, false),
    ] {
        assert_eq!(
            help(
                &json!({"running":running}),
                &[json!({"state":state,"embedded_chunks":n})]
            )
            .iter()
            .any(|s| s.contains("vector install")),
            want
        )
    }
}

#[test]
fn TestFederationRejectsSidecarDatabaseCollisionsAndUnownedFiles() {
    let f = Fixture::new();
    let mut peer = f.db.clone();
    peer["database"] = "other".into();
    let path = f._lab.put(
        "registry.json",
        json!({"schema":2,"databases":[f.db,peer]}).to_string(),
    );
    assert!(registry(&path).unwrap_err().contains("share path"));
}

#[test]
fn TestProgressTreatsLegacySidecarIdentityAsUnknown() {
    let f = Fixture::new();
    f.seal();
    f.index(
        "DELETE FROM meta WHERE key IN ('source_marker','source_fingerprint','progress_identity')",
    );
    assert!(f.report()["candidate_chunks"].is_null());
    assert_eq!(f.report()["state"], "unknown");
}

#[test]
fn TestCostUnchangedSourceAndStoredStatus() {
    let f = Fixture::new();
    f.seal();
    let before = marker(&f.side);
    let row = f.report();
    for _ in 0..5 {
        assert_eq!(row, f.report());
    }
    assert_eq!(before, marker(&f.side));
}

#[test]
fn TestCompletedGenerationInvalidation() {
    let f = Fixture::new();
    f.seal();
    f.index("UPDATE meta SET value='old' WHERE key='completed_generation'");
    assert!(f.report()["candidate_chunks"].is_null());
}

#[test]
fn TestStatusDoesNotReadDeclaredText() {
    let f = Fixture::new();
    f.seal();
    f.source("CREATE VIEW failing AS SELECT missing(body) FROM notes; INSERT INTO notes VALUES(2,zeroblob(65536))");
    assert_eq!(f.report()["candidate_chunks"], 1);
}

#[test]
fn TestStatusAfterDeltaReportsCompleteUntilASourceIsWritten() {
    let f = Fixture::new();
    f.seal();
    assert_eq!(f.report()["state"], "complete");
    f.append();
    assert_eq!(f.report()["state"], "outdated");
}

#[test]
fn TestReportVectorizationTreatsSealedSidecarWithoutMarkerAsUnknown() {
    let f = Fixture::new();
    f.seal();
    f.index("DELETE FROM meta WHERE key='source_marker'");
    assert_eq!(f.report()["state"], "unknown");
}

#[test]
fn TestReportVectorizationReportsUnheldHeldAndInspectionError() {
    let f = Fixture::new();
    let p = suffixed(&f.side, ".index.lock");
    let lock = File::create(&p).unwrap();
    assert_eq!(f.report()["index_lock"], "unheld");
    lock.lock().unwrap();
    assert_eq!(f.report()["index_lock"], "held");
    drop(lock);
    fs::remove_file(&p).unwrap();
    fs::create_dir(&p).unwrap();
    assert_eq!(f.report()["index_lock"], "error");
}

#[test]
fn TestReportVectorizationRecommendsCompactForReclaimableEmbeddingPages() {
    let f = Fixture::new();
    f.seal();
    f.index("CREATE TABLE embeddings_vector_chunks00(id);INSERT INTO embeddings_vector_chunks00 VALUES(1),(2),(3),(4),(5)");
    let row = f.report();
    assert_eq!(row["compact_recommended"], true);
    assert!(help(&V::Null, &[row]).join(" ").contains("vector compact"));
}

#[test]
fn TestStatusSaysCandidatesNotCountedWithoutHighWaterID() {
    let f = Fixture::new();
    f.seal();
    f.index("DELETE FROM sources");
    f.append();
    let row = f.report();
    assert_eq!(row["candidates"], "not counted");
    assert!(row["candidate_chunks"].is_null());
}

#[test]
fn TestStatusAfterDeltaCountsCandidatesStillToEmbed() {
    let f = Fixture::new();
    f.seal();
    f.append();
    assert_eq!(f.report()["candidate_chunks"], 1);
    f.source("INSERT INTO notes VALUES(3,'third')");
    assert_eq!(f.report()["candidate_chunks"], 2);
}

#[test]
fn TestReportVectorizationReadsSidecarFactsAndNeverInventZero() {
    let f = Fixture::new();
    let missing = f.report();
    assert!(missing["embedded_chunks"].is_null() && missing["sidecar_bytes"].is_null());
    f.seal();
    let row = f.report();
    assert_eq!(row["sidecar_bytes"], fs::metadata(&f.side).unwrap().len());
    assert_eq!(row["embedded_chunks"], 2);
    assert!(row["last_write"].is_string());
}

#[test]
fn TestReportVectorizationUnknownNeverBecomesZeroWithoutACompletedCount() {
    let f = Fixture::new();
    f.seal();
    f.index("DELETE FROM meta WHERE key='completed_chunks'");
    assert!(f.report()["candidate_chunks"].is_null());
}

#[test]
fn TestReportVectorizationCountsDeclaredChunksExactly() {
    let f = Fixture::new();
    f.seal();
    assert_eq!(f.report()["candidate_chunks"], 2);
    assert_eq!(f.report()["embedded_chunks"], 2);
}

#[test]
fn TestReportVectorizationHidesCandidateCountFromOlderSourceSnapshot() {
    let f = Fixture::new();
    f.seal();
    f.index("DELETE FROM meta WHERE key='progress_identity'");
    f.append();
    let row = f.report();
    assert_eq!(row["state"], "outdated");
    assert!(row["candidate_chunks"].is_null());
}

#[test]
fn TestReportVectorizationMarksChangedCompletedSourceOutdated() {
    let f = Fixture::new();
    f.seal();
    f.source("UPDATE notes SET body='replacement'");
    assert_eq!(f.report()["state"], "outdated");
}

#[test]
fn TestReadSidecarSnapshotReturnsUnknownInsteadOfHighestID() {
    let f = Fixture::new();
    f.seal();
    f.index("INSERT INTO chunks VALUES(989898);DELETE FROM meta WHERE key='source_fingerprint'");
    let row = f.report();
    assert_eq!(row["embedded_chunks"], 3);
    assert!(row["candidate_chunks"].is_null());
}

#[test]
fn TestReportVectorizationReturnsUnknownWhenSidecarSnapshotCannotBeRead() {
    let f = Fixture::new();
    fs::write(&f.side, b"not SQLite").unwrap();
    let r = f.report();
    assert_eq!(r["state"], "unknown");
    assert!(r["embedded_chunks"].is_null());
}

#[test]
fn TestReportVectorizationTreatsSidecarStatErrorsAsUnknown() {
    let f = Fixture::new();
    symlink(&f.side, &f.side).unwrap();
    let r = f.report();
    assert_eq!(r["state"], "unknown");
    assert!(r["sidecar_bytes"].is_null());
}

#[test]
fn TestReportVectorizationRejectsFileFactsFromOlderSidecarGeneration() {
    let f = Fixture::new();
    f.seal();
    let old = f.report();
    fs::rename(&f.side, f.side.with_extension("saved")).unwrap();
    fs::write(&f.side, "bad").unwrap();
    let row = f.report();
    assert_ne!(old["sidecar_bytes"], row["sidecar_bytes"]);
    assert!(row["embedded_chunks"].is_null());
}

#[test]
fn TestSidecarFileFactsRejectCheckpointGenerationMix() {
    let f = Fixture::new();
    f.seal();
    let original = file_facts(&f.side).unwrap();
    let wal = suffixed(&f.side, "-wal");
    fs::write(&wal, [0; 64]).unwrap();
    assert_eq!(file_facts(&f.side).unwrap().0, original.0 + 64);
    fs::remove_file(wal).unwrap();
    assert_eq!(file_facts(&f.side).unwrap(), original);
}

#[test]
fn TestSourceFileMarkerRejectsCheckpointGenerationMix() {
    let f = Fixture::new();
    let wal = suffixed(&f.source, "-wal");
    let old = marker(&f.source);
    fs::write(&wal, []).unwrap();
    assert_eq!(old, marker(&f.source));
    fs::write(&wal, "changed").unwrap();
    assert_ne!(old, marker(&f.source));
}

#[test]
fn TestVerifiedDatabaseIdentityRejectsAChangedSourceSnapshot() {
    let f = Fixture::new();
    let old = marker(&f.source);
    let other = f.source.with_extension("new");
    fs::copy(&f.source, &other).unwrap();
    fs::rename(other, &f.source).unwrap();
    assert_ne!(old, marker(&f.source));
}

#[test]
fn TestReportVectorizationReturnsWhenADatabaseInspectBlocks() {
    let f = Fixture::new();
    f.seal();
    let (release, wait) = std::sync::mpsc::channel();
    let now = std::time::Instant::now();
    let r = bounded_inspect(&f.db, Duration::from_millis(40), move |_| {
        let _ = wait.recv_timeout(Duration::from_secs(3));
        json!({"state":"complete"})
    });
    let _ = release.send(());
    assert_eq!(r["state"], "unknown");
    assert!(now.elapsed() < Duration::from_secs(1));
}

fn claimed(d: &Lab, run: &str, start: &str) -> File {
    let p = d.put(".worker", format!("{} {run} {start}", std::process::id()));
    let lock = File::open(p).unwrap();
    lock.lock().unwrap();
    lock
}
fn identity() -> String {
    process_start(std::process::id() as i32).unwrap()
}
fn record(d: &Lab, run: &str, db: &str) {
    d.put(
        ".worker-status.json",
        json!({"pid":std::process::id(),"run_id":run,"backend":"cpu","database":db}).to_string(),
    );
}
#[test]
fn TestWorkerClaimDistinguishesLiveAndStaleProcesses() {
    let d = Lab::new();
    let lock = claimed(&d, "run", &identity());
    assert_eq!(worker(&d)["running"], true);
    drop(lock);
    let _lock = claimed(&d, "stale", "old");
    assert_eq!(worker(&d)["running"], false);
}

#[test]
fn TestWorkerRunningRequiresTheClaimOwnerLock() {
    let d = Lab::new();
    let lock = claimed(&d, "current", &identity());
    drop(lock);
    assert_eq!(worker(&d)["running"], false);
}

#[test]
fn TestEmbeddingSchedulerRecordsTheDatabaseItIsEmbedding() {
    let d = Lab::new();
    let _lock = claimed(&d, "current", &identity());
    record(&d, "current", "notes");
    assert_eq!(worker(&d)["database"], "notes");
}

#[test]
fn TestWorkerStatusRejectsActivityFromAnotherRun() {
    let d = Lab::new();
    let _lock = claimed(&d, "a", &identity());
    record(&d, "b", "other");
    let r = worker(&d);
    assert_eq!(r["running"], true);
    assert!(r["database"].is_null() && r["backend"].is_null());
}

#[test]
fn TestUpdateWorkerActivityReplacesCurrentRecord() {
    let d = Lab::new();
    let _lock = claimed(&d, "run", &identity());
    record(&d, "run", "one");
    assert_eq!(worker(&d)["database"], "one");
    record(&d, "run", "two");
    assert_eq!(worker(&d)["database"], "two");
}
fn ops() -> Fixture {
    let mut f = Fixture::new();
    f.db["plugin"] = "roca-ops".into();
    f.db["database"] = "ops".into();
    fs::create_dir_all(f.dir.root.join("roca-ops")).unwrap();
    f.source = source_path(&f.dir, &f.db);
    f.side = sidecar(&f.source);
    f.source("CREATE TABLE memories(id INTEGER PRIMARY KEY,legacy_id INTEGER);INSERT INTO memories VALUES(1,42)");
    f.seal();
    f.index("ALTER TABLE chunks ADD COLUMN source_kind TEXT;ALTER TABLE chunks ADD COLUMN source_id TEXT;UPDATE chunks SET source_kind='memories',source_id='memories/42'");
    f
}
#[test]
fn TestReportVectorizationMarksOpsLegacySidecarInvalid() {
    let f = ops();
    assert_eq!(f.report()["state"], "invalid");
    f.index("UPDATE chunks SET source_id='memories/1'");
    assert_eq!(f.report()["state"], "complete");
}

#[test]
fn TestReportVectorizationReportsUnknownWhileOpsIdentitiesAreLocked() {
    let f = ops();
    let con = Connection::open(&f.source).unwrap();
    con.execute_batch(
        "PRAGMA journal_mode=DELETE; BEGIN EXCLUSIVE; UPDATE memories SET legacy_id=NULL",
    )
    .unwrap();
    assert_eq!(f.report()["state"], "unknown");
}
