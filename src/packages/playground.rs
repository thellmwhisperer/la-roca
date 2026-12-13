//! The answering companion streams its response to stdout. Its separate
//! transport envelope carries the human diagnostics and the row-free audit.
use super::{Invocation, Paths, Result, Value, db, err, io, json, text};
use roca::platform::fs::PermissionsExt;
use std::{
    env,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

pub(crate) fn verb(name: &str) -> bool {
    matches!(
        name,
        "playground" | "explore" | "login" | "models" | "model"
    )
}

fn resolve(paths: &Paths) -> Option<PathBuf> {
    let current = env::current_dir().ok();
    let path = env::var_os("PATH").unwrap_or_default();
    std::iter::once(paths.plugins.join("roca-playground"))
        .chain(
            env::split_paths(&path)
                .filter(|dir| dir.is_absolute() && dir.canonicalize().ok() != current),
        )
        .map(|dir| dir.join("roca-playground"))
        .find(|p| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

pub(crate) fn run(c: &mut Invocation, p: &Paths, read_only: bool) -> Result<()> {
    let Some(exe) = resolve(p) else {
        if c.help {
            eprintln!(
                "{}\nplayground for humans: --full interprets rows; --sql-only generates SQL; explore --deep investigates a concept",
                crate::PLAYGROUND
            );
            return Ok(());
        }
        return Err(crate::PLAYGROUND.into());
    };
    let query = matches!(c.name.as_str(), "playground" | "explore");
    let mut cmd = Command::new(exe);
    if query {
        if !c.help {
            db::prepare_service(p, read_only, false)?;
        }
        cmd.arg("--transport");
    }
    cmd.arg(&c.name).args(&c.local_args);
    let status = if query {
        let output = cmd
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .output()
            .map_err(err)?;
        match serde_json::from_slice::<Value>(&output.stderr) {
            Ok(reply) => {
                eprint!("{}", text(&reply, "stderr"));
                if reply["query"].is_object() {
                    c.cleaned_sql = Some(text(&reply, "cleaned_sql").to_owned());
                    crate::capture(&summary(&reply["query"]));
                }
            }
            Err(e) => {
                io::stderr().write_all(&output.stderr).map_err(err)?;
                if output.status.success() {
                    return Err(format!("playground audit transport: {e}"));
                }
            }
        }
        output.status
    } else {
        cmd.status().map_err(err)?
    };
    if status.success() {
        return Ok(());
    }
    let code = status.code().unwrap_or(-1);
    c.explained = true;
    c.exit_code = Some(code);
    Err(format!("command exited with code {code}"))
}

const PHASES: [&str; 6] = [
    "sql_provider_latency_ms",
    "sql_inference_ms",
    "sql_retry_provider_latency_ms",
    "sql_retry_inference_ms",
    "execution_ms",
    "interpretation_ms",
];

// Match the typed query result on the wire. Older companions may omit
// required counters, while a new companion may send private extra fields.
fn summary(query: &Value) -> Value {
    let mut result = json!({});
    for name in ["question", "path", "version", "source_sha"] {
        result[name] = json!(text(query, name));
    }
    for name in PHASES.into_iter().chain(["row_count", "latency_ms"]) {
        result[name] = json!(query[name].as_i64().unwrap_or_default());
    }
    for name in [
        "mode",
        "sql",
        "columns",
        "match",
        "search",
        "message",
        "clarification_required",
        "missing_slot",
        "databases",
        "omitted_databases",
        "unused_databases",
        "widened",
        "sql_provider",
        "sql_model",
        "sql_provider_note",
        "degraded",
        "retried",
        "retried_sql",
        "retry_type",
        "model_sql",
        "first_model_sql",
        "retry_reason",
        "repaired",
        "first_repaired",
        "queryplan",
        "providers",
        "warnings",
        "terrain",
        "interpretation_provider",
        "interpretation_model",
        "interpretation_provider_note",
        "provider_error",
    ] {
        let field = &query[name];
        if !field.is_null()
            && field != ""
            && field != false
            && !field.as_array().is_some_and(Vec::is_empty)
        {
            result[name] = field.clone();
        }
    }
    result
}

pub(crate) fn audit(data: &mut Value, sql: &str) {
    let reply = &data["result"];
    let raw = text(reply, "model_sql").to_owned();
    let fallback = text(reply, "degraded").to_owned();
    let retry = reply["retried"] == true;
    let mut fields = json!({"model_sql":raw});
    for field in [
        "question",
        "path",
        "sql_provider",
        "sql_model",
        "sql_provider_note",
        "degraded",
        "row_count",
        "retried",
        "retried_sql",
        "retry_reason",
        "retry_type",
        "first_model_sql",
        "queryplan",
        "interpretation_provider",
        "interpretation_model",
    ] {
        let value = &reply[field];
        if !value.is_null() && value != "" && value != false {
            fields[field] = value.clone();
        }
    }
    for field in PHASES {
        fields[field] = reply[field].clone();
    }
    if !sql.is_empty() {
        fields["sql"] = json!(sql);
    }
    if !raw.trim().is_empty() && raw.trim() != sql.trim() {
        fields["raw_sql"] = json!(raw);
    }
    if !fallback.is_empty() {
        fields["fallback_reason"] = json!(fallback);
        if data["ok"] == false {
            fields["error_type"] = json!(fallback);
            if let Some(message) = ["provider_error", "message"]
                .iter()
                .map(|name| text(reply, name))
                .find(|s| !s.is_empty())
            {
                fields["error"] = json!(message);
            }
        }
    } else if retry {
        fields["fallback_reason"] = json!("model_query_empty");
    }
    data.as_object_mut()
        .unwrap()
        .append(fields.as_object_mut().unwrap());
}
