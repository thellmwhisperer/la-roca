#![allow(non_snake_case)]
use super::https::{command, serve};
use super::*;
use crate::port_lab::Lab;

const REPO: &str = "owner/tool";

fn isolated(name: &str, server_count: usize, check: impl FnOnce(&[&str])) {
    if env::var("ROCA_RELEASE_CHANNEL_TEST").as_deref() == Ok(name) {
        let urls = env::var("ROCA_RELEASE_CHANNEL_URLS").unwrap();
        check(&urls.split_whitespace().collect::<Vec<_>>());
    } else {
        let dir = Lab::new();
        let servers: Vec<_> = (0..server_count)
            .map(|index| serve(&dir.join(index.to_string()), "v0", None))
            .collect();
        let urls: Vec<_> = servers.iter().map(|server| server.base.as_str()).collect();
        let mut bundle = Vec::new();
        for server in &servers {
            bundle.extend(fs::read(&server.ca).unwrap());
        }
        let output = command(&dir, &env::current_exe().unwrap())
            .arg("--exact")
            .arg(format!("update::channel_contract::{name}"))
            .env("ROCA_RELEASE_CHANNEL_TEST", name)
            .env("ROCA_RELEASE_CHANNEL_URLS", urls.join(" "))
            .env("SSL_CERT_FILE", dir.put("ca-bundle.pem", bundle))
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains(name),
            "{output:?}"
        );
    }
}
fn channel(auth: bool) -> Channel {
    Channel {
        token: if auth {
            "example".into()
        } else {
            String::new()
        },
        bounded: false,
    }
}
fn asset(base: &str, c: &Channel, path: &str, size: usize) -> Result<Vec<u8>> {
    c.download(
        base,
        REPO,
        &json!({"name":"program","url":format!("{base}/t/{path}"),"size":size}),
    )
}

#[test]
fn TestATagNobodyPublishedIsNotBlamedOnTheCredential() {
    isolated(
        "TestATagNobodyPublishedIsNotBlamedOnTheCredential",
        1,
        |urls| {
            let msg = channel(true)
                .get(
                    &format!("{}/t/status/404", urls[0]),
                    REPO,
                    "release v0",
                    false,
                )
                .unwrap_err();
            assert!(msg.contains("release v0") && msg.contains("does not publish"));
            assert!(!msg.contains("export GITHUB_TOKEN"));
        },
    );
}

#[test]
fn TestWithNoCredentialThe404StillNamesTheToken() {
    isolated("TestWithNoCredentialThe404StillNamesTheToken", 1, |urls| {
        let msg = channel(false)
            .get(&format!("{}/t/status/404", urls[0]), REPO, "latest", false)
            .unwrap_err();
        assert!(msg.contains("export GITHUB_TOKEN"));
    });
}

#[test]
fn TestADownloadTheNetworkCutIsReportedAsWhatItIs() {
    isolated(
        "TestADownloadTheNetworkCutIsReportedAsWhatItIs",
        1,
        |urls| {
            let err = asset(urls[0], &channel(false), "cut", 0).unwrap_err();
            assert!(
                err.contains("program")
                    && err.contains("Nothing was replaced")
                    && err.contains("cut")
            );
        },
    );
}

#[test]
fn TestAnArtefactShorterThanTheChannelDeclaredIsRefused() {
    isolated(
        "TestAnArtefactShorterThanTheChannelDeclaredIsRefused",
        1,
        |urls| {
            let err = asset(urls[0], &channel(false), "bytes", 4096).unwrap_err();
            assert!(err.contains("4096") && err.contains("5 bytes"));
        },
    );
}

#[test]
fn TestAnAssetWithNoDeclaredSizeIsStillDownloaded() {
    isolated(
        "TestAnAssetWithNoDeclaredSizeIsStillDownloaded",
        1,
        |urls| {
            assert_eq!(
                asset(urls[0], &channel(false), "bytes", 0).unwrap(),
                b"bytes"
            );
        },
    );
}

#[test]
fn TestReleaseDownloadBoundsRedirectChains() {
    isolated("TestReleaseDownloadBoundsRedirectChains", 1, |urls| {
        let base = urls[0];
        for auth in [false, true] {
            let mut c = channel(auth);
            c.bounded = true;
            assert!(
                asset(base, &c, "redirect/5", 0)
                    .unwrap_err()
                    .contains("refused more than 3 redirects")
            );
            assert_eq!(asset(base, &c, "redirect/2", 0).unwrap(), b"complete");
            assert!(
                asset(base, &c, "missing-location", 0)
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
        1,
        |urls| {
            assert_eq!(
                asset(urls[0], &channel(false), "redirect/5", 0).unwrap(),
                b"complete"
            );
        },
    );
}

#[test]
fn TestTheLatestReleaseIsReadOverTheAuthenticatedAPI() {
    isolated(
        "TestTheLatestReleaseIsReadOverTheAuthenticatedAPI",
        1,
        |urls| {
            let base = urls[0];
            let c = channel(true);
            let bytes = c
                .get(&format!("{base}/t/headers"), REPO, "latest", false)
                .unwrap();
            assert_eq!(bytes, b"application/vnd.github+json|Bearer example");
            let bytes = c
                .get(
                    &format!("{base}/repos/example/roca/releases/latest"),
                    REPO,
                    "latest",
                    false,
                )
                .unwrap();
            let v: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(v["tag_name"], "v0");
        },
    );
}

#[test]
fn TestReleaseDownloadForwardsCredentialsOnlyWithinTheOrigin() {
    isolated(
        "TestReleaseDownloadForwardsCredentialsOnlyWithinTheOrigin",
        2,
        |urls| {
            let base = urls[0];
            let c = channel(true);
            assert_eq!(
                asset(base, &c, "redirect-to//t/headers", 0).unwrap(),
                b"application/octet-stream|Bearer example"
            );
            let cross_origin = format!("redirect-to/{}/t/headers", urls[1]);
            assert_eq!(
                asset(base, &c, &cross_origin, 0).unwrap(),
                b"application/octet-stream|None"
            );
        },
    );
}

#[test]
fn TestWithNoRepositoryTheCommandSaysWhichFlagNamesIt() {
    let c = channel(false);
    assert!(
        c.get("https://example.invalid", "", "latest", false)
            .unwrap_err()
            .contains("--repo")
    );
}
