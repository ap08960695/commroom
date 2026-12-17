//! Usage tab: G2 cache analytics (cache-read share of input, per day; "not reported" instead of a fake zero),
//! G3 per-task usage (`by_task`; per-bot usage needs gateway work), G5 goal turn accounting and J4 wait
//! barriers of one chat (`session.control.read`).
use super::{kv, load, none, sec, Cx, State};
use crate::pages::{w, Req};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

pub fn demo() -> Vec<(String, Value)> {
    let u = json!({"period_days": 7,
        "totals": {"total_input": 90000, "total_output": 30000, "total_cache_read": 210000, "total_estimated_cost": 6.4, "total_api_calls": 120, "total_sessions": 9},
        "daily": [{"day": "2026-12-16", "input_tokens": 40000, "cache_read_tokens": 120000, "output_tokens": 12000},
                  {"day": "2026-12-17", "input_tokens": 50000, "cache_read_tokens": 90000, "output_tokens": 18000},
                  {"day": "2026-12-18", "input_tokens": 0, "output_tokens": 0}],
        "by_task": [{"task": "compression", "input_tokens": 8000, "output_tokens": 1200, "estimated_cost": 0.31, "api_calls": 14, "models": ["demo-small"]},
                    {"task": "title", "input_tokens": 900, "output_tokens": 80, "estimated_cost": 0.01, "api_calls": 9, "models": ["demo-small"]}]});
    let mut v: Vec<(String, Value)> = [7, 30].iter().map(|d| (format!("/api/analytics/usage?days={d}"), u.clone())).collect();
    v.push(("session.control.read".into(), json!({"control": {"revision": "r1", "updated_at": 1766000000.0,
        "goal": {"title": "Ship the release notes", "status": "waiting", "turns_used": 14, "max_turns": 40, "subgoals": ["draft", "review"], "gates": [],
            "contract": {}, "last_verdict": "continue", "wait_barrier": {"type": "until", "until_at": 1797600000.0, "reason": "provider rate limit"}},
        "loop": null, "heartbeat": null}})));
    v
}

/// Cache-read share of all input tokens, or None when the gateway did not report cache reads.
pub fn cache_share(input: Option<f64>, cache: Option<f64>) -> Option<f64> {
    let c = cache?;
    let total = input.unwrap_or(0.0) + c;
    (total > 0.0).then(|| c / total)
}

fn pct(x: Option<f64>) -> String { x.map(|x| format!("{:.0}%", x * 100.0)).unwrap_or_else(|| "not reported".into()) }

fn tok(x: f64) -> String {
    if x >= 1e6 { format!("{:.1}M", x / 1e6) } else if x >= 1e3 { format!("{:.1}k", x / 1e3) } else { format!("{x:.0}") }
}

