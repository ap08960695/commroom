//! The Manager features of lane core5, against the fake gateway (shapes verified in API.md).
use commroom_core::testutil::{all_features, Fake};
use commroom_core::{Archived, Attachment, BotState, Choice, Error, Event, GoalAction, Manager, MemoryStore, Typed};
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

/// Signed in, rooms listed, `s1` followed, live connected.
async fn ready(f: &Fake) -> (Manager, Rx) {
    let m = Manager::new(Arc::new(MemoryStore::new()), browser);
    let mut rx = m.events().unwrap();
    m.sign_in(&f.origin()).await.unwrap();
    m.rooms().await.unwrap();
    until(&mut rx, Event::Connected).await;
    m.messages("s1").await.unwrap();
    until(&mut rx, Event::Resync { session_id: "s1".into() }).await; // attached: events pushed from now on are delivered
    (m, rx)
}

#[tokio::test]
async fn older_rooms_page_by_offset_and_merge() {
    let f = Fake::start().await;
    f.st.lock().unwrap().extra_rooms = 120; // 122 rooms
    let (m, _rx) = ready(&f).await;
    let p1 = m.rooms_page(0, Archived::Exclude).await.unwrap();
    assert_eq!((p1.rooms.len(), p1.next_offset, p1.has_more), (50, 50, true));
    let p2 = m.rooms_page(p1.next_offset, Archived::Exclude).await.unwrap();
    let p3 = m.rooms_page(p2.next_offset, Archived::Exclude).await.unwrap();
    assert_eq!((p2.rooms.len(), p3.rooms.len(), p3.has_more), (50, 22, false));
    assert_ne!(p1.rooms[0].id, p3.rooms[0].id);
    // a room from the last page can be opened (it was merged into the routing cache): profile is sent
    m.messages_page("x120", 0).await.ok();
    assert!(f.st.lock().unwrap().queries.iter().any(|q| q.contains("offset=100") && q.contains("limit=50") && q.contains("archived=exclude")));
}

#[tokio::test]
async fn older_messages_page_and_around() {
    let f = Fake::start().await;
    f.st.lock().unwrap().history = 250;
    let (m, _rx) = ready(&f).await;
    let p1 = m.messages_page("s1", 0).await.unwrap();
    assert_eq!((p1.messages.len(), p1.messages[0].text.as_str(), p1.messages[99].text.as_str(), p1.next_offset, p1.has_more), (100, "m151", "m250", 100, true));
    let p2 = m.messages_page("s1", p1.next_offset).await.unwrap();
    assert_eq!((p2.messages[0].text.as_str(), p2.next_offset), ("m51", 200));
    let p3 = m.messages_page("s1", p2.next_offset).await.unwrap();
    assert_eq!((p3.messages.len(), p3.messages[0].text.as_str(), p3.has_more), (50, "m1", false));
    let around = m.messages_around("s1", 10).await.unwrap();
    assert_eq!((around[0].id.as_deref(), around.len()), (Some("10"), 120));
}

#[tokio::test]
async fn server_search_finds_titles_and_ids() {
    let f = Fake::start().await;
    let (m, _rx) = ready(&f).await;
    let hits = m.search("deploy").await.unwrap();
    assert_eq!((hits.len(), hits[0].id.as_str(), hits[0].title.as_str()), (1, "s1", "Deploy check"));
    assert_eq!(m.search("x1").await.unwrap()[0].id, "x1", "by id");
    assert!(m.search("  ").await.unwrap().is_empty(), "blank = no call");
}

