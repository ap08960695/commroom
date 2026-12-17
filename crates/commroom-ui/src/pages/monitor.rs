//! D11 Bot Monitor + D12 talk history: running subagents (`delegation.status`, spawn pause), kanban workers
//! (`/workers/active`, `/runs/{id}` on click) and the bot-to-bot talk feed (`/api/plugins/kanban/talk`).
use super::groups::{dot, who};
use super::{w, Cx, Page, Req};
use crate::icons::{self, Icon};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

const K: &str = "/api/plugins/kanban";

#[derive(Default, PartialEq, Clone, Copy)]
enum Tab { #[default] Bots, Workers, Talk }

#[derive(Default)]
pub struct Monitor { tab: Tab, run: Option<i64>, cursor: Vec<String>, note: Option<String> }

/// "3m" / "2h" / "4d" since a unix time (seconds).
fn ago(now: f64, at: f64) -> String {
    let s = (now - at).max(0.0);
    if s < 60.0 { format!("{s:.0}s") } else if s < 3600.0 { format!("{:.0}m", s / 60.0) } else if s < 86400.0 { format!("{:.0}h", s / 3600.0) } else { format!("{:.0}d", s / 86400.0) }
}

fn now() -> f64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0) }

/// One talk line: "Planner to Writer · hand-off" (labels only, never raw ids).
fn talk_line(vm: &crate::vm::ViewModel, it: &Value) -> String {
    let side = |k: &str| it.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(|s| who(vm, s));
    let what = w::s(it, &["label", "channel"]).replace('_', " ");
    let mut s = match (side("from"), side("to")) {
        (Some(f), Some(t)) => format!("{f} to {t} · {what}"),
        (Some(f), None) => format!("{f} · {what}"),
        (None, Some(t)) => format!("to {t} · {what}"),
        (None, None) => what,
    };
    if let Some(st) = it.get("state").and_then(Value::as_str) { s.push_str(&format!(" ({st})")); }
    if let Some(n) = w::n(it, &["size_chars"]) { s.push_str(&format!(" · {n:.0} chars")); }
    s
}

