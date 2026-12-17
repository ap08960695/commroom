//! End to end: `ViewModel` -> `CoreBackend` -> `commroom_core::Manager` -> in-process fake gateway.
//! Every wired feature is driven through the same calls the screens make. Not a real gateway: shapes come from the fake.
use commroom_core as cc;
use commroom_core::testutil::{all_features, Fake};
use commroom_ui::backend::*;
use commroom_ui::core_backend::CoreBackend;
use commroom_ui::vm::ViewModel;
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Rig {
    _rt: tokio::runtime::Runtime, // runs the fake gateway; the backend owns its own runtime
    f: Fake,
    vm: ViewModel,
}

fn grant() -> cc::Grant {
    serde_json::from_value(json!({"access_token": "at1", "refresh_token": "rt1", "expires_at": 0, "provider": "p", "user_id": "u1"})).unwrap()
}

impl Rig {
    /// Fake gateway + a stored sign-in for it (silent restore, no browser). `setup` prepares the fake before the app connects.
    fn new(setup: impl FnOnce(&Fake)) -> Rig {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let f = rt.block_on(Fake::start());
        setup(&f);
        let store = Arc::new(cc::MemoryStore::new());
        cc::CredentialStore::save(&*store, &cc::store::Saved { origin: f.origin(), grant: grant() }).unwrap();
        let b = CoreBackend::with_opener(&f.origin(), "", store, Arc::new(|_| Err("no browser in tests".into())));
        let mut r = Rig { _rt: rt, f, vm: ViewModel::new(Box::new(b)) };
        r.vm.focused = false; // notifications only go out while the window is not focused
        r.until("signed in, rooms and live socket", |vm| vm.auth == AuthState::SignedIn && !vm.rooms.is_empty() && vm.chip_state() == ConnState::Connected);
        r
    }