#[tokio::test]
async fn sidebar_changes_use_the_revision_fence() {
    let f = Fake::start().await;
    let (m, _rx) = ready(&f).await;
    m.rename("s1", "  Release plan ").await.unwrap();
    m.set_pinned("s1", true).await.unwrap();
    m.set_unread("s1", true).await.unwrap();
    {
        let st = f.st.lock().unwrap();
        let first = &st.mutations[0];
        assert_eq!((first["method"].as_str(), first["body"]["title"].as_str(), first["body"]["expected_revision"].as_u64(), first["body"]["profile"].as_str()), (Some("PATCH"), Some("Release plan"), Some(7), Some("release-captain")));
        assert_eq!(st.mutations[1]["body"]["expected_revision"], 8, "each change reads the new fence");
        assert!(first["body"]["request_id"].as_str().unwrap().len() >= 16);
    }
    let rooms = m.rooms_page(0, Archived::Exclude).await.unwrap().rooms;
    let s1 = rooms.iter().find(|r| r.id == "s1").unwrap();
    assert_eq!((s1.title.as_str(), s1.pinned, s1.unread, s1.archived), ("Release plan", true, true, false));
    m.set_unread("s1", false).await.unwrap();
    assert!(!m.rooms_page(0, Archived::Exclude).await.unwrap().rooms.iter().find(|r| r.id == "s1").unwrap().unread);
    // archive hides it from the normal list, the archived list shows it
    m.set_archived("s1", true).await.unwrap();
    assert!(m.rooms_page(0, Archived::Exclude).await.unwrap().rooms.iter().all(|r| r.id != "s1"));
    let only = m.rooms_page(0, Archived::Only).await.unwrap().rooms;
    assert_eq!((only.len(), only[0].id.as_str(), only[0].archived), (1, "s1", true));
    m.set_archived("s1", false).await.unwrap();
    // a change made elsewhere in between: one fresh retry, new request id
    f.st.lock().unwrap().stale_once = true;
    m.set_pinned("s1", false).await.unwrap();
    {
        let st = f.st.lock().unwrap();
        let last = st.mutations.last().unwrap();
        assert_eq!((last["body"]["pinned"].as_bool(), last["body"]["expected_revision"].as_u64().unwrap() > 7), (Some(false), true));
    }
    assert_eq!(m.rename("s1", " ").await.unwrap_err(), Error::Json("empty title".into()));
    // delete: gone from the list, an unknown room is a 404 that counts as deleted
    m.delete("s1").await.unwrap();
    assert!(m.rooms_page(0, Archived::Include).await.unwrap().rooms.iter().all(|r| r.id != "s1"));
    let del = f.st.lock().unwrap().mutations.last().unwrap().clone();
    assert_eq!((del["method"].as_str(), del["query"]["expected_revision"].is_string()), (Some("DELETE"), true));
    m.delete("s1").await.unwrap();
}

#[tokio::test]
async fn new_chat_interrupt_and_goal_control() {
    let f = Fake::start().await;
    let (m, _rx) = ready(&f).await;
    let room = m.new_chat(Some("Release Captain"), Some("Fresh start")).await.unwrap();
    assert_eq!((room.id.as_str(), room.title.as_str(), room.role.as_str()), ("new1", "Fresh start", "Release Captain"));
    let p = f.rpc_params("session.create");
    assert_eq!(p[0], json!({"profile": "release-captain", "title": "Fresh start"}), "raw profile only on the wire; no extra keys");
    // the new chat takes prompts at once (its runtime is known; a resume would fail: no stored row yet)
    assert!(m.send("new1", "hello").await.is_ok());
    assert_eq!(f.st.lock().unwrap().prompts.last().unwrap()["session_id"], "rt-new1");
    // unknown role = default bot, no profile key
    m.new_chat(Some("No Such Bot"), None).await.unwrap();
    assert_eq!(f.rpc_params("session.create")[1], json!({}));

    // interrupt
    f.st.lock().unwrap().active_status.insert("s1".into(), "working".into());
    assert!(m.interrupt("s1").await.unwrap());
    assert!(!m.interrupt("s1").await.unwrap(), "nothing running any more");
    assert_eq!(f.rpc_params("session.interrupt")[0]["session_id"], "rt-s1");

    // goal view + controls (session_id is the runtime id)
    assert_eq!(m.goal("s1").await.unwrap().goal, None);
    f.st.lock().unwrap().goal = Some(json!({"title": "Ship 1.0", "status": "active", "turns_used": 2, "max_turns": 10, "contract": {}, "subgoals": ["tests"], "gates": [],
        "wait_barrier": {"type": "pid", "target": 99, "reason": "build"}}));
    let g = m.goal("s1").await.unwrap().goal.unwrap();
    assert_eq!((g.title.as_str(), g.status.as_str(), g.turns_used, g.waiting.unwrap().reason.as_str()), ("Ship 1.0", "active", 2, "build"));
    assert_eq!(m.goal_action("s1", GoalAction::Pause).await.unwrap().goal.unwrap().status, "paused");
    assert_eq!(m.goal_action("s1", GoalAction::Resume).await.unwrap().goal.unwrap().status, "active");
    assert!(m.goal_action("s1", GoalAction::Unwait).await.unwrap().goal.unwrap().waiting.is_none());
    assert!(m.goal_action("s1", GoalAction::Clear).await.unwrap().goal.is_none());
    assert_eq!(f.rpc_params("session.control")[0], json!({"session_id": "rt-s1", "action": "goal.pause", "profile": "release-captain"}));
}

