//! E17 scheduled jobs (`/api/cron/jobs*`) and E18 missions (`/api/plugins/kanban/{schedules,proposals,tries}`).
//! Job edit is not offered: the route is `PUT` and the page transport has no PUT (see LANE-REPORT-sched.md).
use super::{w, Cx, Gw, Page, Req};
use crate::{icons::{self, Icon}, roles::role_label, theme::Palette};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

const ACT: &str = "cronact";
const KB: &str = "/api/plugins/kanban";

#[derive(Default)]
pub struct Cron {
    tab: usize,
    msg: String,
    confirm: Option<(String, Req)>,
    open: Option<String>,
    f: Form,
}

#[derive(Default)]
struct Form { show: bool, name: String, schedule: String, prompt: String, bot: String, room: String, minutes: String, bots: Vec<String> }

/// Fresh id for a write that the gateway de-duplicates (`[A-Za-z0-9_-]`, 32 chars).
pub(super) fn uid() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:024x}{:08x}", t, N.fetch_add(1, Ordering::Relaxed) as u32)
}

/// Short time: unix seconds or an ISO string -> "MM-DD HH:MM" (UTC for numbers, as given for text).
pub(super) fn when(v: &Value) -> String {
    if let Some(s) = v.as_str() { return s.get(5..16).map(|x| x.replace('T', " ")).unwrap_or_else(|| s.into()); }
    let Some(t) = v.as_f64().filter(|t| *t > 0.0) else { return String::new() };
    let (days, secs) = ((t as i64).div_euclid(86_400), (t as i64).rem_euclid(86_400));
    // civil-from-days (Howard Hinnant), month and day only
    let z = days + 719_468;
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    format!("{m:02}-{d:02} {:02}:{:02}", secs / 3600, secs % 3600 / 60)
}

/// Bot picker over `/api/profiles`: shows role labels, stores the raw profile id.
pub(super) fn bot_pick(ui: &mut egui::Ui, salt: &str, gw: &Gw, sel: &mut String) {
    let r = gw.load("profiles", || Req::get("/api/profiles"));
    let names: Vec<String> = match &r { Some(Ok(v)) => w::arr(v, "profiles").iter().map(|p| w::s(p, &["name"]).to_string()).filter(|n| !n.is_empty()).collect(), _ => vec![] };
    let shown = if sel.is_empty() { "Bot…".to_string() } else { role_label(sel) };
    egui::ComboBox::from_id_salt(salt).selected_text(shown).show_ui(ui, |ui| for n in &names { ui.selectable_value(sel, n.clone(), role_label(n)); });
}

/// Room picker over the 20 newest rooms (stored ids). A bearer may only create missions and tries in its own rooms.
fn room_pick(ui: &mut egui::Ui, salt: &str, gw: &Gw, sel: &mut String) {
    let r = gw.load("rooms", || Req::get("/api/sessions?limit=20&order=recent"));
    let rows: Vec<(String, String)> = match &r { Some(Ok(v)) => w::arr(v, "sessions").iter().map(|s| (w::s(s, &["id"]).to_string(), match w::s(s, &["title"]) { "" => "Room".to_string(), t => t.chars().take(40).collect() })).collect(), _ => vec![] };
    let shown = rows.iter().find(|(id, _)| id == sel).map_or("Room…".to_string(), |(_, t)| t.clone());
    egui::ComboBox::from_id_salt(salt).selected_text(shown).show_ui(ui, |ui| for (id, t) in &rows { ui.selectable_value(sel, id.clone(), t); });
}

/// Yes/No line for a pending risky action. Returns the request to run when confirmed.
pub(super) fn confirm_bar(ui: &mut egui::Ui, c: &mut Option<(String, Req)>, p: &Palette) -> Option<Req> {
    let mut go = None;
    if let Some((text, req)) = c.clone() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{text}?")).color(p.blocked));
            if ui.button("Yes").clicked() { go = Some(req); *c = None; }
            if ui.button("No").clicked() { *c = None; }
        });
    }
    go
}

