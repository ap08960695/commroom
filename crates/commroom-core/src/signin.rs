//! Native sign-in flow: loopback listener, token exchange, refresh, identity verify.
use crate::auth::{authorize_url, challenge, parse_callback, random_token};
use crate::error::{Error, Result};
use crate::http::Http;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use url::Url;

/// Bearer grant. `expires_at` is seconds since epoch (0 = unknown, never proactively refreshed).
#[derive(Clone, Serialize, Deserialize)]
pub struct Grant {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub expires_at: u64,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub user_id: String,
}

impl std::fmt::Debug for Grant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Grant(<redacted>)")
    }
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Refresh this long before `expires_at`.
pub const REFRESH_MARGIN: u64 = 60;

impl Grant {
    /// True when the access token is expired or about to be.
    pub fn stale(&self) -> bool {
        self.expires_at != 0 && now_secs() + REFRESH_MARGIN >= self.expires_at
    }

    /// Strict native token/refresh body (as the Pocket client reads it): Bearer, numeric `expires_at`
    /// in the future, non-empty access token, provider and user id. Empty `refresh_token` is allowed.
    pub fn from_wire(v: &Value) -> Result<Grant> {
        let bad = || Error::Json("bad grant".into());
        let text = |k: &str| v.get(k).and_then(Value::as_str).ok_or_else(bad);
        if text("token_type")? != "Bearer" {
            return Err(bad());
        }
        let exp = v.get("expires_at").and_then(Value::as_f64).filter(|e| *e > 0.0).ok_or_else(bad)? as u64;
        let g = Grant {
            access_token: text("access_token")?.to_owned(),
            refresh_token: text("refresh_token")?.to_owned(),
            expires_at: exp,
            provider: text("provider")?.to_owned(),
            user_id: text("user_id")?.to_owned(),
        };
        if g.access_token.is_empty() || g.provider.is_empty() || g.user_id.is_empty() {
            return Err(bad());
        }
        if exp <= now_secs() {
            return Err(Error::SignIn("grant already expired".into()));
        }
        Ok(g)
    }
}

/// One-shot listener on 127.0.0.1:<ephemeral> for the browser redirect.
pub struct Loopback(TcpListener);

impl Loopback {
    pub async fn bind() -> Result<Self> {
        TcpListener::bind("127.0.0.1:0").await.map(Self).map_err(|e| Error::SignIn(e.to_string()))
    }

    pub fn port(&self) -> u16 {
        self.0.local_addr().map(|a| a.port()).unwrap_or(0)
    }

