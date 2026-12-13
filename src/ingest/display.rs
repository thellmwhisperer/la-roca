use super::*;
fn qty(v: i64, label: &str) -> String {
    let name = match (v, label) {
        (1, _) => label.into(),
        (_, "memory") => "memories".into(),
        _ => format!("{label}s"),
    };
    format!("{v} {name}")
}
fn names(v: &Value) -> String {
    let values = list(v);
    if values.is_empty() {
        "none".into()
    } else {
        values.iter().map(s).collect::<Vec<_>>().join(", ")
    }
}
pub(super) fn sources(report: &Value, stats: &BTreeMap<String, Stats>) -> Vec<String> {
    let mut rows = vec![];
    for (agent, counts) in report["sources"].as_object().into_iter().flatten() {
        let empty = Stats::default();
        let st = stats.get(agent).unwrap_or(&empty);
        let label = if agent == "claude" {
            "claude-code"
        } else {
            agent
        };
        let mut summary = format!(
            "{} seen · {} parsed · {} skipped",
            qty(st.seen, "file"),
            st.read,
            st.seen - st.read - st.excluded - st.errors
        );
        if st.excluded > 0 {
            summary += &format!(" · {} excluded", st.excluded);
        }
        if st.errors > 0 {
            summary += &format!(" · {}", qty(st.errors, "error"));
        }
        let sessions = qty(
            n(&counts["sessions"]) + n(&counts["sessions_updated"]),
            "session",
        );
        let exchanges = qty(n(&counts["exchanges"]), "exchange");
        let memories = qty(
            n(&counts["memories_inserted"]) + n(&counts["memories_updated"]),
            "memory",
        );
        let discarded = if st.discarded > 0 {
            format!("{} discarded · ", st.discarded)
        } else {
            String::new()
        };
        rows.push(format!(
            "  ✓ {label} · {summary} · {sessions} · {exchanges} · {memories} · {discarded}{} ms",
            st.ms
        ));
    }
    rows
}

pub(super) fn render(report: &Value, verbose: bool, stats: &BTreeMap<String, Stats>, total: u128) {
    println!(
        "setup: agents detected: {} · agents not found: {}",
        names(&report["detected_agents"]),
        names(&report["agents_not_found"])
    );
    for warning in list(&report["warnings"]) {
        println!("  warning: {}", s(warning));
    }
    let dry = report["dry_run"] == true;
    let elapsed = n(&report["elapsed_ms"]);
    let seen = qty(n(&report["files_seen"]), "file");
    let read = qty(n(&report["files_read"]), "file");
    let skipped = n(&report["files_skipped"]);
    let excluded = n(&report["files_excluded"]);
    if dry {
        println!(
            "ingest: dry run · {seen} seen · {read} pending · {skipped} skipped · {excluded} excluded · {elapsed} ms"
        );
    } else {
        println!(
            "ingest: {seen} seen · {read} parsed · {skipped} skipped · {excluded} excluded · {} · {elapsed} ms",
            qty(n(&report["errors"]), "error")
        );
    }
    for line in sources(report, stats) {
        println!("{line}");
    }
    let delta = &report["delta"];
    println!(
        "delta: memories={} sessions={} exchanges={} thinking_blocks={} tool_uses={}",
        n(&delta["memories"]),
        n(&delta["sessions"]),
        n(&delta["exchanges"]),
        n(&delta["thinking_blocks"]),
        n(&delta["tool_uses"])
    );
    let coverage = &report["coverage"];
    let f = &coverage["files"];
    println!(
        "coverage: {} seen · {} claimed · {} ingested · {} skipped",
        n(&f["seen"]),
        n(&f["claimed"]),
        n(&f["ingested"]),
        n(&f["skipped"])
    );
    for (label, field) in [
        ("skipped", &f["skip_reasons"]),
        ("gap", &coverage["gaps"]),
        ("records excluded", &coverage["records"]["excluded"]),
    ] {
        for item in list(field) {
            println!("  {label}: {} · {}", s(&item["reason"]), n(&item["count"]));
        }
    }
    if verbose {
        for detail in list(&coverage["details"]) {
            println!(
                "  coverage detail: {}: {}",
                s(&detail["path"]),
                s(&detail["reason"])
            );
        }
    }
    let held = n(&report["exchanges_deferred"]);
    if held > 0 {
        println!(
            "  {} still being written and left for the next run",
            qty(held, "exchange")
        );
    }
    outcome(report, verbose);
    if !report["index"].is_null() {
        println!(
            "index: full-text index ready · {} ms",
            n(&report["index"]["elapsed_ms"])
        );
    }
    println!("total: {total} ms");
    if dry {
        println!("next: run `roca ingest` to write the pending files");
    } else {
        println!("next: run `roca query \"<natural question>\"`");
    }
}

pub(crate) fn outcome(report: &Value, verbose: bool) {
    for e in list(&report["error_details"]) {
        let path = s(&e["path"]);
        let short = if verbose {
            path.into()
        } else {
            scan::base(path)
        };
        println!(
            "error: {short} ({}): {}",
            s(&e["parser"]),
            s(&e["error"]).replace(path, &short)
        );
    }
    for design in [true, false] {
        let mut groups = list(&report["discard_summary"])
            .iter()
            .filter(|x| x["by_design"] == design)
            .collect::<Vec<_>>();
        if groups.is_empty() {
            continue;
        }
        groups.sort_by_key(|x| -n(&x["count"]));
        if design {
            println!(
                "excluded: {} left out by design",
                qty(n(&report["records_excluded"]), "record")
            );
        } else {
            println!(
                "discards: {} could not be read",
                qty(n(&report["records_discarded"]), "record")
            );
        }
        for item in groups.iter().take(5) {
            println!("  · {} · {}", s(&item["reason"]), n(&item["count"]));
        }
        if groups.len() > 5 {
            println!("  · {} more", qty(groups.len() as i64 - 5, "reason"));
        }
    }
    let discards = list(&report["discard_details"]);
    if verbose {
        for d in discards {
            let label = if d["by_design"] == true {
                "excluded"
            } else {
                "discard"
            };
            println!(
                "{label}: {} ({} record {}): {}",
                s(&d["path"]),
                s(&d["parser"]),
                n(&d["record"]),
                s(&d["reason"])
            );
        }
    } else if !discards.is_empty() {
        println!(
            "  detail: run `roca ingest --verbose` for up to 100 records and paths; the ingest log has the full run report"
        );
    }
}
