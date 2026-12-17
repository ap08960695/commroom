//! D8 Group chats: hosted rooms over JSON-RPC `groups.*` (list/create/state/log/send/rename/stop/disband,
//! pending actions retry/discard/approve). Members are local profiles from `groups.capabilities.seatable_profiles`.
use super::{w, Cx, Page, Req};
use crate::icons::{self, Icon};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

#[derive(Default)]
pub struct Groups {
    sel: Option<String>,
    draft: String,
    creating: bool,
    new_name: String,
    picked: Vec<String>,
    renaming: Option<String>,
    confirm_disband: bool,
    confirm_stop: bool,
    /// (trimmed text, event_id) of the last `groups.send`: the draft is cleared only once it succeeds, and a
    /// resend of the same text reuses the event_id so gateway idempotency drops a duplicate.
    sent: Option<(String, String)>,
    /// True while that send is the in-flight `grp:act`.
    sending: bool,
    note: Option<String>,
    polled: Option<std::time::Instant>,
    /// Last good (state, log) per room, shown while a timed refetch is loading (no spinner flicker).
    last: std::collections::HashMap<String, super::Res>,
}

/// Readable label for a profile id: the bot's role when known, else the id tidied up (never shown raw).
pub(super) fn who(vm: &crate::vm::ViewModel, id: &str) -> String {
    if let Some(b) = vm.bots.iter().find(|b| b.id == id && !b.role.is_empty()) { return b.role.clone(); }
    let t = id.replace(['-', '_', '.'], " ");
    let mut c = t.trim().chars();
    match c.next() { Some(f) => f.to_uppercase().chain(c).collect(), None => "Bot".into() }
}

/// Small filled status dot (the UI font has no bullet glyph).
pub(super) fn dot(ui: &mut egui::Ui, col: egui::Color32) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    ui.painter().circle_filled(r.center(), 4.0, col);
    resp
}

/// Fresh client id that matches the gateway identifier rule `[A-Za-z0-9][A-Za-z0-9._:-]*`.
pub(super) fn new_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let ns = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{prefix}-{ns:x}-{}", N.fetch_add(1, Ordering::Relaxed))
}

fn send_params(room: &str, text: &str, event_id: &str) -> Value {
    json!({"room_id": room, "event_id": event_id, "payload": {"text": text.trim(), "thread_id": event_id}})
}

/// `groups.log` reads oldest-first after `since_seq`, so ask for the newest `LOG` events.
const LOG: i64 = 200;
fn log_params(room: &str, latest_seq: Option<i64>) -> Value {
    json!({"room_id": room, "since_seq": (latest_seq.unwrap_or(0) - LOG).max(0), "limit": LOG})
}

fn create_params(room_id: &str, name: &str, profiles: &[String]) -> Value {
    let members: Vec<Value> = profiles.iter().map(|p| json!({"member_id": p, "profile": p, "handle": p})).collect();
    json!({"room_id": room_id, "name": name.trim(), "members": members})
}

/// Method + params for one `driver_status.pending_actions` row; `None` when the row is incomplete.
fn action_req(room: &str, a: &Value, choice: Option<&str>) -> Option<(&'static str, Value)> {
    let method = match w::s(a, &["kind"]) { "retry" => "groups.retry", "discard" => "groups.discard", "approval" => "groups.approve", _ => return None };
    let (member, task) = (w::s(a, &["member_id"]), w::s(a, &["task_id"]));
    // Legacy tui_gateway rows are `{kind: retry, task_id}` and its GroupsRetryParams forbid extra fields.
    if method == "groups.retry" && member.is_empty() && a.get("execution_generation").is_none() && !task.is_empty() {
        return Some((method, json!({"room_id": room, "task_id": task})));
    }
    let gen = a.get("execution_generation").and_then(Value::as_i64).filter(|g| *g >= 1)?;
    if member.is_empty() || task.is_empty() { return None; }
    let mut p = json!({"room_id": room, "member_id": member, "task_id": task, "execution_generation": gen});
    if method == "groups.approve" {
        let rid = w::s(a, &["request_id"]);
        if rid.is_empty() || !matches!(choice, Some("once" | "deny")) { return None; }
        p["request_id"] = rid.into();
        p["choice"] = choice.into();
    }
    Some((method, p))
}

