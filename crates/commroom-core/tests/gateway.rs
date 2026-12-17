use commroom_core::pocket::{BundlePrompt, PromptState};
use commroom_core::store::{Mark, Seqs};
use commroom_core::{http::Http, rpc::{self, Rpc}, signin, Client, Error, Event, Grant};
use commroom_core::testutil::{all_features, Fake};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::timeout;

fn grant_exp(at: &str, rt: &str, exp: u64) -> Grant {
    serde_json::from_value(json!({"access_token": at, "refresh_token": rt, "expires_at": exp, "provider": "p", "user_id": "u1"})).unwrap()
}
fn grant(at: &str, rt: &str) -> Grant {
    grant_exp(at, rt, 0)
}

async fn next(rx: &mut UnboundedReceiver<Event>) -> Event {
    timeout(Duration::from_secs(10), rx.recv()).await.expect("event in time").expect("stream open")
}

/// Next gateway event as (stored room, seq, kind); other events are skipped.
async fn next_gw(rx: &mut UnboundedReceiver<Event>) -> (String, u64, String) {
    loop {
        if let Event::Gateway { session_id, seq, kind, .. } = next(rx).await {
            return (session_id, seq.unwrap(), kind);
        }
    }
}

async fn until(rx: &mut UnboundedReceiver<Event>, want: Event) {
    while next(rx).await != want {}
}

async fn resync(rx: &mut UnboundedReceiver<Event>, room: &str) {
    until(rx, Event::Resync { session_id: room.into() }).await
}

#[tokio::test]
async fn http_is_bounded_and_never_redirects() {
    let f = Fake::start().await;
    let h = Http::new(&f.origin()).unwrap();
    assert_eq!(h.get("/api/auth/big", Some("at1")).await.unwrap_err(), Error::TooLarge); // 64 KiB auth cap
    assert_eq!(h.get("/api/big", Some("at1")).await.unwrap_err(), Error::TooLarge); // 2 MiB read cap
    assert!(matches!(h.get("/api/redir", None).await, Err(Error::Status { status: 302, .. })));
    assert!(h.get("//evil.example/x", None).await.is_err());
}

#[tokio::test]
async fn sign_in_refresh_and_identity() {
    let f = Fake::start().await;
    let h = Http::new(&f.origin()).unwrap();
    // The "browser": follow the authorize URL's redirect_uri back to our loopback listener.
    let open = |u: url::Url| {
        let q: std::collections::HashMap<_, _> = u.query_pairs().into_owned().collect();
        assert_eq!(u.path(), "/auth/native/authorize");
        assert_eq!(q["code_challenge_method"], "S256");
        let redirect = url::Url::parse(&q["redirect_uri"]).unwrap();
        assert_eq!(redirect.host_str(), Some("127.0.0.1"));
        let state = q["state"].clone();
        tokio::spawn(async move {
            // a wrong-state hit must not complete the flow
            hit(&redirect, "/callback?code=goodcode&state=wrong").await;
            hit(&redirect, &format!("/callback?code=goodcode&state={state}")).await;
        });
    };
    let g = signin::sign_in(&h, open, Duration::from_secs(10)).await.unwrap();
    assert_eq!((g.user_id.as_str(), g.provider.as_str()), ("u1", "p"));
    assert!(g.expires_at > 1_000_000_000);
    let tb = f.st.lock().unwrap().token_bodies[0].clone();
    assert_eq!(tb["code"], "goodcode");
    assert!(tb["code_verifier"].as_str().unwrap().len() >= 43);

    let g2 = signin::refresh(&h, &g).await.unwrap();
    assert_eq!((g2.access_token.as_str(), g2.refresh_token.as_str()), ("at2", "rt2"));
    let rb = f.st.lock().unwrap().refresh_bodies[0].clone();
    assert_eq!((rb["strict_provider"].clone(), rb["provider"].clone()), (json!(true), json!("p")));

    let mut dead = g.clone();
    dead.refresh_token = "expired".into();
    assert_eq!(signin::refresh(&h, &dead).await.unwrap_err(), Error::SessionExpired);
    dead.refresh_token.clear();
    assert_eq!(signin::refresh(&h, &dead).await.unwrap_err(), Error::SessionExpired);

    let mut other = g2.clone();
    other.user_id = "someone-else".into();
    assert_eq!(signin::verify(&h, &other).await.unwrap_err(), Error::IdentityMismatch);
    other = g2.clone();
    other.provider = "other-provider".into();
    assert_eq!(signin::verify(&h, &other).await.unwrap_err(), Error::IdentityMismatch);
}

