//! E10-E16 goals, loops and heartbeats of the live rooms (`session.active_list` + `session.control.read` per room,
//! actions via `session.control`, create via `command.dispatch` / `slash.exec`), E19 attention rules
//! (`pocket.attention.read/write`) and E20 room status (`pocket.authority.read` op `room.status`).
//! Only live rooms are listed: the control read needs a runtime id and waking a room is a write.
use super::cron::{confirm_bar, dot, uid, when};
use super::{w, Cx, Gw, Page, Req};
use crate::{icons::{self, Icon}, roles::role_label, theme::Palette};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// Rooms read per refresh (one `session.control.read` each).
const MAX_ROOMS: usize = 20;
const CONTRACT: [(&str, &str); 5] = [("outcome", "Outcome"), ("verification", "Check"), ("constraints", "Constraints"), ("boundaries", "Boundaries"), ("stop_when", "Stop when")];

#[derive(Default)]
pub struct Automation {
    msg: HashMap<String, String>,
    confirm: Option<(String, Req)>,
    confirm_room: String,
    /// Gate remove awaiting confirm: (0-based index, command shown). Checked against a fresh control read on Yes.
    gate_rm: Option<(usize, String)>,
    new_kind: HashMap<String, usize>,
    new_text: HashMap<String, String>,
    gate_text: HashMap<String, String>,
    edit: Option<Edit>,
    attn: Option<(Value, String)>,
    /// Rules last sent with the current request_id: an identical retry reuses the id, changed rules get a new one.
    attn_sent: Option<Value>,
    /// Rooms with an action in flight (settled every frame, even when the room left the list).
    pending: HashSet<String>,
    /// Rooms whose goal kickoff prompt is in flight.
    kick: HashSet<String>,
    attn_msg: String,
}

/// Goal form (E12): bound to the revision it was read at.
struct Edit { room: String, title: String, contract: [String; 5], rev: String }

/// Plain text for a page error: known gateway codes get a sentence, others lose the "rpc error N:" prefix.
fn plain(e: &str) -> String {
    let code = e.strip_prefix("rpc error ").and_then(|r| r.split(':').next()).unwrap_or("");
    match code {
        "4090" => "Changed elsewhere. Reload and try again.".into(),
        "4009" => "The room is busy. Try again when it is idle.".into(),
        "4001" => "The room is no longer live.".into(),
        "4018" => "This gateway does not know that command.".into(),
        "" => e.into(),
        _ => e.splitn(2, ": ").nth(1).unwrap_or(e).into(),
    }
}

/// Visible text of a control / dispatch answer.
fn out_text(v: &Value) -> String {
    let d = if v["dispatch"].is_object() { &v["dispatch"] } else { v };
    let s = w::s(d, &["output", "notice", "message"]).trim();
    if s.is_empty() { "Done.".into() } else { s.lines().next().unwrap_or(s).chars().take(160).collect() }
}

fn secs(x: Option<f64>) -> String {
    match x.unwrap_or(0.0) as u64 { 0 => String::new(), s if s % 86_400 == 0 => format!("{}d", s / 86_400), s if s % 3600 == 0 => format!("{}h", s / 3600), s if s % 60 == 0 => format!("{}m", s / 60), s => format!("{s}s") }
}

/// Goal pieces for the card: (title, "status · turns" line, waiting text).
fn goal_line(g: &Value) -> (String, String, String) {
    let turns = match (w::n(g, &["turns_used"]), w::n(g, &["max_turns"])) { (Some(u), Some(m)) if m > 0.0 => format!(" · {u:.0}/{m:.0} turns"), _ => String::new() };
    let wait = &g["wait_barrier"];
    let waiting = if wait.is_object() {
        let why = w::s(wait, &["reason"]);
        let what = match w::s(wait, &["type"]) { "until" => format!("until {}", when(&wait["until_at"])), "session" => "for another room".into(), "pid" => "for a task".into(), o => o.into() };
        format!("Waiting {what}{}", if why.is_empty() { String::new() } else { format!(": {why}") })
    } else { String::new() };
    (w::s(g, &["title"]).into(), format!("{}{turns}", w::s(g, &["status"])), waiting)
}

/// `session.control` action for a live room.
fn ctl(room: &str, action: &str) -> Req { Req::act("session.control", json!({"session_id": room, "action": action})) }
fn dispatch(room: &str, name: &str, arg: &str) -> Req { Req::act("command.dispatch", json!({"session_id": room, "name": name, "arg": arg})) }

