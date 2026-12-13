//! Init's interactive choices. Explicit locations, JSON, automated jobs and
//! redirected input never start a semantic search setup.
use super::*;
use crate::{Invocation, session::skills::replace_checked};
use std::{
    io::{BufRead, IsTerminal},
    process::Command,
    time::Instant,
};
type Output = Result<(), String>;

fn machine_time(elapsed: Duration, wait: Duration) -> Duration {
    elapsed.saturating_sub(wait)
}
fn read(input: &mut impl BufRead, wait: &mut Duration) -> Res<Option<String>> {
    let start = Instant::now();
    let mut line = String::new();
    let n = input.read_line(&mut line).map_err(err)?;
    *wait += start.elapsed();
    Ok((n != 0).then(|| line.trim().to_owned()))
}
enum Choice {
    New,
    Keep,
    Reset(fs::File),
    Copy(PathBuf),
}
impl Choice {
    fn description(&self, p: &Paths) -> String {
        let dest = p.db.display();
        match self {
            Self::New => format!("created a fresh database at {dest}"),
            Self::Keep => format!("kept the existing home database at {dest}"),
            Self::Reset(_) => format!("reinitialized a fresh database at {dest}"),
            Self::Copy(source) => format!(
                "adopted by copy; {} -> {dest}; original untouched",
                source.display()
            ),
        }
    }
    fn apply(&self, p: &Paths) -> Res<()> {
        match self {
            Self::Reset(file) => {
                if !roca::still_same(file, &p.db).map_err(err)? {
                    return Err(format!(
                        "database changed before reinitialize: {}",
                        p.db.display()
                    ));
                }
                for suffix in ["", "-wal", "-shm", "-journal"] {
                    let mut path = p.db.as_os_str().to_owned();
                    path.push(suffix);
                    if let Err(e) = fs::remove_file(path)
                        && e.kind() != io::ErrorKind::NotFound
                    {
                        return Err(format!(
                            "replace the existing database {}: {e}",
                            p.db.display()
                        ));
                    }
                }
                Ok(())
            }
            Self::Copy(source) => {
                let conn = connect(source, true)?;
                let temp =
                    p.db.with_extension(format!("adopting-{}", std::process::id()));
                fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(&temp)
                    .map_err(err)?;
                let result = conn
                    .backup("main", &temp, None)
                    .map_err(err)
                    .and_then(|_| fs::hard_link(&temp, &p.db).map_err(err));
                let _ = fs::remove_file(&temp);
                result
            }
            _ => Ok(()),
        }
    }
}
fn choose(
    p: &Paths,
    explicit: bool,
    interactive: bool,
    input: &mut impl BufRead,
    wait: &mut Duration,
) -> Res<Choice> {
    let exists = p.db.is_file();
    if explicit {
        return Ok(if exists { Choice::Keep } else { Choice::New });
    }
    let (a, b) = if exists {
        eprintln!(
            "database at {} · {} bytes\nkeep: use the current database here, then index the agent history found on this machine\nreinitialize: permanently replace the current database with an empty one, then index the agent history found on this machine",
            p.db.display(),
            p.db.metadata().map_or(0, |m| m.len())
        );
        ("keep", "reinitialize")
    } else {
        eprintln!(
            "no database at {}\nnew: create an empty database here, then index the agent history found on this machine\nadopt: if you already have a La Roca database elsewhere, type its path and a copy is brought here; the original is never touched",
            p.db.display()
        );
        ("new", "adopt")
    };
    if !interactive {
        return Err(format!(
            "roca init needs an interactive {a} or {b} answer; run it in a terminal, or pass --db-path explicitly"
        ));
    }
    let previous = if exists {
        Some(fs::File::open(&p.db).map_err(err)?)
    } else {
        None
    };
    eprint!("Choose database [{a}/{b}] (no default): ");
    let answer = read(input, wait)?
        .ok_or("roca init received no answer")?
        .to_ascii_lowercase();
    match (answer.as_str(), previous) {
        ("keep", Some(_)) => Ok(Choice::Keep),
        ("reinitialize", Some(file)) => Ok(Choice::Reset(file)),
        ("new", None) => Ok(Choice::New),
        ("adopt", None) => {
            eprint!("Path to the database to adopt: ");
            let raw = read(input, wait)?
                .filter(|s| !s.is_empty())
                .ok_or("roca init received no database path")?;
            let source = std::path::absolute(raw).map_err(err)?;
            let meta = source
                .metadata()
                .ok()
                .filter(|m| m.is_file())
                .ok_or_else(|| {
                    format!(
                        "the database to adopt is not a readable file at {}",
                        source.display()
                    )
                })?;
            if source == p.db {
                return Err(format!(
                    "the adoption source and destination are the same file: {}",
                    source.display()
                ));
            }
            eprintln!(
                "database to adopt: {} · {} bytes\nsummary: existing SQLite database; row counts will be verified after the copy\nadopting copies it to {}; the original stays untouched",
                source.display(),
                meta.len(),
                p.db.display()
            );
            Ok(Choice::Copy(source))
        }
        _ => Err(format!(
            "database choice {answer:?} is not valid; answer {a} or {b}"
        )),
    }
}

fn create_config(p: &Paths) -> Output {
    mkdir(&p.data)?;
    replace_checked(&p.config, None, bootstrap::CONFIG.as_bytes()).map_err(|e| {
        if p.config.exists() {
            format!(
                "{} appeared before it could be created; existing file was preserved",
                p.config.display()
            )
        } else {
            format!(
                "write the new-install configuration at {}: {e}",
                p.config.display()
            )
        }
    })
}

