//! In-process HTTPS client (ureq with rustls). Honours `SSL_CERT_FILE` as the
//! only trust anchors, like `curl --cacert`. Proxy variables (`https_proxy`, `no_proxy`) are honoured.
use std::borrow::Cow;
use std::io::Read;
use std::time::{Duration, Instant};
use ureq::http::{self, header};
use ureq::tls::{Certificate, PemItem, RootCerts, TlsConfig, parse_pem};
use url::{Host, Url};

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
    pub bypass_loopback_proxy: bool,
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
            bypass_loopback_proxy: false,
            redirects: 9,
            max_bytes,
            timeout: Some(Duration::from_secs(60)),
            ca: std::env::var_os("SSL_CERT_FILE"),
        }
    }
}
fn certificates(path: &std::ffi::OsStr) -> Result<Vec<Certificate<'static>>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read SSL_CERT_FILE: {e}"))?;
    let mut out = Vec::new();
    for item in parse_pem(&bytes) {
        if let PemItem::Certificate(cert) = item.map_err(|e| e.to_string())? {
            out.push(cert);
        }
    }
    if out.is_empty() {
        return Err("SSL_CERT_FILE holds no certificate".into());
    }
    Ok(out)
}
/// Fetch a URL, dropping `Authorization` when a redirect crosses origins.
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
    let authenticated_redirects = req.bearer.is_some() && req.post.is_none() && req.redirects > 0;
    let redirects = if authenticated_redirects {
        0
    } else {
        req.redirects
    };
    let mut config = ureq::Agent::config_builder()
        .tls_config(tls.build())
        .https_only(req.https_only)
        .max_redirects(redirects)
        .max_redirects_will_error(redirects > 0)
        .http_status_as_error(false)
        .timeout_global(req.timeout);
    if req.bypass_loopback_proxy
        && Url::parse(req.url).is_ok_and(|url| match url.host() {
            Some(Host::Domain("localhost" | "localhost.")) => true,
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => {
                ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback())
            }
            _ => false,
        })
    {
        config = config.proxy(None);
    }
    let agent: ureq::Agent = config.build().into();
    let mut url = Cow::Borrowed(req.url);
    let mut bearer = req.bearer.map(|token| format!("Bearer {token}"));
    let mut remaining = req.redirects;
    let start = Instant::now();
    let response = loop {
        let mut request = http::Request::builder().uri(url.as_ref());
        if let Some(accept) = req.accept {
            request = request.header(header::ACCEPT, accept);
        }
        if let Some(auth) = &bearer {
            request = request.header(header::AUTHORIZATION, auth.as_str());
        }
        let response = match req.post {
            Some(body) => {
                let post = request
                    .method(http::Method::POST)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(body)
                    .map_err(|e| e.to_string())?;
                agent.run(post)
            }
            None => {
                let get = request.body(()).map_err(|e| e.to_string())?;
                let get = agent
                    .configure_request(get)
                    .timeout_global(req.timeout.map(|t| t.saturating_sub(start.elapsed())))
                    .build();
                agent.run(get)
            }
        }
        .map_err(|e| e.to_string())?;
        if !authenticated_redirects || !response.status().is_redirection() {
            break response;
        }
        if remaining == 0 {
            return Err(ureq::Error::TooManyRedirects.to_string());
        }
        let location = response
            .headers()
            .get(header::LOCATION)
            .ok_or("redirect has no Location header")?
            .to_str()
            .map_err(|e| e.to_string())?;
        let base = Url::parse(&url).map_err(|e| e.to_string())?;
        let mut next = base.join(location).map_err(|e| e.to_string())?;
        if next.origin() != base.origin() {
            bearer = None;
        }
        next.set_fragment(None);
        url = Cow::Owned(next.into());
        remaining -= 1;
    };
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