/// Plain text after a write: the gateway's warning when it sent one, else "Done.".
pub(super) fn done_text(v: &Value) -> String {
    let warn = w::s(v, &["warning"]);
    if warn.is_empty() { "Done.".into() } else { warn.into() }
}

/// Small state dot.
pub(super) fn dot(ui: &mut egui::Ui, c: egui::Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 14.0), egui::Sense::hover());
    ui.painter().circle_filled(r.center(), 4.0, c);
}

/// Short line for a cron job: (name, schedule, paused).
fn job_line(j: &Value) -> (String, String, bool) {
    let name = w::s(j, &["name"]);
    let name = if name.is_empty() { w::s(j, &["prompt"]).lines().next().unwrap_or("").chars().take(60).collect() } else { name.to_string() };
    let paused = w::s(j, &["state"]) == "paused" || j.get("enabled").and_then(Value::as_bool) == Some(false);
    (name, w::s(j, &["schedule_display", "schedule"]).to_string(), paused)
}

/// "max min" field -> max_runtime_seconds: default 30 min, clamped to 1..=cap minutes (no overflow on huge input).
fn runtime_secs(s: &str, cap_min: u64) -> u64 { s.trim().parse::<u64>().unwrap_or(30).clamp(1, cap_min) * 60 }

fn job_path(j: &Value, tail: &str) -> String { format!("/api/cron/jobs/{}{tail}", w::enc(w::s(j, &["id"]))) }

impl Cron {
    fn act(&mut self, gw: &Gw, req: Req) { self.msg.clear(); gw.run(ACT, req); }

