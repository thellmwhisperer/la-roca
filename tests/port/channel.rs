#![allow(non_snake_case)]
use super::*;
use crate::port_lab::Lab;
const REPO: &str = "owner/tool";
use super::https::{Server, serve};
fn channel(server: &Server, auth: bool) -> Channel {
    Channel {
        ca_override: Some(server.ca.clone().into()),
        token: if auth {
            "example".into()
        } else {
            String::new()
        },
        bounded: false,
    }
}
fn asset(s: &Server, c: &Channel, path: &str, size: usize) -> Result<Vec<u8>> {
    c.download(
        &s.base,
        REPO,
        &json!({"name":"program","url":format!("{}/t/{path}",s.base),"size":size}),
    )
}
#[test]
fn TestATagNobodyPublishedIsNotBlamedOnTheCredential() {
    let d = Lab::new();
    let s = serve(&d);
    let c = channel(&s, true);
    let msg = c
        .get(
            &format!("{}/t/status/404", s.base),
            REPO,
            "release v0",
            false,
        )
        .unwrap_err();
    assert!(
        msg.contains("release v0")
            && msg.contains("does not publish")
            && !msg.contains("export GITHUB_TOKEN")
    );
}

#[test]
fn TestWithNoCredentialThe404StillNamesTheToken() {
    let d = Lab::new();
    let s = serve(&d);
    let c = channel(&s, false);
    assert!(
        c.get(&format!("{}/t/status/404", s.base), REPO, "latest", false)
            .unwrap_err()
            .contains("export GITHUB_TOKEN")
    );
}

#[test]
fn TestADownloadTheNetworkCutIsReportedAsWhatItIs() {
    let d = Lab::new();
    let s = serve(&d);
    let err = asset(&s, &channel(&s, false), "cut", 0).unwrap_err();
    assert!(err.contains("program") && err.contains("Nothing was replaced") && err.contains("cut"));
}

#[test]
fn TestAnArtefactShorterThanTheChannelDeclaredIsRefused() {
    let d = Lab::new();
    let s = serve(&d);
    let err = asset(&s, &channel(&s, false), "bytes", 4096).unwrap_err();
    assert!(err.contains("4096") && err.contains("5 bytes"));
}

#[test]
fn TestAnAssetWithNoDeclaredSizeIsStillDownloaded() {
    let d = Lab::new();
    let s = serve(&d);
    assert_eq!(
        asset(&s, &channel(&s, false), "bytes", 0).unwrap(),
        b"bytes"
    );
}

#[test]
fn TestReleaseDownloadBoundsRedirectChains() {
    let d = Lab::new();
    let s = serve(&d);
    for auth in [false, true] {
        let mut c = channel(&s, auth);
        c.bounded = true;
        assert!(
            asset(&s, &c, "redirect/5", 0)
                .unwrap_err()
                .contains("refused more than 3 redirects")
        );
        assert_eq!(asset(&s, &c, "redirect/2", 0).unwrap(), b"complete");
    }
}

#[test]
fn TestReleaseDownloadKeepsPreviousRedirectBehaviorWhenBoundIsOff() {
    let d = Lab::new();
    let s = serve(&d);
    assert_eq!(
        asset(&s, &channel(&s, false), "redirect/5", 0).unwrap(),
        b"complete"
    );
}

#[test]
fn TestReleaseDownloadForwardsCredentialsOnlyWithinTheOrigin() {
    let d = Lab::new();
    let other = Lab::new();
    let s = serve(&d);
    let next = serve(&other);
    let mut bundle = fs::read(&s.ca).unwrap();
    bundle.extend(fs::read(&next.ca).unwrap());
    let mut c = channel(&s, true);
    c.ca_override = Some(d.put("ca-bundle.pem", bundle).into());
    assert_eq!(
        asset(&s, &c, "redirect-to//t/headers", 0).unwrap(),
        b"application/octet-stream|Bearer example"
    );
    assert_eq!(
        asset(&s, &c, &format!("redirect-to/{}/t/headers", next.base), 0).unwrap(),
        b"application/octet-stream|None"
    );
}

#[test]
fn TestTheLatestReleaseIsReadOverTheAuthenticatedAPI() {
    let d = Lab::new();
    let s = serve(&d);
    let c = channel(&s, true);
    let bytes = c
        .get(&format!("{}/t/headers", s.base), REPO, "latest", false)
        .unwrap();
    assert_eq!(
        bytes,
        b"application/vnd.github+json|Bearer example".as_slice()
    );
    let bytes = c
        .get(
            &format!("{}/repos/example/roca/releases/latest", s.base),
            REPO,
            "latest",
            false,
        )
        .unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v["tag_name"], "v0");
}

#[test]
fn TestWithNoRepositoryTheCommandSaysWhichFlagNamesIt() {
    let c = Channel {
        ca_override: None,
        token: String::new(),
        bounded: false,
    };
    assert!(
        c.get("https://example.invalid", "", "latest", false)
            .unwrap_err()
            .contains("--repo")
    );
}
