#![allow(non_snake_case)]
use super::https::{Server, command, serve};
use super::*;
use crate::port_lab::Lab;

const REPO: &str = "owner/tool";

fn isolated(name: &str, check: impl FnOnce(&Lab)) {
    let dir = Lab::new();
    if env::var("ROCA_RELEASE_CHANNEL_TEST").as_deref() == Ok(name) {
        check(&dir);
    } else {
        let output = command(&dir, &env::current_exe().unwrap())
            .arg("--exact")
            .arg(format!("update::channel_contract::{name}"))
            .env("ROCA_RELEASE_CHANNEL_TEST", name)
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains(name),
            "{output:?}"
        );
    }
}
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
    isolated("TestATagNobodyPublishedIsNotBlamedOnTheCredential", |dir| {
        let s = serve(dir, "v0", None);
        let msg = channel(&s, true)
            .get(
                &format!("{}/t/status/404", s.base),
                REPO,
                "release v0",
                false,
            )
            .unwrap_err();
        assert!(msg.contains("release v0") && msg.contains("does not publish"));
        assert!(!msg.contains("export GITHUB_TOKEN"));
    });
}

#[test]
fn TestWithNoCredentialThe404StillNamesTheToken() {
    isolated("TestWithNoCredentialThe404StillNamesTheToken", |dir| {
        let s = serve(dir, "v0", None);
        let msg = channel(&s, false)
            .get(&format!("{}/t/status/404", s.base), REPO, "latest", false)
            .unwrap_err();
        assert!(msg.contains("export GITHUB_TOKEN"));
    });
}

#[test]
fn TestADownloadTheNetworkCutIsReportedAsWhatItIs() {
    isolated("TestADownloadTheNetworkCutIsReportedAsWhatItIs", |dir| {
        let s = serve(dir, "v0", None);
        let err = asset(&s, &channel(&s, false), "cut", 0).unwrap_err();
        assert!(
            err.contains("program") && err.contains("Nothing was replaced") && err.contains("cut")
        );
    });
}

#[test]
fn TestAnArtefactShorterThanTheChannelDeclaredIsRefused() {
    isolated(
        "TestAnArtefactShorterThanTheChannelDeclaredIsRefused",
        |dir| {
            let s = serve(dir, "v0", None);
            let err = asset(&s, &channel(&s, false), "bytes", 4096).unwrap_err();
            assert!(err.contains("4096") && err.contains("5 bytes"));
        },
    );
}

#[test]
fn TestAnAssetWithNoDeclaredSizeIsStillDownloaded() {
    isolated("TestAnAssetWithNoDeclaredSizeIsStillDownloaded", |dir| {
        let s = serve(dir, "v0", None);
        assert_eq!(
            asset(&s, &channel(&s, false), "bytes", 0).unwrap(),
            b"bytes"
        );
    });
}

#[test]
fn TestReleaseDownloadBoundsRedirectChains() {
    isolated("TestReleaseDownloadBoundsRedirectChains", |dir| {
        let s = serve(dir, "v0", None);
        for auth in [false, true] {
            let mut c = channel(&s, auth);
            c.bounded = true;
            assert!(
                asset(&s, &c, "redirect/5", 0)
                    .unwrap_err()
                    .contains("refused more than 3 redirects")
            );
            assert_eq!(asset(&s, &c, "redirect/2", 0).unwrap(), b"complete");
            assert!(
                asset(&s, &c, "missing-location", 0)
                    .unwrap_err()
                    .contains("redirect has no Location header")
            );
        }
    });
}

#[test]
fn TestReleaseDownloadKeepsPreviousRedirectBehaviorWhenBoundIsOff() {
    isolated(
        "TestReleaseDownloadKeepsPreviousRedirectBehaviorWhenBoundIsOff",
        |dir| {
            let s = serve(dir, "v0", None);
            assert_eq!(
                asset(&s, &channel(&s, false), "redirect/5", 0).unwrap(),
                b"complete"
            );
        },
    );
}

#[test]
fn TestTheLatestReleaseIsReadOverTheAuthenticatedAPI() {
    isolated("TestTheLatestReleaseIsReadOverTheAuthenticatedAPI", |dir| {
        let s = serve(dir, "v0", None);
        let c = channel(&s, true);
        let bytes = c
            .get(&format!("{}/t/headers", s.base), REPO, "latest", false)
            .unwrap();
        assert_eq!(bytes, b"application/vnd.github+json|Bearer example");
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
    });
}

#[test]
fn TestReleaseDownloadForwardsCredentialsOnlyWithinTheOrigin() {
    isolated(
        "TestReleaseDownloadForwardsCredentialsOnlyWithinTheOrigin",
        |dir| {
            let s = serve(dir, "v0", None);
            let other = Lab::new();
            let next = serve(&other, "v0", None);
            let mut bundle = fs::read(&s.ca).unwrap();
            bundle.extend(fs::read(&next.ca).unwrap());
            let mut c = channel(&s, true);
            c.ca_override = Some(dir.put("ca-bundle.pem", bundle).into());
            assert_eq!(
                asset(&s, &c, "redirect-to//t/headers", 0).unwrap(),
                b"application/octet-stream|Bearer example"
            );
            let cross_origin = format!("redirect-to/{}/t/headers", next.base);
            assert_eq!(
                asset(&s, &c, &cross_origin, 0).unwrap(),
                b"application/octet-stream|None"
            );
        },
    );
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