    fn jobs(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let (gw, p, t) = (cx.gw, cx.p, cx.t);
        if self.f.show {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.f.name).hint_text("Name").desired_width(120.0));
                ui.add(egui::TextEdit::singleline(&mut self.f.schedule).hint_text("every 1h / 0 9 * * *").desired_width(140.0));
            });
            ui.add(egui::TextEdit::multiline(&mut self.f.prompt).hint_text("Prompt").desired_rows(2).desired_width(f32::INFINITY));
            let ok = !self.f.schedule.trim().is_empty() && !self.f.prompt.trim().is_empty();
            if ui.add_enabled(ok, egui::Button::new("Create")).clicked() {
                let b = json!({"name": self.f.name.trim(), "schedule": self.f.schedule.trim(), "prompt": self.f.prompt.trim(), "deliver": "local"});
                self.act(gw, Req::post("/api/cron/jobs", b));
                self.f = Form::default();
            }
            ui.separator();
        }
        let r = gw.load("cron:jobs", || Req::get("/api/cron/jobs"));
        let Some(v) = w::loaded(ui, &r, p, t) else { return };
        let jobs = w::arr(v, "jobs");
        if jobs.is_empty() { ui.label(RichText::new("No scheduled jobs.").color(p.dim)); }
        for j in jobs {
            let (name, sched, paused) = job_line(j);
            let id = w::s(j, &["id"]).to_string();
            ui.horizontal(|ui| {
                dot(ui, if paused { p.idle } else { p.done });
                ui.label(RichText::new(&name).strong());
                ui.label(RichText::new(&sched).color(p.dim));
                let next = when(&j["next_run_at"]);
                if !paused && !next.is_empty() { ui.label(RichText::new(format!("next {next}")).color(p.dim).size(crate::theme::T_SMALL)); }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icons::button(ui, Icon::Close, "Delete", false, p, t).clicked() { self.confirm = Some((format!("Delete \"{name}\""), Req::delete(job_path(j, "")))); }
                    if ui.add_enabled_ui(!gw.busy(ACT), |ui| icons::button(ui, Icon::Send, "Run now", false, p, t)).inner.clicked() {
                        self.confirm = Some((format!("Run \"{name}\" now (a full paid run{})", if paused { "; overrides the pause" } else { "" }), Req::post(job_path(j, "/trigger"), json!({}))));
                    }
                    let (lbl, tail) = if paused { ("Resume", "/resume") } else { ("Pause", "/pause") };
                    if ui.small_button(lbl).clicked() { self.act(gw, Req::post(job_path(j, tail), json!({}))); }
                    let open = self.open.as_deref() == Some(id.as_str());
                    if icons::button(ui, Icon::Jobs, "Runs", open, p, t).clicked() { self.open = if open { None } else { Some(id.clone()) }; }
                });
            });
            if self.open.as_deref() == Some(id.as_str()) {
                let path = job_path(j, "/runs?limit=10");
                let r = gw.load(&format!("cron:runs:{id}"), || Req::get(path));
                if let Some(rv) = w::loaded(ui, &r, p, t) {
                    let runs = w::arr(rv, "runs");
                    if runs.is_empty() { ui.label(RichText::new("No runs yet.").color(p.dim)); }
                    for run in runs.iter().take(10) {
                        let state = if run["is_active"].as_bool() == Some(true) { "running" } else { w::s(run, &["status", "end_reason"]) };
                        ui.label(RichText::new(format!("  {}  {}  {}", when(&run["started_at"]), w::s(run, &["title", "preview"]), state)).size(crate::theme::T_SMALL).color(p.dim));
                    }
                }
            }
        }
    }

    fn missions(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let (gw, p, t) = (cx.gw, cx.p, cx.t);
        if self.f.show {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.f.name).hint_text("Mission title").desired_width(160.0));
                ui.add(egui::TextEdit::singleline(&mut self.f.schedule).hint_text("every 1d").desired_width(90.0));
                bot_pick(ui, "mission_bot", gw, &mut self.f.bot);
                room_pick(ui, "mission_room", gw, &mut self.f.room);
                ui.add(egui::TextEdit::singleline(&mut self.f.minutes).hint_text("max min").desired_width(56.0));
            });
            let secs = runtime_secs(&self.f.minutes, 240);
            let ok = !self.f.name.trim().is_empty() && !self.f.schedule.trim().is_empty() && !self.f.bot.is_empty() && !self.f.room.is_empty();
            if ui.add_enabled(ok, egui::Button::new("Create")).clicked() {
                let b = json!({"schedule": self.f.schedule.trim(), "mission": {"title": self.f.name.trim(), "assignee": self.f.bot, "max_runtime_seconds": secs, "session_id": self.f.room}});
                self.act(gw, Req::post(format!("{KB}/schedules"), b));
                self.f = Form::default();
            }
            ui.label(RichText::new("At most once an hour. Each run makes one card for review.").size(crate::theme::T_SMALL).color(p.dim));
            ui.separator();
        }
        let r = gw.load("kb:sched", || Req::get(format!("{KB}/schedules")));
        let Some(v) = w::loaded(ui, &r, p, t) else { return };
        let rows = w::arr(v, "schedules");
        if rows.is_empty() { ui.label(RichText::new("No mission schedules.").color(p.dim)); }
        for s in rows {
            let paused = s["paused"].as_bool() == Some(true);
            let base = format!("{KB}/schedules/{}", w::enc(w::s(s, &["id"])));
            let title = w::s(s, &["title", "name"]).to_string();
            ui.horizontal(|ui| {
                dot(ui, if paused { p.idle } else { p.done });
                ui.label(RichText::new(&title).strong());
                ui.label(RichText::new(role_label(w::s(s, &["assignee"]))).color(p.dim));
                ui.label(RichText::new(w::s(s, &["schedule"])).color(p.dim));
                let cards = s["last_cards"].as_array().map_or(0, Vec::len);
                if cards > 0 { ui.label(RichText::new(format!("{cards} cards")).size(crate::theme::T_SMALL).color(p.dim)); }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icons::button(ui, Icon::Close, "Delete", false, p, t).clicked() { self.confirm = Some((format!("Delete schedule \"{title}\""), Req::delete(base.clone()))); }
                    let (lbl, tail) = if paused { ("Resume", "/resume") } else { ("Pause", "/pause") };
                    if ui.small_button(lbl).clicked() { self.act(gw, Req::post(format!("{base}{tail}"), json!({}))); }
                });
            });
        }
    }

    fn ideas(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let (gw, p, t) = (cx.gw, cx.p, cx.t);
        let r = gw.load("kb:ideas", || Req::get(format!("{KB}/proposals")));
        let Some(v) = w::loaded(ui, &r, p, t) else { return };
        let rows = w::arr(v, "proposals");
        if rows.is_empty() { ui.label(RichText::new("No ideas from the team.").color(p.dim)); }
        for i in rows {
            let base = format!("{KB}/proposals/{}", w::enc(w::s(i, &["id"])));
            egui::Frame::none().fill(p.card).rounding(crate::theme::R_SM).inner_margin(crate::theme::S2).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(w::s(i, &["title"])).strong());
                    ui.label(RichText::new(role_label(w::s(i, &["proposer"]))).color(p.dim));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icons::button(ui, Icon::Close, "Dismiss", false, p, t).clicked() {
                            self.confirm = Some((format!("Dismiss idea \"{}\" for good (never offered again)", w::s(i, &["title"])), Req::post(format!("{base}/dismiss"), json!({}))));
                        }
                        if icons::button(ui, Icon::Check, "Accept: make a card for this bot", false, p, t).clicked() {
                            let bot = if self.f.bot.is_empty() { w::s(i, &["proposer"]).to_string() } else { self.f.bot.clone() };
                            self.act(gw, Req::post(format!("{base}/accept"), json!({"assignee": bot})));
                        }
                    });
                });
                for k in ["why", "plan"] { let s = w::s(i, &[k]); if !s.is_empty() { ui.label(RichText::new(s).size(crate::theme::T_SMALL)); } }
            });
            ui.add_space(crate::theme::S1);
        }
        ui.horizontal(|ui| { ui.label(RichText::new("Accept for").color(p.dim)); bot_pick(ui, "idea_bot", gw, &mut self.f.bot); });
    }

    fn tries(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let (gw, p, t) = (cx.gw, cx.p, cx.t);
        if self.f.show {
            ui.add(egui::TextEdit::singleline(&mut self.f.name).hint_text("Title").desired_width(f32::INFINITY));
            ui.add(egui::TextEdit::multiline(&mut self.f.prompt).hint_text("Brief").desired_rows(2).desired_width(f32::INFINITY));
            ui.horizontal_wrapped(|ui| {
                let mut add = String::new();
                room_pick(ui, "try_room", gw, &mut self.f.room);
                bot_pick(ui, "try_bot", gw, &mut add);
                if !add.is_empty() && !self.f.bots.contains(&add) && self.f.bots.len() < 3 { self.f.bots.push(add); }
                let mut drop = None;
                for (k, b) in self.f.bots.iter().enumerate() { if ui.small_button(format!("{} ×", role_label(b))).clicked() { drop = Some(k); } }
                if let Some(k) = drop { self.f.bots.remove(k); }
                ui.add(egui::TextEdit::singleline(&mut self.f.minutes).hint_text("max min").desired_width(56.0));
            });
            let ok = !self.f.name.trim().is_empty() && (2..=3).contains(&self.f.bots.len()) && !self.f.room.is_empty();
            if ui.add_enabled(ok, egui::Button::new(format!("Start {} ways", self.f.bots.len()))).on_hover_text("About N times the cost of one run").clicked() {
                let ways: Vec<Value> = self.f.bots.iter().map(|b| json!({"profile": b})).collect();
                let b = json!({"title": self.f.name.trim(), "body": self.f.prompt.trim(), "ways": ways, "max_runtime_seconds": runtime_secs(&self.f.minutes, 120), "idempotency_key": uid(), "session_id": self.f.room});
                self.act(gw, Req::post(format!("{KB}/tries"), b));
                self.f = Form::default();
            }
            ui.separator();
        }
        let r = gw.load("kb:tries", || Req::get(format!("{KB}/tries")));
        let Some(v) = w::loaded(ui, &r, p, t) else { return };
        let rows = w::arr(v, "tries");
        if rows.is_empty() { ui.label(RichText::new("No tries yet.").color(p.dim)); }
        for s in rows {
            let base = format!("{KB}/tries/{}", w::enc(w::s(s, &["root_id"])));
            let closed = !s["picked"].is_null() || !s["discarded_at"].is_null();
            egui::Frame::none().fill(p.card).rounding(crate::theme::R_SM).inner_margin(crate::theme::S2).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Try {}", w::s(s, &["root_id"]).chars().take(8).collect::<String>())).strong());
                    let state = if !s["picked"].is_null() { "kept" } else if !s["discarded_at"].is_null() { "discarded" } else { "open" };
                    ui.label(RichText::new(state).color(p.dim));
                    if !closed { ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icons::button(ui, Icon::Close, "Discard all ways", false, p, t).clicked() { self.confirm = Some(("Discard every way".into(), Req::post(format!("{base}/discard"), json!({})))); }
                    }); }
                });
                for way in w::arr(s, "ways") {
                    let id = w::s(way, &["task_id"]);
                    ui.horizontal(|ui| {
                        let kept = w::s(s, &["picked"]) == id;
                        ui.label(RichText::new(role_label(w::s(way, &["profile"]))).color(if kept { p.done } else { p.text }));
                        let m = w::s(way, &["model_override"]); if !m.is_empty() { ui.label(RichText::new(m).color(p.dim).size(crate::theme::T_SMALL)); }
                        ui.label(RichText::new(w::s(way, &["status"])).color(p.dim));
                        if !closed && w::s(way, &["status"]) == "review" && icons::button(ui, Icon::Check, "Keep this way", false, p, t).clicked() {
                            self.confirm = Some((format!("Keep {} and archive the other ways", role_label(w::s(way, &["profile"]))), Req::post(format!("{base}/pick"), json!({"winner": id}))));
                        }
                    });
                }
            });
            ui.add_space(crate::theme::S1);
        }
    }
}