/// The create request (E16) for kind 0 goal, 1 loop, 2 heartbeat.
fn create_req(room: &str, kind: usize, text: &str) -> Req {
    match kind {
        0 => dispatch(room, "goal", &format!("-- {text}")),
        1 => dispatch(room, "loop", text),
        _ => Req::act("slash.exec", json!({"session_id": room, "command": format!("/heartbeat {text}")})),
    }
}

fn small(ui: &mut egui::Ui, s: impl Into<String>, p: &Palette) { ui.label(RichText::new(s.into()).size(crate::theme::T_SMALL).color(p.dim)); }

impl Automation {
    fn act(&mut self, gw: &Gw, room: &str, req: Req) { self.msg.remove(room); self.pending.insert(room.into()); gw.run(&format!("ctlact:{room}"), req); }

    /// Settle a room's finished action: refetch its control state; a `/goal` that asks to send its kickoff gets it sent.
    fn settle(&mut self, gw: &Gw, room: &str) {
        let Some(r) = gw.take(&format!("ctlact:{room}")) else { return };
        self.pending.remove(room);
        let kick = self.kick.remove(room);
        match r {
            Ok(v) => {
                // command.dispatch answers the directive at the top level; session.control (goal.resume) nests it under `dispatch`.
                let d = if v["dispatch"].is_object() { &v["dispatch"] } else { &v };
                if !kick && w::s(d, &["type"]) == "send" && !w::s(d, &["message"]).is_empty() {
                    self.act(gw, room, Req::act("prompt.submit", json!({"session_id": room, "text": w::s(d, &["message"]), "queued": true})));
                    self.kick.insert(room.into());
                }
                self.msg.insert(room.into(), if kick { "Goal started.".into() } else { out_text(&v) });
                gw.forget(&format!("ctl:{room}"));
            }
            Err(e) if kick => { self.msg.insert(room.into(), format!("Goal set, not started: {}", e.splitn(2, ": ").nth(1).unwrap_or(&e))); }
            Err(e) => { self.msg.insert(room.into(), plain(&e)); }
        }
    }

