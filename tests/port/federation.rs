#![allow(non_snake_case)]
use super::*;
use crate::port_lab::Lab;
use std::{cell::RefCell, fs};
struct Store {
    lab: Lab,
    dir: Directories,
    row: V,
    sql: RefCell<Vec<String>>,
    texts: RefCell<Vec<String>>,
}
impl Reader for Store {
    fn pages(
        &self,
        sql: String,
        cursor: bool,
        mut visit: impl FnMut(Vec<V>) -> Result<()>,
    ) -> Result<()> {
        self.sql.borrow_mut().push(sql.clone());
        let conn = self.db();
        let mut stmt = conn.prepare(&sql)?;
        let names: Vec<_> = stmt.column_names().iter().map(|s| s.to_string()).collect();
        let mut rows = stmt.query([])?;
        let mut page = vec![];
        while let Some(row) = rows.next()? {
            let mut doc = json!({});
            for (i, k) in names.iter().enumerate() {
                doc[k] = json!(row.get::<_, Option<String>>(i)?)
            }
            page.push(doc);
            if cursor && page.len() == 500 {
                visit(std::mem::take(&mut page))?;
            }
        }
        visit(page)
    }
}
fn vector(text: &str) -> Vec<f32> {
    let mut out = vec![-1.; 768];
    if text.contains("green") {
        out[..384].fill(1.)
    } else {
        out[384..].fill(1.)
    }
    out
}
fn table(name: &str) -> V {
    json!({"name":name,"id_column":"id","text_columns":["body"],"time_columns":["created"]})
}
impl Store {
    fn new() -> Self {
        register();
        let lab = Lab::new();
        let dir = Directories {
            root: lab.join("plugins"),
            state: lab.join("state"),
        };
        let row = json!({"plugin":"test","path":"notes.db","alias":"main","database":"notes","tables":[table("notes")]});
        fs::create_dir_all(dir.root.join("test")).unwrap();
        let f = Self {
            lab,
            dir,
            row,
            sql: RefCell::default(),
            texts: RefCell::default(),
        };
        f.registry();
        f.write("CREATE TABLE notes(id TEXT PRIMARY KEY,body TEXT,created TEXT);INSERT INTO notes VALUES('a','green leaf','2024-01-01'),('b','blue','2023-10-03')");
        f
    }
    fn registry(&self) {
        self.lab.put(
            "plugins/vector-registry.json",
            json!({"schema":2,"databases":[self.row]}).to_string(),
        );
    }
    fn db(&self) -> Connection {
        Connection::open(status::source_path(&self.dir, &self.row)).unwrap()
    }
    fn write(&self, sql: &str) {
        self.db().execute_batch(sql).unwrap()
    }
    fn side(&self) -> Connection {
        Connection::open(status::sidecar(&status::source_path(&self.dir, &self.row))).unwrap()
    }
    fn scan(&self, source: &str) -> [usize; 7] {
        index(
            &self.dir,
            self,
            &self.row,
            source,
            |_, texts| {
                self.texts.borrow_mut().extend_from_slice(texts);
                Ok(texts.iter().map(|v| vector(v)).collect())
            },
            setup::MODEL,
            false,
            false,
        )
        .unwrap()
    }
    fn scope(&self) -> V {
        json!({"databases":["notes"],"selected":[{"database":"notes","source":"plugin:test"}]})
    }
    fn search(&self, req: V) -> V {
        query(&self.dir, self, &req, self.scope(), |_, texts| {
            Ok(texts.iter().map(|v| vector(v)).collect())
        })
        .unwrap()
    }
    fn hits(&self) -> V {
        self.search(json!({"query":"green"}))["results"].take()
    }
    fn count(&self, sql: &str) -> i64 {
        self.side().query_row(sql, [], |r| r.get(0)).unwrap()
    }
}
#[test]
fn TestTokenChunksHonorSizeOverlapAndBoundaries() {
    let text = (0..551)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let parts = windows(&text, &V::Null);
    assert_eq!(parts.len(), 4);
    assert_eq!(parts[0].split_whitespace().count(), 250);
    assert!(parts[1].starts_with("150 "));
    assert!(parts[3].ends_with("550"));
}

#[test]
fn TestTokenChunksKeepAShortDocumentAsOneChunk() {
    let text = "short human question about rest";
    assert_eq!(windows(text, &V::Null), [text]);
}

#[test]
fn TestTokenChunksRejectInvalidWindows() {
    for (n, overlap) in [(0, 0), (4, 4)] {
        assert!(split_windows("abc def", vec![(0, 3), (4, 7)], n, overlap).is_empty())
    }
    assert!(windows("", &V::Null).is_empty());
}

#[test]
fn TestTokenChunksPreserveUnicodeWordBoundaries() {
    let text = "café 🙂 mañana";
    assert_eq!(
        split_windows(text, vec![(0, 5), (6, 10), (11, text.len())], 2, 1),
        ["café 🙂", "🙂 mañana"]
    );
}

#[test]
fn TestChunkHeaderUsesTitleAndYearMonth() {
    for (title, date, want) in [
        (
            "Night shift rest",
            "2026-03-18T04:12:00Z",
            "[Night shift rest · 2026-03] ",
        ),
        ("Night shift rest", "", "[Night shift rest] "),
        ("", "2026-03-18", "[2026-03] "),
        ("", "bad", ""),
    ] {
        assert_eq!(
            header(&json!({"context_title":title,"context_time":date})),
            want
        )
    }
}

#[test]
fn TestChunkHeaderSanitizesAndBoundsContext() {
    let msg = header(
        &json!({"context_title":"meaningful wellbeing ".repeat(12),"context_time":"2026-03-18"}),
    );
    assert!(msg.chars().count() <= 93 && msg.ends_with("… · 2026-03] "));
    assert_eq!(
        header(
            &json!({"context_title":"{\"source\":\"/hidden/file\"}","context_project":"Human project"})
        ),
        "[Human project] "
    );
}

#[test]
fn TestExpandedQueriesWrapTheRawQueryInStaticTemplates() {
    assert_eq!(
        prompts(&json!({"query":"huerto urbano","expand_templates":true})).unwrap(),
        [
            "search_query: huerto urbano",
            "search_query: qué se habló sobre: huerto urbano",
            "search_query: cómo afectó huerto urbano",
            "search_query: what was discussed about huerto urbano"
        ]
    );
}