/// "in 2 h" / "5 min ago" from a unix time.
pub fn rel(at: f64, now: f64) -> String {
    let d = at - now;
    let a = d.abs();
    let s = if a < 90.0 { "1 min".to_string() } else if a < 5400.0 { format!("{:.0} min", a / 60.0) } else if a < 172800.0 { format!("{:.0} h", a / 3600.0) } else { format!("{:.0} days", a / 86400.0) };
    if d >= 0.0 { format!("in {s}") } else { format!("{s} ago") }
}

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx, st: &mut State) {
    let p = cx.p;
    if st.days == 0 { st.days = 7; }
    sec(ui, p, "Prompt cache");
    ui.horizontal(|ui| for d in [7, 30] { if ui.selectable_label(st.days == d, format!("{d} days")).clicked() { st.days = d; } });
    let days = st.days;
    let u = cx.gw.load(&format!("sys:use:{days}"), || Req::get(format!("/api/analytics/usage?days={days}")));
    if let Some(v) = load(ui, cx, &u) {
        let t = &v["totals"];
        let (inp, cache) = (w::n(t, &["total_input"]), w::n(t, &["total_cache_read"]));
        egui::Grid::new("sys_cache").num_columns(2).spacing([16.0, 2.0]).show(ui, |ui| {
            kv(ui, p, "Cache read", cache.map(tok).unwrap_or_else(|| "not reported".into()));
            kv(ui, p, "New input", inp.map(tok).unwrap_or_else(|| "-".into()));
            kv(ui, p, "From cache", pct(cache_share(inp, cache)));
        });
        let daily: Vec<&Value> = w::arr(v, "daily").iter().filter(|d| w::n(d, &["input_tokens"]).unwrap_or(0.0) + w::n(d, &["cache_read_tokens"]).unwrap_or(0.0) > 0.0).collect();
        if daily.is_empty() { none(ui, p, "No usage in this period."); }
        egui::Grid::new("sys_cache_d").num_columns(3).spacing([16.0, 1.0]).striped(true).show(ui, |ui| for d in daily {
            let (i, c) = (w::n(d, &["input_tokens"]), w::n(d, &["cache_read_tokens"]));
            ui.label(w::s(d, &["day"]));
            ui.label(RichText::new(format!("{} cached", c.map(tok).unwrap_or_else(|| "?".into()))).color(p.dim));
            let sh = cache_share(i, c);
            ui.add(egui::ProgressBar::new(sh.unwrap_or(0.0) as f32).desired_width(120.0).text(pct(sh)));
            ui.end_row();
        });

        sec(ui, p, "Background tasks");
        let tasks = w::arr(v, "by_task");
        if tasks.is_empty() { none(ui, p, "No background task usage."); }
        egui::Grid::new("sys_task").num_columns(3).spacing([16.0, 1.0]).show(ui, |ui| for r in tasks {
            ui.label(w::s(r, &["task"]));
            ui.label(RichText::new(format!("in {} · out {} · {} calls", tok(w::n(r, &["input_tokens"]).unwrap_or(0.0)), tok(w::n(r, &["output_tokens"]).unwrap_or(0.0)), w::n(r, &["api_calls"]).unwrap_or(0.0))).color(p.dim));
            ui.label(format!("${:.2}", w::n(r, &["estimated_cost"]).unwrap_or(0.0)));
            ui.end_row();
        });
    }

    sec(ui, p, "Goal of a chat");
    if cx.vm.rooms.is_empty() { none(ui, p, "No chats."); return; }
    let sel = st.room.clone().or_else(|| cx.vm.selected.clone()).filter(|id| cx.vm.rooms.iter().any(|r| &r.id == id)).unwrap_or_else(|| cx.vm.rooms[0].id.clone());
    let name = |id: &str| cx.vm.rooms.iter().find(|r| r.id == id).map(|r| if r.title.is_empty() { "Untitled chat".to_string() } else { r.title.clone() }).unwrap_or_default();
    let mut pick = sel.clone();
    egui::ComboBox::from_id_salt("sys_goal_room").selected_text(name(&sel)).width(240.0).show_ui(ui, |ui| for r in &cx.vm.rooms {
        ui.selectable_value(&mut pick, r.id.clone(), if r.title.is_empty() { "Untitled chat" } else { r.title.as_str() });
    });
    if pick != sel { st.room = Some(pick.clone()); }
    let id = pick;
    let c = cx.gw.load(&format!("sys:goal:{id}"), || Req::rpc("session.control.read", json!({"session_id": id})));
    if let Some(v) = load(ui, cx, &c) {
        let g = &v["control"]["goal"];
        if !g.is_object() { none(ui, p, "No goal in this chat."); return; }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        egui::Grid::new("sys_goal").num_columns(2).spacing([16.0, 2.0]).show(ui, |ui| {
            kv(ui, p, "Goal", w::s(g, &["title"]));
            kv(ui, p, "Status", w::s(g, &["status"]).replace('_', " "));
            let (used, max) = (w::n(g, &["turns_used"]).unwrap_or(0.0), w::n(g, &["max_turns"]).unwrap_or(0.0));
            ui.label(RichText::new("Turns").color(p.dim));
            ui.add(egui::ProgressBar::new(if max > 0.0 { (used / max).clamp(0.0, 1.0) as f32 } else { 0.0 }).desired_width(160.0).text(format!("{used:.0} of {max:.0}")));
            ui.end_row();
            let v = w::s(g, &["last_verdict"]);
            if !v.is_empty() { kv(ui, p, "Last check", v); }
            let pr = w::s(g, &["paused_reason"]);
            if !pr.is_empty() { kv(ui, p, "Paused", super::redact::text(pr)); }
            let wb = &g["wait_barrier"];
            if wb.is_object() {
                let when = match w::s(wb, &["type"]) { "until" => w::n(wb, &["until_at"]).map(|t| if t < now { "ended".into() } else { rel(t, now) }).unwrap_or_default(), _ => "until a target is reached".into() };
                kv(ui, p, "Waiting", format!("{when} {}", super::redact::text(w::s(wb, &["reason"]))).trim().to_string());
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
    fn cache_share_never_fakes_zero() {
        assert_eq!(cache_share(Some(100.0), None), None);
        assert_eq!(cache_share(None, Some(0.0)), None);
        assert_eq!(cache_share(Some(25.0), Some(75.0)), Some(0.75));
        assert_eq!(pct(None), "not reported");
        let gw = Gw::fixed(demo().into_iter().collect::<HashMap<_, _>>());
        let v = gw.load("u", || Req::get("/api/analytics/usage?days=7")).unwrap().unwrap();
        let t = &v["totals"];
        assert_eq!(pct(cache_share(w::n(t, &["total_input"]), w::n(t, &["total_cache_read"]))), "70%");
        let c = gw.load("g", || Req::rpc("session.control.read", json!({"session_id": "x"}))).unwrap().unwrap();
        assert_eq!(c["control"]["goal"]["wait_barrier"]["type"], "until");
        assert_eq!(rel(1000.0 + 7200.0, 1000.0), "in 2 h");
        assert_eq!(rel(1000.0, 1000.0 + 600.0), "10 min ago");
    }
}
