//! E7 Missions and E8 post-mortem: kanban plugin REST `/missions`, `/missions?card=`, `/usage`,
//! `/tasks/{id}/post-mortem`. Per-mission cost (`pocket.mission.usage/cost`) needs a scoped Pocket ticket that the
//! client cannot mint yet; per-bot run counts (`/usage`) stand in.
use super::board::{ago, col_label, label, status_color};
use super::{w, Cx, Page, Req};
use crate::{icons::{self, Icon}, theme::{self, Palette}};
use eframe::egui::{self, RichText, Sense};
use serde_json::{json, Value};

const K: &str = "/api/plugins/kanban";

#[derive(Default)]
pub struct Missions { sel: Option<String>, step: Option<String> }

/// IANA name from a `TZ` value, `/etc/timezone` line or `/etc/localtime` link target ("Asia/Bangkok", "UTC").
fn zone_name(s: &str) -> Option<String> {
    let s = s.trim().trim_start_matches(':');
    let s = s.rsplit_once("zoneinfo/").map_or(s, |(_, z)| z);
    // The gateway refuses the posix/ and right/ trees (kanban_missions.time_zone); the same zone without them is fine.
    let s = s.strip_prefix("posix/").or_else(|| s.strip_prefix("right/")).unwrap_or(s);
    let parts: Vec<&str> = s.split('/').collect();
    let ok = parts.len() <= 3 && parts.iter().all(|p| (1..=32).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphanumeric() || "_+-".contains(c)));
    (ok && (parts.len() > 1 || s == "UTC")).then(|| s.to_string())
}

/// The machine's IANA zone, so "the last seven days" start at local midnight as in Pocket. UTC when unknown
/// (no zone database in the app; Windows has no IANA name without one).
fn local_zone() -> String {
    std::env::var("TZ").ok().as_deref().and_then(zone_name)
        .or_else(|| std::fs::read_to_string("/etc/timezone").ok().as_deref().and_then(zone_name))
        .or_else(|| std::fs::read_link("/etc/localtime").ok().and_then(|l| zone_name(&l.to_string_lossy())))
        .unwrap_or_else(|| "UTC".into())
}

fn list_path() -> String { format!("{K}/missions?time_zone={}", w::enc(&local_zone())) }

fn small(ui: &mut egui::Ui, t: impl Into<String>, p: &Palette) { ui.label(RichText::new(t.into()).size(theme::T_SMALL).color(p.dim)); }

pub(crate) fn state_label(s: &str) -> &'static str {
    match s { "active" => "Working", "waiting" => "Waiting", "stuck_skipped_blocker" => "Stuck", "finished" => "Finished", "ambiguous" => "Unclear", _ => "Unavailable" }
}

/// "3 done · 1 working · 1 skipped": the gateway's member counts, never a computed ratio.
fn counts_line(c: &Value) -> String {
    [("completed", "done"), ("live", "working"), ("skipped", "skipped"), ("released", "released"), ("superseded", "replaced")].iter()
        .filter_map(|(k, l)| w::n(c, &[k]).filter(|n| *n > 0.0).map(|n| format!("{n} {l}"))).collect::<Vec<_>>().join(" · ")
}

/// Steps grouped by stage (1-based stage numbers from the gateway), in stage order.
fn stages(m: &Value) -> Vec<(i64, Vec<&Value>)> {
    let mut out: Vec<(i64, Vec<&Value>)> = vec![];
    for s in w::arr(m, "members") {
        let k = w::n(s, &["stage"]).unwrap_or(0.0) as i64;
        match out.iter_mut().find(|(n, _)| *n == k) { Some((_, v)) => v.push(s), None => out.push((k, vec![s])) }
    }
    out.sort_by_key(|(k, _)| *k);
    out
}

/// One plain line per post-mortem run outcome count that is not zero.
fn outcome_line(c: &Value) -> String {
    c.as_object().map(|o| o.iter().filter(|(k, v)| *k != "runs" && v.as_f64().unwrap_or(0.0) > 0.0)
        .map(|(k, v)| format!("{} {}", v, k.replace('_', " "))).collect::<Vec<_>>().join(" · ")).unwrap_or_default()
}

