//! File identity and incremental ingest state shared with third-party consumers.
//! The caller owns the SQLite transaction and the ingest_file_state schema.
use crate::platform::fs::MetadataExt;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

fn nullable(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}
fn str_err(e: io::Error) -> String {
    e.to_string()
}

pub fn content_fingerprint(fields: &[&str]) -> String {
    let mut h = Sha256::new();
    for field in fields {
        h.update((field.len() as u64).to_be_bytes());
        h.update(field.as_bytes());
    }
    format!("{:x}", h.finalize())
}

pub fn file_hash(path: &Path) -> std::io::Result<String> {
    let mut h = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}

pub fn metadata_fingerprint(path: &Path) -> io::Result<String> {
    let m = fs::metadata(path)?;
    Ok(format!(
        "{}:{}",
        m.len(),
        m.mtime() * 1_000_000_000 + m.mtime_nsec()
    ))
}

pub fn fingerprint(path: &Path) -> io::Result<String> {
    Ok(format!(
        "{}:{}",
        metadata_fingerprint(path)?,
        file_hash(path)?
    ))
}

fn with_sidecars(output: &mut String, path: &Path, mut files: Vec<PathBuf>) -> io::Result<()> {
    let mut wal = path.as_os_str().to_os_string();
    wal.push("-wal");
    let part = match fingerprint(Path::new(&wal)) {
        Ok(value) => value,
        Err(e) if e.kind() == io::ErrorKind::NotFound => "none".into(),
        Err(e) => return Err(e),
    };
    *output += &format!(":wal:{part}");
    if !files.is_empty() {
        files.sort();
        let mut h = Sha256::new();
        for file in files {
            let name = file.to_string_lossy();
            let signature = match fingerprint(&file) {
                Ok(value) => value,
                Err(e) if e.kind() == io::ErrorKind::NotFound => "missing".into(),
                Err(_) => "unreadable".into(),
            };
            h.update(format!(
                "{}:{name}:{}:{signature}",
                name.len(),
                signature.len()
            ));
        }
        *output += &format!(":companions:{:x}", h.finalize());
    }
    Ok(())
}

pub fn target_fingerprint(t: &Target) -> Result<String, String> {
    let mut fp = fingerprint(&t.path).map_err(str_err)?;
    if t.include_sqlite_wal {
        with_sidecars(&mut fp, &t.path, t.companion_paths.clone()).map_err(str_err)?;
    }
    Ok(t.tagged(fp, &t.parser_version))
}

/// Reuse a successfully parsed regular file only when its full change
/// identity (including ctime, machine and parser) is still current.
pub fn cached_target_fingerprint(t: &Target, previous: &FileState) -> Result<String, String> {
    let Some(stamp) = t.change_stamp()? else {
        return target_fingerprint(t);
    };
    let suffix = t.tagged(stamp, &t.parser_version);
    if previous.last_error.is_empty() && previous.fingerprint.ends_with(&suffix) {
        return Ok(previous.fingerprint.clone());
    }
    Ok(fingerprint(&t.path).map_err(str_err)? + &suffix)
}

#[derive(Clone, Debug, Default)]
pub struct FileState {
    pub fingerprint: String,
    pub last_error: String,
    pub metadata: String,
}
pub type State = BTreeMap<PathBuf, FileState>;

pub fn load_state(db: &Connection) -> rusqlite::Result<State> {
    let mut stmt=db.prepare("SELECT path,coalesce(fingerprint,''),coalesce(last_error,''),coalesce(metadata,'{}') FROM ingest_file_state")?;
    stmt.query_map([], |r| {
        Ok((
            PathBuf::from(r.get::<_, String>(0)?),
            FileState {
                fingerprint: r.get(1)?,
                last_error: r.get(2)?,
                metadata: r.get(3)?,
            },
        ))
    })?
    .collect()
}

pub fn unchanged(state: &State, path: &Path, fp: &str) -> bool {
    state
        .get(path)
        .is_some_and(|saved| Target::unchanged(&saved.fingerprint, &saved.last_error, fp))
}

