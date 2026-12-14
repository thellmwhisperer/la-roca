//! In-process HTTPS client (ureq with rustls). Honours `SSL_CERT_FILE` as the
//! only trust anchors, like `curl --cacert`. Proxy variables (`https_proxy`, `no_proxy`) are honoured.
use std::io::Read;
use std::time::Duration;
use ureq::tls::{Certificate, RootCerts, TlsConfig};

pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}
pub struct Request<'a> {
    pub url: &'a str,
    pub accept: Option<&'a str>,
    pub bearer: Option<&'a str>,
    pub post: Option<&'a [u8]>,
    pub https_only: bool,
    pub redirects: u32,
    pub max_bytes: u64,
    pub timeout: Option<Duration>,
    /// Trust anchors file; `get` fills it from `SSL_CERT_FILE`.
    pub ca: Option<std::ffi::OsString>,
}
impl<'a> Request<'a> {
    pub fn get(url: &'a str, max_bytes: u64) -> Self {
        Self {
            url,
            accept: None,
            bearer: None,
            post: None,
            https_only: true,
            redirects: 9,
            max_bytes,
            timeout: Some(Duration::from_secs(60)),
            ca: std::env::var_os("SSL_CERT_FILE"),
        }
    }
}
fn certificates(path: &std::ffi::OsStr) -> Result<Vec<Certificate<'static>>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("read SSL_CERT_FILE: {e}"))?;
    let end = "-----END CERTIFICATE-----";
    let mut out = Vec::new();
    for part in text.split_inclusive(end) {
        if part.contains("-----BEGIN CERTIFICATE-----") {
            out.push(Certificate::from_pem(part.as_bytes()).map_err(|e| e.to_string())?);
        }
    }
    if out.is_empty() {
        return Err("SSL_CERT_FILE holds no certificate".into());
    }
    Ok(out)
}
/// Fetch a URL. `bearer` is sent only to the first host: ureq drops
/// `Authorization` when a redirect crosses origins.
pub fn fetch(req: &Request) -> Result<Response, String> {
    let mut body = Vec::new();
    let status = fetch_to(req, &mut body)?;
    Ok(Response { status, body })
}
/// Like `fetch`, but streams a 2xx body into `out`; any other body is
/// discarded. Returns the status.
pub fn fetch_to(req: &Request, out: &mut dyn std::io::Write) -> Result<u16, String> {
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let _ = provider.install_default();
    let mut tls = TlsConfig::builder();
    if let Some(path) = &req.ca {
        tls = tls.root_certs(RootCerts::new_with_certs(&certificates(path)?));
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls.build())
        .https_only(req.https_only)
        .max_redirects(req.redirects)
        .max_redirects_will_error(req.redirects > 0)
        .http_status_as_error(false)
        .timeout_global(req.timeout)
        .build()
        .into();
    let mut headers = Vec::new();
    if let Some(a) = req.accept {
        headers.push(("Accept", a.to_string()));
    }
    if let Some(t) = req.bearer {
        headers.push(("Authorization", format!("Bearer {t}")));
    }
    let response = match req.post {
        Some(body) => {
            let mut r = agent
                .post(req.url)
                .header("Content-Type", "application/json");
            for (k, v) in &headers {
                r = r.header(*k, v);
            }
            r.send(body)
        }
        None => {
            let mut r = agent.get(req.url);
            for (k, v) in &headers {
                r = r.header(*k, v);
            }
            r.call()
        }
    }
    .map_err(|e| e.to_string())?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Ok(status);
    }
    let copied = std::io::copy(
        &mut response.into_body().into_reader().take(req.max_bytes + 1),
        out,
    )
    .map_err(|e| e.to_string())?;
    if copied > req.max_bytes {
        return Err(format!("response is larger than {} bytes", req.max_bytes));
    }
    Ok(status)
}