#[tokio::test]
async fn sign_in_rejects_a_bad_code() {
    let f = Fake::start().await;
    let h = Http::new(&f.origin()).unwrap();
    let open = |u: url::Url| {
        let q: std::collections::HashMap<_, _> = u.query_pairs().into_owned().collect();
        let (redirect, state) = (url::Url::parse(&q["redirect_uri"]).unwrap(), q["state"].clone());
        tokio::spawn(async move { hit(&redirect, &format!("/callback?code=wrongcode&state={state}")).await });
    };
    assert_eq!(signin::sign_in(&h, open, Duration::from_secs(10)).await.unwrap_err(), Error::SignIn("code rejected".into()));
}

async fn hit(redirect: &url::Url, target: &str) {
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", redirect.port().unwrap())).await.unwrap();
    s.write_all(format!("GET {target} HTTP/1.1\r\nhost: x\r\n\r\n").as_bytes()).await.unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out).await;
}

#[tokio::test]
async fn rpc_ready_frame_server_requests_and_limits() {
    let f = Fake::start().await;
    let h = Http::new(&f.origin()).unwrap();
    let (rpc, mut notes) = Rpc::connect(&h, "at1").await.unwrap();
    // first frame is gateway.ready with the replay epoch
    let ready: Value = timeout(Duration::from_secs(5), notes.recv()).await.unwrap().unwrap();
    assert_eq!((ready["params"]["type"].as_str(), ready["params"]["payload"]["replay_epoch"].as_str()), (Some("gateway.ready"), Some("epoch-1")));
    assert_eq!(rpc.call("gateway.ping", json!({}), false).await.unwrap()["ok"], true);
    // a server->client request is answered "method not found" and never taken for a notification or reply
    f.server_request();
    f.push_event("s1", "message.start");
    let n: Value = timeout(Duration::from_secs(5), notes.recv()).await.unwrap().unwrap();
    assert_eq!((n["method"].as_str(), n["params"]["type"].as_str()), (Some("event"), Some("message.start")));
    assert_eq!(rpc.call("gateway.ping", json!({}), false).await.unwrap()["ok"], true);
    let replies = f.st.lock().unwrap().client_replies.clone();
    assert_eq!((replies[0]["id"].clone(), replies[0]["error"]["code"].clone()), (json!("srv-1"), json!(-32601)));
    // outgoing frame cap
    let big = "x".repeat(rpc::MAX_FRAME);
    assert_eq!(rpc.call("prompt.submit", json!({"session_id": "s1", "text": big}), true).await.unwrap_err(), Error::TooLarge);
    // a ticket works once
    let t = rpc::ticket(&h, "at1").await.unwrap();
    let url = rpc::ws_url(h.base()).unwrap();
    assert!(Rpc::connect_url(&url, &t).await.is_ok());
    assert!(matches!(Rpc::connect_url(&url, &t).await, Err(Error::Status { status: 401, .. })));
    // connection dies mid effectful request -> UnknownOutcome, no retry
    f.st.lock().unwrap().hang_prompt = true;
    assert_eq!(rpc.call("prompt.submit", json!({"session_id": "s1", "text": "hi"}), true).await.unwrap_err(), Error::UnknownOutcome);
    assert!(f.st.lock().unwrap().prompts.is_empty());
    assert_eq!(rpc.call("gateway.ping", json!({}), false).await.unwrap_err(), Error::Closed);
}

