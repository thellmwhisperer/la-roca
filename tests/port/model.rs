#![allow(non_snake_case)]
use super::*;
use lab::Lab;
fn sample<'a>(d: &Lab, hash: &'a str, size: u64) -> Asset<'a> {
    Asset {
        name: FILE,
        local: Some(d.put("source", "fixture").into_os_string()),
        url: "",
        size,
        sha: hash,
    }
}
#[test]
fn TestStageReleasePublishesOnlyVerifiedAssetAndChecksum() {
    let d = Lab::new();
    let hash = format!("{:x}", Sha256::digest("fixture"));
    let dir = d.join("out");
    publish(&dir, &[sample(&d, &hash, 7)]).unwrap();
    assert_eq!(fs::read(dir.join(FILE)).unwrap(), b"fixture");
    assert_eq!(
        fs::read_to_string(dir.join("checksums.txt")).unwrap(),
        format!("{hash}  {FILE}\n")
    );
    assert_eq!(fs::read(d.join("source")).unwrap(), b"fixture");
}

#[test]
fn TestStageReleaseRefusesUnverifiedBytes() {
    let d = Lab::new();
    let dir = d.join("out");
    let hash = format!("{:x}", Sha256::digest("fixture"));
    for spec in [sample(&d, &hash, 8), sample(&d, MODEL_SHA, 7)] {
        assert!(
            publish(&dir, &[spec])
                .unwrap_err()
                .to_string()
                .contains("SHA-256")
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0)
    }
}

#[test]
fn TestModelReleaseTagIsExact() {
    assert!(validate_tag("models-v1").is_ok());
    for tag in ["models-v2", "models-v1 ", "v1", ""] {
        assert!(validate_tag(tag).is_err());
    }
}

// The remote path downloads in process from an HTTPS server the test trusts
// through SSL_CERT_FILE, and refuses a non-200 answer.
#[test]
fn TestStageReleaseDownloadsRemoteAssetInProcess() {
    let d = Lab::new();
    let server = crate::https::serve(&d);
    let base = server.base.clone();
    // SAFETY: no other test in this binary reads or writes the environment.
    unsafe { env::set_var("SSL_CERT_FILE", &server.ca) };
    let hash = format!("{:x}", Sha256::digest("bytes"));
    let url = format!("{base}/t/bytes");
    let spec = |url: &'static str, size| Asset {
        name: FILE,
        local: None,
        url,
        size,
        sha: Box::leak(hash.clone().into_boxed_str()),
    };
    let out = d.join("out");
    publish(&out, &[spec(Box::leak(url.into_boxed_str()), 5)]).unwrap();
    assert_eq!(fs::read(out.join(FILE)).unwrap(), b"bytes");
    let missing = format!("{base}/t/status/404");
    let err = publish(
        &d.join("none"),
        &[spec(Box::leak(missing.into_boxed_str()), 5)],
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("404"), "{err}");
}