    fn room(&mut self, ui: &mut egui::Ui, cx: &mut Cx, row: &Value) {
        let (gw, p, t) = (cx.gw, cx.p, cx.t);
        let id = w::s(row, &["id"]).to_string();
        let title = match w::s(row, &["title"]) { "" => "Room", s => s }.to_string();
        let rid = id.clone();
        let r = gw.load(&format!("ctl:{id}"), || Req::rpc("session.control.read", json!({"session_id": rid})));
        egui::Frame::none().fill(p.card).rounding(crate::theme::R_SM).inner_margin(crate::theme::S2).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(&title).strong());
                small(ui, w::s(row, &["status"]), p);
                if gw.busy(&format!("ctlact:{id}")) { small(ui, "Working…", p); }
                if let Some(m) = self.msg.get(&id) { small(ui, m.clone(), p); }
            });
            if self.confirm_room == id {
                if let Some(req) = confirm_bar(ui, &mut self.confirm, p) { let cur = r.as_ref().and_then(|x| x.as_deref().ok()); self.confirmed(gw, &id, cur, req); }
            }
            let Some(v) = w::loaded(ui, &r, p, t) else { return };
            let c = &v["control"];
            let mut any = false;
            if c["goal"].is_object() { any = true; self.goal(ui, gw, p, t, &id, &c["goal"], w::s(c, &["revision"])); }
            if c["loop"].is_object() { any = true; self.looped(ui, gw, p, &id, &c["loop"]); }
            if c["heartbeat"].is_object() { any = true; self.heartbeat(ui, gw, p, &id, &c["heartbeat"]); }
            if !any { small(ui, "No goal, loop or heartbeat.", p); }
            self.create(ui, gw, &id);
        });
        ui.add_space(crate::theme::S1);
    }

    fn ask(&mut self, room: &str, text: String, req: Req) { self.gate_rm = None; self.confirm = Some((text, req)); self.confirm_room = room.into(); }

    /// Run a confirmed request. A gate remove goes by index only, so it is sent only when the fresh control read
    /// (refetched when the confirm was asked) still has the same command at that index.
    fn confirmed(&mut self, gw: &Gw, room: &str, ctl: Option<&Value>, req: Req) {
        if let Some((i, cmd)) = self.gate_rm.take() {
            let now = ctl.and_then(|v| v["control"]["goal"]["gates"].get(i)).map(|g| w::s(g, &["command"]));
            if now != Some(cmd.as_str()) { self.msg.insert(room.into(), "Gates changed. Check the list and try again.".into()); return; }
        }
        self.act(gw, room, req);
    }

    #[allow(clippy::too_many_arguments)]
    fn goal(&mut self, ui: &mut egui::Ui, gw: &Gw, p: &Palette, t: f64, id: &str, g: &Value, rev: &str) {
        let (title, state, waiting) = goal_line(g);
        let status = w::s(g, &["status"]);
        ui.horizontal(|ui| {
            dot(ui, match status { "active" => p.working, "paused" => p.idle, "done" => p.done, _ => p.blocked });
            ui.label(RichText::new("Goal").color(p.dim));
            ui.label(RichText::new(&title).strong());
            small(ui, state, p);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(ui, Icon::Close, "Clear goal", false, p, t).clicked() { self.ask(id, format!("Clear goal \"{title}\""), ctl(id, "goal.clear")); }
                if icons::button(ui, Icon::Settings, "Edit goal", self.edit.as_ref().is_some_and(|e| e.room == id), p, t).clicked() {
                    self.edit = if self.edit.as_ref().is_some_and(|e| e.room == id) { None } else {
                        Some(Edit { room: id.into(), title: title.clone(), contract: CONTRACT.map(|(k, _)| w::s(&g["contract"], &[k]).to_string()), rev: rev.into() })
                    };
                }
                if status == "paused" { if ui.small_button("Resume").clicked() { self.act(gw, id, ctl(id, "goal.resume")); } }
                else if status == "active" && ui.small_button("Pause").clicked() { self.act(gw, id, ctl(id, "goal.pause")); }
                if !waiting.is_empty() && ui.small_button("Skip wait").clicked() { self.act(gw, id, ctl(id, "goal.unwait")); }
            });
        });
        if !waiting.is_empty() { small(ui, waiting, p); }
        for k in ["paused_reason", "last_reason"] { let s = w::s(g, &[k]); if !s.is_empty() { small(ui, s, p); } }
        for (i, s) in w::arr(g, "subgoals").iter().enumerate() { small(ui, format!("  {}. {}", i + 1, s.as_str().unwrap_or("")), p); }
        // E13 gates: shell checks run after each goal turn (via `/goal gate`, which session.control refuses).
        for (i, gate) in w::arr(g, "gates").iter().enumerate() {
            ui.horizontal(|ui| {
                small(ui, format!("Gate {}: $ {}", i + 1, w::s(gate, &["command"])), p);
                if let Some(x) = w::n(gate, &["last_exit_code"]) { small(ui, format!("exit {x:.0}"), p); }
                // ponytail: the gateway removes by index only (`gate remove N`); a fresh read is compared on Yes, so the race is one round trip. A remove-by-revision action would close it.
                if icons::button_sized(ui, Icon::Close, "Remove gate", false, p, t, 20.0).clicked() {
                    let cmd = w::s(gate, &["command"]).to_string();
                    self.ask(id, format!("Remove gate {}: `{cmd}`", i + 1), dispatch(id, "goal", &format!("gate remove {}", i + 1)));
                    self.gate_rm = Some((i, cmd));
                    gw.forget(&format!("ctl:{id}")); // fresh read while the confirm is shown
                }
            });
        }
        ui.horizontal(|ui| {
            let txt = self.gate_text.entry(id.into()).or_default();
            ui.add(egui::TextEdit::singleline(txt).hint_text("Gate command (runs after each turn)").desired_width(260.0));
            let cmd = txt.trim().to_string();
            if ui.add_enabled(!cmd.is_empty(), egui::Button::new("Add gate").small()).clicked() {
                self.ask(id, format!("Run `{cmd}` in a shell after every goal turn"), dispatch(id, "goal", &format!("gate add {cmd}")));
                self.gate_text.remove(id);
            }
        });
        if let Some(e) = self.edit.as_mut().filter(|e| e.room == id) {
            ui.add(egui::TextEdit::singleline(&mut e.title).hint_text("Goal").desired_width(f32::INFINITY));
            egui::Grid::new(("goal_form", id)).num_columns(2).show(ui, |ui| for (i, (_, l)) in CONTRACT.iter().enumerate() {
                ui.label(RichText::new(*l).color(p.dim)); ui.add(egui::TextEdit::multiline(&mut e.contract[i]).desired_rows(1).desired_width(360.0)); ui.end_row();
            });
            let save = ui.add_enabled(!e.title.trim().is_empty(), egui::Button::new("Save")).clicked();
            if save {
                let contract: serde_json::Map<String, Value> = CONTRACT.iter().zip(&e.contract).map(|((k, _), v)| (k.to_string(), json!(v))).collect();
                let req = Req::act("session.control", json!({"session_id": id, "action": "goal.configure", "args": {"title": e.title.trim(), "contract": contract, "expected_revision": e.rev}}));
                self.edit = None;
                self.act(gw, id, req);
            }
        }
    }

    fn looped(&mut self, ui: &mut egui::Ui, gw: &Gw, p: &Palette, id: &str, l: &Value) {
        let status = w::s(l, &["status"]);
        ui.horizontal(|ui| {
            dot(ui, if status == "active" { p.working } else { p.idle });
            ui.label(RichText::new("Loop").color(p.dim));
            ui.label(RichText::new(w::s(l, &["prompt"]).chars().take(80).collect::<String>()).strong());
            let every = secs(w::n(l, &["current_delay", "interval_seconds"]));
            small(ui, format!("{status}{}{}", if every.is_empty() { String::new() } else { format!(" · every {every}") }, w::n(l, &["ticks_fired"]).map(|n| format!(" · {n:.0} runs")).unwrap_or_default()), p);
            if l["deferred_by_goal"].as_bool() == Some(true) { small(ui, "waits for goal", p); }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Stop").clicked() { self.ask(id, "Stop the loop".into(), ctl(id, "loop.stop")); }
                if status == "paused" { if ui.small_button("Resume").clicked() { self.act(gw, id, ctl(id, "loop.resume")); } }
                else if ui.small_button("Pause").clicked() { self.act(gw, id, ctl(id, "loop.pause")); }
            });
        });
        let next = when(&l["next_due_at"]);
        if status == "active" && !next.is_empty() { small(ui, format!("Next {next} UTC"), p); }
    }

    fn heartbeat(&mut self, ui: &mut egui::Ui, gw: &Gw, p: &Palette, id: &str, h: &Value) {
        let status = w::s(h, &["status"]);
        ui.horizontal(|ui| {
            dot(ui, if status == "active" { p.working } else { p.idle });
            ui.label(RichText::new("Heartbeat").color(p.dim));
            ui.label(RichText::new(w::s(h, &["prompt"]).chars().take(80).collect::<String>()).strong());
            small(ui, format!("{status} · every {} · {} fired", secs(w::n(h, &["interval_seconds"])), w::n(h, &["fire_count"]).unwrap_or(0.0)), p);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Clear").clicked() { self.ask(id, "Clear the heartbeat".into(), ctl(id, "heartbeat.clear")); }
                if status == "paused" { if ui.small_button("Resume").clicked() { self.act(gw, id, ctl(id, "heartbeat.resume")); } }
                else if ui.small_button("Pause").clicked() { self.act(gw, id, ctl(id, "heartbeat.pause")); }
            });
        });
    }

    fn create(&mut self, ui: &mut egui::Ui, gw: &Gw, id: &str) {
        ui.horizontal(|ui| {
            let kind = self.new_kind.entry(id.into()).or_default();
            egui::ComboBox::from_id_salt(("new_kind", id)).width(84.0).selected_text(["Goal", "Loop", "Heartbeat"][*kind]).show_ui(ui, |ui| {
                for (i, l) in ["Goal", "Loop", "Heartbeat"].iter().enumerate() { ui.selectable_value(kind, i, *l); }
            });
            let k = *kind;
            let hint = ["What should the bot reach?", "30m check the build", "every 1h look for new issues"][k];
            let txt = self.new_text.entry(id.into()).or_default();
            ui.add(egui::TextEdit::singleline(txt).hint_text(hint).desired_width(300.0));
            let text = txt.trim().to_string();
            if ui.add_enabled(!text.is_empty(), egui::Button::new("Set")).on_hover_text(["Sets the goal and starts it", "Repeats a prompt: [interval] <prompt>", "Re-enters when idle: every <interval> <prompt>"][k]).clicked() {
                self.new_text.remove(id);
                self.act(gw, id, create_req(id, k, &text));
            }
        });
    }

    fn attention(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let (gw, p, t) = (cx.gw, cx.p, cx.t);
        if let Some(r) = gw.take("attnact") {
            match r { Ok(_) => { self.attn = None; self.attn_sent = None; self.attn_msg = "Saved.".into(); gw.forget("attn"); } Err(e) => self.attn_msg = plain(&e) }
        }
        let r = gw.load("attn", || Req::rpc("pocket.attention.read", json!({})));
        let Some(v) = w::loaded(ui, &r, p, t) else { return };
        let (draft, rid) = self.attn.get_or_insert_with(|| (v.clone(), uid()));
        egui::Grid::new("attn").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
            for (k, l) in [("question", "Questions"), ("failed", "Failures"), ("completed", "Finished work")] {
                ui.label(RichText::new(l).color(p.dim));
                let cur = draft["classes"][k].as_str().unwrap_or("alert").to_string();
                egui::ComboBox::from_id_salt(("attn", k)).selected_text(&cur).show_ui(ui, |ui| for m in ["alert", "silent", "off"] {
                    if ui.selectable_label(cur == m, m).clicked() { draft["classes"][k] = json!(m); }
                });
                ui.end_row();
            }
            ui.label(RichText::new("Quiet hours").color(p.dim));
            ui.horizontal(|ui| {
                let q = &mut draft["quiet"];
                let mut on = q["enabled"].as_bool().unwrap_or(false);
                if ui.checkbox(&mut on, "").changed() { q["enabled"] = json!(on); }
                for k in ["start", "end"] {
                    let mut s = q[k].as_str().unwrap_or("22:00").to_string();
                    if ui.add(egui::TextEdit::singleline(&mut s).desired_width(44.0)).changed() { q[k] = json!(s); }
                }
                let mut tz = q["time_zone"].as_str().unwrap_or("UTC").to_string();
                if ui.add(egui::TextEdit::singleline(&mut tz).hint_text("Time zone").desired_width(110.0)).changed() { q["time_zone"] = json!(tz); }
            });
            ui.end_row();
            ui.label(RichText::new("Allow when quiet").color(p.dim));
            ui.horizontal(|ui| for k in ["question", "failed", "completed"] {
                let list = draft["quiet"]["allow_during_quiet"].as_array().cloned().unwrap_or_default();
                let mut on = list.iter().any(|x| x == k);
                if ui.checkbox(&mut on, k).changed() {
                    let mut l: Vec<Value> = list.into_iter().filter(|x| x != k).collect();
                    if on { l.push(json!(k)); }
                    draft["quiet"]["allow_during_quiet"] = json!(l);
                }
            });
            ui.end_row();
            ui.label(RichText::new("Lock screen").color(p.dim));
            let cur = draft["lock_screen"].as_str().unwrap_or("type_only").to_string();
            ui.horizontal(|ui| for (m, l) in [("type_only", "Kind only"), ("hidden", "Hidden")] {
                if ui.selectable_label(cur == m, l).clicked() { draft["lock_screen"] = json!(m); }
            });
            ui.end_row();
        });
        let mut reload = false;
        ui.horizontal(|ui| {
            if ui.add_enabled(!gw.busy("attnact"), egui::Button::new("Save")).clicked() {
                let rules = json!({"classes": draft["classes"], "quiet": draft["quiet"], "lock_screen": draft["lock_screen"]});
                // Same request_id only for an identical retry (a lost answer is not applied twice); changed rules get a new id,
                // else the gateway would replay the first receipt and drop the edit.
                if self.attn_sent.as_ref().is_some_and(|s| *s != rules) { *rid = uid(); }
                self.attn_sent = Some(rules.clone());
                gw.run("attnact", Req::act("pocket.attention.write", json!({"request_id": rid, "revision": draft["revision"], "rules": rules})));
                self.attn_msg.clear();
            }
            reload = ui.small_button("Reload").clicked();
            if !self.attn_msg.is_empty() { small(ui, self.attn_msg.clone(), p); }
        });
        if reload { self.attn = None; self.attn_sent = None; self.attn_msg.clear(); gw.forget("attn"); }
    }

    fn status(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let (gw, p, t) = (cx.gw, cx.p, cx.t);
        let r = gw.load("rs:rooms", || Req::get(format!("/api/sessions?limit={MAX_ROOMS}&order=recent")));
        let Some(v) = w::loaded(ui, &r, p, t) else { return };
        let rows = w::arr(v, "sessions");
        if rows.is_empty() { small(ui, "No rooms.", p); }
        egui::Grid::new("room_status").striped(true).num_columns(4).show(ui, |ui| for s in rows.iter().take(MAX_ROOMS) {
            let (id, prof) = (w::s(s, &["id"]).to_string(), w::s(s, &["profile"]).to_string());
            ui.label(match w::s(s, &["title"]) { "" => "Room", x => x });
            ui.label(RichText::new(role_label(&prof)).color(p.dim));
            if prof.is_empty() { ui.label(""); ui.label(""); ui.end_row(); continue; }
            let params = json!({"profile_name": prof, "session_id": id, "project_id": s.get("project_id").cloned().unwrap_or(Value::Null), "operation": "room.status", "params": {"session_id": id}});
            let r = gw.load(&format!("rs:{id}"), || Req::rpc("pocket.authority.read", params));
            match &r {
                None => { ui.label(RichText::new("…").color(p.dim)); ui.label(""); }
                Some(Err(e)) => { ui.label(RichText::new(plain(e)).color(p.blocked).size(crate::theme::T_SMALL)); ui.label(""); }
                Some(Ok(v)) => { let (state, extra) = room_status(&v["result"]); ui.label(state); small(ui, extra, p); }
            }
            ui.end_row();
        });
    }
}