#[tokio::test]
async fn reads_match_the_real_gateway_and_refresh() {
    let f = Fake::start().await;
    let c = Client::new(&f.origin(), grant("stale", "rt1")).unwrap();
    let list = c.sessions(None, 500).await.unwrap(); // 401 -> refresh once -> retry; limit clamped to 100
    assert_eq!(f.st.lock().unwrap().refresh_bodies.len(), 1);
    assert_eq!(c.grant().access_token, "at2");
    let q = f.st.lock().unwrap().queries.last().unwrap().clone();
    assert!(q.contains("order=recent") && q.contains("limit=100") && q.contains("pocket_context=true"), "{q}");
    assert_eq!((list[0].title.as_str(), list[0].role.as_str(), list[0].updated_at), ("Deploy check", "Release Captain", Some(100.5)));
    assert_eq!((list[0].project_id.as_deref(), list[0].context_known), (Some("proj1"), true));
    assert_eq!((list[1].title.as_str(), list[1].role.as_str(), list[1].updated_at, list[1].context_known), ("Untitled", "General", Some(50.0), false));
    assert_eq!(c.session("s1", Some("release-captain")).await.unwrap().id, "s1");
    let m = c.messages("s1", Some("release-captain")).await.unwrap();
    let q = f.st.lock().unwrap().queries.last().unwrap().clone();
    assert!(q.contains("order=latest") && q.contains("limit=100") && q.contains("inline_images=false") && q.contains("profile=release-captain"), "{q}");
    // display_content wins, null falls back to content, blocks of other types become a placeholder,
    // system and hidden rows are dropped
    assert_eq!(m.len(), 2);
    assert_eq!((m[0].text.as_str(), m[0].at), ("hi", Some(1.0)));
    assert_eq!((m[1].text.as_str(), m[1].role.as_str()), ("hello\n[attachment]", "assistant"));

    let dead = Client::new(&f.origin(), grant("stale", "expired")).unwrap();
    assert_eq!(dead.sessions(None, 5).await.unwrap_err(), Error::SessionExpired);
}

#[tokio::test]
async fn refreshes_ahead_of_expiry() {
    let f = Fake::start().await;
    let saved = Arc::new(Mutex::new(vec![]));
    // at1 is still accepted by the gateway, but the grant says it expires in 10 s: refresh first.
    let c = Client::new(&f.origin(), grant_exp("at1", "rt1", commroom_core::signin::now_secs() + 10)).unwrap();
    let s2 = saved.clone();
    c.on_grant(Arc::new(move |g: &Grant| s2.lock().unwrap().push(g.access_token.clone())));
    c.sessions(None, 5).await.unwrap();
    assert_eq!(f.st.lock().unwrap().refresh_bodies.len(), 1, "refreshed before the read");
    assert_eq!(*saved.lock().unwrap(), ["at2"]);
    c.sessions(None, 5).await.unwrap();
    assert_eq!(f.st.lock().unwrap().refresh_bodies.len(), 1, "fresh grant: no second refresh");
}

