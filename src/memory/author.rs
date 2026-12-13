use super::Result;
use std::{collections::BTreeSet, env, path::Path, process::Command};

const ALIASES: &[(&str, &str)] = &[
    ("agy", "antigravity"),
    ("claude-desktop", "claude"),
    ("claude desktop", "claude"),
    ("cowork", "claude"),
    ("claude-cowork", "claude"),
    ("claude cowork", "claude"),
    ("claude code", "claude"),
    ("claude-code", "claude"),
    ("claude-ai", "claude"),
    ("claude ai", "claude"),
    ("codex-cli", "codex"),
    ("codex cli", "codex"),
    ("hermes-agent", "hermes"),
    ("pi-signed", "pi"),
    ("pi-launcher", "pi"),
    ("cursor-ide", "cursor"),
    ("qwen-code", "qwen"),
    ("qwencode", "qwen"),
];
const WRITERS: &str =
    "antigravity, claude, claude-code, codex, cursor, grok, hermes, opencode, pi, qwen, zcode";

pub(crate) struct Author {
    pub agent: String,
    pub model: String,
    pub surface: String,
}
pub(crate) fn canonical(name: &str) -> String {
    let name = name.trim().to_lowercase();
    if name.is_empty() {
        return "unknown".to_owned();
    }
    ALIASES
        .iter()
        .find(|(a, _)| *a == name)
        .map(|(_, agent)| agent.to_string())
        .unwrap_or(name)
}
impl Author {
    pub fn mcp(agent: &str, model: &str) -> Self {
        Self {
            agent: canonical(agent),
            model: if model.trim().is_empty() {
                "unknown"
            } else {
                model.trim()
            }
            .into(),
            surface: "mcp".into(),
        }
    }
    pub fn aliases(&self) -> Vec<&str> {
        let mut names = vec![self.agent.as_str()];
        if self.surface == "mcp" {
            names.extend(
                ALIASES
                    .iter()
                    .filter(|(_, name)| *name == self.agent)
                    .map(|(a, _)| *a),
            );
        }
        names
    }
    pub fn cli(agent: &str, model: &str) -> Self {
        let (mut agent, mut model) = (agent.trim().to_owned(), model.trim().to_owned());
        if agent.is_empty() || model.is_empty() {
            let (detected, detected_model) = detect();
            if agent.is_empty() {
                agent = detected.to_owned()
            }
            if model.is_empty() {
                model = if agent == detected {
                    detected_model
                } else {
                    "unknown".to_owned()
                };
            }
        }
        Self {
            agent,
            model,
            surface: "cli".into(),
        }
    }
    pub fn check_handoff(&self, origin: &str) -> Result<()> {
        let name = canonical(&self.agent);
        if matches!(self.surface.as_str(), "mcp" | "cli")
            && matches!(origin, "human" | "agent")
            && WRITERS.split(", ").any(|v| v == name)
        {
            return Ok(());
        }
        Err(format!(
            concat!(
                "handoff refused: agent={:?} surface={:?} origin={:?}; session writers are {} writing from cli or mcp; ",
                "progress belongs in tasks-axi; delivery belongs in the pr field; a session decision belongs in layer decision; ",
                "job state belongs in a layer with expires_at; recommended shape uses the labels ",
                "branch/scope:, done:, state: (or current state:), and next:; ",
                "example: layer=handoff content=\"branch: main\\ndone: recorded\\nstate: stored\\nnext: continue\""
            ),
            name, self.surface, origin, WRITERS
        ))
    }
}

fn harness(command: &str) -> Option<&'static str> {
    let name = Path::new(command).file_name()?.to_str()?.to_lowercase();
    Some(match name.as_str() {
        "claude" | "claude-code" => "claude",
        s if s == "codex" || s.starts_with("codex-") => "codex",
        "opencode" => "opencode",
        "pi" | "pi-signed" | "pi-launcher" => "pi",
        "hermes" | "hermes-agent" => "hermes",
        _ => return None,
    })
}

// Only an unambiguous harness and model count as evidence. Do not retain
// command lines or arbitrary environment variables in a memory.
fn detect() -> (&'static str, String) {
    let mut agents = BTreeSet::new();
    let mut models = BTreeSet::new();
    let var = |name| env::var(name).unwrap_or_default();
    if var("CLAUDECODE") == "1" {
        agents.insert("claude");
    }
    if !var("CODEX_THREAD_ID").trim().is_empty() {
        agents.insert("codex");
    }
    if !var("HERMES_SESSION_ID").trim().is_empty() {
        agents.insert("hermes");
    }
    let mut pid = std::process::id();
    for level in 0..=8 {
        let Ok(out) = Command::new("ps")
            .args([
                "-o",
                "ppid=",
                "-o",
                "comm=",
                "-o",
                "args=",
                "-p",
                &pid.to_string(),
            ])
            .output()
        else {
            break;
        };
        if !out.status.success() {
            break;
        }
        let line = String::from_utf8_lossy(&out.stdout);
        let words: Vec<_> = line.split_whitespace().collect();
        let [parent, command, args @ ..] = words.as_slice() else {
            break;
        };
        if level > 0
            && let Some(name) = harness(command).or_else(|| args.first().and_then(|s| harness(s)))
        {
            agents.insert(name);
            for (i, word) in args.iter().enumerate() {
                let value = if *word == "--model" {
                    args.get(i + 1).copied()
                } else {
                    word.strip_prefix("--model=")
                };
                if let Some(model) = value.filter(|v| !v.is_empty()) {
                    models.insert(model.to_owned());
                }
            }
        }
        let Ok(next) = parent.parse::<u32>() else {
            break;
        };
        if next <= 1 || next == pid {
            break;
        }
        pid = next;
    }
    if agents.len() != 1 {
        return ("unknown", "unknown".into());
    }
    let agent = agents.pop_first().unwrap();
    if agent == "hermes" {
        let model = var("HERMES_INFERENCE_MODEL");
        if !model.trim().is_empty() {
            models.insert(model.trim().to_owned());
        }
    }
    (
        agent,
        if models.len() == 1 {
            models.pop_first().unwrap()
        } else {
            "unknown".into()
        },
    )
}
