use commroom_core::store::{CredentialStore, Mark, Saved};
use commroom_core::{signin, Error, Event, Grant, Manager, MemoryStore};
use commroom_core::testutil::{all_features, Fake};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::timeout;

fn grant(at: &str, rt: &str) -> Grant {
    serde_json::from_value(json!({"access_token": at, "refresh_token": rt, "expires_at": 0, "provider": "p", "user_id": "u1"})).unwrap()
}

async fn next(rx: &mut UnboundedReceiver<Event>) -> Event {
    timeout(Duration::from_secs(10), rx.recv()).await.expect("event in time").expect("stream open")
}
async fn until(rx: &mut UnboundedReceiver<Event>, want: Event) {
    while next(rx).await != want {}
}
async fn gw(rx: &mut UnboundedReceiver<Event>) -> (String, String) {
    loop {
        if let Event::Gateway { session_id, kind, .. } = next(rx).await {
            return (session_id, kind);
        }
    }
}

/// A "browser" that completes the authorize redirect with a good code.
fn browser(u: url::Url) {
    let q: std::collections::HashMap<_, _> = u.query_pairs().into_owned().collect();
    let (redirect, state) = (url::Url::parse(&q["redirect_uri"]).unwrap(), q["state"].clone());
    tokio::spawn(async move {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", redirect.port().unwrap())).await.unwrap();
        s.write_all(format!("GET /callback?code=goodcode&state={state} HTTP/1.1\r\nhost: x\r\n\r\n").as_bytes()).await.unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out).await;
    });
}

fn manager(store: Arc<MemoryStore>) -> Manager {
    Manager::new(store, browser)
}

#[tokio::test]
async fn sign_in_rooms_messages_send_and_events() {
    let f = Fake::start().await;
    let store = Arc::new(MemoryStore::new());
    let m = manager(store.clone());
    let mut ev = m.events().unwrap();
    assert!(m.events().is_none(), "one stream");
    assert_eq!(m.rooms().await.unwrap_err(), Error::SessionExpired, "not signed in");
    m.sign_in(&f.origin()).await.unwrap();
    let saved = store.load().unwrap().unwrap();
    assert_eq!((saved.origin.as_str(), saved.grant.refresh_token.as_str()), (f.origin().as_str(), "rt1"));

    let rooms = m.rooms().await.unwrap();
    assert_eq!((rooms[0].title.as_str(), rooms[0].role.as_str()), ("Deploy check", "Release Captain"));
    let msgs = m.messages("s1").await.unwrap(); // follows the room as well
    assert_eq!((msgs[0].text.as_str(), msgs[1].text.as_str()), ("hi", "hello\n[attachment]"));
    until(&mut ev, Event::Resync { session_id: "s1".into() }).await;

    f.push_event("s1", "message.start");
    assert_eq!(gw(&mut ev).await, ("s1".into(), "message.start".into()));
    let r = m.send("s1", "hello").await.unwrap();
    assert!(!r.queued);
    let p = f.st.lock().unwrap().prompts[0].clone();
    assert_eq!((p["session_id"].clone(), p["profile"].clone()), (json!("rt-s1"), json!("release-captain")));
    // the watermark was written to the store's seq file
    f.push_event("s1", "message.complete");
    assert_eq!(gw(&mut ev).await.1, "message.complete");
    assert_eq!(store.load_seqs().unwrap().get("s1"), Some(&Mark { epoch: "epoch-1".into(), seq: 2 }));
}

#[tokio::test]
async fn restore_from_store_and_dead_session() {
    let f = Fake::start().await;
    let store = Arc::new(MemoryStore::new());
    let m = manager(store.clone());
    assert!(!m.restore().await.unwrap(), "nothing stored");

    // stored access token is stale: the first read refreshes it and persists the new grant
    store.save(&Saved { origin: f.origin(), grant: grant("stale", "rt1") }).unwrap();
    assert!(m.restore().await.unwrap());
    assert_eq!(m.rooms().await.unwrap().len(), 2);
    assert_eq!(store.load().unwrap().unwrap().grant.access_token, "at2");
    assert_eq!(store.load().unwrap().unwrap().grant.refresh_token, "rt2");

    // expired access token is refreshed during restore itself
    store.save(&Saved { origin: f.origin(), grant: Grant { expires_at: 1, ..grant("old", "rt2") } }).unwrap();
    let m2 = manager(store.clone());
    assert!(m2.restore().await.unwrap());
    assert!(store.load().unwrap().unwrap().grant.expires_at > signin::now_secs());

    // dead refresh token: error, and the stored grant is dropped
    store.save(&Saved { origin: f.origin(), grant: Grant { expires_at: 1, ..grant("old", "expired") } }).unwrap();
    let m3 = manager(store.clone());
    assert_eq!(m3.restore().await.unwrap_err(), Error::SessionExpired);
    assert!(store.load().unwrap().is_none());
}

