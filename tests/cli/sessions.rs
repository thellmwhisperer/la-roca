use super::*;
fn pill(h: &Home, p: &str, slug: &str, body: &str) -> i64 {
    h.memory(
        "pill",
        p,
        "2026-06-01 00:00:00",
        body,
        json!({"pill_slug":slug}),
        None,
    )
}
fn note(h: &Home, p: &str, day: u8, body: &str) -> i64 {
    h.memory(
        "handoff",
        p,
        &format!("2026-08-{day:02} 00:00:00"),
        body,
        json!({}),
        None,
    )
}
fn project(h: &Home) -> &str {
    h.0.file_name().unwrap().to_str().unwrap()
}
#[test]
fn TestMenuWarnsFailedNightly() {
    let h = Home::ready();
    h.sql(CRON, include_str!("../../src/db/schema/cron.sql"));
    let insert = |train: &str, ride: &str, date: &str, gate: &str, exit: Option<i64>| {
        h.db(CRON).execute("INSERT INTO journeys(train,ride,plugin,started_at,ended_at,duration_ms,exit_code,gate_status) VALUES(?1,?2,'core',?3,?3,0,?4,?5)",rusqlite::params![train,ride,date,exit,gate]).unwrap();
    };
    insert(
        "nightly",
        "ingest",
        "2026-12-09T05:00:00Z",
        "ready",
        Some(1),
    );
    insert(
        "nightly",
        "vector_delta",
        "2026-12-09T05:01:42Z",
        "deferred_after_ingest",
        None,
    );
    insert("other", "audit", "2026-12-09T06:00:00Z", "ready", Some(0));
    let out = h.ok(&[]);
    assert_eq!(out.matches("warning: nightly ").count(), 1);
    has(
        &out,
        &[
            "warning: nightly ride \"ingest\" failed on 2026-12-09. See \x60roca exec \"SELECT error, stdout, stderr FROM plugin_roca_cron.journeys WHERE id = 1\"\x60\n",
        ],
    );
    insert(
        "nightly",
        "ingest",
        "2026-12-10T05:00:00Z",
        "ready",
        Some(0),
    );
    lacks(&h.ok(&[]), &["warning: nightly "]);
}
#[test]
fn TestPillCommandDedupesSlugsAndPrintsFullContent() {
    let h = Home::ready();
    let old = "April build pill ".to_owned() + &"a".repeat(180);
    let new = "June build pill ".to_owned() + &"j".repeat(180);
    h.memory(
        "pill",
        "demo",
        "2026-04-01 00:00:00",
        &old,
        json!({"pill_slug":"build"}),
        None,
    );
    pill(&h, "demo", "build", &new);
    let key = h.memory(
        "pill",
        "demo",
        "2026-06-02 00:00:00",
        "orphan without slug",
        json!({}),
        None,
    );
    let out = h.ok(&["pill", "--project", "demo"]);
    has(&out, &[&new, "unslugged", &key.to_string()]);
    lacks(&out, &[&old]);
}
#[test]
fn TestPillShowReturnsOneCompletePill() {
    let h = Home::ready();
    let body = "only this build pill ".to_owned() + &"z".repeat(180);
    pill(&h, "demo", "build", &body);
    has(
        &h.ok(&["pill", "show", "build", "--project", "demo"]),
        &[&body],
    );
}
#[test]
fn TestPillDeleteRemovesSlugVersionsAndReportsRows() {
    for json in [false, true] {
        let h = Home::ready();
        pill(&h, "demo", "tmp-x", "temporary pill");
        let list = || h.ok(&["pill", "--project", "demo"]);
        has(&list(), &["tmp-x"]);
        let delete =
            |key: &str| h.run(&["pill", "delete", key, "--json"][..if json { 4 } else { 3 }]);
        let count = || {
            h.count(
                OPS,
                "SELECT COUNT(*) FROM memories WHERE json_extract(metadata,'$.pill_slug')='tmp-x'",
            )
        };
        let o = delete("nope");
        has(&failure(&o), &["no pill with slug \"nope\""]);
        has(
            &String::from_utf8(o.stdout).unwrap(),
            &["help[1]:", "tmp-x"],
        );
        assert_eq!(count(), 1);
        assert_eq!(success(&delete("tmp-x")).trim(), "deleted: 1");
        lacks(&list(), &["tmp-x"]);
        assert_eq!(count(), 0);
    }
}
#[test]
fn TestPillDeleteRejectsProjectScopeWithoutDeleting() {
    let h = Home::ready();
    for p in ["alpha", "beta"] {
        pill(&h, p, "build", "Build");
    }
    for cmd in [
        ["pill", "delete", "build", "--project", "alpha"],
        ["pill", "--project", "alpha", "delete", "build"],
    ] {
        h.err(&cmd);
        assert_eq!(
            h.count(
                OPS,
                "SELECT COUNT(*) FROM memories WHERE json_extract(metadata,'$.pill_slug')='build'"
            ),
            2
        );
    }
}
#[test]
fn TestHandoffLatestSkipsSupersededAndKeepsUnsuperseded() {
    let h = Home::ready();
    let id = note(
        &h,
        "demo",
        1,
        &format!("first session close {}", "f".repeat(180)),
    );
    let kept = format!("second session close {}", "s".repeat(180));
    note(&h, "demo", 2, &kept);
    let new = format!("replacement close {}", "r".repeat(180));
    h.memory(
        "handoff",
        "demo",
        "2026-08-03 00:00:00",
        &new,
        json!({}),
        Some(id),
    );
    let out = h.ok(&["handoff", "latest", "--project", "demo"]);
    has(&out, &[&kept, &new]);
    lacks(&out, &["first session close"]);
}
#[test]
fn TestHandoffLatestLimitKeepsBareCommandCompatible() {
    let h = Home::ready();
    note(&h, "demo", 1, "older session close");
    note(&h, "demo", 2, "newer session close");
    let cmd = ["handoff", "latest", "--project", "demo", "--limit", "1"];
    has(
        &h.ok(&cmd[..4]),
        &["older session close", "newer session close"],
    );
    let out = h.ok(&cmd);
    has(&out, &["newer session close"]);
    lacks(&out, &["older session close"]);
}
#[test]
fn TestHandoffLatestAllProjectsPrintsOneCappedHeadPerProject() {
    let h = Home::ready();
    let now = chrono::Utc::now();
    let date =
        |d| (now - chrono::Duration::days(d)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let old = h.memory(
        "handoff",
        "alpha",
        &date(3),
        "obsolete alpha",
        json!({}),
        None,
    );
    h.memory(
        "handoff",
        "alpha",
        &date(2),
        &"alpha".repeat(800),
        json!({}),
        Some(old),
    );
    h.memory("handoff", "beta", &date(1), "newer beta", json!({}), None);
    h.memory("handoff", "gamma", &date(31), "too old", json!({}), None);
    let out = h.ok(&["handoff", "latest", "--all-projects", "--since", "30d"]);
    has(
        &out,
        &[
            "lab[2]{project,last_handoff,head}:",
            &format!("beta,\"{}\",newer beta", date(1)),
            &format!("alpha,\"{}\",", date(2)),
        ],
    );
    lacks(&out, &["obsolete alpha", "gamma", &"alpha".repeat(800)]);
}
#[test]
fn TestHandoffLatestRejectsUnsupportedSince() {
    let h = Home::ready();
    for bad in [
        "24h",
        "2026-08-02T00:00:00Z",
        "2026-08-02",
        "-1d",
        "1.5d",
        "30",
        "d",
        "106752d",
        "18446744073709551616d",
    ] {
        has(
            &h.err(&["handoff", "latest", "--all-projects", "--since", bad]),
            &["--since"],
        );
    }
}
#[test]
fn TestHandoffLatestUnknownProjectNamesProjectsWithHandoffs() {
    let h = Home::ready();
    note(&h, "alpha", 1, "alpha close");
    note(&h, "", 1, "global close");
    let out = h.ok(&["handoff", "latest", "--project", "demo"]);
    has(&out, &["no handoff for project demo", "alpha"]);
    lacks(&out, &["alpha close", "global close"]);
}
#[test]
fn TestSessionContextCommandsRequireEnabledExistingRocaOps() {
    let h = Home::ready();
    let cfg = h.read(".roca/config.toml");
    h.file(
        ".roca/config.toml",
        cfg.replace("roca_ops = true", "roca_ops = false"),
    );
    let latest = &["handoff", "latest", "--project", "demo"][..];
    for cmd in [
        &["pill", "--project", "demo"][..],
        &["pill", "show", "build", "--project", "demo"],
        &["pill", "delete", "build"],
        latest,
    ] {
        has(&h.err(cmd), &["roca_ops"]);
    }
    h.file(".roca/config.toml", cfg);
    fs::remove_file(h.path(OPS)).unwrap();
    has(&h.err(latest), &["existing roca-ops"]);
    assert!(!h.path(OPS).exists());
}
#[test]
fn TestClaudeSessionHookRunnersLoadSessionContext() {
    let h = Home::ready();
    let p = project(&h);
    pill(&h, p, "hook", "hook pill");
    note(&h, p, 1, "older hook handoff");
    note(&h, p, 2, &format!("hook handoff {}", "x".repeat(5000)));
    has(&h.ok(&["hooks", "run", "claude-pills"]), &["hook pill"]);
    let out = h.ok(&["hooks", "run", "claude-handoff"]);
    has(&out, &["hook handoff"]);
    lacks(&out, &["older hook handoff"]);
    assert!(out.len() < 4000);
}
#[test]
fn TestClaudeHandoffHookByteBudget() {
    let h = Home::ready();
    let mut last = None;
    for text in [
        "界".repeat(2000),
        "😀".repeat(2000),
        "\"".repeat(3000),
        "\\".repeat(3000),
        "\n".repeat(3000),
        "\x01".repeat(2000),
    ] {
        last = Some(h.memory(
            "handoff",
            project(&h),
            "2026-08-02 00:00:00",
            &format!("budget head {text}"),
            json!({}),
            last,
        ));
        let out = h.ok(&["hooks", "run", "claude-handoff"]);
        has(&out, &["handoffs[1]{", "budget head "]);
        assert!(out.ends_with('\n') && out.len() < 4000);
    }
}
#[test]
fn TestPillShowUnknownSlugListsKnownAndWorkingDirectoryScope() {
    let h = Home::ready();
    pill(&h, "demo", "build", "build pill");
    let cmd = ["pill", "show", "missing", "--project", "demo"];
    let error = |args: &[&str]| {
        let o = h.run(args);
        failure(&o) + &String::from_utf8(o.stdout).unwrap()
    };
    let text = error(&cmd);
    has(&text, &["help[", "build"]);
    lacks(&text, &["working directory"]);
    has(
        &error(&cmd[..3]),
        &["project scope came from the working directory"],
    );
}
#[test]
fn TestBareRocaPrintsTheLabMenuVectorFirst() {
    let h = Home::ready();
    note(&h, "alpha", 1, "alpha close");
    let out = h.ok(&[]);
    lacks(&out, &["Available Commands", "Hybrid FTS"]);
    has(
        &out,
        &[
            "lab[",
            "alpha close",
            "roca vector query",
            "20 --databases corpus,ops",
            "roca exec",
            "roca query",
        ],
    );
    assert!(out.find("roca vector query").unwrap() < out.find("roca exec").unwrap());
    assert!(out.find("roca exec").unwrap() < out.rfind("roca query").unwrap());
}