/// E20 row: (turn state, "N queued · M unknown · restarted").
fn room_status(r: &Value) -> (String, String) {
    let state = match w::s(&r["turn"], &["state"]) { "running" => "Working", "idle" => "Idle", "" => "", _ => "Unknown" };
    let mut extra = vec![];
    if let Some(q) = w::n(&r["queued"], &["count"]).filter(|q| *q > 0.0) { extra.push(format!("{q:.0} queued{}", if r["capped"].as_bool() == Some(true) { "+" } else { "" })); }
    if let Some(u) = w::n(r, &["unknown_count"]).filter(|u| *u > 0.0) { extra.push(format!("{u:.0} unknown")); }
    (state.into(), extra.join(" · "))
}

impl Page for Automation {
    fn title(&self) -> &'static str { "Automation" }
    fn icon(&self) -> Icon { Icon::Loop }
    fn demo(&self) -> Vec<(String, Value)> {
        vec![
            ("session.active_list".into(), json!({"sessions": [{"id": "rt-1", "title": "Build triage", "status": "working"}, {"id": "rt-2", "title": "Release prep", "status": "idle"}]})),
            ("session.control.read".into(), json!({"control": {
                "goal": {"title": "Every failing build is triaged", "status": "active", "turns_used": 3, "max_turns": 20, "subgoals": ["Group failures by cause"],
                    "contract": {"outcome": "A cause for each failure", "verification": "Linked log lines", "constraints": "", "boundaries": "Read-only", "stop_when": "Suite is green"},
                    "gates": [{"command": "cargo test --offline", "attempts": 1, "last_exit_code": 0}], "wait_barrier": {"type": "until", "until_at": 1_766_060_000.0, "reason": "next nightly"}},
                "loop": {"prompt": "Check the nightly build", "status": "active", "interval_seconds": 1800, "current_delay": 1800, "ticks_fired": 4, "deferred_by_goal": true},
                "heartbeat": {"prompt": "Look for new issues", "status": "paused", "interval_seconds": 3600, "fire_count": 2},
                "revision": "r1"}})),
            ("session.control".into(), json!({"control": {"goal": null, "loop": null, "heartbeat": null, "revision": ""}, "dispatch": {"type": "exec", "output": "✓ Goal cleared."}})),
            ("command.dispatch".into(), json!({"type": "exec", "output": "Loop set."})),
            ("pocket.attention.read".into(), json!({"protocol": "pocket-attention-v1", "revision": 2, "classes": {"question": "alert", "failed": "alert", "completed": "silent"},
                "quiet": {"enabled": true, "start": "22:00", "end": "07:00", "time_zone": "UTC", "allow_during_quiet": ["question"]}, "lock_screen": "type_only"})),
            (format!("/api/sessions?limit={MAX_ROOMS}&order=recent"), json!({"sessions": [{"id": "s1", "title": "Build triage", "profile": "build-doctor"}, {"id": "s2", "title": "Release prep", "profile": "release-captain"}]})),
            ("pocket.authority.read".into(), json!({"protocol": "pocket-authority-read-v1", "operation": "room.status", "result": {"turn": {"state": "running"}, "queued": {"count": 1}, "unknown_count": 0, "capped": false}})),
        ]
    }
    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        for room in self.pending.clone() { self.settle(cx.gw, &room); }
        if w::header(ui, "Automation", cx.p, cx.t) { for k in ["live", "ctl:*", "attn", "rs:*"] { cx.gw.forget(k); } self.attn = None; }
        egui::ScrollArea::vertical().id_salt("auto_scroll").auto_shrink([false, false]).show(ui, |ui| {
            egui::CollapsingHeader::new("Goals, loops, heartbeats").default_open(true).show(ui, |ui| {
                let r = cx.gw.load("live", || Req::rpc("session.active_list", json!({})));
                let Some(v) = w::loaded(ui, &r, cx.p, cx.t) else { return };
                let rows = w::arr(v, "sessions");
                if rows.is_empty() { small(ui, "No live rooms. Open a room to set a goal, loop or heartbeat.", cx.p); }
                for row in rows.iter().take(MAX_ROOMS) { self.room(ui, cx, row); }
                if rows.len() > MAX_ROOMS { small(ui, format!("{} more live rooms not shown.", rows.len() - MAX_ROOMS), cx.p); }
            });
            egui::CollapsingHeader::new("Room status").default_open(false).show(ui, |ui| self.status(ui, cx));
            egui::CollapsingHeader::new("Attention rules").default_open(false).show(ui, |ui| self.attention(ui, cx));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsing_and_plain_errors() {
        let d: HashMap<String, Value> = Automation::default().demo().into_iter().collect();
        let (title, state, waiting) = goal_line(&d["session.control.read"]["control"]["goal"]);
        assert_eq!((title.as_str(), state.as_str()), ("Every failing build is triaged", "active · 3/20 turns"));
        assert!(waiting.starts_with("Waiting until 12-18 ") && waiting.ends_with(": next nightly"), "{waiting}");
        assert_eq!(goal_line(&json!({"title": "x", "status": "paused", "wait_barrier": {"type": "pid", "reason": ""}})).2, "Waiting for a task");
        assert_eq!(plain("rpc error 4090: goal state changed; review"), "Changed elsewhere. Reload and try again.");
        assert_eq!(plain("rpc error 4004: unknown action: x"), "unknown action: x");
        assert_eq!(plain("Not signed in."), "Not signed in.");
        assert_eq!(out_text(&d["session.control"]), "✓ Goal cleared.");
        assert_eq!((secs(Some(1800.0)).as_str(), secs(Some(7200.0)).as_str(), secs(None).as_str()), ("30m", "2h", ""));
        assert_eq!(room_status(&d["pocket.authority.read"]["result"]), ("Working".into(), "1 queued".into()));
        assert_eq!(create_req("rt", 0, "pause the world"), Req::act("command.dispatch", json!({"session_id": "rt", "name": "goal", "arg": "-- pause the world"})));
        assert_eq!(create_req("rt", 2, "every 1h x"), Req::act("slash.exec", json!({"session_id": "rt", "command": "/heartbeat every 1h x"})));
    }

    #[test]
    fn goal_send_result_submits_kickoff() {
        let gw = Gw::fixed(HashMap::from([
            ("command.dispatch".to_string(), json!({"type": "send", "notice": "Goal set", "message": "Work toward: X"})),
            ("prompt.submit".to_string(), json!({"status": "queued"})),
        ]));
        let mut a = Automation::default();
        a.act(&gw, "rt", create_req("rt", 0, "X"));
        a.settle(&gw, "rt"); // dispatch answered: kickoff sent
        assert_eq!(a.msg["rt"], "Goal set");
        a.settle(&gw, "rt"); // prompt.submit answered
        assert_eq!(a.msg["rt"], "Goal started.");
        assert!(a.pending.is_empty() && a.kick.is_empty());
        let gw = Gw::fixed(HashMap::from([("command.dispatch".to_string(), json!({"type": "send", "message": "Work toward: X"}))]));
        a.act(&gw, "rt", create_req("rt", 0, "X"));
        a.settle(&gw, "rt");
        a.settle(&gw, "rt");
        assert_eq!(a.msg["rt"], "Goal set, not started: no answer for prompt.submit");
        assert!(gw.result("ctlact:rt").is_none());
    }

    #[test]
    fn gate_remove_checks_fresh_read() {
        let gw = Gw::fixed(HashMap::from([("command.dispatch".to_string(), json!({"type": "exec", "output": "Gate removed."}))]));
        let ctl_with = |c: &str| json!({"control": {"goal": {"gates": [{"command": "a"}, {"command": c}]}}});
        let mut a = Automation::default();
        let req = dispatch("rt", "goal", "gate remove 2");
        a.gate_rm = Some((1, "b".into()));
        a.confirmed(&gw, "rt", Some(&ctl_with("c")), req.clone());
        assert!(a.pending.is_empty() && gw.result("ctlact:rt").is_none(), "changed list: nothing sent");
        assert_eq!(a.msg["rt"], "Gates changed. Check the list and try again.");
        a.gate_rm = Some((1, "b".into()));
        a.confirmed(&gw, "rt", None, req.clone());
        assert!(a.pending.is_empty(), "no fresh read yet: nothing sent");
        a.gate_rm = Some((1, "b".into()));
        a.confirmed(&gw, "rt", Some(&ctl_with("b")), req);
        assert!(a.pending.contains("rt") && a.gate_rm.is_none(), "same command: sent");
    }

    #[test]
    fn goal_resume_submits_nested_dispatch() {
        let gw = Gw::fixed(HashMap::from([
            ("session.control".to_string(), json!({"control": {}, "dispatch": {"type": "send", "notice": "Goal resumed: X", "message": "Continue toward: X"}})),
            ("prompt.submit".to_string(), json!({"status": "queued"})),
        ]));
        let mut a = Automation::default();
        a.act(&gw, "rt", ctl("rt", "goal.resume"));
        a.settle(&gw, "rt");
        assert_eq!(a.msg["rt"], "Goal resumed: X");
        assert!(a.kick.contains("rt"), "kickoff sent");
        a.settle(&gw, "rt");
        assert_eq!(a.msg["rt"], "Goal started.");
        // an exec dispatch (e.g. goal.clear) sends nothing
        let gw = Gw::fixed(Automation::default().demo().into_iter().collect());
        a.act(&gw, "rt", ctl("rt", "goal.clear"));
        a.settle(&gw, "rt");
        assert!(a.kick.is_empty() && a.pending.is_empty());
    }

    #[test]
    fn renders_from_demo_and_saves_attention() {
        let mut vm = crate::vm::ViewModel::new(Box::new(crate::backend::FakeBackend::default()));
        let mut d: HashMap<String, Value> = Automation::default().demo().into_iter().collect();
        d.insert("pocket.attention.write".into(), d["pocket.attention.read"].clone());
        let gw = Gw::fixed(d);
        let mut pg = Automation::default();
        let ctx = egui::Context::default();
        let mut frame = |pg: &mut Automation| { let _ = ctx.run(Default::default(), |ctx| { egui::CentralPanel::default().show(ctx, |ui| pg.ui(ui, &mut Cx { vm: &mut vm, gw: &gw, p: &crate::theme::DARK, t: 0.0 })); }); };
        frame(&mut pg);
        assert!(gw.result("ctl:rt-1").is_some() && gw.result("ctl:rt-2").is_some(), "one control read per live room");
        // attention section: build the draft directly and save it
        let mut ui_pg = Automation::default();
        let _ = egui::Context::default().run(Default::default(), |ctx| { egui::CentralPanel::default().show(ctx, |ui| ui_pg.attention(ui, &mut Cx { vm: &mut vm, gw: &gw, p: &crate::theme::DARK, t: 0.0 })); });
        let (draft, rid) = ui_pg.attn.clone().unwrap();
        assert_eq!((draft["revision"].as_i64(), rid.len()), (Some(2), 32));
        gw.run("attnact", Req::act("pocket.attention.write", json!({"request_id": rid, "revision": 2, "rules": {}})));
        let _ = egui::Context::default().run(Default::default(), |ctx| { egui::CentralPanel::default().show(ctx, |ui| ui_pg.attention(ui, &mut Cx { vm: &mut vm, gw: &gw, p: &crate::theme::DARK, t: 0.0 })); });
        assert_eq!(ui_pg.attn_msg, "Saved.");
    }
}
