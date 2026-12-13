#![allow(non_snake_case)]
use super::*;
use crate::cli_contracts::Fixture;
fn purge(p: &Paths) -> Report {
    let mut report = Report::default();
    report.purge(p, &inventory(p), &p.data.join("plugin-custody"));
    report
}
#[test]
fn TestThePurgeDoesNotClaimRuntimeSkillDirectories() {
    let home = Fixture::new();
    let paths = &home.0;
    for r in [".claude", ".codex"] {
        fs::create_dir_all(paths.home.join(r).join("skills/roca")).unwrap();
    }
    for file in inventory(paths) {
        assert!(file.starts_with(&paths.home), "{file:?}");
        assert!(!file.to_string_lossy().contains("skills"), "{file:?}");
    }
}
#[test]
fn TestPurgeRemovesAnAuditCreatedAfterTheOwnershipSnapshot() {
    let home = Fixture::new();
    let p = &home.0;
    let logs = p.data.join("logs");
    fs::create_dir(&logs).unwrap();
    let foreign = logs.join("operator.txt");
    fs::write(&foreign, "mine").unwrap();
    let lock = fs::File::create(logs.join(".roca.lock")).unwrap();
    lock.lock().unwrap();
    let owned = inventory(p);
    let mut report = Report::default();
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| audit::append_existing(p, "executions", json!({})));
        report.purge(p, &owned, &p.data.join("plugin-custody"));
        drop(lock);
        assert_eq!(
            writer.join().unwrap().unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    });
    assert_eq!(children(&logs), [foreign]);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
}
#[test]
fn TestPurgeReconciliationClearsOnlyResolvedLockFailures() {
    let home = Fixture::new();
    let file = home.0.data.join("logs/.roca.lock");
    let stale = format!(
        "delete {}: the product-owned artifact remains",
        file.display()
    );
    let genuine = "delete another product file: permission denied";
    for tail in [vec![], vec![genuine.to_owned()]] {
        let mut report = Report::default();
        report.errors.push(stale.clone());
        report.errors.extend(tail.clone());
        report.reconcile(&file);
        assert_eq!(report.errors, tail);
    }
}
#[test]
fn TestPurgeReconciliationKeepsTheOriginalReasonForAPath() {
    let home = Fixture::new();
    let p = home.0.data.join("owned-log.jsonl");
    fs::write(&p, "still here").unwrap();
    let mut r = Report::default();
    let first = (
        p.clone(),
        "La Roca created it and could not delete it: run the uninstall again".to_owned(),
    );
    r.kept.push(first.clone());
    r.kept.push((
        p,
        "La Roca did not create it: delete it yourself if you want to".into(),
    ));
    r.reconcile(&home.0.data.join(".roca.lock"));
    assert_eq!(r.kept, [first]);
}
#[cfg(unix)]
#[test]
fn TestPurgePreservesSymlinkedProductDirectoriesAndTargets() {
    let home = Fixture::new();
    let p = &home.0;
    let cases = [
        ("backups", "roca.20260811T120000Z.backup.db"),
        ("cache", "models.dev.json"),
        ("logs", "executions-2026-08-11.jsonl"),
    ];
    for (dir, name) in cases {
        let target = p.home.join(dir);
        fs::create_dir(&target).unwrap();
        fs::write(target.join(name), "mine").unwrap();
        std::os::unix::fs::symlink(target, p.data.join(dir)).unwrap();
    }
    let report = purge(p);
    assert!(report.errors.is_empty());
    for (dir, name) in cases {
        assert!(p.data.join(dir).is_symlink());
        assert_eq!(
            fs::read_to_string(p.data.join(dir).join(name)).unwrap(),
            "mine"
        );
    }
}
#[test]
fn TestRecoveryBackupOwnershipIsProductSpecific() {
    let home = Fixture::new();
    let dir = &home.0.data;
    for suffix in ["bak", "roca.bak", "roca.bak.2"] {
        fs::write(dir.join(format!("config.toml.{suffix}")), "fixture").unwrap();
    }
    assert_eq!(
        recovery(&home.0.config),
        [
            dir.join("config.toml.roca.bak"),
            dir.join("config.toml.roca.bak.2")
        ]
    );
}
#[test]
fn TestPurgeOwnsEveryDatedAndRotatedLogStream() {
    let home = Fixture::new();
    let p = &home.0;
    let logs = p.data.join("logs");
    fs::create_dir(&logs).unwrap();
    let cases = [
        ("executions-2026-08-12.jsonl", true),
        ("executions-2026-08-12-3.jsonl", true),
        ("mcp-audit-2026-08-12-1.jsonl", false),
        ("ingest-2026-08-12.jsonl", true),
        ("migrations-2026-08-12.jsonl", true),
        ("migrations-2026-08-12-x.jsonl", false),
        ("migrations-2026-08-12-1.backup", false),
        ("operator-2026-08-12.jsonl", false),
    ];
    for (f, _) in cases {
        fs::write(logs.join(f), "line").unwrap();
    }
    let owned = inventory(p);
    for (f, expected) in cases {
        assert_eq!(owned.contains(&logs.join(f)), expected, "{f}");
    }
}
#[test]
fn TestTheReadableUninstallReportsThePurgeOutcome() {
    for ok in [true, false] {
        let mut r = Report::default();
        if ok {
            r.kept
                .push(("operator.txt".into(), "La Roca did not create it".into()));
        } else {
            r.errors.push("permission denied".into());
        }
        let mut out = vec![];
        r.readable(true, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.contains("purged: yes"), ok);
        assert_eq!(text.contains("purged: no"), !ok);
        assert!(text.contains(&format!("kept paths: {}", r.kept.len())));
    }
}
#[test]
fn TestTheJSONSurfaceScrubsTheDatabasePathOutOfErrors() {
    let db = "fixture/operator/.roca/roca.db";
    let messages = [
        format!("delete {db}-wal: permission denied"),
        format!("delete {db}: permission denied"),
        "withdraw roca from codex: read-only file system".into(),
    ];
    let got = scrub(&messages, Path::new(db));
    assert_eq!(got.len(), messages.len());
    assert!(got.iter().all(|s| !s.contains(db)));
    assert_eq!(got[2], messages[2]);
}
