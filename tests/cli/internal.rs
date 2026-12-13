//! Distribution checks at the command parser and renderer boundaries.
#![allow(non_snake_case)]
use crate::Invocation;

#[test]
fn TestSkillTeachesOnlyCommandsTheCLIHas() {
    for body in [
        include_str!("../../src/ingest/skills/agents.md"),
        include_str!("../../src/ingest/skills/OPERATIONS.md"),
        include_str!("../../src/ingest/skills/VECTOR.md"),
    ] {
        let inline = regex::Regex::new(r"\x60(roca [^\x60]+)\x60").unwrap();
        let mut lines = body
            .lines()
            .filter(|x| x.starts_with("roca "))
            .collect::<Vec<_>>();
        lines.extend(
            inline
                .captures_iter(body)
                .map(|m| m.get(1).unwrap().as_str()),
        );
        for line in lines {
            let raw = line
                .split("#")
                .next()
                .unwrap()
                .split_whitespace()
                .skip(1)
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let Some(name) = raw.first() else { continue };
            if matches!(name.as_str(), "vector" | "explore" | "playground") || name.starts_with('-')
            {
                continue;
            }
            let inv = Invocation::parse(&raw);
            assert!(
                !inv.name.is_empty() && crate::known(&inv.name),
                "unknown command in {line}"
            );
        }
    }
}

pub(crate) struct Fixture(pub(crate) crate::Paths);
impl Fixture {
    pub(crate) fn new() -> Self {
        use std::{
            fs,
            path::Path,
            sync::atomic::{AtomicUsize, Ordering},
        };
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join(".scratch");
        fs::create_dir_all(&base).unwrap();
        let home = loop {
            let dir = base.join(format!(
                "boundary-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&dir) {
                Ok(()) => break dir,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{e}"),
            }
        };
        let data = home.join(".roca");
        fs::create_dir(&data).unwrap();
        let plugins = data.join("plugins");
        Self(crate::Paths {
            home,
            db: data.join("roca.db"),
            config: data.join("config.toml"),
            ops: plugins.join("roca-ops/roca-ops.db"),
            corpus: plugins.join("roca-corpus/roca-corpus.db"),
            cron: plugins.join("roca-cron/roca-cron.db"),
            data,
            plugins,
        })
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0.home);
    }
}
#[path = "render.rs"]
mod render;
#[test]
fn TestPluginConsentDistinguishesDataFromCodeAndNamesTheReplacedChecksum() {
    let checksum = "a".repeat(64);
    let old = "b".repeat(64);
    let changed = format!("replaces the recorded sha256:{old}");
    for (action, risk, exe, trusted, expected) in [
        (
            "install",
            "data-only",
            "",
            "",
            "DATA-ONLY: near-harmless; its worst case is lying content",
        ),
        (
            "install",
            "executable",
            "roca-synthetic",
            "",
            "EXECUTABLE: FULL TRUST; it runs code with your user privileges",
        ),
        (
            "install",
            "executable",
            "",
            "",
            "EXECUTABLE: FULL TRUST; its cron rides run commands with your user privileges",
        ),
        ("update", "data-only", "", old.as_str(), changed.as_str()),
        (
            "update",
            "data-only",
            "",
            checksum.as_str(),
            "unchanged since the recorded install",
        ),
    ] {
        let text = crate::packages::consent_text(
            action,
            &serde_json::json!({"name":"synthetic","version":"1.2.3","source":"owner/synthetic","checksum":checksum,"risk":risk,"executable":exe}),
            trusted,
        );
        for wanted in [
            "source: owner/synthetic",
            "version: 1.2.3",
            expected,
            &format!("sha256:{checksum}"),
        ] {
            assert!(text.contains(wanted), "{text}");
        }
    }
}