pub fn unchanged_metadata(state: &State, path: &Path, stamp: &str, machine: &str) -> bool {
    state.get(path).is_some_and(|saved| {
        matches_metadata(&saved.fingerprint, &saved.last_error, stamp, machine)
    })
}

fn matches_metadata(old: &str, failure: &str, stamp: &str, machine: &str) -> bool {
    failure.is_empty()
        && !stamp.is_empty()
        && old.starts_with(&format!("{stamp}:"))
        && (machine.is_empty() || old.contains(&format!(":machine:{machine}")))
}

pub fn record_state(
    tx: &rusqlite::Transaction<'_>,
    t: &Target,
    fp: &str,
    error: &str,
    metadata: &str,
) -> rusqlite::Result<()> {
    t.state(
        tx,
        fp,
        nullable(error),
        if metadata.is_empty() { "{}" } else { metadata },
    )
}

#[derive(Default, Clone)]
pub struct Target {
    pub path: PathBuf,
    pub agent: &'static str,
    pub kind: &'static str,
    pub project: String,
    pub observed_project: bool,
    pub machine: String,
    pub reason: &'static str,
    pub remote: bool,
    pub parser_version: String,
    pub include_sqlite_wal: bool,
    pub companion_paths: Vec<PathBuf>,
}
impl Target {
    pub fn filename(&self) -> &str {
        self.path.file_name().and_then(|x| x.to_str()).unwrap_or("")
    }
    pub fn version(&self) -> &'static str {
        match self.kind {
            "claude_memory" => "claude-memory-v2",
            "claude_session" => "claude-session-v7",
            "codex_session" => "codex-session-v9",
            "codex_history" => "codex-history-v2",
            "pi_session" => "pi-session-v8",
            "glm_skill" => "glm-skill-v1",
            "qwen_code" => "qwen-code-v1",
            "cowork_audit" => "cowork-audit-v7",
            "claude_web_conversations" => "claude-web-conversations-v4",
            "claude_web_memories" => "claude-web-memories-v1",
            "claude_web_projects" => "claude-web-projects-v1",
            "claude_web_design_chats" => "claude-web-design-chats-v1",
            "chatgpt_web_conversations" => "chatgpt-web-conversations-v4",
            "chatgpt_codex" => "chatgpt-codex-v1",
            "session_metadata" if self.agent == "claude-desktop" => "claude-desktop-rewind-v1",
            "antigravity_session" => "antigravity-v1",
            "subagent" => "subagent-v7",
            "zcode_memory" => "zcode-memory-v1",
            "grok_session" => "grok-session-v5",
            "grok_session_metadata" => "grok-session-metadata-v1",
            "grok_memory" => "grok-memory-v1",
            "hermes_memory" => "hermes-memory-v1",
            "cursor_database" => "cursor-database-v1",
            "cursor_store" => "cursor-store-v1",
            "opencode_database" => "opencode-v9",
            "zcode_database" => "zcode-3.10.2-v1",
            "hermes_database" => "hermes-v9",
            _ => "",
        }
    }
    pub fn is_database(&self) -> bool {
        self.kind.ends_with("_database") || self.kind == "cursor_store"
    }
    pub fn appendable(&self) -> bool {
        matches!(
            self.kind,
            "claude_session"
                | "codex_session"
                | "codex_history"
                | "pi_session"
                | "qwen_code"
                | "cowork_audit"
                | "subagent"
                | "grok_session"
                | "antigravity_session"
        )
    }
    pub fn stamp(&self) -> Result<String, String> {
        metadata_fingerprint(&self.path).map_err(str_err)
    }
    pub fn load_state(
        &self,
        db: &Connection,
    ) -> rusqlite::Result<Option<(String, String, String)>> {
        db.query_row(
            "SELECT coalesce(fingerprint,''),coalesce(last_error,''),coalesce(metadata,'{}')
             FROM ingest_file_state WHERE path=?",
            [self.path.to_string_lossy()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
    }
    pub fn unchanged(old: &str, failure: &str, current: &str) -> bool {
        failure.is_empty() && !old.is_empty() && current == old
    }
    pub fn promotion(&self, old: &str, current: &str) -> bool {
        !old.is_empty()
            && !self.machine.is_empty()
            && old != current
            && old == current.replacen(&format!(":machine:{}", self.machine), "", 1)
    }
    pub fn unchanged_metadata(&self, old: &str, failure: &str, stamp: &str) -> bool {
        matches_metadata(old, failure, stamp, &self.machine)
    }
    pub fn unchanged_stat(&self, last: Option<&(String, String, String)>) -> bool {
        last.is_some_and(|(old, failure, _)| {
            self.stamp()
                .is_ok_and(|stamp| self.unchanged_metadata(old, failure, &stamp))
        })
    }
    pub fn fingerprint(&self, digest: &str) -> Result<String, String> {
        let parser = if self.parser_version.is_empty() {
            self.version()
        } else {
            &self.parser_version
        };
        self.versioned_fingerprint(digest, parser)
    }
    pub fn versioned_fingerprint(&self, digest: &str, parser: &str) -> Result<String, String> {
        let stamp = self.stamp()?;
        let mut fp = format!("{stamp}:{digest}");
        if self.cacheable()
            && let Some(suffix) = self.change_stamp()?
        {
            fp += &suffix;
        }
        if self.is_database() || self.include_sqlite_wal {
            let mut paths = self.companion_paths.clone();
            if self.kind == "cursor_store" {
                let file = self.path.with_file_name("meta.json");
                if file.is_file() {
                    paths.push(file);
                }
            }
            with_sidecars(&mut fp, &self.path, paths).map_err(str_err)?;
        }
        Ok(self.tagged(fp, parser))
    }
    fn cacheable(&self) -> bool {
        matches!(
            self.kind,
            "grok_memory" | "zcode_memory" | "antigravity_session"
        )
    }
    fn change_stamp(&self) -> Result<Option<String>, String> {
        if !cfg!(any(target_os = "linux", target_os = "macos"))
            || self.include_sqlite_wal
            || !self.companion_paths.is_empty()
            || self.is_database()
        {
            return Ok(None);
        }
        let m = fs::metadata(&self.path).map_err(str_err)?;
        Ok(m.is_file().then(|| {
            format!(
                ":stat:{}:{}:{}:{}:{}:{}",
                m.len(),
                m.mtime() * 1_000_000_000 + m.mtime_nsec(),
                m.dev(),
                m.ino(),
                m.ctime(),
                m.ctime_nsec()
            )
        }))
    }
    pub fn can_reuse(&self, old: &str, error: &str) -> bool {
        self.cacheable()
            && error.is_empty()
            && self.change_stamp().ok().flatten().is_some_and(|stamp| {
                let version = if self.parser_version.is_empty() {
                    self.version()
                } else {
                    &self.parser_version
                };
                old.ends_with(&self.tagged(stamp, version))
            })
    }
    fn tagged(&self, mut fp: String, parser: &str) -> String {
        if !self.machine.is_empty() {
            fp += &format!(":machine:{}", self.machine);
        }
        if !parser.is_empty() {
            fp += &format!(":parser:{parser}");
        }
        fp
    }
    pub fn state(
        &self,
        db: &Connection,
        fp: &str,
        error: Option<&str>,
        metadata: &str,
    ) -> rusqlite::Result<()> {
        serde_json::from_str::<serde_json::Value>(metadata)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        db.execute("INSERT INTO ingest_file_state(path,source_kind,source_agent,project,fingerprint,last_synced_at,last_error,metadata)
            VALUES (?1,?2,?3,?4,?5,datetime('now'),?6,?7) ON CONFLICT(path) DO UPDATE SET
            source_kind=excluded.source_kind,source_agent=excluded.source_agent,project=excluded.project,
            fingerprint=excluded.fingerprint,last_synced_at=excluded.last_synced_at,last_error=excluded.last_error,metadata=excluded.metadata",
            params![self.path.to_string_lossy(),self.kind,nullable(self.agent),nullable(&self.project),fp,error,metadata])?;
        Ok(())
    }
}
