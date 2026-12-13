use super::*;
fn qty(v: i64, label: &str) -> String {
    crate::toon::quantity(v, label, (label == "memory").then_some("memories"))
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
        let label = progress::label(agent);
        let mut summary = format!(
            "{} seen · {} parsed · {} skipped",
            qty(st.seen, "file"),
            crate::toon::number(st.read),
            crate::toon::number(
                (st.seen - st.read - st.excluded - st.errors + st.writes_failed).max(0)
            )
        );
        if st.excluded > 0 {
            summary += &format!(" · {} excluded", st.excluded);
        }
        if st.errors > 0 {
            summary += &format!(" · {}", qty(st.errors, "error"));
        }
        let mut sessions = qty(
            n(&counts["sessions"]) + n(&counts["sessions_updated"]),
            "session",
        );
        if n(&counts["sessions_skipped"]) > 0 {
            sessions += &format!(
                " · {} skipped as already present (session_id overlap)",
                qty(n(&counts["sessions_skipped"]), "session")
            );
        }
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
            "  ✓ {label} · {summary} · {sessions} · {exchanges} · {memories} · {discarded}{}",
            crate::toon::duration(st.ms as i64)
        ));
        let seen = &report["seen"][agent];
        if n(&seen["sessions"]) > 0 || n(&seen["messages"]) > 0 {
            rows.push(format!(
                "    saw {} and {}",
                qty(n(&seen["sessions"]), "session"),
                qty(n(&seen["messages"]), "message")
            ));
        }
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
    for line in coverage_lines(report, verbose) {
        println!("{line}");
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

fn sorted(v: &Value) -> BTreeMap<&String, &Value> {
    v.as_object().into_iter().flatten().collect()
}

fn coverage_lines(report: &Value, verbose: bool) -> Vec<String> {
    use crate::toon::number;
    let mut lines = vec![];
    for (name, detail) in sorted(&report["message_coverage"]) {
        let reasons = sorted(&detail["skipped_by_reason"]);
        let skipped = reasons.values().map(|v| n(v)).sum();
        lines.push(format!(
            "coverage: {} messages seen={} converted={} skipped={}",
            progress::label(name),
            number(n(&detail["seen"])),
            number(n(&detail["converted"])),
            number(skipped)
        ));
        for (reason, count) in reasons {
            lines.push(format!("  · skipped: {reason} · {}", number(n(count))));
        }
    }
    let coverage = &report["coverage"];
    let f = &coverage["files"];
    lines.push(format!(
        "coverage: {} seen · {} claimed · {} ingested · {} skipped",
        n(&f["seen"]),
        n(&f["claimed"]),
        n(&f["ingested"]),
        n(&f["skipped"])
    ));
    for (label, field) in [
        ("skipped", &f["skip_reasons"]),
        ("gap", &coverage["gaps"]),
        ("records excluded", &coverage["records"]["excluded"]),
    ] {
        for item in list(field) {
            lines.push(format!(
                "  {label}: {} · {}",
                s(&item["reason"]),
                n(&item["count"])
            ));
        }
    }
    let counters = |name: &str| {
        let map = sorted(&coverage["opencode"][name]);
        if map.is_empty() {
            return "none".to_string();
        }
        map.iter()
            .map(|(k, v)| format!("{k}={}", number(n(v))))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let store = counters("store");
    let extracted = counters("extracted");
    if store != "none" || extracted != "none" {
        lines.push(format!("  opencode: store {store} · extracted {extracted}"));
    }
    if verbose {
        for detail in list(&coverage["details"]) {
            lines.push(format!(
                "  coverage detail: {}: {}",
                s(&detail["path"]),
                s(&detail["reason"])
            ));
        }
    }
    let held = n(&report["exchanges_deferred"]);
    if held > 0 {
        lines.push(format!(
            "  {} still being written and left for the next run",
            qty(held, "exchange")
        ));
    }
    lines
}

pub(crate) fn outcome(report: &Value, verbose: bool) {
    for line in outcome_lines(report, verbose) {
        println!("{line}");
    }
}
fn outcome_lines(report: &Value, verbose: bool) -> Vec<String> {
    let mut lines = vec![];
    for e in list(&report["error_details"]) {
        let path = s(&e["path"]);
        let mut reason = s(&e["error"]).to_owned();
        let short = if path.is_empty() {
            "unknown file".to_owned()
        } else if verbose {
            path.into()
        } else {
            scan::base(path)
        };
        if !verbose {
            static PATH: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
                regex::Regex::new(r#"(^|[\s"'(\[])((?:/|[A-Za-z]:[\\/])[^:\n"')]+)([:\x22')\]])"#)
                    .unwrap()
            });
            if !path.is_empty() {
                reason = reason.replace(path, &short);
            }
            reason = PATH
                .replace_all(&reason, |m: &regex::Captures<'_>| {
                    format!("{}{}{}", &m[1], scan::base(&m[2]), &m[3])
                })
                .into_owned();
        }
        lines.push(format!("error: {short} ({}): {reason}", s(&e["parser"])));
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
            lines.push(format!(
                "excluded: {} left out by design",
                qty(n(&report["records_excluded"]), "record")
            ));
        } else {
            lines.push(format!(
                "discards: {} could not be read",
                qty(n(&report["records_discarded"]), "record")
            ));
        }
        for item in groups.iter().take(5) {
            lines.push(format!(
                "  · {} · {}",
                s(&item["reason"]),
                n(&item["count"])
            ));
        }
        if groups.len() > 5 {
            lines.push(format!(
                "  · {} more",
                qty(groups.len() as i64 - 5, "reason")
            ));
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
            lines.push(format!(
                "{label}: {} ({} record {}): {}",
                s(&d["path"]),
                s(&d["parser"]),
                n(&d["record"]),
                s(&d["reason"])
            ));
        }
    } else if !discards.is_empty() {
        lines.push(format!(
            "  detail: run `roca ingest --verbose` for up to 100 records and paths; the ingest log has the full run report"
        ));
    }
    lines
}
#[cfg(test)]
#[path = "../../tests/cli/ingest_display.rs"]
mod tests;
