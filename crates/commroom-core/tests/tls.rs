//! Private-CA trust: REST + live socket over https with a CA made at test time (openssl CLI; tests that
//! need it skip when it is missing). PEM validation tests need nothing.
use commroom_core::testutil::{Fake, TestCa};
use commroom_core::{http::Http, rpc::{self, Rpc}, Client, Error, Grant, TlsConfig};
use serde_json::json;
use std::time::Duration;
use tokio::time::timeout;

fn grant() -> Grant {
    serde_json::from_value(json!({"access_token": "at1", "refresh_token": "rt1", "expires_at": 0, "provider": "p", "user_id": "u1"})).unwrap()
}

fn ca(name: &str) -> Option<TestCa> {
    let c = TestCa::generate(name);
    if c.is_none() {
        eprintln!("SKIPPED: openssl CLI not available, cannot make a test CA");
    }
    c
}

fn tmp(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("commroom-tlstest-{}-{name}", std::process::id()))
}

fn is_tls(e: &Error) -> bool {
    matches!(e, Error::Tls(m) if m.contains("not trusted"))
}

#[tokio::test]
async fn private_ca_is_trusted_for_rest_and_live_socket() {
    let Some(ca) = ca("ok") else { return };
    let f = Fake::start_tls(&ca).await;
    assert!(f.origin().starts_with("https://127.0.0.1:"));
    let tls = TlsConfig::from_pem_file(&ca.ca_pem_path).unwrap();

    let h = Http::with_tls(&f.origin(), &tls).unwrap();
    assert_eq!(h.get("/api/auth/me", Some("at1")).await.unwrap()["user_id"], "u1");
    let (rpc, mut notes) = Rpc::connect(&h, "at1").await.unwrap(); // ticket over https, then wss
    let ready = timeout(Duration::from_secs(5), notes.recv()).await.unwrap().unwrap();
    assert_eq!(ready["params"]["payload"]["replay_epoch"], "epoch-1");
    assert_eq!(rpc.call("gateway.ping", json!({}), false).await.unwrap()["ok"], true);

    // the same through the public client
    let c = Client::with_tls(&f.origin(), grant(), &tls).unwrap();
    assert!(c.sessions(None, 10).await.is_ok());
}

#[tokio::test]
async fn without_the_ca_or_with_another_ca_verification_still_fails() {
    let (Some(ca), Some(other)) = (ca("a"), ca("b")) else { return };
    let f = Fake::start_tls(&ca).await;
    let good_tls = TlsConfig::from_pem_file(&ca.ca_pem_path).unwrap();
    let wrong_tls = TlsConfig::from_pem_file(&other.ca_pem_path).unwrap();
    let good = Http::with_tls(&f.origin(), &good_tls).unwrap();

    // no extra CA: public roots only
    let plain = Http::new(&f.origin()).unwrap();
    assert!(is_tls(&plain.get("/api/auth/me", Some("at1")).await.unwrap_err()));
    // a different private CA
    let wrong = Http::with_tls(&f.origin(), &wrong_tls).unwrap();
    assert!(is_tls(&wrong.get("/api/auth/me", Some("at1")).await.unwrap_err()));

    // websocket side with a valid ticket (taken over the trusted client)
    let t = rpc::ticket(&good, "at1").await.unwrap();
    let url = rpc::ws_url(good.base()).unwrap();
    assert!(is_tls(&Rpc::connect_url(&url, &t).await.err().unwrap()));
    assert!(is_tls(&Rpc::connect_url_with_tls(&url, &t, &wrong_tls).await.err().unwrap()));
    // the right CA still gets in with that same (never used) ticket
    assert!(Rpc::connect_url_with_tls(&url, &t, &good_tls).await.is_ok());
}

#[test]
fn extra_ca_never_relaxes_the_origin_rules() {
    let Some(ca) = ca("rules") else { return };
    let tls = TlsConfig::from_pem_file(&ca.ca_pem_path).unwrap();
    assert_eq!(Http::with_tls("http://gw.example", &tls).err(), Some(Error::Insecure));
    assert!(Http::with_tls("http://127.0.0.1:1", &tls).is_ok());
    assert!(Http::with_tls("https://gw.example", &tls).is_ok());
}

#[test]
fn pem_validation_is_plain_english_and_pathless() {
    let dir = tmp("pem");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let write = |n: &str, c: &[u8]| { let p = dir.join(n); std::fs::write(&p, c).unwrap(); p };
    let msg = |p: &std::path::Path| match TlsConfig::from_pem_file(p) { Err(Error::Tls(m)) => m, r => panic!("expected Tls error, got {r:?}") };

    assert!(msg(&dir.join("missing.pem")).contains("could not be read"));
    assert!(msg(&dir).contains("not a file"));
    assert!(msg(&write("empty.pem", b"")).contains("no certificate"));
    assert!(msg(&write("text.pem", b"hello, not a certificate\n")).contains("no certificate"));
    assert!(msg(&write("bad.pem", b"-----BEGIN CERTIFICATE-----\n!!!notbase64!!!\n-----END CERTIFICATE-----\n")).contains("damaged"));
    // well-formed PEM whose body is not an X.509 certificate cannot be a trust anchor
    assert!(msg(&write("junk.pem", b"-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n")).contains("cannot use"));
    assert!(msg(&write("big.pem", &vec![b'a'; 300 * 1024])).contains("too large"));
    for n in ["missing.pem", "empty.pem", "bad.pem"] {
        let m = msg(&dir.join(n));
        assert!(!m.contains("commroom-tlstest") && !m.contains('/'));
    }
    if let Some(ca) = ca("pemok") {
        let pem = std::fs::read(&ca.ca_pem_path).unwrap();
        assert!(TlsConfig::from_pem(&pem).unwrap().has_extra_ca());
        let two = [pem.clone(), pem].concat(); // a bundle of several certificates
        assert!(TlsConfig::from_pem(&two).is_ok());
        let key = std::fs::read(ca.dir.join("ca.key")).unwrap(); // a private key file is not a certificate bundle
        assert!(TlsConfig::from_pem(&key).is_err());
    }
    let _ = std::fs::remove_dir_all(&dir);
}
