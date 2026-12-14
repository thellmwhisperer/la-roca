//! The `roca` program and the primitives shared with consumers of the ingest format.
extern crate self as roca;
pub mod incrementality;
#[cfg(unix)]
pub use std::os::unix as platform;
#[cfg(windows)]
#[path = "windows.rs"]
pub mod platform;

#[cfg(unix)]
pub const NOFOLLOW: i32 = libc::O_NOFOLLOW;
#[cfg(windows)]
pub const NOFOLLOW: i32 = 0x00200000; // FILE_FLAG_OPEN_REPARSE_POINT
pub fn socket_file(metadata: &std::fs::Metadata) -> bool {
    use platform::fs::FileTypeExt;
    #[cfg(unix)]
    return metadata.file_type().is_socket();
    #[cfg(windows)]
    return metadata.is_socket();
}

pub mod http;
pub mod payload;

#[cfg(unix)]
pub const NONBLOCK: i32 = libc::O_NONBLOCK;
#[cfg(windows)]
pub const NONBLOCK: i32 = 0;
pub const VECTOR_PROGRAM: &str = if cfg!(windows) {
    "roca-vector.exe"
} else {
    "roca-vector"
};
pub fn home() -> std::path::PathBuf {
    let home = std::env::var_os("HOME");
    #[cfg(windows)]
    let home = home.or_else(|| std::env::var_os("USERPROFILE"));
    home.unwrap_or_default().into()
}

/// Compare the open file with the directory entry after locking or linking.
/// Timestamps and file sizes alone cannot establish file identity.
pub fn still_same(file: &std::fs::File, path: &std::path::Path) -> std::io::Result<bool> {
    let entry = std::fs::symlink_metadata(path)?;
    if !entry.is_file() {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let held = file.metadata()?;
        Ok(held.dev() == entry.dev() && held.ino() == entry.ino())
    }
    #[cfg(windows)]
    {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::*;
        fn id(f: &std::fs::File) -> std::io::Result<(u32, u32, u32)> {
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            // SAFETY: the borrowed file stays open and info is writable.
            if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok((
                info.dwVolumeSerialNumber,
                info.nFileIndexHigh,
                info.nFileIndexLow,
            ))
        }
        let current = std::fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        Ok(id(file)? == id(&current)?)
    }
}
pub mod index_lock;
pub mod log_stream;

