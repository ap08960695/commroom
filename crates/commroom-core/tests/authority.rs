//! Lane chat: gateways whose rooms belong to the session authority (A14, A15, A29), against the fake gateway.
//! Shapes: `gateway/session_pocket_chat.py` (pocket.chat.*), `tui_gateway/contracts/canonical_sessions.py`,
//! `gateway/session_pending_controls.py` (prompt events), `tui_gateway/ws.py::_ready_capabilities`.
use commroom_core::testutil::Fake;
use commroom_core::{Choice, Event, Manager, MemoryStore, Typed};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::timeout;

type Rx = UnboundedReceiver<Event>;

async fn next(rx: &mut Rx) -> Event {
    timeout(Duration::from_secs(10), rx.recv()).await.expect("event in time").expect("stream open")
}
async fn until(rx: &mut Rx, want: Event) {
    while next(rx).await != want {}
}
async fn typed(rx: &mut Rx) -> Typed {
    loop {
        if let Some(t) = next(rx).await.typed() {
            return t;
        }
    }
}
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
async fn ready(f: &Fake) -> (Manager, Rx) {
    let m = Manager::new(Arc::new(MemoryStore::new()), browser);
    let mut rx = m.events().unwrap();
    m.sign_in(&f.origin()).await.unwrap();
    m.rooms().await.unwrap();
    until(&mut rx, Event::Connected).await;
    m.messages("s1").await.unwrap();
    until(&mut rx, Event::Resync { session_id: "s1".into() }).await;
    (m, rx)
}

/// What the live gateway advertises on an owner's Pocket account socket (read-checked 2026-12-18).
fn account_features() -> serde_json::Value {
    json!({"session_authority": true, "pocket_new_chat": "v2", "pocket_mission_workflows_profile": "default", "pocket_owner_inbox": "v1"})
}

#[tokio::test]
async fn account_socket_new_chat_uses_pocket_chat_create_with_unique_titles() {
    let f = Fake::start().await;
    f.st.lock().unwrap().features = Some(account_features());
    let (m, _rx) = ready(&f).await;
    let ft = m.client().unwrap().features().unwrap();
    assert!(ft.session_authority && ft.new_chat_v2 && !ft.canonical && ft.served_profile.as_deref() == Some("default"));
    let a = m.new_chat(None, None).await.unwrap();
    assert!(a.id.starts_with("pc") && a.title.starts_with("New chat "), "{a:?}");
    let p = &f.rpc_params("pocket.chat.create")[0];
    assert_eq!((p["profile_name"].as_str(), p["project_id"].is_null(), p.as_object().unwrap().len()), (Some("default"), true, 4));
    assert!(f.rpc_params("session.create").is_empty(), "never the legacy create here");
    // a title already taken is retried with another; a picked bot goes by its raw profile on the wire only
    f.st.lock().unwrap().titles.insert("x".into(), "Plan".into());
    let b = m.new_chat(Some("Release Captain"), Some("Plan")).await.unwrap();
    assert!(b.title.starts_with("Plan ") && b.role == "Release Captain", "{b:?}");
    let all = f.rpc_params("pocket.chat.create");
    assert_eq!((all.len(), all[1]["title"].as_str(), all[2]["profile_name"].as_str()), (3, Some("Plan"), Some("release-captain")));
    assert_ne!(all[1]["intent_id"], all[2]["intent_id"]);
    // the new room is followed: prompts go to its runtime
    assert!(m.send(&a.id, "hello").await.is_ok());
}

#[tokio::test]
async fn canonical_socket_stop_and_approvals_carry_the_execution_generation() {
    let f = Fake::start().await;
    {
        let mut st = f.st.lock().unwrap();
        st.canonical = true;
        st.open_prompts = vec![json!({"kind": "approval", "prompt_id": "p-old", "execution_generation": 7, "command": "ls", "description": "List", "choices": ["once", "deny"]})];
    }
    let m = Manager::new(Arc::new(MemoryStore::new()), browser);
    let mut rx = m.events().unwrap();
    m.sign_in(&f.origin()).await.unwrap();
    m.rooms().await.unwrap();
    until(&mut rx, Event::Connected).await;
    m.messages("s1").await.unwrap();
    assert!(m.client().unwrap().features().unwrap().canonical);
    // the open prompt of the resume snapshot is shown like a live one (before the resync of the attach)
    let Typed::Approval(a) = typed(&mut rx).await else { panic!() };
    until(&mut rx, Event::Resync { session_id: "s1".into() }).await;
    assert_eq!((a.request_id.as_str(), a.generation, a.description.as_str()), ("p-old", Some(7), "List"));
    // a live prompt event (authority shape: data under payload), then its settle withdraws it
    f.st.lock().unwrap().open_prompts.push(json!({"prompt_id": "p1"}));
    f.push_event_with("s1", "approval.request", json!({"kind": "approval", "prompt_id": "p1", "execution_generation": 7, "command": "rm x", "description": "Clean", "choices": ["once", "deny", "session"]}));
    let Typed::Approval(b) = typed(&mut rx).await else { panic!() };
    assert_eq!((b.request_id.as_str(), b.allow_session, b.command.as_str()), ("p1", true, "rm x"));
    assert_eq!(m.approve("s1", "p1", Choice::Once).await.unwrap(), 1);
    assert_eq!(f.rpc_params("approval.respond")[0], json!({"session_id": "rt-s1", "execution_generation": 7, "prompt_id": "p1", "choice": "once"}));
    assert_eq!(m.approve("s1", "p1", Choice::Deny).await.unwrap(), 0, "already resolved");
    f.push_event_with("s1", "approval.settled", json!({"prompt_id": "p1", "execution_generation": 7}));
    assert_eq!(typed(&mut rx).await, Typed::Cancelled { room_id: "s1".into(), rpc_id: "p1".into(), reason: "settled".into() });
    // a clarify prompt: one question, answered with clarify.respond
    f.push_event_with("s1", "clarify.request", json!({"kind": "clarify", "prompt_id": "c1", "execution_generation": 7, "question": "Which branch?", "choices": ["main"]}));
    let Typed::Clarify(c) = typed(&mut rx).await else { panic!() };
    assert_eq!((c.rpc_id.as_str(), c.questions.len(), c.questions[0].question.as_str()), ("c1", 1, "Which branch?"));
    f.st.lock().unwrap().open_prompts.push(json!({"prompt_id": "c1"}));
    let ans: BTreeMap<String, String> = [("c1".to_string(), "main".to_string())].into();
    assert!(m.answer("s1", "c1", &ans).await.unwrap());
    assert_eq!(f.rpc_params("clarify.respond")[0], json!({"session_id": "rt-s1", "execution_generation": 7, "prompt_id": "c1", "answer": "main"}));
    // Stop: fenced by the newest generation seen on the room's events
    f.st.lock().unwrap().generation = 8;
    f.push_event_with("s1", "message.start", json!({}));
    until(&mut rx, Event::Gateway { session_id: "s1".into(), seq: Some(4), kind: "message.start".into(), data: json!({"type": "message.start", "session_id": "rt-s1", "seq": 4, "payload": {}, "execution_generation": 8}) }).await;
    assert!(m.interrupt("s1").await.unwrap());
    assert_eq!(f.rpc_params("session.interrupt")[0], json!({"session_id": "rt-s1", "execution_generation": 8, "profile": "release-captain"}));
    // the canonical resume had no Pocket-only keys
    assert!(f.rpc_params("session.resume").iter().all(|p| p.get("inline_images").is_none() && p.get("observe_only").is_none()));
}