#[tokio::test]
async fn approvals_and_questions_are_typed_events_and_answered_by_rpc() {
    let f = Fake::start().await;
    let (m, mut rx) = ready(&f).await;
    assert!(f.rpc_methods().contains(&"client.capabilities".to_string()));
    assert_eq!(f.rpc_params("client.capabilities")[0], json!({"server_requests": true}));
    f.ask_approval("s1", "r1");
    let Typed::Approval(a) = typed(&mut rx).await else { panic!("approval") };
    assert_eq!((a.room_id.as_str(), a.request_id.as_str(), a.command.as_str(), a.allow_session), ("s1", "r1", "rm -rf build", true));
    assert_eq!(m.room_state("s1"), BotState::Blocked);
    assert_eq!(m.bot_states()["Release Captain"], BotState::Blocked);
    assert!(f.st.lock().unwrap().client_replies.is_empty(), "an approval request is never answered -32601 (that would withdraw it)");
    assert_eq!(m.approvals("s1").await.unwrap()[0].request_id, "r1");
    assert_eq!(m.approve("s1", "r1", Choice::Once).await.unwrap(), 1);
    assert_eq!(f.st.lock().unwrap().answers.last().unwrap(), &json!({"approval": "once", "request_id": "r1"}));
    assert_eq!(m.approve("s1", "r1", Choice::Deny).await.unwrap(), 0, "already ended");
    assert_eq!(m.room_state("s1"), BotState::Working);

    // clarify
    f.ask_clarify("s1", "srq-q");
    let Typed::Clarify(c) = typed(&mut rx).await else { panic!("clarify") };
    assert_eq!((c.rpc_id.as_str(), c.questions[0].qid.as_str(), c.questions[0].choices.clone()), ("srq-q", "q1", vec!["main".to_string(), "dev".to_string()]));
    assert!(m.answer("s1", "srq-q", &BTreeMap::from([("q1".to_string(), "main".to_string())])).await.unwrap());
    assert_eq!(f.st.lock().unwrap().answers.last().unwrap()["result"], json!({"answers": {"q1": "main"}}));
    assert!(!m.answer("s1", "gone", &BTreeMap::new()).await.unwrap());

    // other server requests are still refused, and a cancel event is typed
    f.server_request_as("srq-sudo", "sudo", json!({"session_id": "rt-s1"}));
    f.push_event_with("s1", "request.cancel", json!({"id": "srq-q", "method": "clarify", "reason": "timeout"}));
    assert_eq!(typed(&mut rx).await, Typed::Cancelled { room_id: "s1".into(), rpc_id: "srq-q".into(), reason: "timeout".into() });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let replies = f.st.lock().unwrap().client_replies.clone();
    assert_eq!((replies.len(), replies[0]["id"].clone(), replies[0]["error"]["code"].clone()), (1, json!("srq-sudo"), json!(-32601)));
}

