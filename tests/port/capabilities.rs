#![allow(non_snake_case)]
use super::*;
use crate::{port_home::paths, port_lab::Lab};
fn propose(p: &Paths, v: &str, answer: Option<&str>) -> String {
    let entry = json!({"ID":"client","Proposal":{"Alert":"Client available","Prompt":"Enable?", "Changes":[{"Kind":"prepend-unique","Table":"models","Key":"order","Value":"claude"}]}});
    let mut output = vec![];
    reconcile(p, &[entry], Some(v), answer.map(str::as_bytes), &mut output).unwrap();
    String::from_utf8(output).unwrap()
}
fn setup() -> (Lab, Paths, String) {
    let d = Lab::new();
    let p = paths(&d);
    let body = "# note\n[models]\ntimeout_ms = 9000\norder = [\"codex\", \"ollama\"]\n";
    d.put(".roca/config.toml", body);
    (d, p, body.into())
}
#[test]
fn TestRunnerOffersEachOpenProposalOncePerVersion() {
    let (_d, p, _) = setup();
    assert!(propose(&p, "v1", None).contains("Client available"));
    assert!(propose(&p, "v1", None).is_empty());
    assert!(propose(&p, "v2", None).contains("Client available"));
}

#[test]
fn TestBinaryDetectionDelegatesPlatformResolution() {
    let entry = json!({"Detection":{"Binary":"client"}});
    let mut requested = String::new();
    assert!(available(&entry, |name| {
        requested = name.into();
        true
    }));
    assert_eq!(requested, "client");
    assert!(!available(&entry, |_| false));
}

#[test]
fn TestTTYAcceptanceWritesSurgicallyWithBackupAndNamesTheResult() {
    let (_d, p, original) = setup();
    let out = propose(&p, "v1", Some("y\n"));
    let backup = format!("{}.roca.bak", p.config.display());
    assert!(out.contains(&backup) && out.contains("configuration updated"));
    assert_eq!(fs::read_to_string(backup).unwrap(), original);
    let updated = fs::read_to_string(p.config).unwrap();
    assert_eq!(
        updated,
        original.replace("[\"codex\"", "[\"claude\", \"codex\"")
    );
}

#[test]
fn TestNonTTYAlertsWithoutPromptingOrChangingConfiguration() {
    let (_d, p, original) = setup();
    let out = propose(&p, "v1", None);
    assert!(out.contains("Client available") && !out.contains("Enable?"));
    assert_eq!(fs::read_to_string(&p.config).unwrap(), original);
    assert!(!p.data.join("config.toml.roca.bak").exists());
}