mod audit;
mod compact;
mod cron;
mod db;
mod dedup;
mod distribution;
mod doctor;
mod gzip;
mod health;
mod ingest;
mod mcp;
mod memory;
mod packages;
#[path = "ingest/registry.rs"]
pub mod parser_registry;
mod reader;
mod readonly;
mod remote;
mod runtime;
mod search;
pub mod service;
mod session;
mod sql;
mod style;
mod toon;
mod uninstall;
mod update;
mod usage;
use db::Paths;
use serde_json::{Value, json};
use std::collections::BTreeMap;
pub const VERSION: &str = match option_env!("ROCA_BUILD_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};
pub const COMMIT: &str = env!("ROCA_BUILD_COMMIT");
pub const DATE: &str = env!("ROCA_BUILD_DATE");
const PLAYGROUND: &str =
    "install the optional playground plugin: roca plugin install thellmwhisperer/roca-playground";
const VECTOR: &str = "vector search is off or not installed: set `vector = true` under [features] in config.toml, then run `roca vector install`";
fn escape(s: String) -> String {
    s.replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}
pub fn print_json(v: &Value) {
    capture(v);
    println!("{}", escape(serde_json::to_string_pretty(v).unwrap()))
}
pub fn capture(v: &Value) {
    audit::RESULT.with(|r| *r.borrow_mut() = v.clone())
}
#[derive(Default, Debug)]
struct Invocation {
    exit_code: Option<i32>,
    prelogged: bool,
    explained: bool,
    cleaned_sql: Option<String>,
    name: String,
    args: Vec<String>,
    flags: BTreeMap<String, String>,
    local_args: Vec<String>,
    error: Option<String>,
    help: bool,
}
fn known(name: &str) -> bool {
    usage::page(name).is_some()
        || matches!(
            name,
            "model"
                | "models"
                | "login"
                | "explore"
                | "playground"
                | "vector"
                | "cron"
                | "cron list"
                | "cron run"
                | "help"
        )
}
impl Invocation {
    fn has(&self, key: &str) -> bool {
        self.flag(key) == Some("true")
    }
    fn flag(&self, key: &str) -> Option<&str> {
        self.flags.get(key).map(String::as_str)
    }
    fn int(&self, k: &str, default: i64) -> i64 {
        self.flag(k).and_then(|v| v.parse().ok()).unwrap_or(default)
    }
    fn parse(raw: &[String]) -> Self {
        let mut me = Self::default();
        let mut i = 0;
        let mut positional = false;
        let mut forwarded = None;
        while i < raw.len() {
            let arg = &raw[i];
            i += 1;
            if !positional && arg == "--" {
                positional = true;
                continue;
            }
            if !positional && arg.starts_with('-') && arg != "-" {
                let key = match arg.as_str() {
                    "-h" => "--help",
                    "-v" => "--version",
                    _ => arg,
                };
                let (k, v) = key
                    .trim_start_matches('-')
                    .split_once('=')
                    .map_or((key.trim_start_matches('-'), None), |(k, v)| (k, Some(v)));
                if k == "help" {
                    me.help = true;
                    continue;
                }
                let global = matches!(k, "json" | "read-only" | "db-path" | "version");
                let next = usage::page(&me.name).unwrap_or("").lines().find_map(|l| {
                    let mut fields = l.split_whitespace();
                    (fields.next() == Some(&format!("--{k}"))).then(|| fields.next().unwrap_or(""))
                });
                if !global
                    && next.is_none()
                    && !matches!(
                        me.name.as_str(),
                        "vector"
                            | "playground"
                            | "model"
                            | "login"
                            | "models"
                            | "explore"
                            | "cron run"
                    )
                {
                    me.error = Some(if arg.starts_with("--") {
                        format!("unknown flag: --{k}")
                    } else {
                        format!(
                            "unknown shorthand flag: '{}' in {arg}",
                            k.chars().next().unwrap_or(' ')
                        )
                    });
                    break;
                }
                let value = if let Some(v) = v {
                    v
                } else if k == "db-path"
                    || matches!(
                        next,
                        Some("string" | "int" | "uint" | "duration" | "strings")
                    )
                {
                    let Some(s) = raw.get(i) else {
                        me.error = Some(format!("flag needs an argument: --{k}"));
                        break;
                    };
                    i += 1;
                    s
                } else {
                    "true"
                };
                if !global {
                    me.local_args.extend([arg.clone()]);
                    if v.is_none() && (value != "true" || next == Some("string")) {
                        me.local_args.push(value.into())
                    }
                }
                me.flags.insert(k.into(), value.into());
            } else {
                let name = if me.name.is_empty() {
                    arg.clone()
                } else {
                    format!("{} {arg}", me.name)
                };
                if !positional && me.args.is_empty() && known(&name) {
                    if packages::playground::verb(&name) {
                        forwarded = Some(i - 1);
                    }
                    me.name = name;
                } else {
                    me.args.push(arg.clone())
                }
                me.local_args.push(arg.clone());
            }
        }
        if let Some(index) = forwarded {
            // Forward the original order, including inherited flags and --.
            me.local_args = raw.to_vec();
            me.local_args.remove(index);
            me.flags.retain(|key, _| {
                matches!(key.as_str(), "json" | "read-only" | "db-path" | "version")
            });
        }
        me
    }
    fn execute(&mut self, p: &Paths, ro: bool) -> Result<(), String> {
        if let Some(e) = &self.error {
            return Err(e.clone());
        }
        let j = self.has("json");
        let cmd = self.name.as_str();
        if matches!(cmd, "cron" | "cron run" | "cron list") && !distribution::feature(p, "cron") {
            return Err(
                "unknown command \"cron\" for \"roca\"; run \x60roca --help\x60 to list commands"
                    .into(),
            );
        }
        if !self.args.is_empty()
            && matches!(
                cmd,
                "version"
                    | "doctor"
                    | "init"
                    | "migrate"
                    | "schema"
                    | "schema status"
                    | "index"
                    | "store"
                    | "health"
                    | "memory"
                    | "layers"
                    | "pill"
                    | "handoff"
                    | "handoff latest"
                    | "mcp"
                    | "mcp serve"
                    | "skill"
                    | "hooks"
                    | "update"
                    | "uninstall"
                    | "plugins"
                    | "plugin"
                    | "remote"
                    | "remote list"
                    | "remote vector"
                    | "_artifacts"
                    | "_capabilities"
                    | "_database-scope"
                    | "_vector-reader"
                    | "_install-bundled-plugins"
            )
        {
            return Err(format!(
                "unknown command {:?} for \"roca {cmd}\"; run `roca --help` to list commands",
                self.args[0]
            ));
        }
        if cmd.is_empty() && !self.args.is_empty() {
            return distribution::unknown(self, p);
        }
        if cmd == "vector" {
            self.args.clear();
            self.flags.clear();
            return Err(VECTOR.into());
        }
        if packages::playground::verb(cmd) {
            return packages::playground::run(self, p, ro);
        }
        if self.help
            || cmd == "help"
            || cmd == "_help"
            || matches!(
                cmd,
                "plugin"
                    | "hooks"
                    | "mcp"
                    | "remote"
                    | "remote vector"
                    | "layers"
                    | "handoff"
                    | "memory"
                    | "schema"
            ) && self.args.is_empty()
        {
            let which = if cmd == "help" || cmd == "_help" && !self.help {
                self.args.join(" ")
            } else {
                cmd.to_string()
            };
            if let Some(page) = usage::page(&which) {
                if which.is_empty() && distribution::feature(p, "cron") {
                    print!("{}",page.replace("Available Commands:\n","Available Commands:\n  cron                     Run and inspect plugin ride trains\n"));
                } else {
                    print!("{page}")
                }
                return Ok(());
            }
        }
        if cmd == "version" || cmd.is_empty() && self.has("version") {
            let os = match std::env::consts::OS {
                "macos" => "darwin",
                s => s,
            };
            let arch = match std::env::consts::ARCH {
                "aarch64" => "arm64",
                "x86_64" => "amd64",
                s => s,
            };
            let platform = format!("{os}/{arch}");
            if j && cmd == "version" {
                print_json(
                    &json!({"built_at":DATE,"platform":platform,"source_sha":COMMIT,"version":VERSION}),
                )
            } else {
                println!("roca {VERSION} ({COMMIT}) {platform}")
            }
            return Ok(());
        }
        if matches!(cmd, "exec" | "query") && self.args.is_empty() {
            return Err("requires at least 1 arg(s), only received 0".into());
        }
        if cmd == "query" && !(1..=100).contains(&self.int("oversample", 10)) {
            return Err("oversample must be between 1 and 100".into());
        }
        if cmd == "query"
            && let Some(raw) = self.flag("databases")
            && let Err(error) = search::explicit_databases(raw)
        {
            if !ro {
                self.args = self.local_args[1..].to_vec();
                self.flags.clear()
            }
            return Err(error);
        }
        for key in ["max-chars", "timeout-ms", "max-rows", "top"] {
            if self.int(key, 0) < 0 {
                if !ro {
                    self.args = self.local_args[1..].to_vec();
                    self.flags.clear()
                }
                return Err(format!("--{key} must be zero or greater"));
            }
        }
        match cmd {
            "" if !self.args.is_empty() => distribution::unknown(self, p),
            "skill" | "skill install" | "hooks run" => session::run(self, p, ro),
            "remote exec" | "remote cross" | "remote vector query" => remote::run(self, p),
            "hooks install" | "hooks uninstall" => session::hooks::run(self, p),
            "mcp status" => mcp::status(self, p),
            "mcp install" | "mcp uninstall" => mcp::config::run(self, p),
            "mcp serve" => mcp::serve(self, p, ro),
            "dedup" | "dedup sessions" => dedup::run(self, p, ro),
            "cron list" | "cron run" => cron::run(self, p, ro),
            "doctor repair" => health::repair(self, p, ro),
            "_install-bundled-plugins" => db::install_bundles(p, ro, j),
            "_database-scope" | "_vector-reader" => reader::run(self, p, ro),
            "_artifacts" if self.flag("executable").unwrap_or("").is_empty() => {
                Err("the artifact refresher needs --executable".into())
            }
            "_artifacts" => session::refresh(self, p),
            "_capabilities" => {
                let value = distribution::pending(p)?;
                print_json(&value);
                Ok(())
            }
            "compact" => compact::run(self, p, ro),
            "doctor" => doctor::run(self, p, ro),
            "update" => update::run(self, p),
            "uninstall" => uninstall::run(self, p),
            "init" => db::chooser::run(self, p, j, ro),
            "migrate" => db::migrate(p, ro, self.has("status"), j),
            "health" => {
                let v = health::report(p, ro, self.int("max-rows", 0) as usize)?;
                if j {
                    print_json(&v)
                } else {
                    println!("{}", health::text(&v))
                }
                Ok(())
            }
            "index" => db::index(p, ro, j),
            "schema status" => db::schema_status(p, ro, j),
            "ingest" => ingest::run(&self.local_args, p, j, ro),
            "exec" => sql::run(self, p, ro),
            "query" => search::run(self, p, ro),
            "" | "store" | "handoff latest" | "pill" | "pill show" | "pill delete"
            | "layers add" | "layers migrate" | "memory resolve" => memory::run(self, p, j, ro),
            _ => distribution::run(self, p, ro),
        }
    }
}
/// Run the `roca` program with the process arguments (without the program
/// name) and return the process exit code.
pub fn run(raw: Vec<String>) -> i32 {
    let start = chrono::Utc::now();
    let mut cli = Invocation::parse(&raw);
    let p = match Paths::resolve(cli.flag("db-path")) {
        Ok(p) => p,
        Err(_) if raw.is_empty() || raw == ["--json"] => {
            memory::empty_menu(cli.has("json"));
            return 0;
        }
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    #[cfg(unix)]
    if let Err(e) = doctor::ownership::guard(&p, &raw) {
        eprintln!("error: {e} (correlation_id: {})", audit::id());
        return 1;
    }
    let ro = cli.has("read-only") || db::read_only();
    let skip = cli.has("read-only")
        || cli.name == "compact" && cli.args.len() <= 1 && cli.error.is_none()
        || cli.name == "remote cross" && !cli.args.is_empty()
        || (cli.name == "dedup" || cli.name == "dedup sessions" && cli.args.len() <= 1)
            && cli.error.is_none()
        || cli.name == "_vector-reader" && cli.args.is_empty()
        || cli.name == "doctor" && cli.has("report")
        || cli.help
        || cli.name == "version"
        || cli.name == "help"
        || cli.name != "update" && raw.iter().any(|s| s == "--version")
        || cli.name == "migrate" && cli.has("status")
        || cli.name.is_empty()
            && cli.args.is_empty()
            && cli.error.is_none()
            && !raw.iter().any(|a| a == "-v");
    let plugin = raw
        .first()
        .filter(|a| {
            !a.starts_with('-')
                && (!known(a)
                    || a.as_str() == "vector"
                        && (distribution::feature(&p, "vector")
                            || raw.iter().any(|x| x == "status" || x == "install")))
        })
        .and_then(|a| distribution::companion(&p, a));
    let result = if let Some(path) = plugin {
        cli.name = raw[0].clone();
        cli.args = raw[1..].to_vec();
        cli.flags.clear();
        if !ro && cli.name == "vector" && p.plugins.join("vector-registry.json").is_file() {
            db::registry(&p)
                .map_err(|e| format!("refresh vector declarations: {e}"))
                .and_then(|_| distribution::dispatch(&mut cli, &path))
        } else {
            distribution::dispatch(&mut cli, &path)
        }
    } else if let Some(answer) = mcp::try_resident(&mut cli, &p, ro) {
        answer
    } else {
        cli.execute(&p, ro)
    };
    // Record pending capabilities once per build even if the requested
    // command failed. Preserve its original error and never block on input
    // for a failed command.
    let result = if !skip && !ro {
        let after = doctor::capabilities::after(&cli, &p, result.is_ok());
        result.and(after)
    } else {
        result
    };
    let id = audit::id();
    let reported = matches!(cli.name.as_str(), "ingest" | "cron run")
        && result
            .as_ref()
            .err()
            .is_some_and(|e| e == "ingest failed" || e == "command exited with code 1");
    let skip =
        skip || cli.prelogged || cli.name == "mcp serve" && cli.has("resident") && !p.data.is_dir();
    let err = result.err().map(|e| {
        if reported {
            "command exited with code 1".to_string()
        } else if cli.explained {
            e
        } else {
            format!("{e} (correlation_id: {id})")
        }
    });
    if !skip
        && let Err(e) = audit::record(&p, &cli, start, err.as_deref().map(|s| (s, id.as_str())))
    {
        eprintln!("warning: this run is not in the execution log: {e}")
    }
    if let Some(e) = err {
        if reported || cli.explained && packages::playground::verb(&cli.name) {
            eprintln!("correlation_id: {id}")
        } else if !cli.explained {
            eprintln!("error: {e}")
        }
        return cli.exit_code.unwrap_or(1);
    }
    0
}

#[cfg(test)]
#[path = "../tests/port/format.rs"]
mod format_contract;
#[cfg(test)]
#[path = "../tests/port/lab.rs"]
mod port_lab;

#[cfg(test)]
#[path = "../tests/cli/internal.rs"]
mod cli_contracts;

#[cfg(all(test, unix))]
#[path = "../tests/port/home.rs"]
mod port_home;
