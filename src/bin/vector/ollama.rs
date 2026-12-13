//! The Windows compatibility package follows the existing Ollama contract.
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
};
type Result<T> = std::result::Result<T, String>;
pub struct Policy;
impl Policy {
    pub fn reader() -> Self {
        Self
    }
    pub fn writer(_: bool, _: &[String]) -> Self {
        Self
    }
}
pub struct Native;

fn post(path: &str, body: Value) -> Result<Value> {
    let base = std::env::var("OLLAMA_HOST").unwrap_or_default();
    let mut base = base.trim().trim_end_matches('/').to_owned();
    if base.is_empty() {
        base = "http://127.0.0.1:11434".into()
    }
    if !base.contains("://") {
        base = format!("http://{base}")
    }
    let mut child = Command::new("curl.exe")
        .args([
            "-q",
            "-fsS",
            "--proto",
            "=http,https",
            "-H",
            "Content-Type: application/json",
            "--data-binary",
            "@-",
            "--url",
            &format!("{base}/api/{path}"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(body.to_string().as_bytes())
        .map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).to_string());
    }
    let value: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    if let Some(msg) = value["error"].as_str() {
        return Err(msg.into());
    }
    Ok(value)
}
pub fn available(model: &str) -> Result<()> {
    post("show", json!({"name":model})).map(drop)
}
pub fn pull(model: &str) -> Result<()> {
    post("pull", json!({"name":model,"stream":false})).map(drop)
}
impl Native {
    pub fn new(_: &str, _: Policy) -> Self {
        Self
    }
    pub fn accelerated(&self) -> bool {
        false
    }
    pub fn embed(&self, model: &str, texts: &[String], _: &str) -> Result<Vec<Vec<f32>>> {
        let mut v = post(
            "embed",
            json!({"model":model,"input":texts,"keep_alive":"2h"}),
        )?;
        let result: Vec<Vec<f32>> =
            serde_json::from_value(v["embeddings"].take()).map_err(|e| e.to_string())?;
        if result.len() != texts.len() {
            return Err(format!(
                "Ollama returned {} embeddings for {} inputs",
                result.len(),
                texts.len()
            ));
        }
        Ok(result)
    }
}