impl Page for Monitor {
    fn title(&self) -> &'static str { "Monitor" }
    fn icon(&self) -> Icon { Icon::Pulse }
    fn demo(&self) -> Vec<(String, Value)> {
        let t = now();
        vec![
            ("delegation.status".into(), json!({"paused": false, "max_spawn_depth": 2, "max_concurrent_children": 3, "active": [
                {"subagent_id": "sa-1", "depth": 1, "goal": "Collect test failures from the nightly run", "model": "claude-haiku-5-5", "started_at": t - 140.0, "status": "running", "tool_count": 7},
                {"subagent_id": "sa-2", "depth": 1, "goal": "Summarise open review comments", "model": "claude-sonnet-5-5", "started_at": t - 30.0, "status": "running", "tool_count": 2}]})),
            (format!("{K}/workers/active"), json!({"count": 1, "checked_at": t as i64, "workers": [
                {"run_id": 41, "task_id": "c-12", "task_title": "Update release notes", "task_status": "running", "task_assignee": "writer", "profile": "writer", "worker_pid": 4242, "started_at": t - 600.0, "last_heartbeat_at": t - 5.0, "max_runtime_seconds": 3600}]})),
            (format!("{K}/runs/41"), json!({"run": {"id": 41, "task_id": "c-12", "profile": "writer", "status": "running", "started_at": t - 600.0, "outcome": null, "summary": "Editing section 2 of 4"}})),
            (format!("{K}/talk"), json!({"head": "h1", "next": null, "items": [
                {"at": t - 60.0, "channel": "kanban_event", "label": "hand-off", "card_id": "c-12", "from": "planner", "to": "writer"},
                {"at": t - 300.0, "channel": "kanban_comment", "label": "comment", "card_id": "c-12", "from": "checker", "to": "writer", "size_chars": 214},
                {"at": t - 900.0, "channel": "delegation", "label": "delegation", "state": "done"}]})),
        ]
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        if w::header(ui, "Bot Monitor", cx.p, cx.t) { cx.gw.forget("mon:*"); }
        if let Some(r) = cx.gw.take("mon-act") { match r { Err(e) => self.note = Some(e), Ok(_) => { self.note = None; cx.gw.forget("mon:deleg"); } } }
        if let Some(n) = &self.note { ui.label(RichText::new(n).color(cx.p.blocked)); }
        ui.horizontal(|ui| for (t, l) in [(Tab::Bots, "Subagents"), (Tab::Workers, "Workers"), (Tab::Talk, "Talk")] {
            if ui.selectable_label(self.tab == t, l).clicked() { self.tab = t; }
        });
        ui.add_space(crate::theme::S1);
        let n = now();
        match self.tab {
            Tab::Bots => {
                let r = cx.gw.load("mon:deleg", || Req::rpc("delegation.status", json!({})));
                let Some(v) = w::loaded(ui, &r, cx.p, cx.t) else { return };
                let paused = v["paused"].as_bool().unwrap_or(false);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Depth {} · up to {} at once", w::n(v, &["max_spawn_depth"]).unwrap_or(0.0), w::n(v, &["max_concurrent_children"]).unwrap_or(0.0))).color(cx.p.dim));
                    let (ic, tip) = if paused { (Icon::Send, "Allow new subagents") } else { (Icon::Stop, "Pause new subagents") };
                    if icons::button(ui, ic, tip, paused, cx.p, cx.t).clicked() && !cx.gw.busy("mon-act") { cx.gw.run("mon-act", Req::act("delegation.pause", json!({"paused": !paused}))); }
                    if paused { ui.label(RichText::new("Paused").color(cx.p.blocked)); }
                });
                let act = w::arr(v, "active");
                if act.is_empty() { icons::empty(ui, Icon::Bot, "No subagents running", cx.p); return; }
                egui::Grid::new("mon_sub").striped(true).num_columns(4).show(ui, |ui| for a in act {
                    let depth = w::n(a, &["depth"]).unwrap_or(1.0).max(1.0) as usize;
                    ui.label(format!("{}{}", "  ".repeat(depth - 1), w::s(a, &["goal"])));
                    ui.label(RichText::new(w::s(a, &["status"])).color(cx.p.working));
                    ui.label(RichText::new(format!("{} tools", w::n(a, &["tool_count"]).unwrap_or(0.0))).color(cx.p.dim));
                    ui.label(RichText::new(w::n(a, &["started_at"]).map(|s| ago(n, s)).unwrap_or_default()).color(cx.p.dim));
                    ui.end_row();
                });
            }
            Tab::Workers => {
                let r = cx.gw.load("mon:workers", || Req::get(format!("{K}/workers/active")));
                let Some(v) = w::loaded(ui, &r, cx.p, cx.t) else { return };
                let ws = w::arr(v, "workers");
                if ws.is_empty() { icons::empty(ui, Icon::Jobs, "No workers running", cx.p); }
                egui::Grid::new("mon_work").striped(true).num_columns(4).show(ui, |ui| for wk in ws {
                    let id = wk["run_id"].as_i64();
                    if ui.selectable_label(self.run == id && id.is_some(), w::s(wk, &["task_title"])).clicked() { self.run = if self.run == id { None } else { id }; }
                    ui.label(who(cx.vm, w::s(wk, &["profile", "task_assignee"])));
                    ui.label(RichText::new(w::n(wk, &["started_at"]).map(|s| format!("up {}", ago(n, s))).unwrap_or_default()).color(cx.p.dim));
                    let hb = w::n(wk, &["last_heartbeat_at"]).map(|s| n - s).unwrap_or(f64::MAX);
                    dot(ui, if hb < 120.0 { cx.p.done } else { cx.p.blocked }).on_hover_text("Heartbeat");
                    ui.end_row();
                });
                if let Some(id) = self.run {
                    ui.separator();
                    let r = cx.gw.load(&format!("mon:run:{id}"), || Req::get(format!("{K}/runs/{id}")));
                    if let Some(v) = w::loaded(ui, &r, cx.p, cx.t) {
                        let run = &v["run"];
                        egui::Grid::new("mon_run").num_columns(2).show(ui, |ui| {
                            for (l, k) in [("Status", "status"), ("Outcome", "outcome"), ("Summary", "summary"), ("Error", "error")] {
                                let s = w::s(run, &[k]);
                                if !s.is_empty() { ui.label(RichText::new(l).color(cx.p.dim)); ui.label(s); ui.end_row(); }
                            }
                        });
                    }
                }
            }
            Tab::Talk => {
                let cur = self.cursor.last().cloned();
                let path = match &cur { Some(c) => format!("{K}/talk?cursor={}", w::enc(c)), None => format!("{K}/talk") };
                let key = format!("mon:talk:{}", cur.as_deref().unwrap_or(""));
                let r = cx.gw.load(&key, || Req::get(path));
                let Some(v) = w::loaded(ui, &r, cx.p, cx.t) else { return };
                let items = w::arr(v, "items");
                if items.is_empty() { icons::empty(ui, Icon::Chat, "No bot talk yet", cx.p); }
                egui::ScrollArea::vertical().max_height(ui.available_height() - 32.0).auto_shrink([false, true]).show(ui, |ui| for it in items {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(w::n(it, &["at"]).map(|s| ago(n, s)).unwrap_or_default()).color(cx.p.dim).size(crate::theme::T_SMALL));
                        ui.label(talk_line(cx.vm, it));
                    });
                });
                let next = v.get("next").and_then(Value::as_str).map(String::from);
                ui.horizontal(|ui| {
                    if !self.cursor.is_empty() && icons::button(ui, Icon::ChevronLeft, "Newer", false, cx.p, cx.t).clicked() { self.cursor.pop(); }
                    if let Some(nx) = next { if icons::button(ui, Icon::ChevronRight, "Older", false, cx.p, cx.t).clicked() { self.cursor.push(nx); } }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::Gw;
    use std::collections::HashMap;

    #[test]
    fn talk_lines_use_labels_and_ages() {
        let vm = crate::vm::ViewModel::new(Box::new(crate::backend::FakeBackend::default()));
        let gw = Gw::fixed(Monitor::default().demo().into_iter().collect::<HashMap<_, _>>());
        let v = gw.load("t", || Req::get(format!("{K}/talk"))).unwrap().unwrap();
        let items = w::arr(&v, "items");
        assert_eq!(talk_line(&vm, &items[0]), "Planner to Writer · hand-off");
        assert_eq!(talk_line(&vm, &items[1]), "Checker to Writer · comment · 214 chars");
        assert_eq!(talk_line(&vm, &items[2]), "delegation (done)");
        assert_eq!(ago(1000.0, 940.0), "1m");
        assert_eq!(ago(10_000.0, 2_800.0), "2h");
        let d = gw.load("d", || Req::rpc("delegation.status", json!({}))).unwrap().unwrap();
        assert_eq!(w::arr(&d, "active").len(), 2);
    }
}