#[tokio::test]
async fn open_requests_are_replayed_after_a_reconnect() {
    let f = Fake::start().await;
    let (_m, mut rx) = ready(&f).await;
    f.ask_approval("s1", "r9");
    assert!(matches!(typed(&mut rx).await, Typed::Approval(a) if a.request_id == "r9"));
    f.drop_connections();
    until(&mut rx, Event::Disconnected).await;
    // the new socket attaches s1 again; `events.since` carries the still open request
    let again = loop {
        if let Typed::Approval(a) = typed(&mut rx).await {
            break a;
        }
    };
    assert_eq!((again.request_id.as_str(), again.rpc_id.as_deref()), ("r9", Some("srq-r9")));
}

#[tokio::test]
async fn bot_state_follows_events_and_active_list() {
    let f = Fake::start().await;
    let (m, mut rx) = ready(&f).await;
    assert_eq!(m.room_state("s1"), BotState::Idle);
    f.push_event("s1", "message.start");
    loop {
        if matches!(next(&mut rx).await, Event::Gateway { kind, .. } if kind == "message.start") {
            break;
        }
    }
    assert_eq!(m.bot_states()["Release Captain"], BotState::Working);
    f.push_event_with("s1", "message.complete", json!({"status": "complete"}));
    loop {
        if matches!(next(&mut rx).await, Event::Gateway { kind, .. } if kind == "message.complete") {
            break;
        }
    }
    assert_eq!(m.room_state("s1"), BotState::Done);
    // active_list says it is waiting on an approval / running; rooms not listed fall back to idle
    f.st.lock().unwrap().active_status.insert("s1".into(), "waiting".into());
    m.refresh_states().await.unwrap();
    assert_eq!(m.room_state("s1"), BotState::Blocked);
    f.st.lock().unwrap().active_status.insert("s1".into(), "working".into());
    m.refresh_states().await.unwrap();
    assert_eq!(m.room_state("s1"), BotState::Working);
    f.st.lock().unwrap().active_status.insert("s1".into(), "idle".into());
    m.refresh_states().await.unwrap();
    assert_eq!(m.room_state("s1"), BotState::Idle);
    assert_eq!(m.room_state("s2"), BotState::Idle);
}

