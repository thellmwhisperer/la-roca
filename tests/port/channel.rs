#![allow(non_snake_case)]
use super::https::{Server, command, serve};
use super::*;
use crate::port_lab::Lab;

const REPO: &str = "owner/tool";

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
fn TestReleaseChannel() {
    let d = Lab::new();
    if env::var_os("ROCA_RELEASE_CHANNEL_TEST").is_none() {
        let output = command(&d, &env::current_exe().unwrap())
            .args(["--exact", "update::channel_contract::TestReleaseChannel"])
            .env("ROCA_RELEASE_CHANNEL_TEST", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        return;
    }
    let s = serve(&d, "v0", None);
    let status = format!("{}/t/status/404", s.base);
    let public = channel(&s, false);
    let private = channel(&s, true);
    let msg = private.get(&status, REPO, "release v0", false).unwrap_err();
    assert!(msg.contains("release v0") && msg.contains("does not publish"));
    assert!(!msg.contains("export GITHUB_TOKEN"));
    assert!(
        public
            .get(&status, REPO, "latest", false)
            .unwrap_err()
            .contains("export GITHUB_TOKEN")
    );

    let err = asset(&s, &public, "cut", 0).unwrap_err();
    assert!(err.contains("program") && err.contains("Nothing was replaced") && err.contains("cut"));
    let err = asset(&s, &public, "bytes", 4096).unwrap_err();
    assert!(err.contains("4096") && err.contains("5 bytes"));
    assert_eq!(asset(&s, &public, "bytes", 0).unwrap(), b"bytes");
    assert_eq!(asset(&s, &public, "redirect/5", 0).unwrap(), b"complete");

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

    let bytes = private
        .get(&format!("{}/t/headers", s.base), REPO, "latest", false)
        .unwrap();
    assert_eq!(bytes, b"application/vnd.github+json|Bearer example");
    let bytes = private
        .get(
            &format!("{}/repos/example/roca/releases/latest", s.base),
            REPO,
            "latest",
            false,
        )
        .unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v["tag_name"], "v0");

    let other = Lab::new();
    let next = serve(&other, "v0", None);
    let mut bundle = fs::read(&s.ca).unwrap();
    bundle.extend(fs::read(&next.ca).unwrap());
    let mut private = private;
    private.ca_override = Some(d.put("ca-bundle.pem", bundle).into());
    assert_eq!(
        asset(&s, &private, "redirect-to//t/headers", 0).unwrap(),
        b"application/octet-stream|Bearer example"
    );
    assert_eq!(
        asset(
            &s,
            &private,
            &format!("redirect-to/{}/t/headers", next.base),
            0
        )
        .unwrap(),
        b"application/octet-stream|None"
    );
}

#[test]
fn TestHttpDownloadIgnoresHttpsProxyAndTrustFile() {
    if let Ok(url) = env::var("ROCA_HTTP_CHANNEL_TEST_URL") {
        let mut request = roca::http::Request::get(&url, Some(5));
        request.https_only = false;
        request.redirects = 0;
        assert_eq!(roca::http::fetch(&request).unwrap().body, b"bytes");
        return;
    }
    let d = Lab::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/t/bytes", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(&stream);
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        assert!(line.starts_with("GET /t/bytes "));
        loop {
            line.clear();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nbytes")
            .unwrap();
    });
    let output = command(&d, &env::current_exe().unwrap())
        .args([
            "--exact",
            "update::channel_contract::TestHttpDownloadIgnoresHttpsProxyAndTrustFile",
        ])
        .env("ROCA_HTTP_CHANNEL_TEST_URL", url)
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("SSL_CERT_FILE", d.join("missing.pem"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    server.join().unwrap();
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