#[tokio::test]
async fn live_attach_replay_and_prompt_use_the_right_ids() {
    let f = Fake::start().await;
    let c = Client::new(&f.origin(), grant("at1", "rt1")).unwrap();
    assert_eq!(c.prompt_submit("s1", Some("release-captain"), "x").await.unwrap_err(), Error::Closed); // not started
    let mut ev = c.start_live();
    c.watch("s1", Some("release-captain"));
    resync(&mut ev, "s1").await; // first attach: history must be (re)read
    // cold room: resume with the STORED id; no activate, no Pocket-only keys on a gateway without features
    assert!(f.rpc_methods().contains(&"session.resume".to_string()));
    assert!(!f.rpc_methods().contains(&"session.activate".to_string()));
    let resume = f.rpc_params("session.resume")[0].clone();
    assert_eq!((resume["session_id"].clone(), resume["profile"].clone(), resume["omit_messages"].clone()), (json!("s1"), json!("release-captain"), json!(true)));
    assert!(resume.get("observe_only").is_none() && resume.get("preserve_work_on_disconnect").is_none());
    assert_eq!(f.rpc_params("session.events.since")[0]["last_seen"], 0);

    // events come keyed by runtime id on the wire, by stored id for the caller
    let s1 = f.push_event("s1", "message.start");
    assert_eq!(next_gw(&mut ev).await, ("s1".into(), s1, "message.start".into()));

    // prompt goes to the RUNTIME id with the queued flag
    let r = c.prompt_submit("s1", Some("release-captain"), "hello").await.unwrap();
    assert_eq!((r.queued, r.user_row_id), (false, Some(1)));
    let p = f.st.lock().unwrap().prompts[0].clone();
    assert_eq!((p["session_id"].clone(), p["text"].clone(), p["queued"].clone(), p["profile"].clone()), (json!("rt-s1"), json!("hello"), json!(true), json!("release-captain")));

    // drop the socket, produce events while down: exactly the gap comes back, via last_seen
    f.drop_connections();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let s2 = f.push_event("s1", "message.delta");
    let s3 = f.push_event("s1", "message.complete");
    assert_eq!(next_gw(&mut ev).await, ("s1".into(), s2, "message.delta".into()));
    assert_eq!(next_gw(&mut ev).await, ("s1".into(), s3, "message.complete".into()));
    assert_eq!(f.rpc_params("session.events.since").last().unwrap()["last_seen"], s1);
    // the runtime is live on the gateway now: re-attach is `activate` of that runtime
    assert_eq!(f.rpc_params("session.activate")[0]["session_id"], "rt-s1");
    let st = f.st.lock().unwrap();
    assert_eq!((st.ws_total, st.ws_max), (2, 1), "one connection at a time, one reconnect");
}

#[tokio::test]
async fn live_active_list_and_attach() {
    let f = Fake::start().await;
    f.st.lock().unwrap().runtimes.insert("s2".into(), "rt-s2".into());
    let c = Client::new(&f.origin(), grant("at1", "rt1")).unwrap();
    let mut ev = c.start_live();
    until(&mut ev, Event::Connected).await;
    let rows = c.active_list(Some("p")).await.unwrap();
    assert_eq!((rows[0].runtime_id.as_str(), rows[0].stored_id.as_str()), ("rt-s2", "s2"));
    assert_eq!(c.attach("s2", Some("p")).await.unwrap(), "rt-s2");
    assert!(f.rpc_methods().contains(&"session.activate".to_string()));
    assert_eq!(c.attach("s1", Some("p")).await.unwrap(), "rt-s1"); // not live yet: resume
    assert!(matches!(c.attach("nope", None).await, Err(Error::Rpc { code: 4007, .. })));
}

#[tokio::test]
async fn live_gateway_restart_resets_watermarks() {
    let f = Fake::start().await;
    let c = Client::new(&f.origin(), grant("at1", "rt1")).unwrap();
    let mut ev = c.start_live();
    c.watch("s1", None);
    resync(&mut ev, "s1").await;
    for _ in 0..3 {
        f.push_event("s1", "message.delta");
    }
    for want in 1..=3 {
        assert_eq!(next_gw(&mut ev).await.1, want);
    }
    // restart: seqs begin again at 1 under a new epoch. They must not be dropped as "old".
    f.restart();
    resync(&mut ev, "s1").await;
    let seq = f.push_event("s1", "message.start");
    assert_eq!(seq, 1);
    assert_eq!(next_gw(&mut ev).await, ("s1".into(), 1, "message.start".into()));
}