fn is_message(ev: &Value) -> bool { matches!(w::s(ev, &["kind"]), "message" | "message.user" | "message.member") }

/// Author label for a log event: actor display name, then the member's display name, then the role.
fn author(vm: &crate::vm::ViewModel, ev: &Value, members: &[Value]) -> String {
    let actor = &ev["actor"];
    if w::s(actor, &["kind"]) == "user" { return "You".into(); }
    let dn = w::s(actor, &["display_name"]);
    if !dn.is_empty() { return dn.into(); }
    let id = w::s(actor, &["id"]);
    let m = members.iter().find(|m| w::s(m, &["member_id", "profile"]) == id);
    match m.map(|m| w::s(m, &["display_name"])).filter(|s| !s.is_empty()) {
        Some(d) => d.into(),
        None => who(vm, m.map(|m| w::s(m, &["profile"])).unwrap_or(id)),
    }
}

fn member_label(vm: &crate::vm::ViewModel, m: &Value) -> String {
    let d = w::s(m, &["display_name"]);
    if d.is_empty() { who(vm, w::s(m, &["profile", "member_id"])) } else { d.into() }
}

impl Groups {
    /// Remember a finished load; while loading again, fall back to the last answer for that key.
    fn keep(&mut self, key: String, r: Option<super::Res>) -> Option<super::Res> {
        match r { Some(r) => { self.last.insert(key, r.clone()); Some(r) } None => self.last.get(&key).cloned() }
    }
    fn act(&mut self, cx: &Cx, method: &str, params: Value) { self.note = None; self.sending = false; cx.gw.run("grp:act", Req::act(method, params)); }
    /// `groups.send` params for the current draft, reusing the last event_id when the same text is resent.
    fn send_req(&mut self, room: &str) -> Value {
        let text = self.draft.trim().to_string();
        let eid = match &self.sent { Some((t, e)) if *t == text => e.clone(), _ => new_id("msg") };
        self.sent = Some((text, eid.clone()));
        send_params(room, &self.draft, &eid)
    }
    /// Apply a finished `grp:act`; true when room data should be refetched.
    fn settle(&mut self, r: super::Res) -> bool {
        let was_send = std::mem::take(&mut self.sending);
        match r {
            Err(e) => { self.note = Some(e); false }
            Ok(v) => {
                if let Some(id) = v.get("room").and_then(|r| r.get("room_id")).and_then(Value::as_str) { if self.creating { self.sel = Some(id.into()); self.creating = false; } }
                if v.get("tombstone").is_some() { self.sel = None; }
                if was_send {
                    // Clear only if the user has not typed something new while it was sending.
                    if let Some((t, _)) = self.sent.take() { if self.draft.trim() == t { self.draft.clear(); } }
                }
                true
            }
        }
    }
}

