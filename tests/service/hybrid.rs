use super::*;

fn garden() -> Home {
    let h = Home::new();
    h.core().execute_batch("INSERT INTO memories(layer,content,origin) VALUES('discovery','a private note about huerto urbano in gardening','agent');
WITH RECURSIVE n(x) AS(SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<40) INSERT INTO memories(layer,content,origin) SELECT 'discovery','the thoughts of the team about the way we look at the day','agent' FROM n;
INSERT INTO sessions(session_id,project,title) VALUES('session-huerto','recovery','Garden notes')").unwrap();
    h
}
fn query(h: &Home) -> V {
    h.json(&["query", "huerto urbano"])
}
#[cfg(unix)]
fn enabled(h: &Home, settings: &str) {
    h.config(&format!(
        "[features]\nplugins=true\nroca_ops=true\nvector=true\n[query]\n{settings}\n"
    ))
}
#[cfg(unix)]
fn vector(h: &Home, reply: V) {
    enabled(h, "");
    h.write("vector.json", reply.to_string());
    h.script(
        ".local/bin/roca-vector",
        r#"printf '%s\n' "$@" > "$HOME/args"
printf '%s\n' "$ROCA_VECTOR_ROCA_BINARY" > "$HOME/host"
/bin/cat "$HOME/vector.json""#,
    )
}
#[cfg(unix)]
fn both() -> V {
    json!({"results":[{"rank":1,"score":0.51,"database":"core","table":"memories","id":"1","text":"a private note about huerto urbano in gardening"},{"rank":2,"score":0.44,"database":"core","table":"sessions","id":"session-huerto","text":"Garden notes\n\nrecovery"}]})
}
#[cfg(unix)]
fn args(h: &Home) -> String {
    fs::read_to_string(h.path("args")).unwrap()
}
#[cfg(unix)]
fn stable(h: &Home) -> V {
    let mut v = query(h);
    v.as_object_mut().unwrap().remove("latency_ms");
    v
}
#[test]
fn TestSearchRunsFTSAloneWhenVectorIsAbsent() {
    let result = query(&garden());
    assert_eq!(result["engines"], json!(["fts"]));
    has(&result["notices"].to_string(), &["FTS-only"]);
    let hit = &result["hits"][0];
    assert_eq!(hit["fts_rank"], 1);
    assert!(hit["vector_rank"].is_null());
    assert!(hit["snippet"].as_str().unwrap().contains("huerto urbano"))
}
#[test]
fn TestDefaultSettingsAreTheCheapHybridPath() {
    let h = Home::new();
    for cfg in ["", "[query]\n"] {
        h.config(cfg);
        let options = &h.json(&["doctor"])["query"];
        assert_eq!(options["oversample"], 10);
        assert_eq!(options["parallel_legs"], true);
        assert_eq!(options["expand_templates"], false)
    }
}
#[test]
fn TestSearchResolvesSessionSnippetsFromDeclaredColumns() {
    let h = garden();
    let v = h.json(&["query", "recovery"]);
    let hit = &v["hits"][0];
    assert_eq!(hit["table"], "sessions");
    assert_eq!(hit["id"], "session-huerto");
    has(
        hit["snippet"].as_str().unwrap(),
        &["Garden notes", "recovery"],
    )
}
#[test]
fn TestSearchLongQuestionDoesNotPromoteGenericFTSNoise() {
    let h = garden();
    let v=h.json(&["query","what are the thoughts of the team about the way we should look at the huerto urbano of the day"]);
    let terms = v["terms"].as_array().unwrap();
    assert!(terms.iter().any(|x| x == "huerto" || x == "urbano"));
    for t in ["the", "of", "about"] {
        assert!(!terms.contains(&json!(t)))
    }
    has(
        v["hits"][0]["snippet"].as_str().unwrap(),
        &["huerto urbano"],
    )
}
#[cfg(unix)]
#[test]
fn TestSearchFusesVectorAndFTSAndCanRequireBoth() {
    let h = garden();
    vector(&h, both());
    let v = query(&h);
    assert_eq!(v["engines"], json!(["fts", "vector"]));
    let hit = &v["hits"][0];
    assert_eq!(hit["table"], "memories");
    assert_eq!(hit["vector_rank"], 1);
    assert_eq!(hit["fts_rank"], 1);
    assert_eq!(hit["consensus"], true);
    assert_eq!(v["row_count"], 2);
    let restricted = h.json(&["query", "huerto urbano", "--require-both"]);
    assert_eq!(restricted["row_count"], 1);
    assert_eq!(restricted["hits"][0], *hit)
}
#[cfg(unix)]
#[test]
fn TestSearchDefaultKnobsMatchAFixedQuestion() {
    let h = garden();
    let mut answer = both();
    answer["results"].as_array_mut().unwrap().truncate(1);
    answer["vector_executed"] = json!(true);
    vector(&h, answer);
    let first = stable(&h);
    assert!(args(&h).ends_with("huerto urbano\n10\n"));
    assert_eq!(first["top"], 10);
    assert_eq!(first["engines"], json!(["fts", "vector"]));
    assert_eq!(stable(&h), first);
    enabled(
        &h,
        "templates=false\nrrf_k=60\nmax_rare_terms=5\noversample=10\nparallel_legs=true\nmin_vector_score=0.35",
    );
    assert_eq!(stable(&h), first)
}
#[cfg(unix)]
#[test]
fn TestSearchParallelLegsFusesTheSameHits() {
    let h = garden();
    vector(&h, both());
    enabled(&h, "parallel_legs=false");
    let sequential = stable(&h);
    assert_eq!(sequential["engines"], json!(["fts", "vector"]));
    enabled(&h, "parallel_legs=true");
    assert_eq!(stable(&h), sequential)
}
#[cfg(unix)]
#[test]
fn TestSearchOversampleFlagReachesTheVectorLeg() {
    let h = garden();
    vector(&h, json!({"vector_executed":true}));
    h.ok(&["query", "huerto urbano", "--oversample", "30"]);
    assert!(args(&h).ends_with("huerto urbano\n30\n"))
}
#[cfg(unix)]
#[test]
fn TestSettingsApplyFlagOverDefaultAndKeepUnsetKnobs() {
    let h = garden();
    vector(&h, both());
    enabled(&h, "templates=['Ask %s now']");
    let baseline = query(&h);
    assert!(args(&h).ends_with("huerto urbano\n10\n"));
    assert!(args(&h).contains("--expand-templates"));
    let explicit = h.json(&[
        "query",
        "huerto urbano",
        "--oversample",
        "30",
        "--no-templates",
    ]);
    assert!(!args(&h).contains("--expand-templates"));
    assert!(args(&h).ends_with("huerto urbano\n30\n"));
    assert_eq!(baseline["hits"], explicit["hits"]);
    assert!((explicit["hits"][0]["rrf"].as_f64().unwrap() - 2.0 / 61.).abs() < 1e-12)
}
#[cfg(unix)]
#[test]
fn TestSettingsWithDefaultsPreservesAnExplicitZeroVectorFloor() {
    let h = garden();
    vector(
        &h,
        json!({"results":[{"rank":1,"score":0.10,"database":"core","table":"memories","id":"1"}]}),
    );
    assert_eq!(query(&h)["hits"][0]["consensus"], false);
    has(&args(&h), &["--min-score\n0.35\n"]);
    for value in ["0.0", "0"] {
        enabled(&h, &format!("min_vector_score={value}"));
        assert_eq!(query(&h)["hits"][0]["consensus"], true);
        has(&args(&h), &["--min-score\n0\n"])
    }
}
#[cfg(unix)]
#[test]
fn TestSearchNamesAVectorTimeoutInTheEnvelope() {
    let h = garden();
    vector(
        &h,
        json!({"notices":["vector search unavailable: roca reader: the validated SQL exceeded the time limit after 5s"]}),
    );
    let v = query(&h);
    assert_eq!(v["degraded"], "vector_timeout");
    assert_eq!(v["engines"], json!(["fts"]));
    has(
        v["hits"][0]["snippet"].as_str().unwrap(),
        &["huerto urbano"],
    )
}
#[cfg(unix)]
#[test]
fn TestSearchDoesNotLabelAnUnavailableVectorEngine() {
    let h = garden();
    vector(
        &h,
        json!({"notices":["database corpus has no ready vector sidecar; continuing with FTS-only"]}),
    );
    let v = query(&h);
    assert_eq!(v["engines"], json!(["fts"]));
    has(&v["notices"].to_string(), &["no ready vector sidecar"])
}
#[cfg(unix)]
#[test]
fn TestSearchReturnsFTSWhenEmbeddingModelIsNotDownloaded() {
    let h = garden();
    vector(
        &h,
        json!({"notices":["vector search unavailable: the embedding model is not downloaded"]}),
    );
    let start = std::time::Instant::now();
    let v = query(&h);
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(v["engines"], json!(["fts"]));
    has(
        v["hits"][0]["snippet"].as_str().unwrap(),
        &["huerto urbano"],
    )
}
#[cfg(unix)]
#[test]
fn TestSearchDoesNotFlattenMixedModelVectorGroups() {
    let h = garden();
    vector(
        &h,
        json!({"vector_executed":true,"mixed_models":true,"results":[{"rank":1,"score":0.91,"database":"corpus","table":"memories","id":"1"},{"rank":1,"score":0.42,"database":"ops","table":"memories","id":"1"}]}),
    );
    let v = query(&h);
    assert_eq!(v["engines"], json!(["fts"]));
    assert_eq!(v["row_count"], 1);
    assert!(v["hits"][0]["vector_rank"].is_null());
    has(&v["notices"].to_string(), &["cannot be fused"])
}
#[cfg(unix)]
#[test]
fn TestSearchUsesOnlyVectorWhenEveryFTSTermHasZeroDocumentFrequency() {
    let h = garden();
    vector(
        &h,
        json!({"vector_executed":true,"results":[{"rank":1,"score":0.58,"database":"core","table":"memories","id":"1","text":"semantic neighbor"}]}),
    );
    let v = h.json(&["query", "tulipanismo"]);
    assert_eq!(v["engines"], json!(["vector"]));
    assert!(v["terms"].is_null());
    assert_eq!(v["hits"][0]["snippet"], "semantic neighbor")
}
#[cfg(unix)]
#[test]
fn TestPluginVectorQueryPassesCoreExecutable() {
    let h = garden();
    vector(&h, both());
    let host = || {
        fs::read_to_string(h.path("host"))
            .unwrap()
            .trim()
            .to_owned()
    };
    query(&h);
    assert_eq!(Path::new(&host()), h.exe());
    for (given, expected) in [("", ""), ("  ", ""), ("custom-core", "custom-core")] {
        passed(
            h.cmd(&["query", "harbor lantern"])
                .env("ROCA_VECTOR_ROCA_BINARY", given)
                .output()
                .unwrap(),
        );
        if expected.is_empty() {
            assert_eq!(Path::new(&host()), h.exe())
        } else {
            assert_eq!(host(), expected)
        }
    }
}
#[cfg(unix)]
#[test]
fn TestPluginVectorQueryDegradesWhenTheScannerOverflows() {
    let h = garden();
    enabled(&h, "");
    h.script(
        ".local/bin/roca-vector",
        "printf '%s\\n' 'bufio.Scanner: token too long' >&2\nexit 1",
    );
    let v = query(&h);
    assert_eq!(v["engines"], json!(["fts"]));
    assert!(v["hits"][0]["vector_rank"].is_null());
    has(&v["notices"].to_string(), &["token too long"])
}
#[test]
fn TestLexicalSearchHonorsLayerAndSearchExclusions() {
    let h = Home::new();
    h.core().execute_batch("INSERT INTO memories(layer,content,origin) VALUES('handoff','handoff where we left zingalor kumquat','agent'),('question','private message with zingalor kumquat','agent'),('feedback','the layer anchor belongs here','agent'),('project','the layer anchor belongs elsewhere','agent')").unwrap();
    for (terms, filter, want) in [
        (
            "zingalor AND kumquat",
            "m.layer NOT IN ('question')",
            "handoff where we left zingalor kumquat",
        ),
        (
            "layer AND anchor",
            "m.layer='feedback'",
            "the layer anchor belongs here",
        ),
    ] {
        let stmt = format!(
            "SELECT m.content AS text FROM main.memories_fts f JOIN main.memories m ON m.id=f.rowid WHERE memories_fts MATCH '{terms}' AND m.id NOT IN (SELECT supersedes FROM main.memories WHERE supersedes IS NOT NULL) AND {filter} ORDER BY bm25(memories_fts) LIMIT 10"
        );
        let v = h.json(&["exec", &stmt]);
        assert_eq!(v["row_count"], 1);
        assert_eq!(v["rows"][0]["text"], want)
    }
}

#[cfg(unix)]
#[test]
fn TestHybridGoldenHitsAtTenMatchesOrBeatsEachLeg() {
    let cases = [
        (
            "why should I never upload a short as private first",
            "Initial privacy sabotaged distribution; publish the clip unlisted before switching visibility.",
        ),
        (
            "what happened when I changed the title of a dead short",
            "Renaming an old dormant clip revived impressions and audience discovery.",
        ),
        (
            "does the bridge from shorts to long-form videos actually work",
            "The bridge from brief vertical clips to full-length films converted viewers.",
        ),
        (
            "what lessons did I learn about making YouTube shorts for my channel",
            "Lessons from producing vertical clips for the creator channel.",
        ),
    ];
    let h = Home::new();
    let conn = h.core();
    for (_, text) in cases {
        conn.execute(
            "INSERT INTO memories(layer,content,origin) VALUES('discovery',?,'agent')",
            [text],
        )
        .unwrap();
    }
    conn.execute_batch("WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<60) INSERT INTO memories(layer,content,origin) SELECT 'discovery','generic unrelated fixture note '||x,'agent' FROM n").unwrap();
    let mut counts = [0; 3];
    for (i, (q, _)) in cases.iter().enumerate() {
        let id = (i + 1).to_string();
        let target = format!("core.memories.{id}");
        h.config("[features]\nvector=false\n");
        let fts = h.json(&["query", q]);
        vector(
            &h,
            json!({"vector_executed":true,"results":[{"rank":1,"score":0.58,"database":"core","table":"memories","id":id}]}),
        );
        let hybrid = h.json(&["query", q]);
        let semantic = h.json(&["query", "absentzqtracking"]);
        assert_eq!(semantic["engines"], json!(["vector"]));
        for (n, v) in counts.iter_mut().zip([fts, semantic, hybrid]) {
            if v["hits"]
                .as_array()
                .unwrap()
                .iter()
                .take(10)
                .any(|x| x["source"] == target)
            {
                *n += 1
            }
        }
    }
    assert_eq!(counts[1], 4);
    assert!(
        counts[2] >= counts[0] && counts[2] >= counts[1],
        "{counts:?}"
    )
}

#[cfg(unix)]
#[test]
fn TestQueryHybridKnobsResolveFlagOverConfigOverDefault() {
    let h = garden();
    vector(&h, both());
    let defaults = &h.json(&["doctor"])["query"];
    assert_eq!(
        *defaults,
        json!({"oversample":10,"expand_templates":false,"rrf_k":60,"min_vector_score":0.35,"max_rare_terms":5,"parallel_legs":true})
    );
    enabled(
        &h,
        "oversample=30\ntemplates=false\nrrf_k=40\nmin_vector_score=0.2\nmax_rare_terms=3\nparallel_legs=true",
    );
    let knobs = &h.json(&["doctor"])["query"];
    assert_eq!(
        *knobs,
        json!({"oversample":30,"expand_templates":false,"rrf_k":40,"min_vector_score":0.2,"max_rare_terms":3,"parallel_legs":true})
    );
    let v = h.json(&["query", "huerto urbano", "--oversample", "50"]);
    assert!((v["hits"][0]["rrf"].as_f64().unwrap() - 2. / 41.).abs() < 1e-12);
    has(&args(&h), &["--min-score\n0.2\n", "huerto urbano\n50\n"]);
    enabled(&h, "templates=['about %s']");
    query(&h);
    has(&args(&h), &["--expand-templates\n--template\nabout %s\n"])
}

fn cobalt() -> Home {
    let h = Home::new();
    h.corpus().execute_batch("INSERT INTO sessions(session_id,source_agent) VALUES('fixture-session','fixture');
 INSERT INTO exchanges(id,session_id,human_text,agent_text,human_timestamp,agent_timestamp) VALUES(1234567,'fixture-session','where is the cobalt atlas','in the perennial corpus','2026-08-14T08:00:00Z','2026-08-14T08:00:01Z')").unwrap();
    h
}
#[test]
fn TestKeywordSearchReadsExchangesFromTheResidentCorpus() {
    let h = cobalt();
    let result = h.json(&[
        "query",
        "cobalt atlas",
        "--databases",
        "roca-corpus",
        "--top",
        "10",
    ]);
    assert_eq!(result["row_count"], 1);
    assert_eq!(result["hits"][0]["database"], "corpus");
    has(
        result["hits"][0]["snippet"].as_str().unwrap(),
        &["cobalt atlas"],
    );
    let v=h.json(&["exec","SELECT 'human' AS source,human_text AS text FROM plugin_roca_corpus.exchanges WHERE id IN (SELECT rowid FROM plugin_roca_corpus.exchanges_fts WHERE exchanges_fts MATCH 'cobalt+atlas')"]);
    assert_eq!(v["row_count"], 1);
    assert_eq!(v["rows"][0]["database"], "plugin:roca-corpus");
    assert_eq!(v["rows"][0]["source"], "human");
    assert_eq!(v["rows"][0]["text"], "where is the cobalt atlas");
}
#[cfg(unix)]
#[test]
fn TestSearchSnippetBudgetPreservesCorpusIdentity() {
    let h = cobalt();
    for (semantic, require) in [(false, false), (true, false), (true, true)] {
        if semantic {
            vector(
                &h,
                json!({"results":[{"rank":1,"score":0.9,"database":"corpus","table":"exchanges","id":"1234567","text":"where is the cobalt atlas"}]}),
            );
        }
        let mut args = vec![
            "query",
            "cobalt atlas",
            "--databases",
            "corpus",
            "--max-chars",
            "5",
        ];
        if require {
            args.push("--require-both");
        }
        let result = h.json(&args);
        assert_eq!(result["row_count"], 1, "{result}");
        let hit = &result["hits"][0];
        assert_eq!(hit["database"], "corpus");
        assert_eq!(hit["table"], "exchanges");
        assert_eq!(hit["id"], "1234567");
        assert_eq!(hit["source"], "corpus.exchanges.1234567");
        assert_eq!(hit["fts_rank"], 1);
        assert_eq!(hit["consensus"].as_bool().unwrap_or(false), semantic);
        assert_eq!(hit["snippet"].as_str().unwrap().chars().count(), 5);
    }
}
