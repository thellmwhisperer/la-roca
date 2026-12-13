//! Load rides in the same order as the CLI: core ingest, verified plugin
//! declarations and operator declarations. Dry runs never record journeys.
use crate::{
    Invocation,
    db::{self, Paths},
    print_json,
    sql::err,
};
use chrono::Utc;
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
    process::{Command, Stdio},
};
type Result<T> = std::result::Result<T, String>;
pub(crate) mod rides;
use chrono::DateTime;
pub(crate) use rides::inspect_rides;
use rides::load;
use rusqlite::{Connection, OptionalExtension};

fn observe(mut pipe: impl Read, mut writer: impl Write, silent: bool) -> Result<String> {
    let mut kept = Vec::new();
    let mut dropped = 0;
    let mut buf = [0; 8192];
    loop {
        let n = pipe.read(&mut buf).map_err(err)?;
        if n == 0 {
            break;
        }
        if !silent {
            let _ = writer.write_all(&buf[..n]);
        }
        let take = n.min(65536 - kept.len());
        kept.extend_from_slice(&buf[..take]);
        dropped += n - take;
    }
    let mut text = json!(String::from_utf8_lossy(&kept));
    crate::audit::clean(&mut text);
    let mut head = text.as_str().unwrap_or_default().to_string();
    if dropped > 0 {
        head += &format!("\n[{dropped} more bytes were not kept]")
    }
    Ok(head)
}
fn execute(command: &str, silent: bool) -> Result<(i32, String, String)> {
    let mut child = Command::new("/bin/sh")
        .args(["-c", command])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(err)?;
    let stderr = child.stderr.take().unwrap();
    let reader = std::thread::spawn(move || observe(stderr, io::stderr(), silent));
    let out = observe(child.stdout.take().unwrap(), io::stdout(), silent)?;
    let error = reader
        .join()
        .map_err(|_| "could not read cron diagnostic")??;
    let code = child.wait().map_err(err)?.code().unwrap_or(-1);
    Ok((code, out, error))
}
fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

fn lock_free(path: &Path) -> Result<bool> {
    let file = match fs::OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(e) => {
            return Err(format!(
                "open {}: {}",
                path.display(),
                e.to_string()
                    .split(" (os error")
                    .next()
                    .unwrap_or_default()
                    .to_lowercase()
            ));
        }
    };
    match file.try_lock() {
        Ok(()) => file.unlock().map(|_| true).map_err(err),
        Err(fs::TryLockError::WouldBlock) => Ok(false),
        Err(fs::TryLockError::Error(e)) => Err(err(e)),
    }
}
fn gate_status(db: Option<&Connection>, all: &[Value], ride: &Value) -> Result<String> {
    let gate = s(ride, "gate");
    if gate.is_empty() {
        return Ok("ready".to_owned());
    }
    let dep = gate.strip_prefix("after_").unwrap_or_default();
    let plugin = s(ride, "plugin");
    let owner = if all
        .iter()
        .any(|r| r["plugin"] == plugin && r["ride"] == dep)
    {
        plugin
    } else if dep == "ingest" {
        "core"
    } else {
        return Err(format!(
            "ride {plugin}/{} gate {gate} has no declared dependency",
            s(ride, "ride")
        ));
    };
    let last = if let Some(db) = db {
        db.query_row(
            "SELECT exit_code FROM journeys WHERE plugin=? AND ride=? ORDER BY id DESC LIMIT 1",
            (owner, dep),
            |r| r.get::<_, Option<i32>>(0),
        )
        .optional()
        .map_err(|e| format!("read the last {owner}/{dep} journey: {e}"))?
        .flatten()
    } else {
        None
    };
    Ok(if last == Some(0) {
        format!("{gate}_ok")
    } else {
        format!("deferred_{gate}")
    })
}

fn timestamp(time: DateTime<Utc>) -> String {
    let text = time.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
    format!(
        "{}Z",
        text.trim_end_matches('Z')
            .trim_end_matches('0')
            .trim_end_matches('.')
    )
}

type RideCommand<'a> = dyn FnMut(&str) -> Result<(i32, String, String)> + 'a;

struct Observer<'a> {
    db: Option<&'a Connection>,
    lock: &'a dyn Fn() -> Result<bool>,
    now: &'a mut dyn FnMut() -> DateTime<Utc>,
    command: &'a mut RideCommand<'a>,
}