#[test]
fn TestExpandWithUsesTheSuppliedTemplatesOrNone() {
    assert_eq!(
        prompts(&json!({"query":"garden","templates":["about %s"],"expand_templates":true}))
            .unwrap(),
        ["search_query: garden", "search_query: about garden"]
    );
    assert_eq!(
        prompts(&json!({"query":"garden"})).unwrap(),
        ["search_query: garden"]
    );
}

#[test]
fn TestExpandedQueriesSkipEmptyInput() {
    assert!(
        prompts(&json!({"query":"  ","expand_templates":true}))
            .unwrap_err()
            .to_string()
            .contains("empty")
    );
}

#[test]
fn TestChunksOverlapWithoutRepeatingTerminalChunk() {
    let t = json!({"chunking":{"max_chars":4,"overlap_chars":2}});
    assert_eq!(windows("abcdefgh", &t), ["abcd", "cdef", "efgh"]);
}

#[test]
fn TestFederationBuildsOwnedSidecarsAndGarbageCollectsByDelta() {
    let f = Store::new();
    assert_eq!(f.scan("")[1], 2);
    assert_eq!(metadata(&f.side(), "owner").unwrap(), "test/notes");
    f.write("DELETE FROM notes WHERE id='a'");
    assert_eq!(f.scan("")[3], 1);
    assert_eq!(f.count("SELECT COUNT(*) FROM chunks"), 1);
}

#[test]
fn TestQueryExpandedLiftsBareNounsAndFloorsWeakNeighbors() {
    let f = Store::new();
    f.scan("");
    let r=f.search(json!({"query":"leaf","k":1,"expand_templates":true,"templates":["green %s"],"min_score":0.8}));
    assert_eq!(r["results"].as_array().unwrap().len(), 2);
    assert!(
        items(&r["results"])
            .iter()
            .all(|h| h["score"].as_f64().unwrap() > 0.8)
    );
}

#[test]
fn TestQueryExpandedBatchesDeclaredSourceResolution() {
    let f = Store::new();
    f.scan("");
    f.sql.borrow_mut().clear();
    assert_eq!(items(&f.hits()).len(), 2);
    let sql = f.sql.borrow();
    assert_eq!(sql.len(), 1);
    assert!(sql[0].contains(" IN ("));
}

#[test]
fn TestFederationQueryUsesTheCoreRuntimeInventory() {
    let f = Store::new();
    f.scan("");
    let scope =
        json!({"databases":["other"],"selected":[{"database":"other","source":"plugin:other"}]});
    let r = query(&f.dir, &f, &json!({"query":"x"}), scope, |_, _| panic!()).unwrap();
    assert_eq!(r["databases"], json!(["other"]));
    assert!(items(&r["results"]).is_empty());
}

#[test]
fn TestResolveSourcesUsesRawIDPredicate() {
    let f = Store::new();
    f.scan("");
    f.hits();
    let sql = f.sql.borrow();
    let sql = sql.last().unwrap();
    assert!(sql.contains("WHERE \"id\" IN (") && !sql.contains("WHERE CAST("));
}

#[test]
fn TestFederationSealsEmptySidecarWithDimensions() {
    let f = Store::new();
    f.write("DELETE FROM notes");
    assert_eq!(f.scan("")[6], 0);
    let c = f.side();
    assert_eq!(metadata(&c, "dimensions").unwrap(), "768");
    assert!(!metadata(&c, "completed_generation").unwrap().is_empty());
}

#[test]
fn TestResweepGarbageCollectsStaleTrailingChunks() {
    let mut f = Store::new();
    f.row["tables"][0]["chunking"] = json!({"max_chars":4,"overlap_chars":1});
    assert!(f.scan("")[6] > 2);
    f.write("UPDATE notes SET body='tiny' WHERE id='a'");
    assert!(f.scan("")[3] > 0);
    assert_eq!(f.count("SELECT COUNT(*) FROM chunks"), 2);
}

#[test]
fn TestDeclaredWalkEmitsPerColumnChunkIdentity() {
    let mut f = Store::new();
    f.row["tables"][0]["text_columns"] = json!(["body", "created"]);
    assert_eq!(f.scan("")[6], 4);
    assert_eq!(f.count("SELECT COUNT(DISTINCT text_column) FROM chunks"), 2);
}

#[test]
fn TestEmbeddingInputPrependsHeaderWithoutStoringIt() {
    let f = Store::new();
    f.scan("");
    assert!(f.texts.borrow()[0].contains("[2024-01] green leaf"));
    assert_eq!(f.hits()[0]["text"], "green leaf");
}

#[test]
fn TestDeclaredPagesNewestFirst() {
    let f = Store::new();
    f.scan("");
    assert!(f.texts.borrow()[0].contains("green leaf"));
    assert!(f.texts.borrow()[1].contains("blue"));
}

#[test]
fn TestLocatorRecordsTextColumn() {
    let f = Store::new();
    f.scan("");
    assert_eq!(f.count("SELECT COUNT(*) FROM chunks WHERE json_extract(locator,'$.text_column')=text_column AND text_column='body'"),2);
}

#[test]
fn TestDeltaIndexIsIdempotentAndMapsResultsBackToCore() {
    let f = Store::new();
    f.scan("");
    assert_eq!(f.scan("")[4], 2);
    f.write("UPDATE notes SET body='green update' WHERE id='a'");
    assert_eq!(f.scan("")[2], 1);
    assert_eq!(f.hits()[0]["text"], "green update");
}

#[test]
fn TestQueryDeduplicatesChunksByStableSource() {
    let mut f = Store::new();
    f.row["tables"][0]["chunking"] = json!({"max_chars":5,"overlap_chars":1});
    f.scan("");
    assert!(f.count("SELECT COUNT(*) FROM chunks") > 2);
    assert_eq!(items(&f.hits()).len(), 2);
}