#[tokio::test]
async fn live_persists_watermarks_and_resumes_from_them() {
    let f = Fake::start().await;
    let c = Client::new(&f.origin(), grant("at1", "rt1")).unwrap();
    let saved: Arc<Mutex<Seqs>> = Arc::default();
    let s2 = saved.clone();
    let mut ev = c.start_live_with(Seqs::new(), Arc::new(move |m| *s2.lock().unwrap() = m.clone()));
    c.watch("s1", None);
    resync(&mut ev, "s1").await;
    f.push_event("s1", "message.start");
    let done = f.push_event("s1", "message.complete");
    next_gw(&mut ev).await;
    next_gw(&mut ev).await;
    // message.complete flushes
    assert_eq!(saved.lock().unwrap().get("s1"), Some(&Mark { epoch: "epoch-1".into(), seq: done }));
    c.stop_live();

    // a new process: starts from the stored mark, gets only what came after it
    let missed = f.push_event("s1", "message.delta");
    let marks = saved.lock().unwrap().clone();
    let c2 = Client::new(&f.origin(), grant("at1", "rt1")).unwrap();
    let mut ev2 = c2.start_live_with(marks, Arc::new(|_| {}));
    c2.watch("s1", None);
    assert_eq!(next_gw(&mut ev2).await, ("s1".into(), missed, "message.delta".into()));
    assert_eq!(f.rpc_params("session.events.since").last().unwrap()["last_seen"], done);

    // marks from another epoch are ignored
    let other: Seqs = [("s1".to_string(), Mark { epoch: "old-epoch".into(), seq: 99 })].into();
    let c3 = Client::new(&f.origin(), grant("at1", "rt1")).unwrap();
    let mut ev3 = c3.start_live_with(other, Arc::new(|_| {}));
    c3.watch("s1", None);
    resync(&mut ev3, "s1").await;
    assert_eq!(f.rpc_params("session.events.since").last().unwrap()["last_seen"], 0);
}

#[tokio::test]
async fn live_refreshes_a_refused_ticket_then_gives_up() {
    let f = Fake::start().await;
    let c = Client::new(&f.origin(), grant("stale", "rt1")).unwrap();
    let mut ev = c.start_live();
    assert_eq!(next(&mut ev).await, Event::Connected); // ticket 401 -> refresh -> retry, no AuthExpired
    assert_eq!(f.st.lock().unwrap().refresh_bodies.len(), 1);
    assert_eq!(c.grant().access_token, "at2");

    let f2 = Fake::start().await;
    let dead = Client::new(&f2.origin(), grant("stale", "expired")).unwrap();
    let mut ev = dead.start_live();
    assert_eq!(next(&mut ev).await, Event::AuthExpired);
}

#[tokio::test]
async fn prompt_refusal_and_unknown_outcome() {
    let f = Fake::start().await;
    let c = Client::new(&f.origin(), grant("at1", "rt1")).unwrap();
    let mut ev = c.start_live();
    c.watch("s1", None);
    resync(&mut ev, "s1").await;
    f.st.lock().unwrap().prompt_error = Some(4124);
    assert!(matches!(c.prompt_submit("s1", None, "x").await, Err(Error::Rpc { code: 4124, .. })), "refused before queueing");
    f.st.lock().unwrap().prompt_error = Some(5000);
    assert_eq!(c.prompt_submit("s1", None, "x").await.unwrap_err(), Error::UnknownOutcome);
    f.st.lock().unwrap().prompt_error = None;
    let big = "x".repeat(commroom_core::rpc::MAX_FRAME);
    assert_eq!(c.prompt_submit("s1", None, &big).await.unwrap_err(), Error::TooLarge);
    f.st.lock().unwrap().hang_prompt = true;
    assert_eq!(c.prompt_submit("s1", None, "x").await.unwrap_err(), Error::UnknownOutcome);
    assert!(f.st.lock().unwrap().prompts.is_empty());
}

async fn listed(c: &Client) -> commroom_core::SessionSummary {
    c.sessions(None, 10).await.unwrap().remove(0)
}

