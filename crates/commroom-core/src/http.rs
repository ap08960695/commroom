//! Bounded JSON client for ONE origin: https (http only on loopback), no cookies, no redirects.
use crate::error::{Error, Result};
use crate::tls::TlsConfig;
use reqwest::redirect::Policy;
use serde_json::Value;
use std::time::Duration;
use url::{Host, Url};

pub const AUTH_LIMIT: usize = 64 * 1024;
pub const READ_LIMIT: usize = 2 * 1024 * 1024;
/// Chat export (`/api/sessions/{id}/export`) is streamed with no Content-Length and holds every message.
pub const EXPORT_LIMIT: usize = 64 * 1024 * 1024;

/// Reply size cap for `path` (query ignored).
fn limit_for(path: &str) -> usize {
    let p = path.split('?').next().unwrap_or(path);
    if p.starts_with("/auth/") || p.starts_with("/api/auth/") { return AUTH_LIMIT; }
    match p.strip_prefix("/api/sessions/").and_then(|r| r.strip_suffix("/export")) {
        Some(id) if !id.is_empty() && !id.contains('/') => EXPORT_LIMIT,
        _ => READ_LIMIT,
    }
}

pub(crate) fn is_loopback(u: &Url) -> bool {
    match u.host() {
        Some(Host::Ipv4(a)) => a.is_loopback(),
        Some(Host::Ipv6(a)) => a.is_loopback(),
        Some(Host::Domain(d)) => d == "localhost",
        None => false,
    }
}

#[derive(Clone)]
pub struct Http {
    c: reqwest::Client,
    base: Url,
    tls: TlsConfig,
}

impl Http {
    pub fn new(origin: &str) -> Result<Self> {
        Self::with_tls(origin, &TlsConfig::default())
    }

    /// `tls` adds trust anchors (private CA); it never turns verification off.
    pub fn with_tls(origin: &str, tls: &TlsConfig) -> Result<Self> {
        let base = Url::parse(origin).map_err(|e| Error::Url(e.to_string()))?;
        if !(base.scheme() == "https" || (base.scheme() == "http" && is_loopback(&base))) {
            return Err(Error::Insecure);
        }
        if base.path() != "/" || base.query().is_some() || base.fragment().is_some() || !base.username().is_empty() {
            return Err(Error::Url("origin only, no path/query/userinfo".into()));
        }
        let mut b = reqwest::Client::builder()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30));
        if is_loopback(&base) {
            b = b.no_proxy();
        }
        for der in tls.extra_ca() {
            let cert = reqwest::Certificate::from_der(der).map_err(|_| Error::Tls("The file has a certificate this app cannot use.".into()))?;
            b = b.add_root_certificate(cert);
        }
        let c = b.build().map_err(|e| Error::Net(e.without_url().to_string()))?;
        Ok(Self { c, base, tls: tls.clone() })
    }

    pub(crate) fn tls(&self) -> &TlsConfig {
        &self.tls
    }

    pub fn base(&self) -> &Url {
        &self.base
    }

    pub async fn get(&self, path: &str, bearer: Option<&str>) -> Result<Value> {
        self.send(self.c.get(self.url(path)?), path, bearer).await
    }

    pub async fn post(&self, path: &str, body: &Value, bearer: Option<&str>) -> Result<Value> {
        self.write(reqwest::Method::POST, path, Some(body), bearer).await
    }

    pub async fn patch(&self, path: &str, body: &Value, bearer: Option<&str>) -> Result<Value> {
        self.write(reqwest::Method::PATCH, path, Some(body), bearer).await
    }

    pub async fn put(&self, path: &str, body: &Value, bearer: Option<&str>) -> Result<Value> {
        self.write(reqwest::Method::PUT, path, Some(body), bearer).await
    }

    pub async fn delete(&self, path: &str, bearer: Option<&str>) -> Result<Value> {
        self.write(reqwest::Method::DELETE, path, None, bearer).await
    }

    async fn write(&self, m: reqwest::Method, path: &str, body: Option<&Value>, bearer: Option<&str>) -> Result<Value> {
        let mut rb = self.c.request(m, self.url(path)?);
        if let Some(b) = body {
            let bytes = serde_json::to_vec(b).map_err(|e| Error::Json(e.to_string()))?;
            if bytes.len() > AUTH_LIMIT {
                return Err(Error::TooLarge);
            }
            rb = rb.header("content-type", "application/json").body(bytes);
        }
        self.send(rb, path, bearer).await
    }

    fn url(&self, path: &str) -> Result<Url> {
        if !path.starts_with('/') || path.starts_with("//") {
            return Err(Error::Url("path must start with a single /".into()));
        }
        self.base.join(path).map_err(|e| Error::Url(e.to_string()))
    }

    async fn send(&self, rb: reqwest::RequestBuilder, path: &str, bearer: Option<&str>) -> Result<Value> {
        let net = |e: reqwest::Error| net_error(e);
        let rb = match bearer {
            Some(t) => rb.bearer_auth(t),
            None => rb,
        };
        let limit = limit_for(path);
        let mut resp = rb.send().await.map_err(net)?;
        if resp.content_length().is_some_and(|n| n > limit as u64) {
            return Err(Error::TooLarge);
        }
        let status = resp.status();
        let mut buf = Vec::new();
        while let Some(ch) = resp.chunk().await.map_err(net)? {
            if buf.len() + ch.len() > limit {
                return Err(Error::TooLarge);
            }
            buf.extend_from_slice(&ch);
        }
        let v: Value = if buf.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&buf).map_err(|e| if status.is_success() { Error::Json(e.to_string()) } else { Error::Status { status: status.as_u16(), code: None } })?
        };
        if !status.is_success() {
            // FastAPI refusals carry a short machine word in `detail` (e.g. `session_busy`); auth routes use `error`.
            let code = v.get("error").and_then(Value::as_str).or_else(|| v.get("detail").and_then(Value::as_str).filter(|d| d.len() <= 64 && d.bytes().all(|c| c.is_ascii_lowercase() || c == b'_'))).map(str::to_owned);
            return Err(Error::Status { status: status.as_u16(), code });
        }
        Ok(v)
    }
}