impl Page for Groups {
    fn title(&self) -> &'static str { "Groups" }
    fn icon(&self) -> Icon { Icon::People }
    fn demo(&self) -> Vec<(String, Value)> {
        let members = json!([{"member_id": "planner", "profile": "planner", "handle": "planner", "display_name": "Planner"},
            {"member_id": "writer", "profile": "writer", "handle": "writer", "display_name": "Writer"}]);
        let room = json!({"room_id": "demo-room-1", "name": "Launch plan", "members": members, "authority_gateway_id": "demo", "authority_epoch": 1, "revision": 3, "created_at": 1.7e9, "updated_at": 1.7e9});
        vec![
            ("groups.capabilities".into(), json!({"driver": true, "seatable_profiles": ["planner", "writer", "checker"], "max_log_limit": 500})),
            ("groups.list".into(), json!({"rooms": [room.clone(), {"room_id": "demo-room-2", "name": "Bug triage", "members": members, "revision": 1, "created_at": 1.7e9, "updated_at": 1.7e9}], "next_offset": null})),
            ("groups.state".into(), json!({"room": room, "driver_status": {"running": true, "working": true, "blocked": true, "counts": {}, "peer_routes": [],
                "member_activity": [{"member_id": "planner", "status": "working"}, {"member_id": "writer", "status": "waiting"}],
                "pending_actions": [{"kind": "approval", "member_id": "writer", "task_id": "t1", "execution_generation": 1, "request_id": "r1", "command": "write docs/plan.md"}]}})),
            ("groups.log".into(), json!({"events": [
                {"room_id": "demo-room-1", "seq": 1, "event_id": "e1", "kind": "message.user", "actor": {"kind": "user", "id": "owner"}, "payload": {"text": "Draft the launch plan for Friday.", "thread_id": "e1"}, "created_at": 1.7e9},
                {"room_id": "demo-room-1", "seq": 2, "event_id": "e2", "kind": "message.member", "actor": {"kind": "member", "id": "planner"}, "payload": {"text": "Three steps: freeze, test, ship. Writer takes the notes."}, "created_at": 1.7e9},
                {"room_id": "demo-room-1", "seq": 3, "event_id": "e3", "kind": "message.member", "actor": {"kind": "member", "id": "writer"}, "payload": {"text": "On it. I need to write docs/plan.md."}, "created_at": 1.7e9}],
                "cursor": 3, "latest_seq": 3, "has_more": false})),
        ]
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        if w::header(ui, "Groups", cx.p, cx.t) { cx.gw.forget("grpd:*"); }
        if let Some(r) = cx.gw.take("grp:act") { if self.settle(r) { cx.gw.forget("grpd:*"); } }
        let busy = cx.gw.busy("grp:act");
        if let Some(n) = &self.note { ui.label(RichText::new(n).color(cx.p.blocked)); }
        match self.sel.clone() {
            Some(id) => self.room(ui, cx, &id, busy),
            None if self.creating => self.create(ui, cx, busy),
            None => self.list(ui, cx),
        }
    }
}

impl Groups {
    fn list(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        if icons::button(ui, Icon::Add, "New group", false, cx.p, cx.t).clicked() { self.creating = true; self.picked.clear(); self.new_name.clear(); }
        let r = cx.gw.load("grpd:list", || Req::rpc("groups.list", json!({})));
        let Some(v) = w::loaded(ui, &r, cx.p, cx.t) else { return };
        let rooms = w::arr(v, "rooms");
        if rooms.is_empty() { icons::empty(ui, Icon::Rooms, "No group chats yet", cx.p); return; }
        for room in rooms {
            let names: Vec<String> = w::arr(room, "members").iter().map(|m| member_label(cx.vm, m)).collect();
            let text = format!("{}  ·  {}", w::s(room, &["name"]), names.join(", "));
            if ui.selectable_label(false, text).clicked() { self.sel = Some(w::s(room, &["room_id"]).into()); self.confirm_disband = false; self.confirm_stop = false; self.renaming = None; }
        }
    }

    fn create(&mut self, ui: &mut egui::Ui, cx: &mut Cx, busy: bool) {
        ui.horizontal(|ui| {
            if icons::button(ui, Icon::Back, "Back", false, cx.p, cx.t).clicked() { self.creating = false; }
            ui.add(egui::TextEdit::singleline(&mut self.new_name).hint_text("Group name").desired_width(220.0));
        });
        let r = cx.gw.load("grpd:caps", || Req::rpc("groups.capabilities", json!({})));
        let Some(v) = w::loaded(ui, &r, cx.p, cx.t) else { return };
        let seats: Vec<String> = w::arr(v, "seatable_profiles").iter().filter_map(|s| s.as_str().map(String::from)).collect();
        if seats.is_empty() { icons::empty(ui, Icon::Bot, "No bots can join a group", cx.p); return; }
        ui.label(RichText::new("Members (2–6)").color(cx.p.dim));
        ui.horizontal_wrapped(|ui| for s in &seats {
            let on = self.picked.contains(s);
            if ui.selectable_label(on, who(cx.vm, s)).clicked() { if on { self.picked.retain(|x| x != s) } else if self.picked.len() < 6 { self.picked.push(s.clone()) } }
        });
        let ok = !busy && !self.new_name.trim().is_empty() && (2..=6).contains(&self.picked.len());
        if ui.add_enabled(ok, egui::Button::new("Create")).clicked() {
            let p = create_params(&new_id("room"), &self.new_name, &self.picked);
            self.act(cx, "groups.create", p);
        }
    }