#[tokio::test]
async fn live_survives_a_revoked_token_with_one_event_stream() {
    let f = Fake::start().await;
    let store = Arc::new(MemoryStore::new());
    let m = manager(store.clone());
    let mut ev = m.events().unwrap();
    m.sign_in(&f.origin()).await.unwrap();
    m.rooms().await.unwrap();
    m.messages("s1").await.unwrap();
    until(&mut ev, Event::Resync { session_id: "s1".into() }).await; // attached

    // gateway revokes the access token and cuts the socket: ticket 401 -> refresh -> reconnect
    f.revoke("at1");
    f.drop_connections();
    until(&mut ev, Event::Disconnected).await;
    until(&mut ev, Event::Connected).await; // known watermark: replayed, no Resync needed
    assert_eq!(store.load().unwrap().unwrap().grant.access_token, "at2", "refreshed grant persisted");
    f.push_event("s1", "message.delta");
    assert_eq!(gw(&mut ev).await, ("s1".into(), "message.delta".into()), "same stream, room still followed");
    assert_eq!(f.st.lock().unwrap().refresh_bodies.len(), 1);
}

#[tokio::test]
async fn dead_session_ends_with_auth_expired_and_clears_the_store() {
    let f = Fake::start().await;
    let store = Arc::new(MemoryStore::new());
    let m = manager(store.clone());
    let mut ev = m.events().unwrap();
    m.sign_in(&f.origin()).await.unwrap();
    until(&mut ev, Event::Connected).await;
    f.st.lock().unwrap().refresh_dead = true;
    f.revoke("at1");
    f.drop_connections();
    until(&mut ev, Event::AuthExpired).await;
    assert!(store.load().unwrap().is_none());
    assert!(!m.is_signed_in());
    assert_eq!(m.send("s1", "x").await.unwrap_err(), Error::SessionExpired);
}

#[tokio::test]
async fn bots_are_role_labels_of_the_rooms() {
    let f = Fake::start().await;
    let m = manager(Arc::new(MemoryStore::new()));
    assert!(m.bots().is_empty());
    m.sign_in(&f.origin()).await.unwrap();
    m.rooms().await.unwrap();
    let bots = m.bots();
    let roles: Vec<_> = bots.iter().map(|b| (b.role.as_str(), b.room_ids.clone())).collect();
    // s1 has activity (100.5) and sorts before the role-less room s2
    assert_eq!(roles, vec![("Release Captain", vec!["s1".to_string()]), ("General", vec!["s2".to_string()])]);
    assert!(bots.iter().all(|b| !b.role.contains('-')), "no raw profile ids");
}

#[tokio::test]
async fn jobs_from_pocket_work_and_results() {
    let f = Fake::start().await;
    let m = manager(Arc::new(MemoryStore::new()));
    let mut ev = m.events().unwrap();
    m.sign_in(&f.origin()).await.unwrap();
    m.rooms().await.unwrap();
    until(&mut ev, Event::Connected).await;
    // gateway without features: empty, not an error
    let none = m.jobs("s1").await.unwrap();
    assert!(!none.supported && none.jobs.is_empty() && none.files.is_empty());

    f.st.lock().unwrap().features = Some(all_features());
    f.restart(); // new socket sees the features in gateway.ready
    until(&mut ev, Event::Disconnected).await;
    until(&mut ev, Event::Connected).await;
    let j = m.jobs("s1").await.unwrap();
    assert!(j.supported);
    assert_eq!(j.jobs.len(), 1);
    let job = &j.jobs[0];
    assert_eq!((job.id.as_str(), job.title.as_str(), job.status.as_str(), job.assignee.as_deref(), job.room_id.as_str()), ("t-1", "Trace flaky test", "done", Some("Bot"), "s1"));
    assert_eq!(j.files.len(), 1);
    assert_eq!(j.files[0].room_id, "s1");
    assert!(!j.files[0].name.is_empty());
}

#[tokio::test]
async fn failed_send_returns_the_draft() {
    let f = Fake::start().await;
    let m = manager(Arc::new(MemoryStore::new()));
    let mut ev = m.events().unwrap();
    m.sign_in(&f.origin()).await.unwrap();
    m.rooms().await.unwrap();
    until(&mut ev, Event::Connected).await;
    assert!(m.send_draft("s1", "ok".into()).await.is_ok());

    f.st.lock().unwrap().prompt_error = Some(4090); // refused before queueing
    let e = m.send_draft("s1", "my draft".into()).await.unwrap_err();
    assert_eq!(e.text, "my draft");
    assert!(e.can_restore());

    f.st.lock().unwrap().prompt_error = Some(5000); // gateway failed after taking it: unknown
    let e = m.send_draft("s1", "again".into()).await.unwrap_err();
    assert_eq!((e.text.as_str(), e.error.clone()), ("again", Error::UnknownOutcome));
    assert!(!e.can_restore(), "do not invite a double send");

    m.sign_out().unwrap();
    let e = m.send_draft("s1", "later".into()).await.unwrap_err();
    assert_eq!((e.text.as_str(), e.can_restore()), ("later", true), "signed out: nothing was sent");
}

#[tokio::test]
async fn one_manager_is_shared_by_reference_between_tasks() {
    let f = Fake::start().await;
    let m = Arc::new(manager(Arc::new(MemoryStore::new())));
    m.sign_in(&f.origin()).await.unwrap();
    let (a, b) = (m.clone(), m.clone());
    let (ra, rb) = tokio::join!(tokio::spawn(async move { a.rooms().await.unwrap().len() }), tokio::spawn(async move { b.messages("s1").await.unwrap().len() }));
    assert_eq!((ra.unwrap(), rb.unwrap()), (2, 2));
}
