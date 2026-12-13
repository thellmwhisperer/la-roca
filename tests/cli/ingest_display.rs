#![allow(non_snake_case)]
use super::*;
fn contains(body: &str, expected: &[&str]) {
    for needle in expected {
        assert!(body.contains(needle), "missing {needle:?} in {body}");
    }
}
#[test]
fn TestTheDeferredLineCountsHeldExchangesInProse() {
    for (n, text) in [
        (1, "1 exchange still being written"),
        (2, "2 exchanges still being written"),
    ] {
        let out = coverage_lines(&json!({"exchanges_deferred":n}), false).join("\n");
        contains(&out, &[text]);
    }
}
#[test]
fn TestMessageCoverageReportsTheConversionRatioAndReasons() {
    let report = json!({"message_coverage":{"opencode":{"seen":5,"converted":3,"skipped_by_reason":{"assistant message still being written":1,"unsupported message role: system":1}}}});
    contains(
        &coverage_lines(&report, false).join("\n"),
        &[
            "coverage: opencode messages seen=5 converted=3 skipped=2",
            "skipped: assistant message still being written · 1",
            "skipped: unsupported message role: system · 1",
        ],
    );
}
#[test]
fn TestASourceKeepsOneNameForTheWholeRun() {
    assert_eq!(progress::label("claude"), "claude-code");
    assert_eq!(progress::label("codex"), "codex");
}
#[test]
fn TestTheDefaultSummaryCollapsesWhatWasLeftOut() {
    let report = json!({"error_details":[{"path":"/somewhere/private/broken.jsonl","parser":"codex_session","error":"fingerprint: open /somewhere/private/broken.jsonl: permission denied; sidecar /another/private/paired.json: unavailable"}],"records_excluded":9,"records_discarded":2,
 "discard_summary":[{"reason":"codex runtime event not ingested: token_count","count":9,"by_design":true},{"reason":"invalid JSON: unexpected end of input","count":2,"by_design":false}],
 "discard_details":[{"path":"/somewhere/private/runtime.jsonl","parser":"codex_session","record":3,"reason":"runtime event","by_design":true},{"path":"/somewhere/private/rollout.jsonl","parser":"codex_session","record":4,"reason":"invalid JSON: unexpected end of input"}]});
    let short = outcome_lines(&report, false).join("\n");
    contains(
        &short,
        &[
            "error: broken.jsonl (codex_session): fingerprint: open broken.jsonl: permission denied; sidecar paired.json: unavailable",
            "excluded: 9 records left out by design",
            "· codex runtime event not ingested: token_count · 9",
            "discards: 2 records could not be read",
            "· invalid JSON: unexpected end of input · 2",
            "roca ingest --verbose",
        ],
    );
    assert!(!short.contains("/private/"));
    let long = outcome_lines(&report, true).join("\n");
    contains(
        &long,
        &[
            "fingerprint: open /somewhere/private/broken.jsonl: permission denied",
            "excluded: /somewhere/private/runtime.jsonl",
            "discard: /somewhere/private/rollout.jsonl",
            "excluded: 9 records left out by design",
        ],
    );
    assert!(!long.contains("roca ingest --verbose"));
}
fn summary(agent: &str, counts: Value, seen: Value, stats: Stats) -> String {
    sources(
        &json!({"sources":{agent:counts},"seen":{agent:seen}}),
        &BTreeMap::from([(agent.to_owned(), stats)]),
    )
    .join("\n")
}
#[test]
fn TestAHealthySourceRowCarriesNoDiscardCount() {
    let out = summary(
        "codex",
        json!({"sessions":2,"exchanges":7}),
        Value::Null,
        Stats {
            read: 3,
            ..Default::default()
        },
    );
    assert!(!out.contains("discarded"));
    contains(&out, &["7 exchanges"]);
}
#[test]
fn TestAStoreBackedSourceRowShowsWhatItSaw() {
    let out = summary(
        "hermes",
        json!({"sessions":2,"exchanges":7}),
        json!({"sessions":2,"messages":28152}),
        Stats {
            read: 1,
            ..Default::default()
        },
    );
    contains(&out, &["saw 2 sessions", "28,152 messages"]);
}
#[test]
fn TestLegacyStoreSourceRowReportsSessionOverlap() {
    let out = summary(
        "legacy-store",
        json!({"sessions":3,"sessions_skipped":2,"exchanges":7}),
        Value::Null,
        Stats {
            seen: 1,
            processed: 1,
            read: 1,
            ..Default::default()
        },
    );
    contains(
        &out,
        &[
            "3 sessions",
            "2 sessions skipped as already present (session_id overlap)",
            "7 exchanges",
        ],
    );
}
#[test]
fn TestASourceRowReportsReadAndWriteFailuresWithoutNegativeSkips() {
    for (writes_failed, text) in [(0, "1 skipped"), (1, "2 skipped")] {
        let out = summary(
            "pi",
            json!({}),
            Value::Null,
            Stats {
                seen: 3,
                processed: 3,
                read: 1,
                errors: 1,
                writes_failed,
                ..Default::default()
            },
        );
        contains(&out, &["3 files seen", "1 parsed", text, "1 error"]);
        assert!(!out.contains("-1 skipped"));
    }
}
#[test]
fn TestCoverageRendersOneSummaryBlockAndHidesPathsUntilVerbose() {
    let report = json!({"coverage":{"files":{"seen":12,"claimed":9,"ingested":7,"skipped":5,"skip_reasons":[{"reason":"unchanged fingerprint","count":2}]},
 "gaps":[{"reason":"Claude memory manifest link is absent from disk","count":1}],"details":[{"path":"/private/missing.md","reason":"Claude memory manifest link is absent from disk"}],
 "opencode":{"store":{"sessions":8,"messages":21},"extracted":{"sessions":7,"exchanges":13}}}});
    for verbose in [false, true] {
        let out = coverage_lines(&report, verbose).join("\n");
        contains(
            &out,
            &[
                "coverage: 12 seen · 9 claimed · 7 ingested · 5 skipped",
                "skipped: unchanged fingerprint · 2",
                "gap: Claude memory manifest link is absent from disk · 1",
                "opencode: store messages=21 sessions=8 · extracted exchanges=13 sessions=7",
            ],
        );
        assert_eq!(out.matches("coverage:").count(), 1);
        assert_eq!(out.contains("/private/missing.md"), verbose);
    }
}
