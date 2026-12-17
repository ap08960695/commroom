//! Live RPC probe: `rpcprobe <origin> <ca.pem> <token-file> [method [json-params]]...`.
//! Reads the access token from a JSON file (`access_token`); never prints it.
//! Prints gateway.ready features, then the shape of each call's result.
use commroom_core::{http::Http, rpc::Rpc, tls::TlsConfig};
use serde_json::Value;
fn shape(v: &Value) -> String {
    match v {
        Value::Object(m) => format!("{{{}}}", m.iter().map(|(k, x)| format!("{k}:{}", match x { Value::Array(a) => if a.len()<=24 && a.iter().all(|y| y.is_string()) { x.to_string() } else { format!("[{}]", a.len()) }, Value::Object(_) => "{..}".into(), o => o.to_string().chars().take(40).collect() })).collect::<Vec<_>>().join(", ")),
        Value::Array(a) => format!("[{}] first={}", a.len(), a.first().map(shape).unwrap_or_default()),
        o => o.to_string().chars().take(80).collect(),
    }
}
#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let tls = TlsConfig::from_pem_file(std::path::Path::new(&a[1])).expect("ca");
    let http = Http::with_tls(&a[0], &tls).expect("client");
    let tok: Value = serde_json::from_str(&std::fs::read_to_string(&a[2]).unwrap()).unwrap();
    let (rpc, mut notes) = Rpc::connect(&http, tok["access_token"].as_str().unwrap()).await.expect("connect");
    if let Some(n) = notes.recv().await {
        let pay = &n["params"]["payload"];
        println!("READY features={}", pay["features"]);
        let keys: Vec<String> = pay.as_object().map(|o| o.iter().filter(|(k, _)| *k != "skin" && *k != "features").map(|(k, v)| format!("{k}={}", v.to_string().chars().take(40).collect::<String>())).collect()).unwrap_or_default();
        println!("READY other={}", keys.join(" "));
    }
    let mut i = 3;
    while i < a.len() {
        let m = &a[i];
        let p: Value = a.get(i + 1).filter(|s| s.starts_with('{')).map(|s| { i += 1; serde_json::from_str(s).unwrap() }).unwrap_or(Value::Object(Default::default()));
        match rpc.call(m, p, false).await {
            Ok(v) => if std::env::var_os("RAW").is_some() { println!("OK  {m} {v}") } else { println!("OK  {m} {}", shape(&v).chars().take(600).collect::<String>()) },
            Err(e) => println!("ERR {m} {e}"),
        }
        i += 1;
    }
}