pub(crate) fn run(cli: &Invocation, paths: &Paths, json: bool, ro: bool) -> Output {
    if ro {
        return Err("init refuses to write in read-only mode".into());
    }
    let started = Instant::now();
    let mut wait = Duration::ZERO;
    let mut p = paths.clone();
    p.config = p.data.join("config.toml");
    let fresh = !p.config.is_file();
    let explicit = !cli.flag("db-path").unwrap_or("").is_empty();
    let interactive = !json && io::stdin().is_terminal();
    let mut input = io::stdin().lock();
    let choice = choose(&p, explicit, interactive, &mut input, &mut wait)?;
    if fresh {
        create_config(&p)?;
    }
    choice.apply(&p)?;
    let mut result = bootstrap::init(&p, ro)?;
    if let Choice::Copy(source) = &choice {
        result["adopted_by_copy"] = true.into();
        result["adopted_from"] = json!(source);
    }
    crate::capture(&result);
    if json {
        crate::print_json(&result);
        return Ok(());
    }
    bootstrap::render_init(
        &p,
        &result,
        &choice.description(&p),
        machine_time(started.elapsed(), wait),
    );
    let ci = env::var("CI")
        .is_ok_and(|s| !matches!(s.trim().to_ascii_lowercase().as_str(), "" | "false" | "0"));
    let bin = env::var_os("ROCA_PREFIX")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| p.home.join(".local/bin"));
    let policy = Policy {
        interactive,
        explicit,
        ci,
        fresh,
    };
    let mut ui = Ui {
        input: &mut input,
        out: &mut io::stdout(),
        prompts: &mut io::stderr(),
        command: |path, _| Command::new(path),
    };
    policy.offer(
        &p,
        &result["word_search"],
        &mut ui,
        || match stage::payload() {
            Ok(body) => place(&p, &bin, body).map(Some),
            Err(e) if e == "running roca binary does not carry a bundled vector executable" => {
                Ok(None)
            }
            Err(e) => Err(e),
        },
        || {
            let program = bin.join(roca::VECTOR_PROGRAM);
            if program.is_file() {
                return Some(program);
            }
            env::split_paths(&env::var_os("PATH")?)
                .filter(|d| d.is_absolute() && d.canonicalize().ok() != env::current_dir().ok())
                .map(|d| d.join(roca::VECTOR_PROGRAM))
                .find(|p| p.is_file())
        },
    )
}

fn place(p: &Paths, bin: &Path, body: Vec<u8>) -> Res<PathBuf> {
    stage::place_with(p, bin, || Ok(body))?;
    Ok(bin.join(roca::VECTOR_PROGRAM))
}
struct Policy {
    interactive: bool,
    explicit: bool,
    ci: bool,
    fresh: bool,
}
struct Ui<'a> {
    input: &'a mut dyn BufRead,
    out: &'a mut dyn Write,
    prompts: &'a mut dyn Write,
    command: fn(&Path, &Paths) -> Command,
}
impl Policy {
    fn offer(
        &self,
        p: &Paths,
        proof: &Value,
        ui: &mut Ui<'_>,
        ensure: impl FnOnce() -> Res<Option<PathBuf>>,
        discover: impl Fn() -> Option<PathBuf>,
    ) -> Output {
        if !self.interactive
            || self.explicit
            || self.ci
            || proof["ready"] != true
            || proof["word"].as_str().is_none_or(str::is_empty)
            || proof["matches"].as_u64().unwrap_or(0) == 0
        {
            return Ok(());
        }
        let previous = fs::read_to_string(&p.config).map_err(err)?;
        let cfg = previous.parse::<toml::Table>().map_err(err)?;
        let feature = |name: &str| cfg.get("features")?.get(name);
        if feature("vector_consent").is_some()
            || feature("vector").and_then(toml::Value::as_bool) == Some(true)
            || (!self.fresh && feature("vector").is_none())
            || p.plugins.join("roca-vector/state/.worker").exists()
        {
            return Ok(());
        }
        let fail = |out: &mut dyn Write, found: bool| {
            let step = if found {
                "roca vector install"
            } else {
                "roca init"
            };
            writeln!(out,"semantic search: setup did not start; word search keeps answering\n  next step: \x60{step}\x60").map_err(err)
        };
        let installed = match ensure() {
            Ok(value) => value,
            Err(_) => return fail(ui.out, discover().is_some()),
        };
        writeln!(ui.prompts,"word search already answers, but exact words only find part of your history\nsemantic search finds the rest by meaning\nit downloads one embedding model once, then reads your history in the background\nword search keeps answering the whole time").map_err(err)?;
        let enabled = loop {
            writeln!(ui.prompts, "[yes/no]").map_err(err)?;
            let mut answer = String::new();
            if ui.input.read_line(&mut answer).map_err(err)? == 0 {
                return Ok(());
            }
            match answer.trim().to_ascii_lowercase().as_str() {
                "yes" | "y" => break true,
                "no" | "n" => break false,
                _ => continue,
            }
        };
        if enabled {
            let Some(program) = installed.or_else(discover) else {
                return fail(ui.out, false);
            };
            let launched = (ui.command)(&program, p)
                .args(["--json", "install"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
                .is_some_and(|v| v["background"] == true);
            if !launched {
                return fail(ui.out, true);
            }
            writeln!(
                ui.out,
                "semantic search: setup continues in the background; word search keeps answering"
            )
            .map_err(err)?;
        }
        let mut next = config::set(&previous, "features", "vector_consent", true.into())?;
        if enabled {
            next = config::set(&next, "features", "vector", true.into())?;
        }
        replace_checked(&p.config, Some(previous.as_bytes()), next.as_bytes())
    }
}
#[cfg(test)]
#[path = "../../tests/cli/consent.rs"]
mod consent;
