//! In-process HTTPS client (ureq with rustls). Honours `SSL_CERT_FILE` as the
//! only trust anchors, like `curl --cacert`. Proxy variables are honoured per protocol.
use std::fmt;
use std::io::Read;
use std::time::{Duration, Instant};
use ureq::http::{self, header};
use ureq::tls::{Certificate, PemItem, RootCerts, TlsConfig, parse_pem};
use ureq::{Proxy, ProxyProtocol};
use url::{Host, Url};

pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}
#[derive(Debug)]
pub enum Error {
    TooManyRedirects,
    Other(String),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyRedirects => f.write_str("too many redirects"),
            Self::Other(message) => f.write_str(message),
        }
    }
}
impl std::error::Error for Error {}
impl From<String> for Error {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}
pub struct Request<'a> {
    pub url: &'a str,
    pub accept: Option<&'a str>,
    pub bearer: Option<&'a str>,
    pub post: Option<&'a [u8]>,
    pub https_only: bool,
    pub bypass_loopback_proxy: bool,
    pub redirects: u32,
    pub max_bytes: Option<u64>,
    pub timeout: Option<Duration>,
    /// Trust anchors file; `get` fills it from `SSL_CERT_FILE`.
    pub ca: Option<std::ffi::OsString>,
}
impl<'a> Request<'a> {
    pub fn get(url: &'a str, max_bytes: Option<u64>) -> Self {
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
fn proxy_for(uri: &http::Uri, env_proxy: Option<&Proxy>) -> Option<Proxy> {
    if env_proxy.is_some_and(|proxy| proxy.is_no_proxy(uri)) {
        return None;
    }
    let names = match uri.scheme_str() {
        Some("http") => ["http_proxy", "HTTP_PROXY"],
        Some("https") => ["https_proxy", "HTTPS_PROXY"],
        _ => return None,
    };
    names
        .into_iter()
        .chain(["all_proxy", "ALL_PROXY"])
        .filter_map(|name| std::env::var(name).ok())
        .filter_map(|value| Proxy::new(&value).ok())
        .find(|proxy| matches!(proxy.protocol(), ProxyProtocol::Http | ProxyProtocol::Https))
}
/// Fetch a URL, dropping `Authorization` when a redirect crosses origins.
pub fn fetch(req: &Request) -> Result<Response, Error> {
    let mut body = Vec::new();
    let status = fetch_to(req, &mut body)?;
    Ok(Response { status, body })
}
/// Like `fetch`, but streams a 2xx body into `out`; any other body is
/// discarded. Returns the status.
pub fn fetch_to(req: &Request, out: &mut dyn std::io::Write) -> Result<u16, Error> {
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let _ = provider.install_default();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .https_only(req.https_only)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .build()
        .into();
    let env_proxy = Proxy::try_from_env();
    let mut tls = None;
    let mut url = Url::parse(req.url).map_err(|e| e.to_string())?;
    url.set_fragment(None);
    let mut bearer = req.bearer.map(|token| format!("Bearer {token}"));
    let mut remaining = req.redirects;
    let start = Instant::now();
    let response = loop {
        let uri: http::Uri = url
            .as_str()
            .parse()
            .map_err(|e: http::uri::InvalidUri| e.to_string())?;
        let loopback = match url.host() {
            Some(Host::Domain("localhost" | "localhost.")) => true,
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => {
                ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback())
            }
            _ => false,
        };
        let proxy = if req.bypass_loopback_proxy && loopback {
            None
        } else {
            proxy_for(&uri, env_proxy.as_ref())
        };
        let encrypted = url.scheme() == "https"
            || proxy
                .as_ref()
                .is_some_and(|p| p.protocol() == ProxyProtocol::Https);
        let mut request = http::Request::builder().uri(uri);
        if let Some(accept) = req.accept {
            request = request.header(header::ACCEPT, accept);
        }
        if let Some(auth) = &bearer {
            request = request.header(header::AUTHORIZATION, auth.as_str());
        }
        if req.post.is_some() {
            request = request
                .method(http::Method::POST)
                .header(header::CONTENT_TYPE, "application/json");
        }
        let request = request.body(()).map_err(|e| e.to_string())?;
        let mut config = agent
            .configure_request(request)
            .proxy(proxy)
            .timeout_global(req.timeout.map(|t| t.saturating_sub(start.elapsed())));
        if encrypted && let Some(path) = &req.ca {
            if tls.is_none() {
                tls = Some(
                    TlsConfig::builder()
                        .root_certs(RootCerts::new_with_certs(&certificates(path)?))
                        .build(),
                );
            }
            config = config.tls_config(tls.as_ref().unwrap().clone());
        }
        let request = config.build();
        let response = match req.post {
            Some(body) => agent.run(request.map(|()| body)),
            None => agent.run(request),
        }
        .map_err(|e| e.to_string())?;
        if req.redirects == 0 || req.post.is_some() || !response.status().is_redirection() {
            break response;
        }
        let location = response
            .headers()
            .get(header::LOCATION)
            .ok_or_else(|| "redirect has no Location header".to_owned())?
            .to_str()
            .map_err(|e| e.to_string())?;
        let mut next = url.join(location).map_err(|e| e.to_string())?;
        if remaining == 0 {
            return Err(Error::TooManyRedirects);
        }
        if next.origin() != url.origin() {
            bearer = None;
        }
        next.set_fragment(None);
        url = next;
        remaining -= 1;
    };
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Ok(status);
    }
    let mut body = response.into_body().into_reader();
    if let Some(limit) = req.max_bytes {
        let copied = std::io::copy(&mut body.take(limit.saturating_add(1)), out)
            .map_err(|e| e.to_string())?;
        if copied > limit {
            return Err(format!("response is larger than {limit} bytes").into());
        }
    } else {
        std::io::copy(&mut body, out).map_err(|e| e.to_string())?;
    }
    Ok(status)
}