/// A failed certificate check is told apart from a plain network failure (the user fixes it differently).
fn net_error(e: reqwest::Error) -> Error {
    let mut src: Option<&dyn std::error::Error> = std::error::Error::source(&e);
    let mut chain: Vec<String> = vec![];
    while let Some(s) = src {
        chain.push(s.to_string());
        if s.to_string().to_lowercase().contains("certificate") {
            return Error::Tls("The gateway's certificate is not trusted. If it uses a private CA, add the CA file in Settings.".into());
        }
        src = s.source();
    }
    // The whole cause chain (e.g. "tcp connect error: No route to host (os error 65)"): it names no URL or secret.
    chain.insert(0, e.without_url().to_string());
    Error::Net(chain.join(": "))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_alone_gets_the_big_cap() {
        assert_eq!(limit_for("/api/sessions/r%201/export"), EXPORT_LIMIT);
        assert_eq!(limit_for("/api/sessions/r1/export?profile=writer"), EXPORT_LIMIT);
        assert_eq!(limit_for("/api/sessions//export"), READ_LIMIT);
        assert_eq!(limit_for("/api/sessions/a/b/export"), READ_LIMIT);
        assert_eq!(limit_for("/api/sessions/r1/messages"), READ_LIMIT);
        assert_eq!(limit_for("/api/big"), READ_LIMIT);
        assert_eq!(limit_for("/api/auth/me"), AUTH_LIMIT);
        assert_eq!(limit_for("/auth/x?y=/export"), AUTH_LIMIT);
    }

    #[test]
    fn origin_rules() {
        assert!(Http::new("https://gw.example").is_ok());
        assert!(Http::new("http://127.0.0.1:8080").is_ok());
        assert!(Http::new("http://[::1]:8080").is_ok());
        assert_eq!(Http::new("http://gw.example").err(), Some(Error::Insecure));
        assert_eq!(Http::new("http://127.0.0.1.example").err(), Some(Error::Insecure));
        assert!(matches!(Http::new("https://gw.example/x"), Err(Error::Url(_))));
        assert!(matches!(Http::new(&format!("https://u:p{}gw.example", '@')), Err(Error::Url(_))));
    }
}