#[tokio::test]
async fn owner_inbox_pocket_surface_and_desktop_fallback() {
    use commroom_core::{Decision, InboxAnswer};
    // neither surface: Unsupported
    let f = Fake::start().await;
    let (m, _rx) = ready(&f).await;
    assert_eq!(m.inbox().await.unwrap_err(), Error::Unsupported);
    // desktop surface only (`owner_inbox.list`)
    f.st.lock().unwrap().inbox = Some(json!({"items": [
        {"profile": "release-captain", "session_id": "s1", "prompt_id": "p1", "execution_generation": 3, "authority_epoch": 1, "created_at": 5.0, "kind": "approval", "command": "git push", "description": "publish", "choices": ["once", "deny"]}]}));
    let items = m.inbox().await.unwrap();
    assert_eq!((items[0].bot.as_str(), items[0].summary.as_str()), ("Release Captain", "publish: git push"));
    assert_eq!(m.inbox_respond(&items[0], &InboxAnswer::Choice("once".into())).await.unwrap(), Decision::Applied);
    let sent = f.rpc_params("owner_inbox.respond")[0].clone();
    assert_eq!((sent["prompt_id"].as_str(), sent["execution_generation"].as_u64(), sent["kind"].as_str(), sent["value"].as_str()), (Some("p1"), Some(3), Some("approval"), Some("once")));
    assert!(m.inbox_respond(&items[0], &InboxAnswer::Choice("always".into())).await.is_err(), "only offered choices");

    // Pocket surface: advertised in gateway.ready.features
    f.st.lock().unwrap().features = Some(json!({"pocket_owner_inbox": "v1", "pocket_owner_decisions": "v1"}));
    f.st.lock().unwrap().inbox = Some(json!({"protocol": "pocket-owner-inbox-account-v1", "truncated": false, "rooms": [{"protocol": "pocket-owner-inbox-v1", "profile_name": "release-captain",
        "session_id": "s1", "project_id": "proj1", "instance_id": "i1", "authority_epoch": 4, "truncated": false, "items": [
        {"execution_generation": 2, "prompt_id": "p9", "kind": "approval", "question_id": null, "summary": "rm x", "choices": [{"id": "once", "label": "Approve once"}, {"id": "deny", "label": "Deny"}], "decidable": true},
        {"execution_generation": 2, "prompt_id": "p10", "kind": "clarification", "question_id": "p10", "summary": "Which?", "choices": [], "decidable": true}]}]}));
    f.restart();
    let (m, _rx) = ready(&f).await;
    let items = m.inbox().await.unwrap();
    assert_eq!((items.len(), items[0].bot.as_str(), items[0].kind.as_str(), items[1].free_text), (2, "Release Captain", "approval", true));
    assert_eq!(f.rpc_params("pocket.owner_inbox.list")[0], json!({"scope": "account"}));
    assert_eq!(m.inbox_respond(&items[0], &InboxAnswer::Choice("deny".into())).await.unwrap(), Decision::Applied);
    assert_eq!(m.inbox_respond(&items[1], &InboxAnswer::Text("main".into())).await.unwrap(), Decision::Applied);
    let d = f.rpc_params("pocket.owner_inbox.decide");
    assert_eq!((d[0]["choice_id"].as_str(), d[0]["kind"].as_str(), d[0]["instance_id"].as_str(), d[0]["project_id"].as_str()), (Some("deny"), Some("approval"), Some("i1"), Some("proj1")));
    assert_eq!((d[1]["choice_id"].as_str(), d[1]["answer_text"].as_str(), d[1]["kind"].as_str()), (Some("text"), Some("main"), Some("clarification")));
    // the same item asked twice carries the same intent id (the gateway applies it once)
    m.inbox_respond(&items[0], &InboxAnswer::Choice("deny".into())).await.unwrap();
    let d = f.rpc_params("pocket.owner_inbox.decide");
    assert_eq!(d[0]["intent_id"], d[2]["intent_id"]);
    assert_eq!(m.inbox_receipt(&items[0], &InboxAnswer::Choice("deny".into())).await.unwrap(), Decision::Applied);
}

#[tokio::test]
async fn files_upload_in_chunks_then_submit_the_bound_prompt() {
    let f = Fake::start().await;
    let (m, mut rx) = ready(&f).await;
    let big: Vec<u8> = (0..600_000u32).map(|i| (i % 251) as u8).collect(); // 3 chunks of <= 256 KiB
    let files = [Attachment::from_bytes("report/../big.bin", "", big.clone()).unwrap(), Attachment::from_bytes("shot.png", "image/png", vec![1, 2, 3]).unwrap()];
    assert_eq!(files[0].name, "report_.._big.bin");
    // a gateway without the file feature refuses before anything is uploaded
    assert_eq!(m.send_files("s1", "see files", &files).await.unwrap_err(), Error::Unsupported);
    assert!(!f.rpc_methods().iter().any(|x| x.starts_with("pocket.files")));
    f.st.lock().unwrap().features = Some(all_features());
    f.restart();
    until(&mut rx, Event::Disconnected).await;
    until(&mut rx, Event::Connected).await; // the new socket sees the features in gateway.ready
    let sent = m.send_files("s1", "see files", &files).await.unwrap();
    assert_eq!(sent.user_row_id, Some(11));
    let writes = f.rpc_params("pocket.files.write");
    let offsets: Vec<u64> = writes.iter().filter(|w| w["file_id"] == "f1").map(|w| w["offset"].as_u64().unwrap()).collect();
    assert_eq!(offsets, [0, 262_144, 524_288]);
    {
        let st = f.st.lock().unwrap();
        let bundle = st.bundles.values().next().unwrap();
        let got: Vec<u8> = bundle["data"]["f1"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as u8).collect();
        assert_eq!((got == big, bundle["state"].as_str()), (true, Some("sealed")));
        assert_eq!(bundle["data"]["f2"].as_array().unwrap().len(), 3);
        let begin = &st.rpc_log.iter().find(|(m, _)| m == "pocket.files.begin").unwrap().1;
        assert_eq!((begin["files"][1]["mime"].as_str(), begin["files"][0]["sha256"].as_str().unwrap().len(), begin["project_id"].clone()), (Some("image/png"), 64, json!("proj1")));
    }
    // limits
    assert_eq!(m.send_files("s1", " ", &files).await.unwrap_err(), Error::Json("a prompt with files needs text".into()));
    let nine: Vec<Attachment> = (0..9).map(|i| Attachment::from_bytes(&format!("f{i}"), "text/plain", vec![1]).unwrap()).collect();
    assert_eq!(m.send_files("s1", "x", &nine).await.unwrap_err(), Error::TooLarge);
    assert_eq!(Attachment::from_bytes("e", "text/plain", vec![]).unwrap_err().plain(), "The file is empty.");
}

