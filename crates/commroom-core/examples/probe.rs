//! Unauthenticated gateway reachability probe: `probe <https-origin> [ca.pem]`.
//! Prints provider names and whether native sign-in is offered. Sends no credentials.
use commroom_core::{http::Http, tls::TlsConfig};
#[tokio::main]
async fn main() {
    let mut a = std::env::args().skip(1);
    let origin = a.next().expect("origin");
    let tls = match a.next() {
        Some(p) => TlsConfig::from_pem_file(std::path::Path::new(&p)).expect("ca"),
        None => TlsConfig::default(),
    };
    let http = Http::with_tls(&origin, &tls).expect("client");
    match http.get("/api/auth/providers", None).await {
        Ok(v) => {
            let names: Vec<&str> = v["providers"].as_array().map(|p| p.iter().filter_map(|x| x["name"].as_str()).collect()).unwrap_or_default();
            println!("OK providers={names:?} native_strict_refresh={}", v["native_strict_refresh"]);
        }
        Err(e) => println!("ERR {e:?}"),
    }
}