/// E8 timeline of one card (also used from the board's card detail).
pub(crate) fn postmortem(ui: &mut egui::Ui, cx: &mut Cx, id: &str) {
    let p = cx.p;
    let r = cx.gw.load(&format!("board:pm:{id}"), || Req::get(format!("{K}/tasks/{}/post-mortem", w::enc(id))));
    let Some(v) = w::loaded(ui, &r, p, cx.t) else { return };
    let c = &v["counts"];
    small(ui, format!("{} runs{}", w::n(c, &["runs"]).unwrap_or(0.0), match outcome_line(c) { s if s.is_empty() => s, s => format!(": {s}") }), p);
    for s in w::arr(v, "signals") { ui.label(RichText::new(w::s(s, &["kind"]).replace('_', " ")).color(p.blocked)); }
    for r in w::arr(v, "runs") {
        small(ui, format!("#{} · {} · {}{}", w::n(r, &["id"]).unwrap_or(0.0), label(r["profile"].as_str()), w::s(r, &["outcome", "status"]).replace('_', " "), if r["has_error"] == true { " · error" } else { "" }), p);
    }
    for e in w::arr(v, "events") { small(ui, format!("{} · {}", w::s(e, &["kind"]).replace('_', " "), ago(w::n(e, &["at"]))), p); }
    let again = w::arr(v, "relaunched_as").len();
    if again > 0 { small(ui, format!("Relaunched {again} time(s)."), p); }
    if v["truncated"] == true { small(ui, "Older entries are not shown.", p); }
}

impl Missions {
    fn detail(&mut self, ui: &mut egui::Ui, cx: &mut Cx, root: &str) {
        let p = cx.p;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Mission").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| if icons::button(ui, Icon::Close, "Close", false, p, cx.t).clicked() { self.sel = None; self.step = None; });
        });
        let r = cx.gw.load(&format!("missions:one:{root}"), || Req::get(format!("{K}/missions?card={}", w::enc(root))));
        let Some(v) = w::loaded(ui, &r, p, cx.t) else { return };
        let m = &v["mission"];
        egui::ScrollArea::vertical().id_salt("mission_detail").show(ui, |ui| {
            ui.label(RichText::new(w::s(m, &["title"])).size(theme::T_BODY + 1.0).strong().color(p.text));
            small(ui, format!("{} · {}", state_label(w::s(m, &["state"])), counts_line(&m["counts"])), p);
            if m["complete"] == false { small(ui, "Some steps could not be checked.", p); }
            for (k, steps) in stages(m) {
                ui.add_space(theme::S1);
                ui.label(RichText::new(format!("Stage {k}")).strong().color(if Some(k as f64) == w::n(m, &["current_stage"]) { p.accent } else { p.dim }));
                for s in steps {
                    let id = w::s(s, &["id"]);
                    let st = w::s(s, &["status"]);
                    let resp = ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), Sense::hover()); ui.painter().circle_filled(r.center(), 4.0, status_color(st, p));
                        ui.add(egui::Label::new(RichText::new(w::s(s, &["title"])).color(p.text)).truncate());
                        small(ui, format!("{} · {}", col_label(st), label(s["assignee"].as_str())), p);
                    }).response.interact(Sense::click());
                    if resp.on_hover_text("Show post-mortem").clicked() { self.step = Some(id.to_string()); }
                }
            }
            let act = w::arr(m, "activity");
            if !act.is_empty() { egui::CollapsingHeader::new(format!("Activity ({})", act.len())).id_salt("ms_act").show(ui, |ui| for a in act {
                small(ui, format!("{} · {} · {}", if w::s(a, &["author"]) == "hermes" { "Hermes" } else { "Worker" }, w::s(a, &["kind"]).replace('_', " "), ago(w::n(a, &["at"]))), p);
            }); }
            let step = self.step.clone().unwrap_or_else(|| root.to_string());
            egui::CollapsingHeader::new("Post-mortem").id_salt(("ms_pm", step.as_str())).default_open(self.step.is_some()).show(ui, |ui| postmortem(ui, cx, &step));
        });
    }
}

