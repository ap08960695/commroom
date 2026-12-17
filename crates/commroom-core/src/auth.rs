//! Native PKCE sign-in (RFC 8252 loopback), wire-compatible with the gateway broker.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use rand::RngCore;
use sha2::{Digest, Sha256};
use url::Url;

/// 43-char base64url token (32 random bytes): valid verifier and state.
pub fn random_token() -> String {
    let mut b = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut b);
    B64.encode(b)
}

pub fn challenge(verifier: &str) -> String {
    B64.encode(Sha256::digest(verifier.as_bytes()))
}

/// `/auth/native/authorize` URL for a loopback redirect on `port`.
pub fn authorize_url(base: &Url, port: u16, state: &str, challenge: &str) -> Url {
    let mut u = base.join("/auth/native/authorize").expect("static path");
    u.query_pairs_mut()
        .append_pair("redirect_uri", &format!("http://127.0.0.1:{port}/callback"))
        .append_pair("state", state)
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256");
    u
}

/// Extract the single `code` from the callback request target, checking `state`.
pub fn parse_callback(target: &str, state: &str) -> Option<String> {
    let u = Url::parse(&format!("http://127.0.0.1{target}")).ok()?;
    if u.path() != "/callback" {
        return None;
    }
    let (mut code, mut st, mut n) = (None, None, 0);
    for (k, v) in u.query_pairs() {
        n += 1;
        match &*k {
            "code" if code.is_none() => code = Some(v.into_owned()),
            "state" if st.is_none() => st = Some(v.into_owned()),
            _ => return None,
        }
    }
    let code = code?;
    let ok = n == 2 && st.as_deref() == Some(state) && !code.is_empty() && code.len() <= 512
        && code.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_');
    ok.then_some(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rfc7636_vector() {
        // RFC 7636 appendix B
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!(random_token().len(), 43);
    }
    #[test]
    fn callback_rules() {
        assert_eq!(parse_callback("/callback?code=abc_1&state=S", "S").as_deref(), Some("abc_1"));
        assert!(parse_callback("/callback?code=abc&state=X", "S").is_none());
        assert!(parse_callback("/callback?code=a&code=b&state=S", "S").is_none());
        assert!(parse_callback("/callback?code=a&state=S&x=1", "S").is_none());
        assert!(parse_callback("/other?code=a&state=S", "S").is_none());
    }
    #[test]
    fn url_is_canonical_loopback() {
        let u = authorize_url(&Url::parse("https://gw.example").unwrap(), 5123, "S", "C");
        assert!(u.as_str().contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A5123%2Fcallback"));
    }
}