impl Observer<'_> {
    fn ride(&mut self, all: &[Value], r: &Value, dry: bool, result: &mut Value) -> Result<()> {
        let (plugin, ride, train, command) =
            (s(r, "plugin"), s(r, "ride"), s(r, "train"), s(r, "command"));
        let status = if !(self.lock)().map_err(|e| format!("check the core lock: {e}"))? {
            "deferred_locked".to_owned()
        } else {
            gate_status(self.db, all, r)?
        };
        result["gate_status"] = json!(status);
        if dry {
            return Ok(());
        }
        let start = (self.now)();
        let (end, code, out, diagnostic, reason) = if status.starts_with("deferred_") {
            let reason = if status == "deferred_locked" {
                "the core log lock is busy"
            } else {
                "the gated dependency has no latest successful journey"
            };
            (
                start,
                None,
                String::new(),
                String::new(),
                reason.to_string(),
            )
        } else {
            let (code, out, diagnostic) = (self.command)(command)?;
            let end = (self.now)();
            result["executed"] = json!(true);
            result["exit_code"] = json!(code);
            let reason = if code == 0 {
                String::new()
            } else {
                format!("exit status {code}")
            };
            (end, Some(code), out, diagnostic, reason)
        };
        let ms = (end - start).num_milliseconds().max(0);
        result["duration_ms"] = json!(ms);
        self.db.ok_or("the read-only journey observer cannot record a journey")?
            .execute("INSERT INTO journeys(train,ride,plugin,started_at,ended_at,duration_ms,exit_code,error,gate_status,stdout,stderr) VALUES (?,?,?,?,?,?,?,?,?,?,?)",
                rusqlite::params![train,ride,plugin,timestamp(start),timestamp(end),ms,code,reason,status,out,diagnostic])
            .map_err(|e|format!("record the {plugin}/{ride} journey: {e}"))?;
        Ok(())
    }
    fn report(&mut self, list: (Vec<Value>, Vec<String>), train: &str, dry: bool) -> Result<Value> {
        let (all, mut warnings) = list;
        let train = if train.trim().is_empty() {
            "nightly"
        } else {
            train.trim()
        };
        let mut results = vec![];
        let (mut failed, mut deferred) = (0, 0);
        for ride in all.iter().filter(|r| r["train"] == train) {
            let (plugin, name) = (s(ride, "plugin"), s(ride, "ride"));
            let mut result =
                json!({"plugin":plugin,"ride":name,"train":train,"command":ride["command"]});
            if !ride["gate"].is_null() {
                result["gate"] = ride["gate"].clone()
            }
            result["gate_status"] = json!("unobserved");
            result["executed"] = json!(false);
            let outcome = self.ride(&all, ride, dry, &mut result);
            if result["duration_ms"].is_null() {
                result["duration_ms"] = json!(0)
            }
            if let Err(e) = outcome {
                result["error"] = json!(e);
                warnings.push(format!("ride {plugin}/{name}: {e}"));
                failed += 1;
            } else if s(&result, "gate_status").starts_with("deferred_") {
                deferred += 1
            } else if result["exit_code"].as_i64().is_some_and(|n| n != 0) {
                failed += 1
            }
            results.push(result);
        }
        if results.is_empty() {
            return Err(format!("train {train:?} has no registered rides"));
        }
        let mut report = json!({"train":train,"dry_run":dry,"rides":results});
        if !warnings.is_empty() {
            report["warnings"] = json!(warnings)
        }
        report["failed"] = json!(failed);
        report["deferred"] = json!(deferred);
        Ok(report)
    }
}
fn listed((all, warnings): (Vec<Value>, Vec<String>)) -> Value {
    let warnings = if warnings.is_empty() {
        Value::Null
    } else {
        json!(warnings)
    };
    json!({"rides":all,"warnings":warnings})
}

pub fn run(c: &Invocation, p: &Paths, ro: bool) -> Result<()> {
    let dry = c.has("dry-run");
    let j = c.has("json");
    if c.name == "cron run" && c.args.len() > 1 {
        return Err(format!(
            "accepts at most 1 arg(s), received {}",
            c.args.len()
        ));
    }
    if c.name == "cron run" && ro && !dry {
        return Err("ROCA_READ_ONLY refuses cron runs because they record journeys".into());
    }
    if !ro {
        db::ensure_cron(p)?
    }
    let list = load(p, crate::distribution::feature(p, "vector"))?;
    if c.name == "cron list" {
        for warning in &list.1 {
            eprintln!("warning: {warning}")
        }
        if j {
            print_json(&listed(list))
        } else {
            for x in list.0 {
                println!(
                    "{}\t{}\t{}\t{}\t{}",
                    s(&x, "plugin"),
                    s(&x, "ride"),
                    s(&x, "train"),
                    x["gate"].as_str().unwrap_or("-"),
                    s(&x, "command")
                )
            }
        }
        return Ok(());
    }
    let train = c.args.first().map_or("", String::as_str);
    let db = if p.cron.is_file() {
        Some(db::connect(&p.cron, ro)?)
    } else {
        None
    };
    let report = Observer {
        db: db.as_ref(),
        lock: &|| lock_free(&p.data.join("logs/.roca.lock")),
        now: &mut Utc::now,
        command: &mut |cmd| execute(cmd, j),
    }
    .report(list, train, dry)?;
    if j {
        print_json(&report)
    } else {
        for warning in report["warnings"].as_array().into_iter().flatten() {
            eprintln!("warning: {}", warning.as_str().unwrap_or_default())
        }
        let results = report["rides"].as_array().unwrap();
        for r in results {
            println!(
                "{}\t{}\t{}\texit={}\t{}",
                s(r, "plugin"),
                s(r, "ride"),
                s(r, "gate_status"),
                r.get("exit_code")
                    .map(|x| x.to_string())
                    .unwrap_or("-".into()),
                s(r, "command")
            )
        }
        println!(
            "train {}: {} rides, {} failed, {} deferred",
            s(&report, "train"),
            results.len(),
            report["failed"],
            report["deferred"]
        )
    }
    if report["failed"] != 0 {
        return Err("command exited with code 1".into());
    }
    Ok(())
}

#[cfg(all(test, unix))]
#[path = "../tests/port/cron.rs"]
mod contract;
