//! Standalone companion. Keep plugin discovery independent of the database path.
#[cfg_attr(unix, path = "vector/engine.rs")]
#[cfg_attr(windows, path = "vector/ollama.rs")]
mod engine;
#[path = "vector/federation.rs"]
mod federation;
#[path = "vector/frontier.rs"]
mod frontier;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

#[path = "vector/calm.rs"]
mod calm;
#[path = "vector/core.rs"]
mod core;
#[path = "vector/delta.rs"]
mod delta;
#[cfg(test)]
#[path = "../../tests/native/vector_setup.rs"]
mod probes;
#[path = "../readonly.rs"]
mod readonly;
#[path = "vector/resident.rs"]
mod resident;
#[path = "vector/setup.rs"]
mod setup;
#[path = "vector/status.rs"]
mod status;
#[cfg(unix)]
#[path = "vector/verification.rs"]
mod verification;
#[path = "vector/watchdog.rs"]
mod watchdog;
const VERSION: &str = match option_env!("ROCA_BUILD_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

fn read_only() -> bool {
    matches!(
        env::var("ROCA_READ_ONLY")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "yes" | "on"
    )
}
fn option(args: &mut Vec<String>, name: &str) -> Result<Option<String>, String> {
    if let Some(i) = args
        .iter()
        .position(|a| a == name || a.starts_with(&format!("{name}=")))
    {
        let flag = args.remove(i);
        if let Some((_, value)) = flag.split_once('=') {
            return Ok(Some(value.to_owned()));
        }
        if i >= args.len() {
            return Err(format!("flag needs an argument: {name}"));
        }
        return Ok(Some(args.remove(i)));
    }
    Ok(None)
}
fn flag(args: &mut Vec<String>, name: &str) -> bool {
    let before = args.len();
    args.retain(|a| a != name);
    args.len() != before
}
fn help(cmd: &str) -> Result<(), String> {
    let page = match cmd {
        "" => include_str!("../../assets/vector/root.txt"),
        "query" => include_str!("../../assets/vector/query.txt"),
        "status" => include_str!("../../assets/vector/status.txt"),
        "compact" => include_str!("../../assets/vector/compact.txt"),
        "install" => include_str!("../../assets/vector/install.txt"),
        "ingest" => include_str!("../../assets/vector/ingest.txt"),
        "completion" => include_str!("../../assets/vector/completion.txt"),
        _ => return Err(format!("unknown command {cmd:?} for \"roca-vector\"")),
    };
    print!("{page}");
    Ok(())
}
fn run(mut args: Vec<String>) -> Result<(), String> {
    if watchdog::handle(&args) {
        return Ok(());
    }
    let db = option(&mut args, "--db-path")?.unwrap_or_default();
    let explicit = option(&mut args, "--state-dir")?.unwrap_or_default();
    let json = flag(&mut args, "--json");
    let progress = flag(&mut args, "--stream-progress") || !json;
    if flag(&mut args, "--version") || flag(&mut args, "-v") {
        println!(
            "roca-vector version {VERSION} (commit {}, built {})",
            env!("ROCA_BUILD_COMMIT"),
            env!("ROCA_BUILD_DATE")
        );
        return Ok(());
    }
    let want_help = flag(&mut args, "--help")
        || flag(&mut args, "-h")
        || args.first().is_some_and(|s| s == "help") && flag(&mut args, "help");
    if args.is_empty() {
        return help("");
    }
    let cmd = args.remove(0);
    if want_help {
        return help(&cmd);
    }
    // A direct invocation has no host-supplied --db-path. Resolve the
    // default before deriving model, worker, socket and log locations.
    let db = if db.trim().is_empty() {
        env::var("ROCA_DB_PATH")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| roca::home().join(".roca/roca.db").display().to_string())
    } else {
        db
    };
    let db = std::path::absolute(db.trim())
        .map_err(|e| e.to_string())?
        .display()
        .to_string();
    let dir = setup::Directories::resolve(&db, &explicit)?;
    match cmd.as_str() {
        "ingest" if !flag(&mut args, "--delta") => {
            Err("vector ingest is incremental; pass --delta".into())
        }
        "install" | "compact" | "ingest" if read_only() => {
            let action = if cmd == "ingest" {
                "ingest --delta"
            } else {
                &cmd
            };
            Err(format!(
                "vector {action} is disabled while ROCA_READ_ONLY is enabled"
            ))
        }
        "compact" | "status" => status::run(&dir, &cmd, json),
        "install" => setup::install(
            &dir,
            &db,
            &option(&mut args, "--model")?.unwrap_or_else(|| setup::MODEL.into()),
            json,
            |r| setup::spawn_worker(r, progress, &args),
        ),
        "query" => {
            let mut templates = vec![];
            while let Some(t) = option(&mut args, "--template")? {
                templates.push(t);
            }
            let expand = flag(&mut args, "--expand-templates");
            if !templates.is_empty() && !expand {
                return Err("--template requires --expand-templates".into());
            }
            if templates.iter().any(|s| !s.contains("%s")) {
                return Err("--template must be a non-empty question wrapper containing %s".into());
            }
            let databases = option(&mut args, "--databases")?.unwrap_or_default();
            let min_score = option(&mut args, "--min-score")?
                .unwrap_or_else(|| "0".into())
                .parse::<f64>()
                .map_err(|e| e.to_string())?;
            if !(1..=2).contains(&args.len()) {
                return Err(format!(
                    "accepts between 1 and 2 arg(s), received {}",
                    args.len()
                ));
            }
            if args.len() == 2 && args[1].parse::<i64>().is_err() {
                return Err(format!(
                    "k must be an integer: strconv.Atoi: parsing {:?}: invalid syntax",
                    args[1]
                ));
            }
            setup::background(&dir, &db, setup::spawn)?;
            let request = serde_json::json!({
                "query":args[0], "k":args.get(1).and_then(|v| v.parse::<i64>().ok()).unwrap_or(10),
                "databases":databases, "min_score":min_score, "expand_templates":expand,"templates":templates,
            });
            resident::query(&dir, &db, &request, json, templates.is_empty())
        }
        "ingest" => delta::run(&dir, &db, &mut args, json),
        "_resident" => resident::serve(&dir, &db, &mut args),
        "_worker" => setup::worker(&dir, &db, &mut args, json).map_err(|e| e.to_string()),
        _ => help(&cmd),
    }
}
fn main() {
    if let Err(e) = run(env::args().skip(1).collect()) {
        eprintln!("error: {e}");
        std::process::exit(1)
    }
}

#[cfg(test)]
#[path = "../../tests/port/lab.rs"]
mod port_lab;

#[cfg(all(test, unix))]
#[path = "vector/ollama.rs"]
mod ollama;
