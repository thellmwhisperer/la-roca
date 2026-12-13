#![allow(non_snake_case)]
use super::*;
use crate::port_lab::Lab;
use std::os::unix::fs::PermissionsExt;
const REPO: &str = "owner/tool";
const API: &str = "https://example.invalid";
fn channel(d: &Lab, body: &str, auth: bool) -> Channel {
    let curl = d.put("transport", format!("#!/bin/sh\nset -eu\n{body}\n"));
    fs::set_permissions(&curl, fs::Permissions::from_mode(0o700)).unwrap();
    Channel {
        curl,
        token: if auth {
            "example".into()
        } else {
            String::new()
        },
        bounded: false,
    }
}
fn asset(c: &Channel, size: usize) -> Result<Vec<u8>> {
    c.download(
        API,
        REPO,
        &json!({"name":"program","url":format!("{API}/asset"),"size":size}),
    )
}
#[test]
fn TestATagNobodyPublishedIsNotBlamedOnTheCredential() {
    let d = Lab::new();
    let c = channel(&d, "cat >/dev/null; printf 404", true);
    let msg = c.get(API, REPO, "release v0", false).unwrap_err();
    assert!(
        msg.contains("release v0")
            && msg.contains("does not publish")
            && !msg.contains("export GITHUB_TOKEN")
    );
}

#[test]
fn TestWithNoCredentialThe404StillNamesTheToken() {
    let d = Lab::new();
    let c = channel(&d, "printf 404", false);
    assert!(
        c.get(API, REPO, "latest", false)
            .unwrap_err()
            .contains("export GITHUB_TOKEN")
    );
}

#[test]
fn TestADownloadTheNetworkCutIsReportedAsWhatItIs() {
    let d = Lab::new();
    let err = asset(&channel(&d, "printf partial; exit 18", false), 0).unwrap_err();
    assert!(err.contains("program") && err.contains("Nothing was replaced") && err.contains("cut"));
}

#[test]
fn TestAnArtefactShorterThanTheChannelDeclaredIsRefused() {
    let d = Lab::new();
    let err = asset(&channel(&d, "printf half200", false), 4096).unwrap_err();
    assert!(err.contains("4096") && err.contains("4 bytes"));
}

#[test]
fn TestAnAssetWithNoDeclaredSizeIsStillDownloaded() {
    let d = Lab::new();
    assert_eq!(
        asset(&channel(&d, "printf bytes200", false), 0).unwrap(),
        b"bytes"
    );
}

const REDIRECT: &str = r#"while [ "$1" != "--max-redirs" ]; do shift; done
if [ "$2" -lt 4 ]; then exit 47; fi
printf complete200"#;
#[test]
fn TestReleaseDownloadBoundsRedirectChains() {
    let d = Lab::new();
    let mut c = channel(&d, REDIRECT, false);
    c.bounded = true;
    assert!(
        asset(&c, 0)
            .unwrap_err()
            .contains("refused more than 3 redirects")
    );
}

#[test]
fn TestReleaseDownloadKeepsPreviousRedirectBehaviorWhenBoundIsOff() {
    let d = Lab::new();
    let c = channel(&d, REDIRECT, false);
    assert_eq!(asset(&c, 0).unwrap(), b"complete");
}

#[test]
fn TestTheLatestReleaseIsReadOverTheAuthenticatedAPI() {
    let d = Lab::new();
    let c = channel(
        &d,
        r#"read -r line; test "$line" = 'Authorization: Bearer example'; case "$*" in *Bearer*) exit 1;; *repos/owner/tool/releases/latest*) printf '{"tag_name":"v1","assets":[{"name":"checksums.txt"}]}200';; esac"#,
        true,
    );
    let bytes = c
        .get(
            &format!("{API}/repos/{REPO}/releases/latest"),
            REPO,
            "latest",
            false,
        )
        .unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v["tag_name"], "v1");
    assert_eq!(v["assets"][0]["name"], "checksums.txt");
}

#[test]
fn TestWithNoRepositoryTheCommandSaysWhichFlagNamesIt() {
    let d = Lab::new();
    let c = channel(&d, "exit 1", false);
    assert!(
        c.get(API, "", "latest", false)
            .unwrap_err()
            .contains("--repo")
    );
}
