//! Dev probe: restore a grant from a token JSON file, follow rooms, print event kinds + room states (no text).
//! `evprobe <origin> <ca.pem> <token-file> [secs]`
use commroom_core::{store::{CredentialStore, MemoryStore, Saved}, Event, Grant, Manager, TlsConfig};
use std::sync::Arc;
#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&a[2]).unwrap()).unwrap();
    let store = Arc::new(MemoryStore::new());
    store.save(&Saved { origin: a[0].clone(), grant: Grant::from_wire(&v).unwrap() }).unwrap();
    let m = Manager::with_tls(store, |_| {}, TlsConfig::from_pem_file(std::path::Path::new(&a[1])).unwrap());
    let mut rx = m.events().unwrap();
    println!("restore={:?}", m.restore().await.map_err(|e| e.to_string()));
    let rooms = m.rooms().await.unwrap();
    for r in rooms.iter().take(8) { let _ = m.messages(&r.id).await; }
    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(a.get(3).and_then(|s| s.parse().ok()).unwrap_or(15));
    while let Ok(Some(e)) = tokio::time::timeout_at(end, rx.recv()).await {
        match &e { Event::Gateway { session_id, kind, seq, .. } => println!("EV {session_id} {kind} seq={seq:?} -> {:?}", m.room_state(session_id)), o => println!("EV {:?}", std::mem::discriminant(o)) }
    }
    for r in rooms.iter().take(8) { println!("STATE {} {:?}", r.id, m.room_state(&r.id)); }
}