impl Store {
    fn refresh(
        &self,
        install: bool,
        rebuild: bool,
        embed: impl Fn(&str, &[String]) -> std::result::Result<Vec<Vec<f32>>, String>,
    ) -> Result<[usize; 7]> {
        index(
            &self.dir,
            self,
            &self.row,
            "",
            embed,
            setup::MODEL,
            rebuild,
            install,
        )
    }
    fn many(&self, n: usize) {
        self.write(&format!("WITH RECURSIVE seq(i) AS(VALUES(1) UNION ALL SELECT i+1 FROM seq WHERE i<{n}) INSERT INTO notes SELECT CAST(i AS TEXT),'blue k'||i,'2001-01-01' FROM seq"))
    }
    fn interrupt(&self, install: bool, rebuild: bool) -> String {
        let calls = std::cell::Cell::new(0);
        self.refresh(install, rebuild, |_, texts| {
            if calls.replace(calls.get() + 1) > 0 {
                return Err("batch failure".into());
            }
            Ok(texts.iter().map(|t| vector(t)).collect())
        })
        .unwrap_err()
        .to_string()
    }
    fn side_path(&self) -> std::path::PathBuf {
        status::sidecar(&status::source_path(&self.dir, &self.row))
    }
    fn words(&self, words: &str) {
        self.write(&format!(
            "UPDATE notes SET body={} WHERE id='a'",
            literal(words)
        ))
    }
    fn dual(&mut self, tables: &str) {
        self.write(&format!("CREATE TABLE {tables} AS SELECT * FROM notes"));
        self.row["tables"]
            .as_array_mut()
            .unwrap()
            .push(table(tables));
        self.registry()
    }
}
#[test]
fn TestCostFederationBatchTransactionsAndResume() {
    let f = Store::new();
    f.many(132);
    assert_eq!(f.interrupt(true, false), "batch failure");
    assert_eq!(f.count("SELECT COUNT(*) FROM chunks"), 64);
    let stats = f.scan("");
    assert_eq!((stats[4], stats[1]), (64, 70));
    assert_eq!(f.count("SELECT COUNT(*) FROM embeddings"), 134);
}

#[test]
fn TestBatchProgressFailureRollsBackEmbeddings() {
    let f = Store::new();
    f.many(65);
    assert_eq!(f.interrupt(false, false), "batch failure");
    f.scan("");
    f.words("replacement");
    let prev = metadata(&f.side(), "source_marker").unwrap();
    assert_eq!(f.interrupt(false, true), "batch failure");
    assert_eq!(metadata(&f.side(), "source_marker").unwrap(), prev);
    assert_eq!(f.count("SELECT COUNT(*) FROM chunks"), 67);
}

#[test]
fn TestCoreCLIPaginatesEmptyTimestampsAndCarriesProjectContext() {
    let f = Store::new();
    f.many(501);
    f.write("UPDATE notes SET created=NULL");
    assert_eq!(f.scan("")[6], 503);
    assert_eq!(f.texts.borrow().len(), 503);
    assert!(f.texts.borrow().iter().all(|s| !s.contains('[')));
}

#[test]
fn TestCoreCLIThinkingHeaderFallsBackToSessionProject() {
    let row = json!({"plugin":"roca-corpus","alias":"main","tables":[{"name":"sessions","id_column":"session_id","columns":["title","project"]}]});
    let mut t = table("thinking_blocks");
    t["columns"] = json!(["session_id"]);
    let sql = select(&row, &t, None);
    assert!(sql.contains("ctx.project") && sql.contains("ctx.title"));
    assert_eq!(
        header(&json!({"context_project":"human project"})),
        "[human project] "
    );
}

#[test]
fn TestCoreCLIResolvesLiveTextAndQuotesStoredLocators() {
    let f = Store::new();
    f.write("INSERT INTO notes VALUES('a''b','green leaf','2024')");
    f.scan("");
    f.write("UPDATE notes SET body='current' WHERE id='a''b'");
    assert!(
        items(&f.hits())
            .iter()
            .any(|r| r["id"] == "a'b" && r["text"] == "current")
    );
}

#[test]
fn TestCoreCLIResolvesDistinctMemoriesSharingALocator() {
    let mut f = Store::new();
    f.dual("memories");
    f.write("UPDATE memories SET created='2024-01-01',body='same'");
    f.scan("");
    let h = f.hits();
    let ids = items(&h)
        .iter()
        .filter(|r| r["table"] == "memories")
        .map(|v| s(&v["id"]))
        .collect::<HashSet<_>>();
    assert_eq!(ids, HashSet::from(["a", "b"]));
}

#[test]
fn TestCoreCLIResolvesDistinctThinkingBlocksSharingALocator() {
    let mut f = Store::new();
    f.dual("thinking_blocks");
    f.write("UPDATE thinking_blocks SET body='thought', created='2024-01-01'");
    f.scan("");
    let h = f.hits();
    let ids = items(&h)
        .iter()
        .filter(|r| r["table"] == "thinking_blocks")
        .map(|v| s(&v["source_id"]))
        .collect::<HashSet<_>>();
    assert_eq!(ids.len(), 2);
}

#[test]
fn TestLargeCoreIdentifiersRemainExactAcrossJSON() {
    let f = Store::new();
    f.write("UPDATE notes SET id='9007199254740993' WHERE id='a'");
    f.scan("");
    assert_eq!(f.hits()[0]["id"], "9007199254740993");
}

#[test]
fn TestQueryExpandedResolvesSessionSnippetsFromTheCatalog() {
    let mut f = Store::new();
    f.dual("sessions");
    f.write("UPDATE sessions SET body='human project' WHERE id='b'");
    f.scan("");
    let out = f.search(json!({"query":"blue","expand_templates":true}));
    assert!(
        items(&out["results"])
            .iter()
            .any(|h| h["table"] == "sessions" && h["id"] == "b" && h["text"] == "human project")
    );
}

#[test]
fn TestFederationDefaultSearchIncludesLargeSidecars() {
    let f = Store::new();
    f.many(802);
    f.scan("");
    assert_eq!(f.hits()[0]["id"], "a");
    assert_eq!(f.count("SELECT COUNT(*) FROM chunks"), 804);
}

#[test]
fn TestFederationReportsSidecarOpenFailures() {
    let f = Store::new();
    f.scan("");
    f.side()
        .execute("UPDATE meta SET value='other/owner' WHERE key='owner'", [])
        .unwrap();
    let result = query(
        &f.dir,
        &f,
        &json!({"query":"blue"}),
        f.scope(),
        |_, _| panic!(),
    );
    assert!(result.unwrap_err().to_string().contains("owner"));
}

#[test]
fn TestDeltaSealsStatusAfterSourceChangeTimeMoves() {
    let f = Store::new();
    f.scan("");
    let old = metadata(&f.side(), "source_marker").unwrap();
    f.words("different body");
    f.scan("");
    let seal = metadata(&f.side(), "source_marker").unwrap();
    assert_ne!(old, seal);
    assert_eq!(
        seal,
        status::marker(&status::source_path(&f.dir, &f.row)).unwrap()
    );
}

