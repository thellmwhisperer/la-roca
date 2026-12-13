#![allow(non_snake_case)]
use super::*;
use crate::memory::service_tests::Lab;

const HISTORY: &str =
    "INSERT INTO memories(layer,content,origin) VALUES('discovery','alpha lighthouse','agent')";
fn world(p: &Lab, seed: &str) -> Connection {
    let db = p.core();
    fs::create_dir_all(p.corpus.parent().unwrap()).unwrap();
    let corpus = connect(&p.corpus, false).unwrap();
    corpus
        .execute_batch(include_str!("../../src/db/schema/schema.sql"))
        .unwrap();
    adoption::lexical(&corpus, true).unwrap();
    drop(corpus);
    db.execute(
        "ATTACH ? AS plugin_roca_corpus",
        [p.corpus.to_str().unwrap()],
    )
    .unwrap();
    db.execute_batch(seed).unwrap();
    adoption::lexical(&db, true).unwrap();
    db
}
fn prove(db: &Connection) -> Res<Value> {
    proof(db, Duration::from_secs(5))
}
#[test]
fn TestProofAsksTheIndexForAWordTheDatabaseHolds() {
    let p = Lab::new();
    let db = world(&p, HISTORY);
    let report = prove(&db).unwrap();
    assert_eq!(report["ready"], true);
    assert_eq!(report["word"], "lighthouse");
    assert_eq!(report["matches"], 1);
    assert!(
        p.string("SELECT content FROM memories")
            .contains(report["word"].as_str().unwrap())
    )
}
#[test]
fn TestProofSaysEmptyRatherThanBrokenOnAFreshDatabase() {
    let p = Lab::new();
    let db = world(&p, "");
    let report = prove(&db).unwrap();
    assert_eq!(report["ready"], false);
    assert_eq!(report["empty"], true);
    assert!(!report["reason"].as_str().unwrap().is_empty())
}
#[test]
fn TestProofTreatsTokenlessHistoryAsNothingSearchable() {
    let p = Lab::new();
    let db = world(
        &p,
        "INSERT INTO memories(layer,content,origin) VALUES ('discovery','😀','agent')",
    );
    let report = prove(&db).unwrap();
    assert_eq!(report["empty"], true);
    assert_eq!(report["matches"], 0)
}
#[test]
fn TestProofRefusesToCallAnEmptiedIndexEmpty() {
    let p = Lab::new();
    let db = world(&p, HISTORY);
    for index in [
        "memories_fts",
        "exchanges_fts",
        "sessions_fts",
        "thinking_fts",
    ] {
        db.execute_batch(&format!(
            "INSERT INTO {index}({index}) VALUES('delete-all')"
        ))
        .unwrap()
    }
    let error = prove(&db).unwrap_err();
    assert!(
        error.contains("lighthouse") && error.contains("did not answer"),
        "{error}"
    )
}
#[test]
fn TestProofSkipsANewerTokenlessRow() {
    let p = Lab::new();
    let db = world(&p, HISTORY);
    db.execute_batch(
        "INSERT INTO memories(layer,content,origin) VALUES ('discovery','😀','agent')",
    )
    .unwrap();
    let report = prove(&db).unwrap();
    assert_eq!(report["word"], "lighthouse");
    assert_eq!(report["matches"], 1)
}
#[test]
fn TestProofUsesEveryIndexedColumn() {
    let p = Lab::new();
    let db = world(
        &p,
        "INSERT INTO sessions(session_id,project,title) VALUES ('project-only','harbour','')",
    );
    let report = prove(&db).unwrap();
    assert_eq!(report["ready"], true);
    assert_eq!(report["word"], "harbour");
    assert_eq!(report["matches"], 1)
}
#[test]
fn TestProofTreatsAMissingIndexAsAFaultWhenItsSourceHasHistory() {
    let p = Lab::new();
    let db = world(&p, HISTORY);
    db.execute_batch("DROP TABLE memories_fts").unwrap();
    let e = prove(&db).unwrap_err();
    assert!(
        e.contains("memories_fts") && e.contains("lighthouse"),
        "{e}"
    )
}
#[test]
fn TestProofDoesNotLetAHealthySourceMaskABrokenSiblingIndex() {
    let p = Lab::new();
    let db = world(&p, HISTORY);
    db.execute_batch("INSERT INTO sessions(session_id,project,title) VALUES('broken-sibling','harbour','broken sibling');INSERT INTO sessions_fts(sessions_fts) VALUES('delete-all')").unwrap();
    let e = prove(&db).unwrap_err();
    assert!(e.contains("sessions") && e.contains("sibling"), "{e}")
}
#[test]
fn TestInitOnAHealthyLargeCorpusProvesWordSearchWithoutRebuilding() {
    let p = Lab::new();
    let db = world(
        &p,
        "INSERT INTO sessions(session_id,title) VALUES('s','');WITH RECURSIVE n(x) AS(SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<200000) INSERT INTO exchanges(session_id,exchange_number,human_text,agent_text) SELECT 's',x,CASE WHEN x BETWEEN 100000 AND 149999 THEN 'lighthouse keeper' END,NULL FROM n",
    );
    let before = db.total_changes();
    assert!(!adoption::lexical(&db, true).unwrap());
    let report = proof(&db, Duration::from_secs(1)).unwrap();
    assert_eq!(report["ready"], true);
    assert_eq!(report["word"], "lighthouse");
    assert_eq!(report["matches"], 50);
    assert_eq!(report["capped"], true);
    assert_eq!(db.total_changes(), before)
}
#[test]
fn TestInitKeepsTimeoutWhenAnotherSurfaceHasAFastFault() {
    let p = Lab::new();
    let db = world(&p, HISTORY);
    db.execute_batch("INSERT INTO sessions(session_id,title) VALUES('session-fast-fault','harbour');INSERT INTO sessions_fts(sessions_fts) VALUES('delete-all');WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<500) INSERT INTO memories(layer,content,origin) SELECT 'fact',printf('%*s',131072,' '),'agent' FROM n").unwrap();
    let before = db.total_changes();
    let e = proof(&db, Duration::from_millis(5)).unwrap_err();
    assert!(e.contains("could not be proven in time"), "{e}");
    assert_eq!(db.total_changes(), before);
    assert_eq!(
        p.num("SELECT count(*) FROM sessions_fts WHERE sessions_fts MATCH 'harbour'"),
        0
    )
}
#[test]
fn TestATimedOutProbeIsReportedAndDoesNotRebuild() {
    let p = Lab::new();
    let db = world(&p, HISTORY);
    let before = db.total_changes();
    let e = proof(&db, Duration::from_nanos(1)).unwrap_err();
    assert!(
        e.contains("could not be proven in time")
            && e.contains("index was left as it was")
            && e.contains("retry with ")
            && e.contains("roca init"),
        "{e}"
    );
    assert_eq!(db.total_changes(), before);
    assert_eq!(prove(&db).unwrap()["matches"], 1)
}