#[tokio::test]
async fn result_files_save_safely_and_verify() {
    let f = Fake::start().await;
    f.st.lock().unwrap().features = Some(all_features());
    let (m, mut rx) = {
        let m = Manager::new(Arc::new(MemoryStore::new()), browser);
        let mut rx = m.events().unwrap();
        m.sign_in(&f.origin()).await.unwrap();
        m.rooms().await.unwrap();
        until(&mut rx, Event::Connected).await;
        (m, rx)
    };
    let _ = &mut rx;
    let file = m.jobs("s1").await.unwrap().files.remove(0);
    let dir = std::env::temp_dir().join(format!("commroom-core5-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let saved = m.save_result(&file, &dir, false).await.unwrap();
    assert_eq!((saved.parent().unwrap(), saved.file_name().unwrap().to_str().unwrap()), (dir.as_path(), "report.txt"));
    assert_eq!(std::fs::read(&saved).unwrap(), b"hello");
    // never overwrites unless asked; never leaves its temp file
    assert_eq!(m.save_result(&file, &dir, false).await.unwrap_err().plain(), "A file with that name already exists there.");
    std::fs::write(&saved, b"old").unwrap();
    m.save_result(&file, &dir, true).await.unwrap();
    assert_eq!(std::fs::read(&saved).unwrap(), b"hello");
    // a full path chosen by the caller
    let chosen = dir.join("mine.bin");
    assert_eq!(m.save_result(&file, &chosen, false).await.unwrap(), chosen);
    assert!(m.save_result(&file, &dir.join("no/such/dir/x"), false).await.is_err());
    // corrupted bytes never reach the target
    f.st.lock().unwrap().corrupt_result = true;
    let target = dir.join("bad.txt");
    assert_eq!(m.save_result(&file, &target, false).await.unwrap_err().plain(), "The file did not arrive intact. Try again.");
    assert!(!target.exists());
    f.st.lock().unwrap().corrupt_result = false;
    let names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert!(names.iter().all(|n| !n.ends_with(".part")), "{names:?}");
    // open: private temp folder
    let opened = m.open_result(&file).await.unwrap();
    assert_eq!(std::fs::read(&opened).unwrap(), b"hello");
    let _ = std::fs::remove_dir_all(opened.parent().unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn every_error_has_a_plain_sentence() {
    use Error::*;
    let all = [Insecure, Url("https://h.example/x".into()), Net("h".into()), TooLarge, Status { status: 404, code: None }, Status { status: 409, code: Some("session_busy".into()) }, Status { status: 409, code: None },
        Status { status: 403, code: None }, Status { status: 502, code: None }, Status { status: 418, code: None }, Json("tok".into()), SessionExpired, IdentityMismatch, SignIn("tok".into()), Closed, UnknownOutcome,
        Rpc { code: 4090, message: "x".into() }, Rpc { code: 4004, message: "QUOTA".into() }, Rpc { code: 4004, message: "weird tok".into() }, Timeout, Ws("tok".into()), Unsupported, Storage("/home/x".into()),
        Storage("file integrity".into())];
    for e in &all {
        let t = e.plain();
        assert!(t.ends_with('.') && !t.contains("tok") && !t.contains("h.example") && !t.contains("/home"), "{t}");
    }
}