#[test]
fn TestRefreshedSourceSealKeepsIndexedIdentityWhenSourceChanges() {
    let f = Store::new();
    f.scan("");
    let prev = metadata(&f.side(), "source_marker").unwrap();
    f.words("replacement");
    let res = f.refresh(false, false, |_, t| {
        f.words("after");
        Ok(t.iter().map(|t| vector(t)).collect())
    });
    assert!(res.unwrap_err().to_string().contains("source changed"));
    assert_eq!(metadata(&f.side(), "source_marker").unwrap(), prev);
}

#[test]
fn TestRefreshedSourceSealPreservesIdentityWhenMarkerReadFails() {
    let f = Store::new();
    f.scan("");
    let prev = metadata(&f.side(), "source_fingerprint").unwrap();
    f.words("replacement");
    let res = f.refresh(false, false, |_, t| {
        fs::remove_file(status::source_path(&f.dir, &f.row)).unwrap();
        Ok(t.iter().map(|t| vector(t)).collect())
    });
    assert!(res.is_err());
    assert_eq!(metadata(&f.side(), "source_fingerprint").unwrap(), prev);
}

#[test]
fn TestChronologicalContractChangeDoesNotReembedExistingChunks() {
    let mut f = Store::new();
    f.scan("");
    f.write("ALTER TABLE notes ADD COLUMN seen TEXT;UPDATE notes SET seen=created");
    f.row["tables"][0]["time_columns"] = json!(["seen"]);
    f.texts.borrow_mut().clear();
    assert_eq!(f.scan("")[4], 2);
    assert!(f.texts.borrow().is_empty());
}

#[test]
fn TestLegacySeedReembedsWhenContextChangesEmbeddingInput() {
    let f = Store::new();
    f.scan("");
    f.write("UPDATE notes SET created='2026-03-01' WHERE id='a'");
    assert_eq!(f.scan("")[2], 1);
    assert!(f.texts.borrow().last().unwrap().contains("[2026-03]"));
}

#[test]
fn TestFederationTargetedDeltaPreservesOtherTablesAndCorpusQueryCompatibility() {
    let mut f = Store::new();
    f.dual("sessions");
    f.scan("");
    f.words("x");
    f.write("DELETE FROM sessions");
    let s = f.scan("notes");
    assert_eq!(s[2], 1);
    assert_eq!(
        f.count("SELECT COUNT(*) FROM chunks WHERE source_kind='sessions'"),
        2
    );
}

#[test]
fn TestResolveSourcesAlignsUnionArmsAcrossChunkGenerations() {
    let mut f = Store::new();
    f.dual("other");
    f.row["tables"][1]["text_columns"] = json!(["body", "created"]);
    f.registry();
    f.scan("");
    let hits = f.hits();
    assert_eq!(items(&hits).len(), 4);
    assert!(
        items(&hits)
            .iter()
            .any(|h| h["text"] == "green leaf\n\n2024-01-01")
    );
}

#[test]
fn TestMixedChunkPolicySidecarStaysQueryable() {
    let mut f = Store::new();
    f.scan("");
    f.row["tables"][0]["chunking"] = json!({"max_chars":4,"overlap_chars":1});
    f.registry();
    assert_eq!(f.hits()[0]["text"], "green leaf");
    f.scan("");
    assert_eq!(f.hits()[0]["text"], "green leaf");
}

#[test]
fn TestInitOwnedSidecarSatisfiesOwnerCheck() {
    let f = Store::new();
    f.scan("");
    assert_eq!(metadata(&f.side(), "owner").unwrap(), status::owner(&f.row));
    assert_eq!(f.hits()[0]["database"], "notes");
}