impl Page for Missions {
    fn title(&self) -> &'static str { "Missions" }
    fn icon(&self) -> Icon { Icon::Flag }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let p = cx.p;
        if w::header(ui, "Missions", p, cx.t) { cx.gw.forget("missions:*"); cx.gw.forget("board:pm:*"); }
        if let Some(root) = self.sel.clone() {
            egui::SidePanel::right("mission_one").resizable(false).exact_width(360.0).frame(egui::Frame::none().fill(p.panel).inner_margin(theme::S2))
                .show_inside(ui, |ui| self.detail(ui, cx, &root));
        }
        let mut r = cx.gw.load("missions:list", || Req::get(list_path()));
        // A zone the gateway's tz database refuses is a bare 400 here ("invalid time_zone" is not a machine word, so
        // core drops it): on any failure ask once more in UTC, the gateway's old default, rather than fail every time.
        if matches!(r, Some(Err(_))) { r = cx.gw.load("missions:list:utc", || Req::get(format!("{K}/missions?time_zone=UTC"))); }
        let Some(v) = w::loaded(ui, &r, p, cx.t) else { return };
        let ms = w::arr(v, "missions");
        let rooms: Vec<(String, String)> = cx.vm.rooms.iter().map(|r| (r.id.clone(), r.title.clone())).collect();
        egui::ScrollArea::vertical().id_salt("missions_list").show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(560.0));
            if ms.is_empty() { icons::empty(ui, Icon::Pin, "No missions this week.", p); }
            for m in ms {
                let root = w::s(m, &["root_id"]);
                let on = self.sel.as_deref() == Some(root);
                let room = rooms.iter().find(|(id, _)| id == w::s(m, &["session_id"])).map_or("Other room", |(_, t)| t.as_str());
                let resp = egui::Frame::none().fill(if on { p.card_hover } else { p.card }).stroke((1.0, if on { p.accent } else { p.border })).rounding(theme::R_SM).inner_margin(theme::S2).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(w::s(m, &["title"])).color(p.text)).truncate());
                    let stage = match (w::n(m, &["current_stage"]), w::n(m, &["stage_count"])) { (Some(a), Some(b)) => format!(" · stage {a} of {b}"), _ => String::new() };
                    small(ui, format!("{} · {room}{stage} · {} · {}", state_label(w::s(m, &["state"])), counts_line(&m["counts"]), ago(w::n(m, &["updated_at"]))), p);
                }).response.interact(Sense::click());
                if resp.clicked() { self.sel = Some(root.to_string()); self.step = None; }
                ui.add_space(theme::S1);
            }
            if v["truncated"] == true { small(ui, "More missions exist than are shown.", p); }
            // Per-bot activity this week (stands in for per-mission cost, see the module note).
            let r = cx.gw.load("missions:usage", || Req::get(format!("{K}/usage?days=7")));
            if let Some(Ok(u)) = &r {
                let bots = w::arr(u, "bots");
                if !bots.is_empty() {
                    ui.add_space(theme::S3);
                    ui.label(RichText::new("Bot runs (7 days)").strong());
                    egui::Grid::new("ms_bots").striped(true).num_columns(4).spacing([16.0, 2.0]).show(ui, |ui| for b in bots {
                        ui.label(label(b["bot"].as_str()));
                        ui.label(format!("{} runs", w::n(b, &["runs"]).unwrap_or(0.0)));
                        ui.label(format!("{} failed", w::n(b, &["failed"]).unwrap_or(0.0)));
                        let lim = w::n(b, &["rate_limited"]).unwrap_or(0.0);
                        ui.label(if lim > 0.0 { format!("{lim} quota hits") } else { String::new() });
                        ui.end_row();
                    });
                }
            }
        });
    }

    fn demo(&self) -> Vec<(String, Value)> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as f64;
        let step = |id: &str, title: &str, st: &str, class: &str, stage: i64, who: &str| json!({"id": id, "title": title, "status": st, "class": class, "stage": stage, "assignee": who});
        let ship = json!({"root_id": "m1", "session_id": "r2", "title": "Ship version 2.1", "state": "active", "complete": true, "unscoped": true,
            "counts": {"completed": 2, "live": 2, "skipped": 0, "released": 0, "superseded": 0}, "stage_count": 3, "current_stage": 2, "updated_at": now - 900.0,
            "members": [step("m1", "Ship version 2.1", "done", "completed", 1, "release-captain"), step("t1", "Write release notes", "done", "completed", 2, "docs-writer"),
                step("t2", "Build installers", "running", "live", 2, "release-captain"), step("t5", "Tag the release", "ready", "live", 3, "release-captain")],
            "edges": [{"parent": "m1", "child": "t1"}, {"parent": "m1", "child": "t2"}, {"parent": "t2", "child": "t5"}],
            "activity": [{"card_id": "t2", "kind": "claimed", "at": now - 900.0, "author": "hermes"}, {"card_id": "t1", "kind": "completed", "at": now - 2000.0, "author": "worker"}]});
        let docs = json!({"root_id": "m2", "session_id": "r1", "title": "Tidy the build docs", "state": "finished", "complete": true,
            "counts": {"completed": 3, "live": 0, "skipped": 1, "released": 0, "superseded": 0}, "stage_count": 2, "current_stage": null, "updated_at": now - 86400.0,
            "members": [step("m2", "Tidy the build docs", "done", "completed", 1, "docs-writer")]});
        let pm = |state: &str| json!({"task": {"state": state}, "counts": {"runs": 2, "completed": 1, "crashed": 1, "blocked": 0},
            "runs": [{"id": 8, "profile": "release-captain", "outcome": "completed", "has_error": false}, {"id": 7, "profile": "release-captain", "outcome": "crashed", "has_error": true}],
            "events": [{"kind": "completed", "at": now - 600.0}, {"kind": "crashed", "at": now - 2400.0}, {"kind": "created", "at": now - 3600.0}],
            "signals": [{"kind": "repeated_crash", "severity": "warning", "count": 1}], "relaunched_as": [], "truncated": false});
        let mut out = vec![
            (list_path(), json!({"missions": [ship.clone(), docs.clone()], "truncated": false, "excluded": 0})),
            (format!("{K}/missions?card=m1"), json!({"mission": ship})), (format!("{K}/missions?card=m2"), json!({"mission": docs})),
            (format!("{K}/usage?days=7"), json!({"bots": [{"bot": "release-captain", "runs": 9, "failed": 1, "rate_limited": 0}, {"bot": "docs-writer", "runs": 4, "failed": 0, "rate_limited": 2}]})),
        ];
        let ids = ["m1", "m2", "t1", "t2", "t3", "t4", "t5"].map(String::from).into_iter().chain((0..26).map(|i| format!("h{i}")));
        for id in ids { out.push((format!("{K}/tasks/{id}/post-mortem"), pm("finished"))); }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::Gw;

    #[test]
    fn mission_list_and_detail_parse() {
        let gw = Gw::fixed(Missions::default().demo().into_iter().collect());
        let v = gw.load("missions:list", || Req::get(list_path())).unwrap().unwrap();
        let ms = w::arr(&v, "missions");
        assert_eq!(ms.len(), 2);
        assert_eq!(counts_line(&ms[0]["counts"]), "2 done · 2 working");
        assert_eq!(state_label(w::s(&ms[1], &["state"])), "Finished");
        let one = gw.load("missions:one:m1", || Req::get(format!("{K}/missions?card=m1"))).unwrap().unwrap();
        let st = stages(&one["mission"]);
        assert_eq!(st.iter().map(|(k, s)| (*k, s.len())).collect::<Vec<_>>(), [(1, 1), (2, 2), (3, 1)]);
        let pm = gw.load("board:pm:t2", || Req::get(format!("{K}/tasks/t2/post-mortem"))).unwrap().unwrap();
        assert_eq!(outcome_line(&pm["counts"]), "1 completed · 1 crashed");
        assert!(gw.load("x", || Req::get(format!("{K}/missions?card=nope"))).unwrap().is_err(), "unknown mission is a plain error");
    }

    #[test]
    fn mission_list_asks_in_the_local_zone() {
        assert_eq!(zone_name(":Asia/Bangkok").as_deref(), Some("Asia/Bangkok"));
        assert_eq!(zone_name("/usr/share/zoneinfo/America/New_York").as_deref(), Some("America/New_York"));
        assert_eq!(zone_name("/var/db/timezone/zoneinfo/Etc/GMT+7").as_deref(), Some("Etc/GMT+7"));
        assert_eq!(zone_name("/usr/share/zoneinfo/posix/Asia/Bangkok").as_deref(), Some("Asia/Bangkok"));
        assert_eq!(zone_name("right/Europe/Paris").as_deref(), Some("Europe/Paris"));
        assert_eq!(zone_name("A/B/C/D"), None);
        assert_eq!(zone_name("Europe/Berlin\n").as_deref(), Some("Europe/Berlin"));
        assert_eq!(zone_name("UTC").as_deref(), Some("UTC"));
        // POSIX rules and junk are not IANA names: fall back to UTC rather than a 400 from the gateway.
        assert_eq!(zone_name("EST5EDT"), None);
        assert_eq!(zone_name("/etc/localtime"), None);
        assert_eq!(zone_name(""), None);
        assert!(list_path().starts_with(&format!("{K}/missions?time_zone=")));
        let q = list_path();
        assert!(!q.split_once("time_zone=").unwrap().1.contains('/'), "the zone is encoded: {q}");
    }
}