#[test]
fn TestWordProofIncludesAndRebuildsOperationalHistory() {
    let p = Lab::new();
    let db = world(&p, "");
    bundles::ensure(&p, bundles::OPS).unwrap();
    db.execute("ATTACH ? AS plugin_roca_ops", [p.ops.to_string_lossy()])
        .unwrap();
    db.execute_batch("INSERT INTO plugin_roca_ops.memories(layer,content,origin) VALUES('handoff','harbour lighthouse','agent')").unwrap();
    let ready = prove(&db).unwrap();
    assert_eq!(ready["word"], "lighthouse");
    assert_eq!(ready["ready"], true);
    db.execute_batch("INSERT INTO plugin_roca_ops.memories_fts(memories_fts) VALUES('delete-all')")
        .unwrap();
    let error = prove(&db).unwrap_err();
    assert!(error.contains("lighthouse"), "{error}");
    drop(db);
    fs::write(&p.config, "[features]\nroca_ops=true\n").unwrap();
    rebuild(&p, &config_toml(&p).unwrap()).unwrap();
    let restored = open(&p, true, false).unwrap();
    assert_eq!(prove(&restored).unwrap(), ready);
}
#[test]
fn TestWordProofIncludesBrokenCorpusBesideHealthyCore() {
    let p = Lab::new();
    let db = world(
        &p,
        "INSERT INTO memories(layer,content,origin) VALUES('fact','healthy core lighthouse','agent')",
    );
    assert_eq!(prove(&db).unwrap()["word"], "lighthouse");
    db.execute_batch("INSERT INTO plugin_roca_corpus.memories(layer,content,origin) VALUES('fact','broken corpus harbour','agent');INSERT INTO plugin_roca_corpus.memories_fts(memories_fts) VALUES('delete-all')").unwrap();
    let failure = prove(&db).unwrap_err();
    assert!(
        failure.contains("harbour") && failure.contains("did not answer"),
        "{failure}"
    );
}