    /// Pump the view-model like the app does until `cond` holds (10 s at most).
    fn until(&mut self, what: &str, mut cond: impl FnMut(&mut ViewModel) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            self.vm.pump();
            if cond(&mut self.vm) { return; }
            assert!(Instant::now() < end, "timed out waiting for: {what} (status: {:?}; gateway saw: {:?})", self.vm.status, self.f.rpc_methods());
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    /// The first room is followed live and attached (events pushed from now on are delivered).
    fn attached(&mut self) {
        let f = self.f.clone();
        self.until("room attached", |_| f.rpc_methods().iter().any(|m| m == "session.events.since"));
    }

    fn rpc(&self, m: &str) -> Vec<serde_json::Value> { self.f.rpc_params(m) }
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("commroom-adapter-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn chip_follows_the_live_socket_and_bot_states_come_from_the_gateway() {
    let mut r = Rig::new(|f| { f.st.lock().unwrap().active_status.insert("s1".into(), "working".into()); });
    r.until("connected chip", |vm| vm.chip_state() == ConnState::Connected);
    let chip = r.vm.chip_text();
    assert!(chip.starts_with("Connected · This computer · "), "{chip}");
    assert!(!chip.contains("127.0.0.1"), "the host stays in the tooltip: {chip}");
    assert!(r.vm.chip_host().starts_with("127.0.0.1:"));
    // D2: the state was read on connect (session.active_list), then events move it
    r.until("working from active_list", |vm| vm.bots.iter().any(|b| b.role == "Release Captain" && b.state == BotState::Working));
    r.attached();
    r.f.push_event("s1", "message.complete");
    r.until("done after message.complete", |vm| vm.bots.iter().any(|b| b.role == "Release Captain" && b.state == BotState::Done));
    r.f.push_event("s1", "message.start");
    r.until("working after message.start", |vm| vm.bots.iter().any(|b| b.role == "Release Captain" && b.state == BotState::Working));
    // connection loss shows as reconnecting, then connected again with a notice
    r.f.drop_connections();
    r.until("reconnecting", |vm| vm.chip_state() == ConnState::Reconnecting);
    assert!(r.vm.chip_text().starts_with("Reconnecting… · This computer"));
    r.until("connected again", |vm| vm.chip_state() == ConnState::Connected);
}

#[test]
fn older_rooms_and_older_messages_page_in() {
    let mut r = Rig::new(|f| { let mut st = f.st.lock().unwrap(); st.extra_rooms = 120; st.history = 250; });
    assert_eq!((r.vm.rooms.len(), r.vm.more_rooms), (50, true));
    r.until("newest messages", |vm| vm.messages.len() == 100 && vm.more_messages);
    assert_eq!(r.vm.messages.last().unwrap().text, "m250");
    r.vm.load_older_rooms();
    r.until("second room page", |vm| vm.rooms.len() == 100);
    r.vm.load_older_rooms();
    r.until("last room page", |vm| vm.rooms.len() == 122 && !vm.more_rooms);
    // older messages: offsets count gateway rows, the view just prepends
    r.vm.load_older_messages();
    assert_eq!((r.vm.messages.len(), r.vm.messages[0].text.as_str(), r.vm.more_messages), (200, "m51", true));
    r.vm.refresh(); // a refresh keeps what was loaded
    assert_eq!(r.vm.messages.len(), 200);
    r.vm.load_older_messages();
    assert_eq!((r.vm.messages.len(), r.vm.messages[0].text.as_str(), r.vm.more_messages), (250, "m1", false));
    assert!(r.f.st.lock().unwrap().queries.iter().any(|q| q.contains("offset=100") && q.contains("limit=50") && q.contains("archived=include")));
}

#[test]
fn new_chat_send_and_stop() {
    let mut r = Rig::new(|_| {});
    r.vm.new_chat();
    assert_eq!(r.vm.selected.as_deref(), Some("new1"));
    assert_eq!(r.vm.rooms[0].id, "new1");
    r.vm.draft = "hello there".into();
    r.vm.send();
    let f = r.f.clone();
    r.until("prompt arrived", |_| f.st.lock().unwrap().prompts.iter().any(|p| p["session_id"] == "rt-new1" && p["text"] == "hello there"));
    // a refresh while the new chat is not listed yet keeps it
    r.vm.refresh();
    assert!(r.vm.rooms.iter().any(|x| x.id == "new1"));
    // stop: nothing running -> plain notice; running -> interrupt reaches the gateway
    r.vm.stop();
    r.until("nothing-running notice", |vm| vm.status.contains("Nothing was running"));
    r.f.st.lock().unwrap().active_status.insert("new1".into(), "working".into());
    r.vm.stop();
    r.until("interrupt sent", |_| f.st.lock().unwrap().active_status.get("new1").is_some_and(|s| s == "idle"));
    assert_eq!(r.rpc("session.interrupt").last().unwrap()["session_id"], "rt-new1");
}

#[test]
fn approvals_and_questions_show_as_cards_and_are_answered_once() {
    let mut r = Rig::new(|_| {});
    r.attached();
    r.f.ask_approval("s1", "req1");
    r.f.st.lock().unwrap().active_status.insert("s1".into(), "waiting".into()); // what the real gateway reports for a room that waits on an approval
    r.until("approval card", |vm| vm.approvals.len() == 1);
    let a = r.vm.approvals[0].clone();
    assert_eq!((a.room_id.as_str(), a.role.as_str(), a.what.as_str(), a.detail.as_str(), a.question), ("s1", "Release Captain", "delete the build folder", "rm -rf build", false));
    assert!(r.vm.pending_approval().is_some(), "the open room shows it");
    r.until("blocked bot", |vm| vm.bots.iter().any(|b| b.role == "Release Captain" && b.state == BotState::Blocked));
    // J1/J3: one notification, no command text
    let n = r.vm.take_notifications();
    assert_eq!(n.len(), 1, "{n:?}");
    assert_eq!(n[0].title, "Release Captain needs your approval");
    assert!(!format!("{} {}", n[0].title, n[0].body).contains("rm -rf"));
    // a reconnect replays the open request: still one card, no second notification
    r.f.drop_connections();
    r.until("reconnected", |vm| vm.chip_state() == ConnState::Reconnecting);
    r.until("reconnected", |vm| vm.chip_state() == ConnState::Connected);
    std::thread::sleep(Duration::from_millis(300));
    r.vm.pump();
    assert_eq!(r.vm.approvals.len(), 1);
    assert!(r.vm.take_notifications().is_empty());
    // approve: gateway gets the choice, the card goes
    r.vm.answer_approval("req1", true);
    assert!(r.vm.approvals.is_empty());
    let f = r.f.clone();
    r.until("answer reached the gateway", |_| !f.st.lock().unwrap().answers.is_empty());
    assert_eq!(r.f.st.lock().unwrap().answers[0], json!({"approval": "once", "request_id": "req1"}));
    // a question card (clarify): options + typed answer, sent as request.answer
    r.f.ask_clarify("s1", "srq-c1");
    r.until("question card", |vm| vm.approvals.iter().any(|a| a.question));
    let q = r.vm.approvals.iter().find(|a| a.question).unwrap().clone();
    assert_eq!((q.detail.as_str(), q.options.clone(), q.what.as_str()), ("Which branch?", vec!["main".to_string(), "dev".to_string()], "Question"));
    r.vm.answer_question(&q.id, "main");
    assert!(r.vm.approvals.is_empty());
    r.until("answer reached the gateway", |_| f.st.lock().unwrap().answers.len() == 2);
    let ans = r.f.st.lock().unwrap().answers[1].clone();
    assert_eq!((ans["id"].as_str(), ans["result"]["answers"]["q1"].as_str()), (Some("srq-c1"), Some("main")));
    // deny path
    r.f.ask_approval("s1", "req2");
    r.until("second card", |vm| vm.approvals.len() == 1);
    r.vm.answer_approval("req2", false);
    r.until("deny sent", |_| f.st.lock().unwrap().answers.len() == 3);
    assert_eq!(r.f.st.lock().unwrap().answers[2]["approval"], "deny");
}

#[test]
fn room_menu_actions_reach_the_gateway_and_failures_undo() {
    let mut r = Rig::new(|_| {});
    let f = r.f.clone();
    assert!(r.vm.rename("s1", "Nightly"));
    assert_eq!(r.vm.rooms.iter().find(|x| x.id == "s1").unwrap().title, "Nightly"); // at once
    assert!(r.vm.pin("s1", true));
    assert!(r.vm.is_pinned("s1"));
    assert!(r.vm.archive("s2", true));
    assert!(r.vm.is_archived("s2") && r.vm.room_order("").len() == 1, "archived rooms are hidden unless asked");
    r.vm.show_archived = true;
    assert_eq!(r.vm.room_order("").len(), 2);
    let flag = |id: &str, k: &str| f.st.lock().unwrap().flags.get(id).map(|x| x[k].clone());
    r.until("rename, pin and archive stored", |_| f.st.lock().unwrap().titles.get("s1").is_some_and(|t| t == "Nightly") && flag("s1", "pinned") == Some(json!(true)) && flag("s2", "archived") == Some(json!(true)));
    assert!(r.vm.archive("s2", false));
    assert!(r.vm.mark_unread("s2"));
    r.until("unarchive and unread stored", |_| flag("s2", "archived") == Some(json!(false)) && flag("s2", "last_read_at") == Some(json!(0.0)));
    // the archived view of the real list survives a refetch
    r.vm.select("s2"); // opening clears unread on the gateway
    r.until("read again", |_| flag("s2", "last_read_at") != Some(json!(0.0)));
    // delete after the confirm
    assert!(r.vm.delete("s2"));
    assert!(r.vm.rooms.iter().all(|x| x.id != "s2"));
    r.until("deleted on the gateway", |_| f.st.lock().unwrap().deleted.contains("s2"));
    assert!(r.rpc("session.create").is_empty());
    // someone else deleted s1 meanwhile: the rename fails, says so in plain words, and the list is read again
    f.st.lock().unwrap().deleted.insert("s1".into());
    assert!(r.vm.rename("s1", "Zed"));
    r.until("plain failure", |vm| vm.status.contains("could not find"));
    r.until("list re-read", |vm| vm.rooms.iter().all(|x| x.id != "s1"));
}

#[test]
fn server_search_opens_hits_that_are_not_in_the_list() {
    let mut r = Rig::new(|f| { f.st.lock().unwrap().flags.insert("x1".into(), json!({"archived": true})); });
    r.vm.search_server("x"); // too short: nothing asked
    assert!(r.f.st.lock().unwrap().queries.iter().all(|q| !q.contains("/search")));
    r.vm.search_server("old chat");
    assert!(r.vm.search_results.busy);
    r.until("hits", |vm| !vm.search_results.busy && !vm.search_results.hits.is_empty());
    let h = r.vm.search_results.hits[0].clone();
    assert_eq!((h.id.as_str(), h.title.as_str(), h.archived), ("x1", "Old chat 1", true));
    assert!(r.vm.rooms.iter().all(|x| x.id != "x1"));
    r.vm.open_hit("x1");
    assert_eq!(r.vm.selected.as_deref(), Some("x1"));
    assert!(r.vm.rooms.iter().any(|x| x.id == "x1"));
    r.vm.refresh(); // the selection must survive a refresh
    assert_eq!(r.vm.selected.as_deref(), Some("x1"));
}

#[test]
fn owner_inbox_lists_and_answers() {
    let mut r = Rig::new(|f| {
        let mut st = f.st.lock().unwrap();
        st.features = Some(json!({"pocket_owner_inbox": "v1", "pocket_owner_decisions": "v1"}));
        st.inbox = Some(json!({"protocol": "pocket-owner-inbox-account-v1", "truncated": false, "rooms": [{"protocol": "pocket-owner-inbox-v1", "profile_name": "release-captain",
            "session_id": "s1", "project_id": "proj1", "instance_id": "i1", "authority_epoch": 4, "truncated": false, "items": [
            {"execution_generation": 2, "prompt_id": "p9", "kind": "approval", "question_id": null, "summary": "rm x", "choices": [{"id": "once", "label": "Approve once"}, {"id": "deny", "label": "Deny"}], "decidable": true},
            {"execution_generation": 2, "prompt_id": "p10", "kind": "clarification", "question_id": "p10", "summary": "Which?", "choices": [], "decidable": true}]}]}));
    });
    r.until("two inbox items", |vm| vm.inbox.len() == 2);
    let (a, q) = (r.vm.inbox[0].clone(), r.vm.inbox[1].clone());
    assert_eq!((a.role.as_str(), a.kind.as_str(), q.free_text), ("Release Captain", "approval", true));
    r.vm.inbox_respond(&a.id, InboxReply::Choice("deny".into()));
    r.vm.inbox_respond(&q.id.clone(), InboxReply::Text("main".into()));
    let f = r.f.clone();
    r.until("two decisions sent", |_| f.rpc_params("pocket.owner_inbox.decide").len() == 2);
    let d = r.rpc("pocket.owner_inbox.decide"); // both go out in order, but do not rely on which lands first
    assert!(d.iter().any(|p| p["choice_id"] == "deny" && p["kind"] == "approval"));
    assert!(d.iter().any(|p| p["choice_id"] == "text" && p["answer_text"] == "main" && p["kind"] == "clarification"));
}

#[test]
fn goal_strip_reads_and_controls_the_goal() {
    let mut r = Rig::new(|f| { f.st.lock().unwrap().goal = Some(json!({"title": "Ship 1.0", "status": "active", "turns_used": 2, "max_turns": 10, "contract": {}, "subgoals": [], "gates": [],
        "wait_barrier": {"type": "pid", "target": 99, "reason": "build"}})); });
    r.until("goal", |vm| vm.goal.is_some());
    let g = r.vm.goal.clone().unwrap();
    assert_eq!((g.text.as_str(), g.state, g.turns, g.waiting), ("Ship 1.0", GoalState::Active, 2, true));
    r.vm.goal_action(GoalAction::Unwait);
    assert!(!r.vm.goal.as_ref().unwrap().waiting);
    r.vm.goal_action(GoalAction::Pause);
    assert_eq!(r.vm.goal.as_ref().unwrap().state, GoalState::Paused);
    r.vm.goal_action(GoalAction::Resume);
    assert_eq!(r.vm.goal.as_ref().unwrap().state, GoalState::Active);
    r.vm.goal_action(GoalAction::Clear);
    assert!(r.vm.goal.is_none());
    assert_eq!(r.rpc("session.control").iter().map(|p| p["action"].as_str().unwrap().to_string()).collect::<Vec<_>>(), ["goal.unwait", "goal.pause", "goal.resume", "goal.clear"]);
}

#[test]
fn attachments_travel_as_a_sealed_bundle_and_failures_give_everything_back() {
    let dir = tmp("attach");
    let file = dir.join("note.txt");
    std::fs::write(&file, b"file body").unwrap();
    let mut r = Rig::new(|f| f.st.lock().unwrap().features = Some(all_features()));
    r.vm.attach_path(&file);
    assert_eq!((r.vm.attachments().len(), r.vm.attachments()[0].name.as_str(), r.vm.attachments()[0].kind), (1, "note.txt", AttachKind::File));
    r.vm.draft = "see the file".into();
    r.vm.send();
    assert!(r.vm.attachments().is_empty());
    let f = r.f.clone();
    r.until("prompt with bundle", |_| !f.rpc_params("pocket.prompt.submit").is_empty());
    let st = r.f.st.lock().unwrap();
    let b = st.bundles.values().next().unwrap();
    assert_eq!((b["files"][0]["name"].as_str(), b["state"].as_str()), (Some("note.txt"), Some("sealed")));
    assert_eq!(b["data"][b["files"][0]["file_id"].as_str().unwrap()].as_array().unwrap().len(), 9);
    drop(st);

    // gateway without file support: plain notice, text and a hint to attach again, nothing half-sent
    let mut r = Rig::new(|_| {});
    r.vm.attach_path(&file);
    r.vm.draft = "see the file".into();
    r.vm.send();
    r.until("plain refusal", |vm| vm.status.contains("attach them again"));
    assert_eq!(r.vm.draft, "see the file");
    assert!(r.vm.attachments().is_empty());
    assert!(r.f.st.lock().unwrap().bundles.is_empty());
    // an unreadable or empty file is refused before anything is queued
    std::fs::write(dir.join("empty.txt"), b"").unwrap();
    r.vm.attach_path(&dir.join("empty.txt"));
    assert!(r.vm.status.contains("The file is empty."), "{}", r.vm.status);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn result_files_are_listed_saved_and_opened_safely() {
    let home = tmp("home");
    std::env::set_var("HOME", &home); // `downloads_dir()` falls back to the home folder when there is no Downloads
    let mut r = Rig::new(|f| f.st.lock().unwrap().features = Some(all_features()));
    r.until("result file", |vm| vm.files.len() == 1);
    assert_eq!((r.vm.files[0].name.as_str(), r.vm.files[0].size), ("report.txt", 5));
    r.until("job", |vm| !vm.jobs.is_empty());
    let p = r.vm.save_result(0).expect("saved");
    assert_eq!((p.parent().unwrap(), std::fs::read(&p).unwrap()), (home.as_path(), b"hello".to_vec()));
    let p2 = r.vm.save_result(0).expect("saved again");
    assert_eq!(p2.file_name().unwrap().to_str().unwrap(), "report (2).txt"); // never over the first
    assert_eq!(std::fs::read(&p).unwrap(), b"hello");
    // a corrupted download never lands
    r.f.st.lock().unwrap().corrupt_result = true;
    assert!(r.vm.save_result(0).is_none());
    assert!(r.vm.status.contains("did not arrive intact"), "{}", r.vm.status);
    assert!(!home.join("report (3).txt").exists());
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn replies_in_other_rooms_badge_and_notify_without_text() {
    let mut r = Rig::new(|_| {});
    r.vm.new_chat(); // new1 follows live at once
    r.vm.select("s1");
    r.attached();
    let f = r.f.clone();
    r.until("new1 attached", |_| f.rpc_params("session.events.since").iter().any(|p| p["session_id"] == "rt-new1"));
    r.f.push_event("new1", "message.start");
    r.f.push_event("new1", "message.complete");
    r.until("badge for the other room", |vm| vm.unread_count("new1") >= 1);
    assert_eq!(r.vm.unread_count("new1"), 1, "one reply, one count");
    let n = r.vm.take_notifications();
    assert_eq!(n.len(), 1);
    assert!(n[0].title.ends_with(" replied") && n[0].room_id == "new1");
    assert!(!n[0].body.contains("hello") && n[0].body.len() < 80);
    assert_eq!(r.vm.total_unread(), 1);
    assert_eq!(r.vm.route_to.as_deref(), Some("new1")); // coming back opens it
    r.vm.focused = true;
    r.vm.on_focus_gained();
    assert_eq!(r.vm.selected.as_deref(), Some("new1"));
    assert_eq!(r.vm.unread_count("new1"), 0);
}

#[test]
fn sign_out_clears_everything_and_forgets_the_grant() {
    let mut r = Rig::new(|_| {});
    r.vm.sign_out();
    assert_eq!(r.vm.auth, AuthState::SignedOut);
    r.vm.pump();
    assert!(r.vm.rooms.is_empty() && r.vm.approvals.is_empty() && r.vm.inbox.is_empty());
    assert_eq!(r.vm.chip_state(), ConnState::NotConnected);
    assert!(r.vm.chip_text().starts_with("Offline"));
}

#[test]
fn pairing_code_signs_in_without_a_browser_and_is_not_kept() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let f = rt.block_on(Fake::start());
    let b = CoreBackend::with_opener(&f.origin(), "", Arc::new(cc::MemoryStore::new()), Arc::new(|_| Err("no browser in tests".into())));
    let mut vm = ViewModel::new(Box::new(b));
    vm.focused = false;
    vm.gateway_url = f.origin();
    vm.pair_code = "12".into();
    vm.pair();
    assert_eq!(vm.auth, AuthState::SignedOut, "short code never starts a sign-in");
    assert!(vm.status.contains("9-digit"));
    vm.pair_code = "123-456-789".into();
    vm.pair();
    assert!(vm.pair_code.is_empty(), "code is cleared once used");
    let end = Instant::now() + Duration::from_secs(10);
    while vm.auth != AuthState::SignedIn {
        vm.pump();
        assert!(Instant::now() < end, "not signed in: {:?} {:?}", vm.auth, vm.status);
        std::thread::sleep(Duration::from_millis(15));
    }
    let name = f.st.lock().unwrap().pair_bodies[0]["client_name"].as_str().unwrap().to_string();
    assert!(name.starts_with("Commroom desktop"), "{name}");
}