#[tokio::test]
async fn pocket_features_are_used_only_when_advertised() {
    // gateway without features: no Pocket keys, pocket.* is Unsupported
    let f = Fake::start().await;
    let c = Client::new(&f.origin(), grant("at1", "rt1")).unwrap();
    let mut ev = c.start_live();
    let r = listed(&c).await;
    c.watch(&r.id, None);
    resync(&mut ev, "s1").await;
    assert_eq!(c.work_list(&r, None).await.unwrap_err(), Error::Unsupported);
    assert_eq!(c.results_list(&r, None, None).await.unwrap_err(), Error::Unsupported);
    let bundle = BundlePrompt { request_id: "req1", bundle_id: "b1", text: "go" };
    assert_eq!(c.pocket_prompt_submit(&r, &bundle).await.unwrap_err(), Error::Unsupported);
    assert!(!f.rpc_methods().iter().any(|m| m.starts_with("pocket.")));

    // gateway with every feature
    let f = Fake::start().await;
    f.st.lock().unwrap().features = Some(all_features());
    let c = Client::new(&f.origin(), grant("at1", "rt1")).unwrap();
    let mut ev = c.start_live();
    let r = listed(&c).await;
    c.watch(&r.id, Some("release-captain"));
    resync(&mut ev, "s1").await;
    let resume = f.rpc_params("session.resume")[0].clone();
    assert_eq!((resume["observe_only"].clone(), resume["preserve_work_on_disconnect"].clone()), (json!(true), json!(true)));

    let page = c.work_list(&r, None).await.unwrap();
    assert_eq!((page.refs[0].task_id.as_str(), page.refs[0].board.as_str(), page.next_cursor), ("t-1", "main", None));
    let d = c.work_get(&r, &page.refs[0].source_message_uid).await.unwrap();
    assert_eq!((d.title.text.as_str(), d.status.as_str(), d.runs.len(), d.result.text.as_str()), ("Trace flaky test", "done", 1, "fixed"));
    let params = f.rpc_params("pocket.work.get")[0].clone();
    assert_eq!((params["session_id"].clone(), params["stored_session_id"].clone(), params["project_id"].clone()), (json!("rt-s1"), json!("s1"), json!("proj1")));

    let rl = c.results_list(&r, None, None).await.unwrap();
    assert_eq!((rl.refs[0].name.as_str(), rl.refs[0].size), ("report.txt", 5));
    let chunk = c.results_read(&r, &rl.refs[0], 0, 10).await.unwrap();
    assert_eq!((chunk.bytes.as_slice(), chunk.eof), (&b"hello"[..], true));
    assert!(c.results_read(&r, &rl.refs[0], 0, 0).await.is_err());

    let sub = c.pocket_prompt_submit(&r, &bundle).await.unwrap();
    assert_eq!((sub.state, sub.user_row_id), (PromptState::Queued, Some(11)));
    let st = c.pocket_prompt_status(&r, "req1", "b1").await.unwrap();
    assert_eq!((st.state, st.final_assistant_row_id), (PromptState::Completed, Some(12)));
}

#[tokio::test]
async fn pairing_code_redeems_once_and_rejects_bad_codes() {
    let f = Fake::start().await;
    let h = Http::new(&f.origin()).unwrap();
    assert!(matches!(signin::redeem(&h, "12", "Mac").await, Err(Error::SignIn(_))), "bad shape never leaves the client");
    assert!(f.st.lock().unwrap().pair_bodies.is_empty());
    assert!(matches!(signin::redeem(&h, "000-000-000", "Mac").await, Err(Error::SignIn(_))));
    let g = signin::redeem(&h, "123-456-789", "Mac").await.unwrap();
    assert_eq!((g.user_id.as_str(), g.provider.as_str()), ("u1", "p"));
    let b = f.st.lock().unwrap().pair_bodies.last().unwrap().clone();
    assert_eq!((b["code"].as_str(), b["client_name"].as_str()), (Some("123456789"), Some("Mac")));
    assert!(matches!(signin::redeem(&h, "123456789", "Mac").await, Err(Error::SignIn(_))), "single use");
}

#[tokio::test]
async fn raw_writes_never_turn_into_delete() {
    let f = Fake::start().await;
    let c = commroom_core::Client::redeem_with_tls(&f.origin(), "123456789", "t", &commroom_core::TlsConfig::default()).await.unwrap();
    for (m, body) in [("PUT", None), ("GET", None), ("put", Some(serde_json::json!({}))), ("DELETE", Some(serde_json::json!({}))), ("POST", None)] {
        assert!(matches!(c.send_json(m, "/api/sessions/s1", body.as_ref()).await, Err(Error::Unsupported)), "{m} refused");
    }
}
