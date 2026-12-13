//! Operational memories. The registry lives in ops even on homes still writing
//! the records themselves to the legacy core.
mod author;
mod session;
mod store;

use crate::{
    db::{self, Paths},
    print_json,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use std::collections::BTreeMap;

pub(crate) use author::{Author, canonical};
pub use session::resident_context;
pub use session::{handoff_mcp, pill_mcp};
pub use session::{hook_view, legacy_view};
pub(crate) use store::{guide, json_error};
pub use store::{store_mcp, store_resident};

type Result<T> = std::result::Result<T, String>;
use crate::{Invocation, VERSION};

fn err(e: rusqlite::Error) -> String {
    match &e {
        rusqlite::Error::SqliteFailure(f, Some(s)) if f.extended_code & 255 == 19 => {
            format!("constraint failed: {s} ({})", f.extended_code)
        }
        _ => e.to_string(),
    }
}

fn writable(read_only: bool, op: &str) -> Result<()> {
    if read_only {
        Err(format!(
            "La Roca is in read-only mode: this operation writes (operation: {op})"
        ))
    } else {
        Ok(())
    }
}

#[derive(Default)]
struct Args<'a> {
    flags: BTreeMap<&'a str, &'a str>,
    integer: i64,
    all_projects: bool,
}
impl<'a> Args<'a> {
    fn get(&self, key: &str) -> &'a str {
        self.flags.get(key).copied().unwrap_or_default()
    }
    fn from_invocation(cli: &'a mut Invocation) -> Result<Self> {
        let mut out = Self::default();
        for key in ["limit", "supersedes", "all-projects"] {
            if let Some(v) = cli.flags.remove(key) {
                let normalized = if key == "all-projects" {
                    out.all_projects = match v.as_str() {
                        "1" | "t" | "T" | "true" | "TRUE" | "True" => true,
                        "0" | "f" | "F" | "false" | "FALSE" | "False" => false,
                        _ => {
                            return Err(format!(
                                "invalid argument {v:?} for \"--{key}\" flag: strconv.ParseBool: parsing {v:?}: invalid syntax"
                            ));
                        }
                    };
                    out.all_projects.to_string()
                } else {
                    out.integer = parse_int(key, &v)?;
                    out.integer.to_string()
                };
                cli.flags.insert(key.into(), normalized);
            }
        }
        out.flags
            .extend(cli.flags.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        Ok(out)
    }
}
fn parse_int(key: &str, value: &str) -> Result<i64> {
    let raw = value.strip_prefix(['+', '-']).unwrap_or(value);
    let (base, skip) = match raw.as_bytes() {
        [b'0', b'x' | b'X', ..] => (16, 2),
        [b'0', b'o' | b'O', ..] => (8, 2),
        [b'0', b'b' | b'B', ..] => (2, 2),
        [b'0', ..] => (8, 0),
        _ => (10, 0),
    };
    let mut digits = raw[skip..].replace('_', "");
    if value.starts_with('-') {
        digits.insert(0, '-')
    }
    let bad = |why: &str| {
        format!(
            "invalid argument {value:?} for \"--{key}\" flag: strconv.ParseInt: parsing {value:?}: {why}"
        )
    };
    if raw.starts_with('_')
        || raw.ends_with('_')
        || raw.contains("__")
        || raw.starts_with(['+', '-'])
    {
        return Err(bad("invalid syntax"));
    }
    i64::from_str_radix(&digits, base).map_err(|error| match error.kind() {
        std::num::IntErrorKind::PosOverflow | std::num::IntErrorKind::NegOverflow => {
            bad("value out of range")
        }
        _ => bad("invalid syntax"),
    })
}

pub fn empty_menu(json: bool) {
    if json {
        session::empty_menu_json()
    } else {
        println!("lab[0]:\nno active pills");
        print!("{}", crate::toon::help(session::MENU_HELP));
    }
}
pub fn run(cli: &mut Invocation, paths: &Paths, json: bool, read_only: bool) -> Result<()> {
    if cli.name.is_empty() {
        return session::menu(paths, json);
    }
    // The "pill" parent accepts --project. "pill delete" is deliberately
    // global, including when the illegal flag precedes the subcommand.
    if cli.name == "pill delete" && cli.flags.remove("project").is_some() {
        cli.args.clear();
        return Err("unknown flag: --project".into());
    }
    let cmd = cli.name.clone();
    let args = cli.args.iter().map(String::as_str).collect::<Vec<_>>();
    let n = match cmd.as_str() {
        "pill show" | "pill delete" | "layers add" | "memory resolve" => 1,
        "layers migrate" => 2,
        _ => 0,
    };
    if n == 0
        && let Some(arg) = args.first()
    {
        return Err(format!(
            "unknown command {arg:?} for \"roca {cmd}\"; run `roca --help` to list commands"
        ));
    }
    if n != args.len() {
        return Err(format!("accepts {n} arg(s), received {}", args.len()));
    }
    if matches!(cmd.as_str(), "pill" | "handoff latest")
        && cli.flag("project").is_some_and(|p| p.trim().is_empty())
    {
        return Err("--project must not be empty or whitespace".into());
    }
    match cmd.as_str() {
        "store" => store::cli(paths, &Args::from_invocation(cli)?, json, read_only),
        "handoff latest" => {
            let a = Args::from_invocation(cli)?;
            if a.integer < 0 {
                return Err("--limit must be zero or greater".into());
            }
            session::latest(paths, &a, json, read_only)
        }
        "pill" | "pill show" => session::pills(
            paths,
            cli.flag("project").unwrap_or_default(),
            args.first().copied(),
            json,
        ),
        "pill delete" => session::delete(paths, args[0], read_only),
        "layers add" | "layers migrate" => layers(paths, &args, json, read_only),
        "memory resolve" => resolve(paths, args[0], json, read_only),
        _ => Err(format!("unknown command {cmd:?} for \"roca\"")),
    }
}
fn registered(paths: &Paths, name: &str) -> Result<String> {
    let db = db::connect(
        if paths.ops.is_file() {
            &paths.ops
        } else {
            &paths.db
        },
        true,
    )?;
    let mut stmt = db
        .prepare("SELECT name, coalesce(alias_of,'') FROM layers ORDER BY name")
        .map_err(err)?;
    let all = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(err)?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()
        .map_err(err)?;
    if !all.contains_key(name) {
        let names = if all.is_empty() {
            "(none)".to_owned()
        } else {
            all.keys().cloned().collect::<Vec<_>>().join(", ")
        };
        return Err(format!(
            "layer {name:?} is not registered; registered layers: {names}"
        ));
    }
    let mut physical = name;
    for _ in 0..all.len() {
        let Some(next) = all.get(physical).filter(|s| !s.is_empty()) else {
            break;
        };
        physical = next;
    }
    Ok(physical.to_owned())
}