impl Page for Cron {
    fn title(&self) -> &'static str { "Schedules" }
    fn icon(&self) -> Icon { Icon::Clock }
    fn demo(&self) -> Vec<(String, Value)> {
        vec![
            ("/api/profiles".into(), json!({"profiles": [{"name": "release-captain"}, {"name": "build-doctor"}, {"name": "doc-writer"}]})),
            ("/api/cron/jobs".into(), json!([
                {"id": "c1", "name": "Morning brief", "prompt": "Summarise overnight builds", "schedule_display": "0 9 * * *", "state": "scheduled", "enabled": true, "next_run_at": "2026-12-19T09:00:00+00:00"},
                {"id": "c2", "name": "", "prompt": "Check stale pull requests\nand list them", "schedule_display": "every 6h", "state": "paused", "enabled": false}])),
            ("/api/cron/jobs/c1/runs?limit=10".into(), json!({"runs": [{"title": "Morning brief", "started_at": 1_766_050_000.0, "status": "completed"}]})),
            ("/api/cron/jobs/c2/runs?limit=10".into(), json!({"runs": []})),
            (format!("{KB}/schedules"), json!({"schedules": [{"id": "m1", "name": "Weekly audit", "title": "Dependency audit", "assignee": "build-doctor", "schedule": "every 7d", "paused": false, "last_cards": [{"id": "t1", "status": "review"}]}]})),
            (format!("{KB}/proposals"), json!({"board": "default", "proposals": [{"id": "p1", "proposer": "doc-writer", "title": "Add a glossary page", "why": "Three questions this week were about terms.", "plan": "Collect terms from the last 20 rooms.", "status": "pending"}]})),
            (format!("{KB}/tries"), json!({"board": "default", "tries": [{"root_id": "rt0001abcd", "picked": null, "discarded_at": null, "ways": [
                {"task_id": "w1", "profile": "release-captain", "model_override": null, "status": "review"},
                {"task_id": "w2", "profile": "build-doctor", "model_override": "claude-haiku-5-5", "status": "running"}]}]})),
            ("/api/sessions?limit=20&order=recent".into(), json!({"sessions": [{"id": "s1", "title": "Build triage", "profile": "build-doctor"}]})),
            ("POST /api/cron/jobs/c1/trigger".into(), json!({"ok": true})),
        ]
    }
    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        if let Some(r) = cx.gw.take(ACT) {
            match r { Ok(v) => { self.msg = done_text(&v); for k in ["cron:*", "kb:*"] { cx.gw.forget(k); } } Err(e) => self.msg = e }
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Schedules").size(crate::theme::T_TITLE).strong().color(cx.p.text));
            for (i, l) in ["Jobs", "Missions", "Ideas", "Tries"].iter().enumerate() {
                if ui.selectable_label(self.tab == i, *l).clicked() && self.tab != i { self.tab = i; self.f = Form::default(); }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(ui, Icon::Refresh, "Refresh", false, cx.p, cx.t).clicked() { for k in ["cron:*", "kb:*", "profiles", "rooms"] { cx.gw.forget(k); } }
                if self.tab != 2 && icons::button(ui, Icon::Add, "New", self.f.show, cx.p, cx.t).clicked() { self.f.show = !self.f.show; }
            });
        });
        if cx.gw.busy(ACT) { ui.label(RichText::new("Working…").color(cx.p.dim)); }
        if !self.msg.is_empty() { ui.label(RichText::new(&self.msg).color(if self.msg == "Done." { cx.p.done } else { cx.p.blocked })); }
        if let Some(req) = confirm_bar(ui, &mut self.confirm, cx.p) { self.act(cx.gw, req); }
        ui.add_space(crate::theme::S1);
        egui::ScrollArea::vertical().id_salt("cron_scroll").auto_shrink([false, false]).show(ui, |ui| match self.tab {
            0 => self.jobs(ui, cx),
            1 => self.missions(ui, cx),
            2 => self.ideas(ui, cx),
            _ => self.tries(ui, cx),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn job_lines_and_times() {
        let (n, s, paused) = job_line(&json!({"name": "", "prompt": "Check PRs\nmore", "schedule_display": "every 6h", "enabled": false}));
        assert_eq!((n.as_str(), s.as_str(), paused), ("Check PRs", "every 6h", true));
        assert!(!job_line(&json!({"name": "a", "state": "scheduled"})).2);
        assert_eq!(when(&json!(0)), "");
        assert_eq!(when(&json!(1_766_052_000.0)), "12-18 10:00");
        assert_eq!(when(&json!("2026-12-19T09:00:00+00:00")), "12-19 09:00");
        let (a, b) = (uid(), uid());
        assert!(a != b && a.len() == 32 && a.bytes().all(|c| c.is_ascii_alphanumeric()));
        assert_eq!((runtime_secs("", 240), runtime_secs("0", 240), runtime_secs("999999999999999999", 240), runtime_secs("x", 120)), (1800, 60, 14_400, 1800));
        assert_eq!(done_text(&json!({"ok": true, "warning": "Saved; the scheduler re-arms on start."})), "Saved; the scheduler re-arms on start.");
    }

    #[test]
    fn actions_refetch_and_errors_are_plain() {
        let gw = Gw::fixed(Cron::default().demo().into_iter().collect::<HashMap<_, _>>());
        assert_eq!(w::arr(&gw.load("cron:jobs", || Req::get("/api/cron/jobs")).unwrap().unwrap(), "jobs").len(), 2);
        gw.run(ACT, Req::post(job_path(&json!({"id": "c1"}), "/trigger"), json!({})));
        assert_eq!(done_text(&gw.take(ACT).unwrap().unwrap()), "Done.");
        gw.run(ACT, Req::delete(job_path(&json!({"id": "a b"}), "")));
        assert_eq!(gw.take(ACT).unwrap().unwrap_err(), "no answer for DELETE /api/cron/jobs/a%20b");
    }

    #[test]
    fn renders_every_tab_from_demo() {
        let mut vm = crate::vm::ViewModel::new(Box::new(crate::backend::FakeBackend::default()));
        let gw = super::super::demo_gw();
        let mut pg = Cron { open: Some("c1".into()), ..Default::default() };
        let ctx = egui::Context::default();
        for tab in 0..4 {
            pg.tab = tab; pg.f.show = true;
            let _ = ctx.run(Default::default(), |ctx| { egui::CentralPanel::default().show(ctx, |ui| pg.ui(ui, &mut Cx { vm: &mut vm, gw: &gw, p: &crate::theme::DARK, t: 0.0 })); });
        }
        assert!(gw.result("cron:runs:c1").is_some(), "open job loads its runs");
    }
}
