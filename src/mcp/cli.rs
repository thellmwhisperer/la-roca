//! Use a resident only when the configured socket is already serving this
//! database. A disconnected call is never retried locally: it might be a write.
use super::{
    Invocation, Paths, Result, Value, audit, health, json, memory, resident, search, sql, string,
};

fn request(c: &Invocation) -> Option<Value> {
    let num = |k: &str, d: i64| c.int(k, d);
    let mut args = json!({});
    match c.name.as_str() {
        "exec" if !c.args.is_empty() => {
            args = json!({"SQL":c.args.join(" "),"MaxChars":num("max-chars",500)});
            if let Some(timeout) = c.flag("timeout-ms") {
                args["TimeoutSet"] = json!(true);
                args["Timeout"] = json!(timeout.parse::<i64>().ok()?.checked_mul(1_000_000)?);
            }
        }
        "query"
            if !c.args.is_empty() && c.flag("project").is_none() && c.flag("since").is_none() =>
        {
            let names = match c.flag("databases") {
                None => vec![],
                Some(s) => {
                    let list = s.split(',').map(str::trim).collect::<Vec<_>>();
                    if list.contains(&"") {
                        return None;
                    }
                    list
                }
            };
            args = json!({"Question":c.args.join(" "),"Databases":names,"MaxChars":num("max-chars",500),"Top":num("top",10),
                        "RequireBoth":c.has("require-both"),"Overlay":{"NoTemplates":c.has("no-templates")}});
            if num("oversample", 0) > 0 {
                args["Overlay"]["Oversample"] = json!(num("oversample", 0))
            }
        }
        "health" if c.args.is_empty() => args = json!({"MaxRows":num("max-rows",0)}),
        "store"
            if c.args.is_empty()
                && !c.flag("content")?.is_empty()
                && !c.flag("layer")?.is_empty() =>
        {
            for k in ["layer", "content", "origin", "project", "status"] {
                if let Some(v) = c.flag(k) {
                    args[k] = json!(v)
                }
            }
            if let Some(raw) = c.flag("metadata").filter(|s| !s.is_empty()) {
                let value: Value = serde_json::from_str(raw).ok()?;
                if !value.is_object() {
                    return None;
                }
                args["metadata"] = value;
            }
            if let Some(id) = c.flag("supersedes") {
                args["supersedes"] = json!(id.parse::<i64>().ok()?)
            }
            let by =
                memory::Author::cli(c.flag("agent").unwrap_or(""), c.flag("model").unwrap_or(""));
            args["authorship"] = json!({"agent":by.agent,"model":by.model,"surface":by.surface});
        }
        _ => return None,
    }
    Some(args)
}

pub(crate) fn try_resident(c: &mut Invocation, p: &Paths, ro: bool) -> Option<Result<()>> {
    if ro
        || c.help
        || c.error.is_some()
        || c.has("version")
        || !matches!(c.name.as_str(), "query" | "store" | "exec" | "health")
        || ["max-chars", "timeout-ms", "top", "max-rows"]
            .iter()
            .any(|k| c.int(k, 0) < 0)
        || !resident::socket(p).exists()
    {
        return None;
    }
    let args = request(c)?;
    let result = resident::call(p, &c.name, &args)?;
    let as_json = c.has("json");
    audit::RESIDENT_CALL.with(|slot| slot.set(true));
    c.flags.clear();
    c.args = c.local_args.iter().skip(1).cloned().collect();
    Some(
        result
            .map(|v| {
                if as_json {
                    crate::print_json(&v);
                    return;
                }
                match c.name.as_str() {
                    "exec" => {
                        crate::capture(&v);
                        println!("{}", sql::text(&v, false));
                    }
                    "query" => {
                        crate::capture(&v);
                        println!("{}", search::text(&v, false));
                    }
                    "health" => println!("{}", health::text(&v)),
                    "store" => println!(
                        "{}stored: memory {} in layer {}",
                        if v["skipped_duplicate"] == true {
                            "already "
                        } else {
                            ""
                        },
                        v["id"],
                        string(&v["layer"])
                    ),
                    _ => unreachable!(),
                }
            })
            .map_err(|e| {
                // The socket carries plain text, losing typed local SQL errors.
                e
            }),
    )
}
