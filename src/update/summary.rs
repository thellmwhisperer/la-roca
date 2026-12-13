use serde_json::Value;
pub(crate) fn artifacts(info: &Value) -> (Vec<String>, Vec<String>) {
    let (mut lines, mut warnings) = (vec![], vec![]);
    if info["enabled"] == true {
        lines.push(format!(
            "agent artifacts: {} refreshed; {} outdated",
            info["refreshed"], info["outdated"]
        ));
    } else {
        lines.push(format!(
            "agent artifacts: automatic refresh is off (features.artifact_refresh); {} outdated",
            info["outdated"]
        ));
    }
    for item in info["diverged"].as_array().into_iter().flatten() {
        let path = item["path"].as_str().unwrap_or_default();
        if item["missing"] == true {
            let what = if item["hook"] == true {
                "the Claude authorship hook in "
            } else {
                ""
            };
            warnings.push(format!(
                            "warning: {what}{path} was removed after La Roca registered it and is no longer tracked"
                        ));
        } else {
            let why = if item["unregistered"] == true {
                "has no record in La Roca's artifact registry, so its SYSTEM zone cannot be proven to be ours"
            } else {
                "has edits in its SYSTEM zone"
            };
            warnings.push(format!(
                "warning: {path} {why}; run `roca update --force-artifacts` to replace it"
            ));
        }
    }
    for failure in info["failed"].as_array().into_iter().flatten() {
        let reason = failure["reason"].as_str().unwrap_or_default();
        let remedy = if failure["repairable"] == true {
            "; run `roca update --force-artifacts` to replace it, keeping the file in its recovery copy"
        } else {
            ""
        };
        warnings.push(format!("warning: {reason}{remedy}"));
    }
    for backup in info["backups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        lines.push(format!("agent artifact: replaced content kept at {backup}"));
    }
    for proposal in info["proposals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        lines.push(format!("agent artifact available: run `{proposal}`"));
    }
    (lines, warnings)
}
