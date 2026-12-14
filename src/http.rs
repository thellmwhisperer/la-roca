//! In-process HTTPS client (ureq with rustls). Honours `SSL_CERT_FILE` as the
//! only trust anchors, like `curl --cacert`.
use std::fmt;
use std::io::Read;
use std::time::{Duration, Instant};
use ureq::http::{self, header};
use ureq::tls::{Certificate, PemItem, RootCerts, TlsConfig, parse_pem};
use url::Url;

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
    pub no_proxy: bool,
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
            no_proxy: false,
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

#[cfg(unix)]
fn unix_http_proxy(
    inherited: Option<&ureq::Proxy>,
    uri: &http::Uri,
) -> Result<Option<ureq::Proxy>, Error> {
    if inherited.is_some_and(|proxy| proxy.is_no_proxy(uri)) {
        return Ok(None);
    }
    // On Unix, curl's HTTP downloads use lowercase http_proxy or ALL_PROXY.
    let Some(value) = ["http_proxy", "all_proxy", "ALL_PROXY"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let proxy = ureq::Proxy::new(&value).map_err(|e| e.to_string())?;
    if let Some(inherited) = inherited.filter(|p| p.uri() == proxy.uri()) {
        return Ok(Some(inherited.clone()));
    }
    if !matches!(
        proxy.protocol(),
        ureq::ProxyProtocol::Http | ureq::ProxyProtocol::Https
    ) {
        return Err("unsupported HTTP proxy protocol".to_owned().into());
    }
    Ok(Some(proxy))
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
    let mut config = ureq::Agent::config_builder()
        .https_only(req.https_only)
        .max_redirects(0)
        .http_status_as_error(false);
    if req.no_proxy {
        config = config.proxy(None);
    }
    let agent = config.build().new_agent();
    let mut tls = None;
    let mut url = Url::parse(req.url).map_err(|e| e.to_string())?;
    url.set_fragment(None);
    let mut bearer = req.bearer.map(|token| format!("Bearer {token}"));
    let mut remaining = req.redirects;
    let start = Instant::now();
    let response = loop {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!("unsupported URL scheme: {}", url.scheme()).into());
        }
        let mut request = http::Request::builder().uri(url.as_str());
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
        #[cfg(unix)]
        let http_proxy = if !req.no_proxy && url.scheme() == "http" {
            Some(unix_http_proxy(agent.config().proxy(), request.uri())?)
        } else {
            None
        };
        let mut config = agent
            .configure_request(request)
            .timeout_global(req.timeout.map(|t| t.saturating_sub(start.elapsed())));
        #[cfg(unix)]
        if let Some(proxy) = http_proxy {
            config = config.proxy(proxy);
        }
        if url.scheme() == "https"
            && let Some(path) = &req.ca
        {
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
        if req.redirects == 0 || !response.status().is_redirection() {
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
    let body = response.into_body();
    if let Some(limit) = req.max_bytes {
        let too_large = || Error::Other(format!("response is larger than {limit} bytes"));
        if body.content_length().is_some_and(|length| length > limit) {
            return Err(too_large());
        }
        let mut reader = body.into_reader();
        let copied =
            std::io::copy(&mut (&mut reader).take(limit), out).map_err(|e| e.to_string())?;
        if copied == limit
            && std::io::copy(&mut reader.take(1), &mut std::io::sink())
                .map_err(|e| e.to_string())?
                != 0
        {
            return Err(too_large());
        }
    } else {
        std::io::copy(&mut body.into_reader(), out).map_err(|e| e.to_string())?;
    }
    Ok(status)
}