    fn room(&mut self, ui: &mut egui::Ui, cx: &mut Cx, id: &str, busy: bool) {
        let rid = id.to_string();
        let fresh = cx.gw.load(&format!("grpd:state:{id}"), || Req::rpc("groups.state", json!({"room_id": rid})));
        // While state refetches, the kept copy may still list an action just answered: don't offer it again.
        let stale = fresh.is_none();
        let st = self.keep(format!("grpd:state:{id}"), fresh);
        let Some(st) = w::loaded(ui, &st, cx.p, cx.t).cloned() else {
            if icons::button(ui, Icon::Back, "Back", false, cx.p, cx.t).clicked() { self.sel = None; }
            return;
        };
        let room = &st["room"];
        let members = w::arr(room, "members").to_vec();
        ui.horizontal(|ui| {
            if icons::button(ui, Icon::Back, "Back", false, cx.p, cx.t).clicked() { self.sel = None; }
            match &mut self.renaming {
                Some(name) => {
                    ui.add(egui::TextEdit::singleline(name).desired_width(200.0));
                    if icons::button(ui, Icon::Check, "Save name", false, cx.p, cx.t).clicked() && !busy && !name.trim().is_empty() {
                        let p = json!({"room_id": id, "event_id": new_id("ren"), "name": name.trim()});
                        self.renaming = None;
                        self.act(cx, "groups.rename", p);
                    }
                }
                None => {
                    ui.label(RichText::new(w::s(room, &["name"])).strong());
                    if icons::button(ui, Icon::More, "Rename", false, cx.p, cx.t).clicked() { self.renaming = Some(w::s(room, &["name"]).into()); }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.confirm_disband {
                    if ui.button(RichText::new("Disband").color(cx.p.blocked)).clicked() && !busy { self.confirm_disband = false; self.act(cx, "groups.disband", json!({"room_id": id, "cancel_id": new_id("cancel")})); }
                    if ui.button("Keep").clicked() { self.confirm_disband = false; }
                } else if icons::button(ui, Icon::Close, "Disband group", false, cx.p, cx.t).clicked() { self.confirm_disband = true; self.confirm_stop = false; }
                // Stop cancels every queued and running task in the room: two-step like Disband.
                if self.confirm_stop {
                    if ui.button(RichText::new("Stop all work").color(cx.p.blocked)).clicked() && !busy { self.confirm_stop = false; self.act(cx, "groups.stop", json!({"room_id": id, "cancel_id": new_id("cancel")})); }
                    if ui.button("Keep working").clicked() { self.confirm_stop = false; }
                } else if icons::button(ui, Icon::Stop, "Stop all work", false, cx.p, cx.t).clicked() { self.confirm_stop = true; self.confirm_disband = false; }
            });
        });
        // Members with their current activity.
        let ds = &st["driver_status"];
        // ponytail: timed refetch while members work; switch to room events if the socket exposes them.
        if ds["working"].as_bool() == Some(true) {
            if self.polled.map_or(true, |t| t.elapsed().as_secs() >= 4) {
                if self.polled.is_some() { cx.gw.forget(&format!("grpd:state:{id}")); cx.gw.forget(&format!("grpd:log:{id}")); }
                self.polled = Some(std::time::Instant::now());
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
        } else if self.polled.take().is_some() { cx.gw.forget(&format!("grpd:log:{id}")); } // last reply after work ends
        ui.horizontal_wrapped(|ui| for m in &members {
            let mid = w::s(m, &["member_id"]);
            let act = w::arr(ds, "member_activity").iter().find(|a| w::s(a, &["member_id"]) == mid).map(|a| w::s(a, &["status"])).unwrap_or("");
            let col = match act { "working" | "running" => cx.p.working, "blocked" | "failed" => cx.p.blocked, _ => cx.p.dim };
            ui.horizontal(|ui| { dot(ui, col); ui.label(RichText::new(member_label(cx.vm, m)).color(col)) }).response.on_hover_text(if act.is_empty() { "idle" } else { act });
        });
        for a in w::arr(ds, "pending_actions") {
            let m = members.iter().find(|m| w::s(m, &["member_id"]) == w::s(a, &["member_id"]));
            let name = m.map(|m| member_label(cx.vm, m)).unwrap_or_else(|| "A member".into());
            ui.horizontal(|ui| {
                let what = match w::s(a, &["kind"]) { "approval" => "needs approval", "retry" => "task failed", "discard" => "task state unknown", k => k };
                ui.label(RichText::new(format!("{name}: {what}")).color(cx.p.blocked));
                let detail = w::s(a, &["command", "description", "summary"]);
                if !detail.is_empty() { ui.label(RichText::new(detail).color(cx.p.dim).size(crate::theme::T_SMALL)); }
                let buttons: &[(Icon, &str, Option<&str>)] = match w::s(a, &["kind"]) {
                    "approval" => &[(Icon::Check, "Allow once", Some("once")), (Icon::Blocked, "Deny", Some("deny"))],
                    "retry" => &[(Icon::Refresh, "Retry", None)],
                    "discard" => &[(Icon::Close, "Discard", None)],
                    _ => &[],
                };
                for (ic, tip, choice) in buttons {
                    if ui.add_enabled_ui(!busy && !stale, |ui| icons::button(ui, *ic, tip, false, cx.p, cx.t)).inner.clicked() {
                        match action_req(id, a, *choice) {
                            Some((m, p)) => self.act(cx, m, p),
                            None => self.note = Some("This action can't be sent from here (the gateway did not give enough detail).".into()),
                        }
                    }
                }
            });
        }
        ui.separator();
        let rid = id.to_string();
        let latest = room["latest_seq"].as_i64();
        let log = self.keep(format!("grpd:log:{id}"), cx.gw.load(&format!("grpd:log:{id}"), || Req::rpc("groups.log", log_params(&rid, latest))));
        let composer_h = 40.0;
        egui::ScrollArea::vertical().max_height((ui.available_height() - composer_h).max(80.0)).stick_to_bottom(true).auto_shrink([false, true]).show(ui, |ui| {
            let Some(v) = w::loaded(ui, &log, cx.p, cx.t) else { return };
            let evs = w::arr(v, "events");
            if !evs.iter().any(is_message) { icons::empty(ui, Icon::Chat, "No messages yet", cx.p); }
            for ev in evs {
                if is_message(ev) {
                    let text = w::s(&ev["payload"], &["text", "content"]);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(author(cx.vm, ev, &members)).strong().color(cx.p.accent));
                        ui.label(text);
                    });
                } else {
                    ui.label(RichText::new(w::s(ev, &["kind"]).replace(['.', '_'], " ")).size(crate::theme::T_SMALL).color(cx.p.dim));
                }
            }
        });
        ui.horizontal(|ui| {
            let te = ui.add(egui::TextEdit::singleline(&mut self.draft).hint_text("Message the group").desired_width(ui.available_width() - 40.0));
            let enter = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (icons::button(ui, Icon::Send, "Send", false, cx.p, cx.t).clicked() || enter) && !busy && !self.draft.trim().is_empty() {
                let p = self.send_req(id);
                self.act(cx, "groups.send", p);
                self.sending = true;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::Gw;
    use std::collections::HashMap;

    #[test]
    fn params_match_gateway_contract() {
        let s = send_params("r1", "  hi  ", "msg-1");
        assert_eq!(s["payload"], json!({"text": "hi", "thread_id": "msg-1"}));
        let c = create_params("room-1", " Team ", &["a".into(), "b".into()]);
        assert_eq!(c["members"][1], json!({"member_id": "b", "profile": "b", "handle": "b"}));
        assert_eq!(c["name"], "Team");
        let ap = json!({"kind": "approval", "member_id": "w", "task_id": "t", "execution_generation": 2, "request_id": "q"});
        let (m, p) = action_req("r1", &ap, Some("once")).unwrap();
        assert_eq!(m, "groups.approve");
        assert_eq!(p, json!({"room_id": "r1", "member_id": "w", "task_id": "t", "execution_generation": 2, "request_id": "q", "choice": "once"}));
        assert!(action_req("r1", &ap, None).is_none(), "approval needs a choice");
        let (m, p) = action_req("r1", &json!({"kind": "retry", "member_id": "w", "task_id": "t", "execution_generation": 1}), None).unwrap();
        assert_eq!(m, "groups.retry");
        assert!(p.get("choice").is_none());
        assert!(action_req("r1", &json!({"kind": "retry", "member_id": "w", "task_id": "t", "execution_generation": 0}), None).is_none());
        let id = new_id("room");
        assert!(id.chars().next().unwrap().is_ascii_alphanumeric() && id.chars().all(|c| c.is_ascii_alphanumeric() || "._:-".contains(c)));
        assert_ne!(new_id("x"), new_id("x"));
        assert_eq!(log_params("r", Some(950))["since_seq"], 750);
        assert_eq!(log_params("r", None)["since_seq"], 0);
        // Legacy tui_gateway retry row: only room_id + task_id (extra fields are rejected there).
        let (m, p) = action_req("r1", &json!({"kind": "retry", "task_id": "t"}), None).unwrap();
        assert_eq!((m, p), ("groups.retry", json!({"room_id": "r1", "task_id": "t"})));
        assert!(action_req("r1", &json!({"kind": "retry", "member_id": "w", "task_id": "t"}), None).is_none(), "canonical row needs a generation");
    }

    #[test]
    fn draft_kept_until_send_succeeds_and_resend_reuses_event_id() {
        let mut g = Groups { draft: "long message".into(), ..Default::default() };
        let p1 = g.send_req("r1");
        g.sending = true;
        assert!(!g.settle(Err("socket lost".into())));
        assert_eq!(g.draft, "long message", "failed send keeps the text");
        assert_eq!(g.note.as_deref(), Some("socket lost"));
        let p2 = g.send_req("r1");
        assert_eq!(p1["event_id"], p2["event_id"], "resend of same text is idempotent");
        g.sending = true;
        assert!(g.settle(Ok(std::sync::Arc::new(json!({"event": {}})))));
        assert!(g.draft.is_empty());
        g.draft = "other".into();
        assert_ne!(g.send_req("r1")["event_id"], p1["event_id"]);
        // A non-send action finishing does not touch the draft.
        g.sending = false;
        assert!(g.settle(Ok(std::sync::Arc::new(json!({})))));
        assert_eq!(g.draft, "other");
    }

    #[test]
    fn refetching_state_reports_loading_so_actions_are_disabled() {
        let gw = Gw::new(Some(std::sync::Arc::new(|_| Box::pin(std::future::pending()))), std::sync::Arc::new(|_| {}));
        let mut g = Groups::default();
        g.last.insert("grpd:state:r".into(), Ok(std::sync::Arc::new(json!({"driver_status": {"pending_actions": [{}]}}))));
        let fresh = gw.load("grpd:state:r", || Req::rpc("groups.state", json!({})));
        assert!(fresh.is_none(), "refetch in flight = stale");
        assert!(g.keep("grpd:state:r".into(), fresh).is_some(), "old state still shown");
    }

    #[test]
    fn demo_log_reads_with_labels() {
        let gw = Gw::fixed(Groups::default().demo().into_iter().collect::<HashMap<_, _>>());
        let log = gw.load("l", || Req::rpc("groups.log", json!({}))).unwrap().unwrap();
        let st = gw.load("s", || Req::rpc("groups.state", json!({}))).unwrap().unwrap();
        let members = w::arr(&st["room"], "members");
        let vm = crate::vm::ViewModel::new(Box::new(crate::backend::FakeBackend::default()));
        let evs = w::arr(&log, "events");
        assert_eq!(author(&vm, &evs[0], members), "You");
        assert_eq!(author(&vm, &evs[1], members), "Planner");
        assert_eq!(who(&vm, "night_shift-bot"), "Night shift bot");
        assert_eq!(w::arr(&st["driver_status"], "pending_actions").len(), 1);
    }
}