#[test]
fn TestAnInterruptedIndexStillAnswersWithTheRowsItAlreadyWrote() {
    let f = Store::new();
    f.many(100);
    assert_eq!(f.interrupt(true, false), "batch failure");
    assert_eq!(f.hits()[0]["id"], "a");
    assert!(
        metadata(&f.side(), "completed_generation")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn TestProgressCountsHistoryReadAgainstHistoryDeclared() {
    let f = Store::new();
    f.scan("");
    assert_eq!(metadata(&f.side(), "completed_sources").unwrap(), "2");
    assert_eq!(metadata(&f.side(), "completed_chunks").unwrap(), "2");
}

#[test]
fn TestReembedIsIdempotentAcrossInterruptAndRerun() {
    let f = Store::new();
    f.many(80);
    f.scan("");
    assert_eq!(f.interrupt(false, true), "batch failure");
    assert_eq!(f.scan("")[4], 82);
    assert_eq!(f.count("SELECT count(*) FROM ann_embeddings"), 82);
}

#[test]
fn TestIndexLockNamesItsHolderAndHonoursCancellation() {
    let f = Store::new();
    let p = status::suffixed(&f.side_path(), ".index.lock");
    let lock = File::create(&p).unwrap();
    lock.lock().unwrap();
    let start = Instant::now();
    let e = f.refresh(false, false, |_, _| panic!()).unwrap_err();
    assert!(e.to_string().contains(p.to_str().unwrap()));
    assert!(start.elapsed().as_secs() < 1);
}

#[test]
fn TestPreExistingIndexLockIsNotReowned() {
    let f = Store::new();
    let p = status::suffixed(&f.side_path(), ".index.lock");
    let handle = File::create(&p).unwrap();
    let prior = handle.metadata().unwrap();
    f.scan("");
    let now = fs::metadata(&p).unwrap();
    assert_eq!(prior.ino(), now.ino());
    assert_eq!(prior.uid(), now.uid());
}

#[test]
fn TestIndexLockRejectsSymlinkWithoutTouchingTarget() {
    let f = Store::new();
    let p = status::suffixed(&f.side_path(), ".index.lock");
    let target = f.lab.put("other", "original");
    std::os::unix::fs::symlink(&target, &p).unwrap();
    assert!(f.refresh(false, false, |_, _| panic!()).is_err());
    assert_eq!(fs::read(target).unwrap(), b"original");
}

#[test]
fn TestVectorQueryIgnoresWithdrawnMemoryTables() {
    let mut f = Store::new();
    f.dual("memories");
    f.scan("");
    f.row["tables"].as_array_mut().unwrap().pop();
    f.registry();
    assert!(items(&f.hits()).iter().all(|r| r["table"] == "notes"));
    assert_eq!(items(&f.hits()).len(), 2);
}

#[test]
fn TestDeclaredCorpusPagesNewestFirst() {
    let mut f = Store::new();
    f.write("UPDATE notes SET created='2027-12-03' WHERE id='b'");
    fs::rename(f.dir.root.join("test"), f.dir.root.join("roca-corpus")).unwrap();
    f.row["plugin"] = "roca-corpus".into();
    let sql = select(&f.row, &f.row["tables"][0], None);
    let page = rows(&f, sql, true).unwrap();
    assert_eq!(page[0]["source_id"], "b");
}

#[test]
fn TestDeclaredCorpusFallsBackToDeclaredIDWithoutChronologicalColumns() {
    let mut f = Store::new();
    f.row["tables"][0]["time_columns"] = json!([]);
    let sql = select(&f.row, &f.row["tables"][0], None);
    assert_eq!(rows(&f, sql, true).unwrap()[0]["source_id"], "b");
}

#[test]
fn TestDeclaredCorpusLimitsUnboundedStatementsToIngestReads() {
    let f = Store::new();
    let ids = vec!["a".into()];
    let page = rows(&f, select(&f.row, &f.row["tables"][0], Some(&ids)), false).unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(page[0]["source_id"], "a");
}

#[test]
fn TestDeclaredSweepPagesALargeExchangesTableWithinStatementBudget() {
    let f = Store::new();
    f.many(1201);
    let mut sizes = vec![];
    f.pages(select(&f.row, &f.row["tables"][0], None), true, |p| {
        sizes.push(p.len());
        Ok(())
    })
    .unwrap();
    assert_eq!(sizes, [500, 500, 203]);
}

#[test]
fn TestIngestProgressCountsOnlyPendingEmbeddingWork() {
    let f = Store::new();
    f.scan("");
    f.texts.borrow_mut().clear();
    f.words("one");
    let stats = f.scan("");
    assert_eq!(stats[2], 1);
    assert_eq!(stats[4], 1);
    assert_eq!(f.texts.borrow().len(), 1);
}

#[test]
fn TestNewestFirstIngestMakesRecentRowsQueryableWhileOlderWait() {
    let f = Store::new();
    f.many(128);
    let calls = std::cell::Cell::new(0);
    let r = f.refresh(true, false, |_, t| {
        if calls.replace(calls.get() + 1) == 1 {
            assert_eq!(f.hits()[0]["id"], "a");
            return Err("paused".into());
        }
        Ok(t.iter().map(|t| vector(t)).collect())
    });
    assert_eq!(r.unwrap_err().to_string(), "paused");
}

#[test]
fn TestPerColumnChunkingLiftsShortHumanTextAboveConcatenation() {
    let mut f = Store::new();
    f.write("ALTER TABLE notes ADD COLUMN human TEXT;UPDATE notes SET human='green' WHERE id='b'");
    f.row["tables"][0]["text_columns"] = json!(["body", "human"]);
    f.registry();
    f.scan("");
    let h = f.hits();
    assert!(
        items(&h)
            .iter()
            .any(|r| r["id"] == "b" && r["score"].as_f64().unwrap() > 0.9)
    );
}

#[test]
fn TestQueryDoesNotLoadEveryStoredChunk() {
    let f = Store::new();
    f.many(125);
    f.scan("");
    f.sql.borrow_mut().clear();
    let r = f.search(json!({"query":"green","k":1}));
    assert_eq!(r["results"][0]["id"], "a");
    assert!(f.sql.borrow()[0].len() < 500);
}

#[test]
fn TestQueryDoesNotDecodeUnrelatedChunkMetadata() {
    let f = Store::new();
    f.many(64);
    f.scan("");
    f.side().execute("INSERT INTO chunks(source_kind,source_id,chunk_index,fingerprint,locator) VALUES('unrelated','unused','not-an-integer','fp','invalid')",[]).unwrap();
    let h = f.search(json!({"query":"green","k":1}));
    assert_eq!(h["results"][0]["id"], "a");
}

#[test]
fn TestCostVectorSynthetic() {
    let f = Store::new();
    f.many(90);
    let first = f.scan("");
    let second = f.scan("");
    assert_eq!(first[1], 92);
    assert_eq!(second[4], 92);
    assert_eq!(items(&f.hits()).len(), 10);
}

#[test]
fn TestQueryKeepsTheSameRawIDAcrossSourceTables() {
    let mut f = Store::new();
    f.dual("second");
    f.scan("");
    assert_eq!(
        items(&f.hits()).iter().filter(|h| h["id"] == "a").count(),
        2
    );
}

#[test]
fn TestTargetedSessionDeltaInvalidatesOldTextOnce() {
    let mut f = Store::new();
    f.dual("sessions");
    f.scan("");
    f.write("UPDATE sessions SET body='changed' WHERE id='b'");
    assert_eq!(f.scan("sessions")[2], 1);
    assert_eq!(f.scan("sessions")[2], 0);
}

#[test]
fn TestSourcesWithoutNaturalKeysStaySeparateAndResolve() {
    let f = Store::new();
    f.words("identical");
    f.write("UPDATE notes SET body='identical'");
    f.scan("");
    let h = f.hits();
    assert_eq!(items(&h).len(), 2);
    assert_ne!(h[0]["source_id"], h[1]["source_id"]);
}

#[test]
fn TestQueryStopsWalkingAnIndexTheCorpusMovedUnder() {
    let f = Store::new();
    f.many(100);
    f.scan("");
    f.write("DELETE FROM notes");
    assert!(items(&f.hits()).is_empty());
}

fn fanout(model: &str, same: bool, fail: bool) -> V {
    let f = Store::new();
    f.scan("");
    let mut other = f.row.clone();
    other["plugin"] = "peer".into();
    if !same {
        other["database"] = "more".into();
    }
    let other_path = status::source_path(&f.dir, &other);
    fs::create_dir_all(other_path.parent().unwrap()).unwrap();
    let peer = status::sidecar(&other_path);
    fs::copy(f.side_path(), &peer).unwrap();
    let conn = Connection::open(peer).unwrap();
    for (k, v) in [
        ("model", model.to_owned()),
        ("owner", status::owner(&other)),
    ] {
        conn.execute("UPDATE meta SET value=? WHERE key=?", [&v, k])
            .unwrap();
    }
    conn.execute("UPDATE chunks SET source_id='other/'||source_id", [])
        .unwrap();
    f.lab.put(
        "plugins/vector-registry.json",
        json!({"schema":2,"databases":[f.row,other]}).to_string(),
    );
    let mut scope = f.scope();
    scope["selected"]
        .as_array_mut()
        .unwrap()
        .push(json!({"source":"plugin:peer","database":other["database"]}));
    query(&f.dir, &f, &json!({"query":"green"}), scope, |m, t| {
        if fail && m == model {
            return Err("model offline".into());
        }
        Ok(t.iter().map(|v| vector(v)).collect())
    })
    .unwrap()
}
#[test]
fn TestFederationQueryFansOutWithRoutingAndTaggedMergedHits() {
    let doc = fanout(setup::MODEL, false, false);
    let r = items(&doc["results"]);
    assert_eq!(r.len(), 4);
    assert_eq!(r[0]["database"], "more");
    assert_eq!(r[1]["database"], "notes");
    for (i, h) in r.iter().enumerate() {
        assert_eq!(h["rank"], i + 1);
    }
}

#[test]
fn TestFederationQueryFansOutDuplicateCanonicalNamesBySource() {
    let doc = fanout("alternate", true, false);
    let groups = items(&doc["database_results"]);
    assert_eq!(groups.len(), 2);
    assert!(
        groups
            .iter()
            .all(|g| g["database"] == "notes" && items(&g["results"]).len() == 2)
    );
}

#[test]
fn TestFederationQueryKeepsMixedModelsPerDatabaseAndFailsSoftWithoutModel() {
    let doc = fanout("alternate", false, true);
    assert_eq!(doc["mixed_models"], true);
    assert_eq!(items(&doc["database_results"]).len(), 1);
    assert!(doc["notices"].to_string().contains("model offline"));
}

#[test]
fn TestDivergentFederatedVersionsStaySeparateAndIdempotent() {
    let f = Store::new();
    f.many(1);
    f.scan("");
    let original = f.hits();
    f.scan("");
    assert_eq!(original, f.hits());
    assert_eq!(items(&original).len(), 3);
}

#[test]
fn TestQueryNamesTheCauseWhenTheIndexHasNoMetaTable() {
    let f = Store::new();
    f.side().execute_batch("CREATE TABLE chunks(id)").unwrap();
    let r = f.search(json!({"query":"blue"}));
    assert_eq!(r["vector_executed"], false);
    assert!(r["notices"].to_string().contains("no ready vector sidecar"));
}

#[test]
fn TestReadIndexMetaReadsAFreshIndexAsNoModelAndRejectsBadDimensions() {
    let fresh = Connection::open_in_memory().unwrap();
    fresh
        .execute_batch("CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT)")
        .unwrap();
    assert_eq!(index_meta(&fresh).unwrap(), (String::new(), 0));
    fresh
        .execute_batch("INSERT INTO meta VALUES ('model', 'm'), ('dimensions', 'eight')")
        .unwrap();
    let cause = index_meta(&fresh).unwrap_err().to_string();
    assert!(
        cause.contains("index dimensions \"eight\" is not a number"),
        "{cause}"
    );
    let f = Store::new();
    f.scan("");
    for dim in ["bad", "0"] {
        f.side()
            .execute("UPDATE meta SET value=? WHERE key='dimensions'", [dim])
            .unwrap();
        assert_eq!(f.search(json!({"query":"green"}))["vector_executed"], false)
    }
}

#[test]
fn TestReplaceFilePublishesAndReplaces() {
    let f = Store::new();
    f.scan("");
    let p = f.side_path();
    let before = fs::metadata(&p).unwrap();
    status::compact::single(&p).unwrap();
    assert_ne!(fs::metadata(&p).unwrap().ino(), before.ino());
    assert_eq!(items(&f.hits()).len(), 2);
}

#[test]
fn TestCompactRebuildsDenseEquivalentStoreAndRefusesAnActiveIngest() {
    let f = Store::new();
    f.scan("");
    let p = f.side_path();
    let before = f.hits();
    let lock = File::create(status::suffixed(&p, ".index.lock")).unwrap();
    lock.lock().unwrap();
    assert!(status::compact::single(&p).is_err());
    drop(lock);
    status::compact::single(&p).unwrap();
    assert_eq!(f.hits(), before);
}

#[test]
fn TestIssue336CLICompactsStaleSidecarWithoutLosingResults() {
    let f = Store::new();
    f.scan("");
    let before = f.hits();
    f.write("INSERT INTO notes VALUES('c','untouched','2004')");
    status::compact::single(&f.side_path()).unwrap();
    assert_eq!(f.hits(), before);
    assert_eq!(f.scan("")[1], 1);
}

fn corpus() -> Store {
    let mut f = Store::new();
    fs::rename(f.dir.root.join("test"), f.dir.root.join("roca-corpus")).unwrap();
    f.row["plugin"] = "roca-corpus".into();
    f.row["tables"] = json!([{"name":"sessions","id_column":"session_id","text_columns":["title","project"],"time_columns":["started_at"],"columns":["title","project"]},{"name":"exchanges","id_column":"id","text_columns":["human_text","agent_text"],"columns":["session_id"]}]);
    f.registry();
    f.write("CREATE TABLE sessions(session_id TEXT PRIMARY KEY,title TEXT,project TEXT,started_at TEXT);CREATE TABLE exchanges(id INTEGER PRIMARY KEY,session_id TEXT,human_text TEXT,agent_text TEXT);CREATE TABLE vector_changes(sequence INTEGER PRIMARY KEY,token TEXT,source_kind TEXT,source_id TEXT);INSERT INTO sessions VALUES('a','January','p','2026-01-01'),('b','November','p','2026-11-01');WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<40) INSERT INTO exchanges SELECT x,'a','ask '||x,'answer '||x FROM n;INSERT INTO vector_changes VALUES(1,'start','sessions','a')");
    f
}
#[test]
fn TestCorpusChangeFrontierAppend() {
    let f = corpus();
    let stats = f.scan("");
    assert_eq!((stats[0], stats[1]), (42, 84));
    f.write("INSERT INTO exchanges VALUES(41,'b','new','answer');INSERT INTO vector_changes VALUES(2,'next','exchanges','41')");
    let s = f.scan("");
    assert_eq!((s[0], s[1], s[3], s[4], s[5], s[6]), (1, 2, 0, 0, 43, 86));
}

#[test]
fn TestCorpusChangeFrontierContextAndRecovery() {
    let f = corpus();
    f.scan("");
    f.write("UPDATE sessions SET title='renamed' WHERE session_id='b';INSERT INTO vector_changes VALUES(2,'two','sessions','b')");
    assert_eq!(f.scan("")[0], 1);
    f.write("UPDATE vector_changes SET token='recovered' WHERE sequence=2");
    assert_eq!(f.scan("")[0], 42);
}

#[test]
fn TestCorpusChangeFrontierDependentSources() {
    let f = corpus();
    f.scan("");
    f.write("UPDATE sessions SET title='context' WHERE session_id='a';INSERT INTO vector_changes SELECT 1+id,'change'||id,'exchanges',CAST(id AS TEXT) FROM exchanges;INSERT INTO vector_changes VALUES(42,'rename','sessions','a')");
    let stats = f.scan("");
    assert_eq!(stats[0], 41);
    assert!(stats[2] >= 80);
}
#[test]
fn TestResidentQueryDuringModelDownloadReturnsNotices() {
    let f = Store::new();
    f.scan("");
    let session =
        crate::resident::Session::new(&f.dir, "", || Ok(Some("download pending".into())), || None)
            .unwrap();
    let v = session
        .query_scoped(&json!({"query":"green"}), f.scope(), &f)
        .unwrap();
    assert_eq!(v["vector_executed"], false);
    assert!(v["notices"].to_string().contains("download pending"));
}

#[test]
fn TestResidentSessionRefreshesRegistryWithoutRewarming() {
    let f = Store::new();
    let mut calls = 0;
    let session = crate::resident::Session::new(
        &f.dir,
        "",
        || {
            calls += 1;
            Ok(None)
        },
        || None,
    )
    .unwrap();
    let answer = || {
        session
            .query_scoped(&json!({"query":"green"}), f.scope(), &f)
            .unwrap()["notices"]
            .to_string()
    };
    assert!(answer().contains("no ready vector sidecar"));
    f.lab.put(
        "plugins/vector-registry.json",
        r#"{"schema":2,"databases":[]}"#,
    );
    assert!(answer().contains("no vector declaration"));
    assert_eq!(calls, 1)
}
#[test]
fn TestFederationUsesTheResidentPrewarmedEmbedder() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let f = Store::new();
    f.scan("");
    let count = Arc::new(AtomicUsize::new(0));
    let c = count.clone();
    let native = Native::start(
        f.lab.join("log"),
        std::time::Duration::from_secs(5),
        move || {
            c.fetch_add(1, Ordering::SeqCst);
            Ok(|t: Option<&str>| Ok((vector(t.unwrap_or_default()), "cpu", "")))
        },
    );
    native
        .embed(setup::MODEL, &["warm".into()], "prewarm")
        .unwrap();
    let mut session = crate::resident::Session::new(&f.dir, "", || Ok(None), || None).unwrap();
    session.with_engine(native);
    for q in ["green", "blue"] {
        let v = session
            .query_scoped(&json!({"query":q}), f.scope(), &f)
            .unwrap();
        assert_eq!(v["vector_executed"], true);
        assert_eq!(v["results"], f.search(json!({"query":q}))["results"])
    }
    assert_eq!(count.load(Ordering::SeqCst), 1)
}
#[test]
fn TestFederationReportsSchedulerStallInsteadOfWorkerCancellation() {
    let f = Store::new();
    let e = index(
        &f.dir,
        &f,
        &f.row,
        "",
        |_, _| Err("semantic search stalled while preparing embeddings".into()),
        setup::MODEL,
        false,
        false,
    )
    .unwrap_err();
    assert!(e.to_string().contains("stalled"), "{e}");
}
fn legacy_ops() -> Store {
    let mut f = Store::new();
    f.row["plugin"] = "roca-ops".into();
    f.row["tables"] = json!([table("memories")]);
    fs::create_dir_all(f.dir.root.join("roca-ops")).unwrap();
    f.registry();
    f.write("CREATE TABLE memories(id INTEGER PRIMARY KEY,body TEXT,created TEXT);INSERT INTO memories VALUES(1152921504606853945,'green leaf','2026-03-01')");
    assert_eq!(f.scan("")[1], 1);
    f
}
fn ops_hit(f: &Store) -> V {
    query(
        &f.dir,
        f,
        &json!({"query":"green"}),
        json!({"databases":["notes"],"selected":[{"database":"notes","source":"plugin:roca-ops"}]}),
        |_, ts| Ok(ts.iter().map(|s| vector(s)).collect()),
    )
    .unwrap()["results"][0]
        .take()
}
const RENUMBER: &str =
    "ALTER TABLE memories ADD COLUMN legacy_id INTEGER; UPDATE memories SET id=1,legacy_id=id";
#[test]
fn TestResolveSourcesUsesOpsLegacyID() {
    let f = legacy_ops();
    f.write(RENUMBER);
    assert_eq!(ops_hit(&f)["text"], "green leaf");
}

#[test]
fn TestResolveSourcesUsesOpsRemapAlias() {
    let f = legacy_ops();
    f.write("CREATE TABLE memory_id_remaps(old_id INTEGER PRIMARY KEY,canonical_id INTEGER NOT NULL);INSERT INTO memory_id_remaps SELECT id,4 FROM memories;UPDATE memories SET id=4");
    let h = ops_hit(&f);
    assert_eq!(h["text"], "green leaf");
    assert_eq!(h["id"], "4")
}

#[test]
fn TestOpsLegacyIDSidecarDeltaKeepsEmbeddingsAndQueryHits() {
    let f = legacy_ops();
    f.write(RENUMBER);
    let n = f.texts.borrow().len();
    let stats = f.scan("");
    assert_eq!(&stats[1..5], &[0, 0, 0, 1]);
    assert_eq!(f.texts.borrow().len(), n);
    assert_eq!(
        f.count("SELECT count(*) FROM chunks WHERE source_id='memories/1'"),
        1
    );
    assert_eq!(ops_hit(&f)["id"], "1");
}

#[test]
fn TestRetiredCensusTablesAreDroppedByIngestAndCompact() {
    let f = Store::new();
    f.scan("");
    for compact in [false, true] {
        f.side().execute_batch("CREATE TABLE census(term TEXT PRIMARY KEY,docs INTEGER);CREATE TABLE census_totals(key TEXT PRIMARY KEY,documents INTEGER)").unwrap();
        if compact {
            status::compact::single(&f.side_path()).unwrap();
        } else {
            f.scan("");
        }
        assert_eq!(
            f.count("SELECT count(*) FROM sqlite_master WHERE name LIKE 'census%'"),
            0
        );
        assert_eq!(f.hits().as_array().unwrap().len(), 2)
    }
}
#[test]
fn TestIndexQueryExpandedSupportsTheLegacyBoundary() {
    let f = Store::new();
    f.write(
        "DELETE FROM notes;INSERT INTO notes VALUES('huerto-1','green huerto urbano','2026-01-01')",
    );
    f.scan("");
    let raw = f.search(json!({"query":"huerto urbano"}));
    assert!(raw["results"][0]["score"].as_f64().unwrap() < 0.35);
    let expanded=f.search(json!({"query":"huerto urbano","expand_templates":true,"templates":["green %s"],"min_score":0.35}));
    assert_eq!(expanded["results"][0]["id"], "huerto-1");
    assert!(expanded["results"][0]["score"].as_f64().unwrap() >= 0.35)
}
fn migration(missing: bool) -> (Store, Vec<V>, std::path::PathBuf) {
    let f = Store::new();
    let old = f.lab.put("state/vector.db", "legacy central index");
    let mut rows = vec![];
    for name in ["ops", "corpus"] {
        let mut row = f.row.clone();
        row["plugin"] = json!(format!("roca-{name}"));
        row["database"] = json!(name);
        let path = status::source_path(&f.dir, &row);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(status::source_path(&f.dir, &f.row), path).unwrap();
        rows.push(row);
    }
    if missing {
        rows.push(json!({"plugin":"test","database":"missing","path":"missing.db","tables":[table("absent")]}));
    }
    (f, rows, old)
}
struct Synthetic;
impl Reader for Synthetic {
    fn pages(&self, _: String, _: bool, mut visit: impl FnMut(Vec<V>) -> Result<()>) -> Result<()> {
        visit(vec![
            json!({"source_id":"1","body":"green"}),
            json!({"source_id":"2","body":"blue","context_title":"context"}),
        ])
    }
}
fn migrate(f: &Store, rows: &[V]) -> Result<Vec<String>> {
    let old = legacy::Legacy::open(&f.dir, setup::MODEL, true, false)?.unwrap();
    let mut texts = vec![];
    let dir = &f.dir;
    let stats = schedule::run(
        rows,
        |row, j| {
            scan(
                dir,
                &Synthetic,
                row,
                "",
                setup::MODEL,
                false,
                true,
                |b| j.send(b),
                || j.pulse(),
            )
        },
        |row, b| {
            legacy::embed(Some(&old), row, b, |input| {
                texts.extend_from_slice(input);
                Ok(input.iter().map(|s| vector(s)).collect())
            })
        },
        |_| Ok(()),
    )?;
    assert!(stats.iter().all(|s| s[6] == 2));
    old.retire(&f.dir, rows)?;
    Ok(texts)
}
fn migrated(f: &Store, row: &V) -> Connection {
    let db = status::open_reader(&status::sidecar(&status::source_path(&f.dir, row))).unwrap();
    assert_eq!(metadata(&db, "owner").unwrap(), status::owner(row));
    assert!(!metadata(&db, "completed_generation").unwrap().is_empty());
    db
}
#[test]
fn TestFederatedWorkerBuildsOwnedSidecarsBeforeRetiringLegacyMonolith() {
    let (f, rows, path) = migration(false);
    assert_eq!(migrate(&f, &rows).unwrap().len(), 4);
    assert!(!path.exists());
    for row in &rows {
        migrated(&f, row);
    }
    assert_eq!(
        fs::read_to_string(status::suffixed(&path, ".retired")).unwrap(),
        "legacy central index"
    );
}

#[test]
fn TestFederatedWorkerReusesLegacyMonolithEmbeddingsBeforeRetiringIt() {
    let (f, rows, path) = migration(false);
    fs::remove_file(&path).unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE meta(key TEXT,value TEXT);CREATE TABLE chunks(id INTEGER PRIMARY KEY,source_kind TEXT,chunk_index INT,fingerprint TEXT);CREATE VIRTUAL TABLE embeddings USING vec0(embedding float[768])").unwrap();
    db.execute(
        "INSERT INTO meta VALUES('dimensions','768'),('model',?)",
        [setup::MODEL],
    )
    .unwrap();
    let bytes = vec![0.125_f32; 768]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    db.execute(
        "INSERT INTO chunks VALUES(99,'notes',0,?)",
        [fingerprint(vec!["green".into()])],
    )
    .unwrap();
    db.execute(
        "INSERT INTO embeddings(rowid,embedding) VALUES(99,?)",
        [&bytes],
    )
    .unwrap();
    drop(db);
    let sent = migrate(&f, &rows).unwrap();
    assert_eq!(sent.len(), 2);
    assert!(
        sent.iter()
            .all(|s| s.contains("blue") && s.contains("context"))
    );
    assert!(!path.exists());
    for row in &rows {
        let side = migrated(&f, row);
        let stored:Vec<u8>=side.query_row("SELECT embedding FROM embeddings WHERE rowid=(SELECT id FROM chunks WHERE source_id='notes/1')",[],|r|r.get(0)).unwrap();
        assert_eq!(bytes, stored);
    }
}

#[test]
fn TestFederatedWorkerKeepsLegacyMonolithUntilEveryDeclaredSidecarCompletes() {
    let (f, rows, path) = migration(true);
    let err = migrate(&f, &rows).unwrap_err();
    assert!(err.to_string().contains("test/missing"), "{err}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "legacy central index");
    for row in &rows[..2] {
        migrated(&f, row);
    }
}
#[test]
fn TestCoreCLIWalkSourcesMergesFamiliesNewestFirst() {
    let rows = ["sessions", "memories", "thinking_blocks", "exchanges"].map(
        |kind| json!({"plugin":"fixture","alias":"main","database":kind,"tables":[table(kind)]}),
    );
    let mut order = vec![];
    schedule::run(&rows,|row,job|{let f=Store::new();let name=s(&row["database"]);let day=match name{"sessions"=>19,"memories"=>20,"thinking_blocks"=>21,_=>23};f.write(&format!("CREATE TABLE {name}(id TEXT,body TEXT,created TEXT);INSERT INTO {name} VALUES ('x','{name}','2026-08-{day}')"));let mut declared=row.clone();declared["plugin"]=json!("test");declared["path"]=json!("notes.db");scan(&f.dir,&f,&declared,"",setup::MODEL,false,false,|b|job.send(b),||job.pulse())},|_,b|{order.push(b.kind);Ok(vec![vector(&b.texts[0])])},|_|Ok(())).unwrap();
    assert_eq!(
        order,
        ["exchanges", "thinking_blocks", "memories", "sessions"]
    );
}