fn layers(paths: &Paths, args: &[&str], json: bool, read_only: bool) -> Result<()> {
    let db = db::open(paths, read_only, true)?;
    let name = args[0].trim();
    if args.len() == 1 {
        writable(read_only, "add layer")?;
        if name.is_empty() {
            return Err("a layer name is required".into());
        }
        let layer_db = db::connect(&paths.ops, false)?;
        let changed = layer_db
            .execute(
                "INSERT INTO layers
            (name,description,schema_file,ingest_allowed,added_by,lifecycle,since_version)
            VALUES (?, 'Operator-registered memory layer.', '', 1, 'operator', 'curated', ?)
            ON CONFLICT(name) DO NOTHING",
                params![name, VERSION],
            )
            .map_err(|e| format!("register layer {name:?}: {}", err(e)))?
            != 0;
        if json {
            print_json(&json!({"name":name,"added":changed}));
        } else if changed {
            println!("registered layer {name}")
        } else {
            println!("layer {name} is already registered")
        }
    } else {
        writable(read_only, "migrate layer")?;
        let to = args[1].trim();
        if name.is_empty() || to.is_empty() {
            return Err("both source and destination layers are required".into());
        }
        let to = registered(paths, to)?;
        let table = memory_table(paths);
        let count = db
            .execute(
                &format!("UPDATE {table} SET layer=? WHERE layer=?"),
                params![to, name],
            )
            .map_err(|e| format!("migrate memories from layer {name:?} to {to:?}: {}", err(e)))?;
        if json {
            print_json(&json!({"from":name,"to":to,"migrated":count}));
        } else {
            println!("migrated {count} memories from layer {name} to {to}")
        }
    }
    Ok(())
}

fn memory_table(paths: &Paths) -> &'static str {
    if db::ops_enabled(paths) {
        "plugin_roca_ops.memories"
    } else {
        "main.memories"
    }
}

// Missing optional tables are normal on homes from before aliases existed.
fn lookup(db: &Connection, sql: &str, id: i64) -> Result<Option<i64>> {
    match db.query_row(sql, [id], |r| r.get(0)).optional() {
        Ok(found) => Ok(found),
        Err(e)
            if e.to_string().contains("no such table")
                || e.to_string().contains("no such column") =>
        {
            Ok(None)
        }
        Err(e) => Err(err(e)),
    }
}
fn resolve(paths: &Paths, id: &str, json: bool, read_only: bool) -> Result<()> {
    let db = db::open(paths, read_only, false)?;
    let id = id
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or("memory id must be a positive integer")?;
    for (schema, source) in [
        ("plugin_roca_ops", "roca-ops"),
        ("main", "core"),
        ("plugin_roca_corpus", "plugin:roca-corpus"),
    ] {
        let table = format!("{schema}.memories");
        let direct = lookup(&db, &format!("SELECT id FROM {table} WHERE id=?"), id)?;
        let canonical = if let Some(found) = direct {
            found
        } else if let Some(found) = lookup(
            &db,
            &format!("SELECT id FROM {table} WHERE legacy_id=?"),
            id,
        )? {
            found
        } else if let Some(found) = lookup(
            &db,
            &format!("SELECT canonical_id FROM {schema}.memory_id_remaps WHERE old_id=?"),
            id,
        )? {
            found
        } else {
            continue;
        };
        let (layer, content) = db
            .query_row(
                &format!("SELECT layer,content FROM {table} WHERE id=?"),
                [canonical],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(err)?
            .ok_or_else(|| {
                format!("memory alias {id} points to missing canonical id {canonical}")
            })?;
        let alias = direct.is_none();
        if json {
            print_json(
                &json!({"requested_id":id,"canonical_id":canonical,"alias":alias,"database":source,"layer":layer,"content":content}),
            );
        } else {
            println!(
                "memory: requested={id} canonical={canonical} alias={alias} database={source} layer={layer}"
            )
        }
        return Ok(());
    }
    Err(format!(
        "memory {id} was not found directly or through an exact-dedup alias"
    ))
}

#[cfg(test)]
#[path = "../tests/service/direct.rs"]
pub(crate) mod service_tests;
