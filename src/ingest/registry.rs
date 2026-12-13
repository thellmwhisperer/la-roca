//! Discovery and routing rules for supported transcript and memory formats.
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Destination(pub u8);
pub const CORPUS: Destination = Destination(1);
pub const STORE: Destination = Destination(2);
pub const BOTH: Destination = Destination(3);
impl Destination {
    pub fn name(self) -> &'static str {
        match self {
            CORPUS => "corpus",
            STORE => "store",
            BOTH => "both",
            _ => "invalid",
        }
    }
    pub fn conforms(self, sessions: usize, memories: usize) -> Result<(), String> {
        match self {
            CORPUS if memories > 0 => Err("corpus parser produced store memories".into()),
            STORE if sessions > 0 => Err("store parser produced corpus sessions".into()),
            STORE | CORPUS | BOTH => Ok(()),
            _ => Err(format!("parser declares invalid destination {}", self.0)),
        }
    }
}
#[derive(Clone)]
pub struct Registration {
    pub name: &'static str,
    pub agent: &'static str,
    pub harness: &'static str,
    pub destination: Destination,
    pub locations: Vec<String>,
    pub harvest_locations: Vec<String>,
}
impl Registration {
    pub fn resolve(&self, home: &Path, harvest: bool) -> (Vec<PathBuf>, Vec<String>) {
        let locations = if harvest && !self.harvest_locations.is_empty() {
            &self.harvest_locations
        } else {
            &self.locations
        };
        let mut accepted = vec![];
        let mut warnings = vec![];
        for location in locations {
            let relative = Path::new(location);
            let joined = if relative.is_absolute() {
                relative.to_owned()
            } else {
                home.join(relative)
            };
            if location.trim().is_empty()
                || (!relative.is_absolute() && home.as_os_str().is_empty())
                || joined.parent().is_none()
                || joined == home
                || relative
                    .components()
                    .any(|x| matches!(x, Component::ParentDir | Component::CurDir))
            {
                warnings.push(format!(
                    "{}: unusable parser location {location:?}",
                    self.name
                ));
                continue;
            }
            accepted.push(joined);
        }
        (accepted, warnings)
    }
    pub fn detects(&self, path: &Path, agent: &str, source_type: &str, content: &[u8]) -> bool {
        if !agent.is_empty()
            && agent != self.agent
            && !(self.name == "subagent" && agent == "claude-code")
            && !(self.name == "session_metadata" && agent == "cowork")
        {
            return false;
        }
        if self.agent == "cursor" {
            return content.starts_with(b"SQLite format 3\0")
                && match self.name {
                    "cursor_store" => path.ends_with("store.db"),
                    _ => path.ends_with("state.vscdb") || path.ends_with("ai-code-tracking.db"),
                };
        }
        if content.trim_ascii().is_empty() {
            return false;
        }
        let doc = serde_json::from_slice::<Value>(content)
            .ok()
            .or_else(|| {
                content
                    .split(|&b| b == b'\n')
                    .find_map(|line| serde_json::from_slice(line).ok())
            })
            .unwrap_or_default();
        let obj = doc.get(0).unwrap_or(&doc);
        let kind = obj["type"].as_str().unwrap_or_default();
        let has = |key: &str| obj.get(key).is_some();
        match self.name {
            "claude_session" => {
                matches!(kind, "user" | "assistant" | "summary")
                    && !has("agentId")
                    && !has("sessionId")
                    && !has("_audit_timestamp")
            }
            "claude_memory" => !obj.is_object(),
            "session_metadata" => has("cliSessionId") || has("sessionId"),
            "cowork_audit" => (has("session_id") || has("_audit_timestamp")) && has("message"),
            "codex_session" => matches!(
                kind,
                "session_meta" | "turn_context" | "event_msg" | "response_item"
            ),
            "codex_history" => kind.is_empty() && (has("session_id") || has("text") || has("ts")),
            "codex_memory_aggregate" => content
                .split(|&b| b == b'\n')
                .any(|line| line.starts_with(b"## Thread `")),
            "codex_file" => matches!(source_type, "memory" | "rule"),
            "subagent" => has("agentId") || has("sessionId"),
            "pi_session" => kind == "session" && (has("version") || has("id") || has("cwd")),
            "qwen_code" => has("sessionId") && has("version"),
            "antigravity_session" => path.ends_with("transcript_full.jsonl") && has("type"),
            "glm_skill" => path.ends_with("SKILL.md"),
            "claude_web_conversations" => has("chat_messages"),
            "claude_web_projects" => has("uuid") && has("docs") && has("prompt_template"),
            "claude_web_memories" => {
                has("conversations_memory") || has("project_memories") || has("memory_files")
            }
            "claude_web_design_chats" => has("messages") && has("project") && has("uuid"),
            "chatgpt_web_conversations" => has("mapping") || has("conversation_id"),
            "chatgpt_codex" => has("id") && obj.is_object(),
            "grok_session" => matches!(
                obj["method"].as_str(),
                Some("session/update" | "_x.ai/session/update")
            ),
            "grok_session_metadata" => {
                has("info")
                    && (has("session_summary") || has("chat_format_version") || has("created_at"))
            }
            "grok_memory" | "hermes_memory" | "zcode_memory" => {
                !obj.is_object() && path.extension().is_some_and(|ext| ext == "md")
            }
            _ => false,
        }
    }
}
pub fn registered() -> Vec<Registration> {
    let mut entries = vec![];
    let mut add = |agent, harness, dest, names: &[&'static str]| {
        for &name in names {
            let locations: &[&str] = match name {
                "qwen_code" => &[".qwen/projects"],
                "antigravity_session" => {
                    &[".gemini/antigravity-cli/brain", ".gemini/antigravity/brain"]
                }
                "glm_skill" => &[".glm/skills"],
                "cursor_database" => &[
                    "Library/Application Support/Cursor/User/globalStorage/state.vscdb",
                    "Library/Application Support/Cursor/User/workspaceStorage",
                    ".cursor/ai-tracking/ai-code-tracking.db",
                ],
                "cursor_store" => &[".cursor/chats"],
                _ => &[],
            };
            let harvest = match name {
                "pi_session" => ".pi/agent/sessions",
                "grok_session" => ".grok/sessions",
                "grok_memory" => ".grok/memory-v2",
                "zcode_memory" => ".zcode/cli/memories",
                "hermes_memory" => ".hermes/memories",
                _ => "",
            };
            entries.push(Registration {
                name,
                agent,
                harness,
                destination: dest,
                locations: locations.iter().map(|p| p.to_string()).collect(),
                harvest_locations: if harvest.is_empty() {
                    vec![]
                } else {
                    vec![harvest.to_string()]
                },
            });
        }
    };
    add(
        "claude",
        "Claude Code",
        CORPUS,
        &["claude_session", "subagent"],
    );
    add("claude", "Claude Code", STORE, &["claude_memory"]);
    add(
        "claude-desktop",
        "Claude Desktop",
        CORPUS,
        &["session_metadata"],
    );
    add("cowork", "Cowork", CORPUS, &["cowork_audit"]);
    add(
        "codex",
        "Codex CLI",
        CORPUS,
        &["codex_session", "codex_history"],
    );
    add(
        "codex",
        "Codex CLI",
        STORE,
        &["codex_file", "codex_memory_aggregate"],
    );
    add("pi", "Pi", CORPUS, &["pi_session"]);
    add("qwen-code", "Qwen Code", CORPUS, &["qwen_code"]);
    add(
        "antigravity",
        "Antigravity",
        CORPUS,
        &["antigravity_session"],
    );
    add("glm", "GLM", STORE, &["glm_skill"]);
    add(
        "claude-web",
        "Claude Web",
        CORPUS,
        &["claude_web_design_chats", "claude_web_conversations"],
    );
    add(
        "claude-web",
        "Claude Web",
        STORE,
        &["claude_web_memories", "claude_web_projects"],
    );
    add(
        "chatgpt-web",
        "ChatGPT",
        CORPUS,
        &["chatgpt_web_conversations"],
    );
    add("codex-cloud", "Codex CLI", CORPUS, &["chatgpt_codex"]);
    add(
        "cursor",
        "Cursor",
        CORPUS,
        &["cursor_database", "cursor_store"],
    );
    add(
        "grok",
        "Grok Build",
        CORPUS,
        &["grok_session", "grok_session_metadata"],
    );
    add("grok", "Grok Build", STORE, &["grok_memory"]);
    add("zcode", "ZCode", STORE, &["zcode_memory"]);
    add("hermes", "Hermes", STORE, &["hermes_memory"]);
    entries
}
pub fn lookup(name: &str) -> Option<Registration> {
    registered().into_iter().find(|p| p.name == name)
}

impl Registration {
    /// A contribution can reject foreign input without ever invoking its parser.
    pub fn parse_if<T>(
        &self,
        data: &[u8],
        detect: impl FnOnce(&[u8]) -> bool,
        parse: impl FnOnce(&[u8]) -> Result<T, String>,
    ) -> Result<Option<T>, String> {
        if detect(data) {
            parse(data).map(Some)
        } else {
            Ok(None)
        }
    }
}
pub fn near_zero_yield(bytes: u64, exchanges: u64, memories: u64) -> bool {
    bytes >= (1 << 20) && exchanges.saturating_add(memories) < 10
}