    /// Serve connections one at a time until a valid callback (right state) arrives.
    pub async fn wait_code(&self, state: &str) -> Result<String> {
        loop {
            let (mut s, _) = self.0.accept().await.map_err(|e| Error::SignIn(e.to_string()))?;
            let target = timeout(Duration::from_secs(5), request_target(&mut s)).await.ok().flatten();
            let code = target.as_deref().and_then(|t| parse_callback(t, state));
            let (status, body) = if code.is_some() {
                ("200 OK", "Signed in. You can close this tab.")
            } else {
                ("404 Not Found", "Not found.")
            };
            let resp = format!("HTTP/1.1 {status}\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            let _ = s.write_all(resp.as_bytes()).await;
            let _ = s.shutdown().await;
            if let Some(c) = code {
                return Ok(c);
            }
        }
    }
}

/// Request target of a `GET` request line (max 8 KiB read).
async fn request_target(s: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buf.windows(2).any(|w| w == b"\r\n") && buf.len() < 8192 {
        let n = s.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let line = std::str::from_utf8(&buf).ok()?.lines().next()?;
    let mut it = line.split(' ');
    (it.next()? == "GET").then(|| it.next().map(str::to_owned))?
}

/// Full interactive sign-in. `open` receives the authorize URL (caller opens the system browser).
pub async fn sign_in(http: &Http, open: impl FnOnce(Url), wait: Duration) -> Result<Grant> {
    let lb = Loopback::bind().await?;
    let (verifier, state) = (random_token(), random_token());
    open(authorize_url(http.base(), lb.port(), &state, &challenge(&verifier)));
    let code = timeout(wait, lb.wait_code(&state)).await.map_err(|_| Error::Timeout)??;
    let v = match http.post("/auth/native/token", &json!({"code": code, "code_verifier": verifier}), None).await {
        Err(Error::Status { status: 400 | 401 | 403, .. }) => return Err(Error::SignIn("code rejected".into())),
        r => r?,
    };
    let g = Grant::from_wire(&v)?;
    if g.refresh_token.is_empty() {
        return Err(Error::SignIn("no refresh token".into()));
    }
    verify(http, &g).await?;
    Ok(g)
}

/// Strip spaces/dashes from a typed pairing code; `None` unless exactly 9 digits.
pub fn clean_code(raw: &str) -> Option<String> {
    let c: String = raw.chars().filter(|c| !matches!(c, ' ' | '-' | '\u{2013}')).collect();
    (c.len() == 9 && c.bytes().all(|b| b.is_ascii_digit())).then_some(c)
}

/// Device pairing: the owner mints a one-time code on the host (`hermes pair new`) and types it here.
/// Any server failure is a generic 401 (429 = global limit); the grant is the same as native sign-in.
pub async fn redeem(http: &Http, raw_code: &str, client_name: &str) -> Result<Grant> {
    let code = clean_code(raw_code).ok_or_else(|| Error::SignIn("code must be 9 digits".into()))?;
    let v = match http.post("/auth/pair/redeem", &json!({"code": code, "client_name": client_name}), None).await {
        Err(Error::Status { status: 401, .. }) => return Err(Error::SignIn("code rejected".into())),
        Err(Error::Status { status: 429, .. }) => return Err(Error::SignIn("too many attempts, wait a minute".into())),
        r => r?,
    };
    let g = Grant::from_wire(&v)?;
    if g.refresh_token.is_empty() {
        return Err(Error::SignIn("no refresh token".into()));
    }
    verify(http, &g).await?;
    Ok(g)
}

/// Refresh with strict provider. A 401 means the session is gone: sign in again.
pub async fn refresh(http: &Http, old: &Grant) -> Result<Grant> {
    if old.refresh_token.is_empty() {
        return Err(Error::SessionExpired);
    }
    let body = json!({"refresh_token": old.refresh_token, "provider": old.provider, "strict_provider": true});
    let v = match http.post("/auth/native/refresh", &body, None).await {
        Err(Error::Status { status: 401, .. }) => return Err(Error::SessionExpired),
        r => r?,
    };
    let mut g = Grant::from_wire(&v)?;
    // A rotated refresh token replaces the old one; an empty one keeps it. Identity must not change.
    if g.refresh_token.is_empty() {
        g.refresh_token = old.refresh_token.clone();
    }
    if g.provider != old.provider || g.user_id != old.user_id {
        return Err(Error::IdentityMismatch);
    }
    verify(http, &g).await?;
    Ok(g)
}

/// GET /api/auth/me must name the same user AND provider (the gateway always sends both).
pub async fn verify(http: &Http, g: &Grant) -> Result<()> {
    let me = http.get("/api/auth/me", Some(&g.access_token)).await?;
    let field = |k: &str| me.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
    if field("user_id") == Some(g.user_id.as_str()) && field("provider") == Some(g.provider.as_str()) {
        Ok(())
    } else {
        Err(Error::IdentityMismatch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grant_wire_rules() {
        let ok = json!({"access_token": "a", "refresh_token": "r", "token_type": "Bearer", "expires_at": now_secs() + 3600, "provider": "p", "user_id": "u"});
        let g = Grant::from_wire(&ok).unwrap();
        assert!(!g.stale());
        let mut soon = g.clone();
        soon.expires_at = now_secs() + 30;
        assert!(soon.stale(), "inside the refresh margin");
        soon.expires_at = 0;
        assert!(!soon.stale(), "0 = unknown");
        for (k, v) in [("token_type", json!("mac")), ("expires_at", json!("5")), ("expires_at", json!(1)), ("provider", json!("")), ("user_id", json!(7))] {
            let mut b = ok.clone();
            b[k] = v;
            assert!(Grant::from_wire(&b).is_err(), "{k}");
        }
        let mut no_refresh = ok.clone();
        no_refresh["refresh_token"] = json!("");
        assert!(Grant::from_wire(&no_refresh).is_ok());
    }

    #[test]
    fn pairing_code_is_cleaned() {
        assert_eq!(clean_code("123-456-789").as_deref(), Some("123456789"));
        assert_eq!(clean_code(" 123 456 789 ").as_deref(), Some("123456789"));
        for bad in ["", "12345678", "1234567890", "12345678a", "١٢٣٤٥٦٧٨٩"] {
            assert!(clean_code(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn debug_hides_secrets() {
        let g = Grant { access_token: "sekret".into(), refresh_token: "r".into(), expires_at: 0, provider: "p".into(), user_id: "u".into() };
        assert!(!format!("{g:?}").contains("sekret"));
    }
}
