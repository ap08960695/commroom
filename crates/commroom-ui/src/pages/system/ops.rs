//! Ops tab: H12 memory providers (status; reset with confirm), H13 messaging platforms (status), I8 webhooks
//! (list, turn the webhook platform on) and hooks (list), K6 doctor / dump (run with confirm, redacted output).
//! [`log_view`] shows the output of any gateway job started from this page (backup, import, doctor, ...).
use super::{b, bytes, dot, load, none, redact, sec, Cx, State};
use crate::{icons::{self, Icon}, pages::{w, Req}};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

const MEM_TARGETS: [(&str, &str); 3] = [("all", "All memory"), ("memory", "Bot notes"), ("user", "User profile")];

pub fn demo() -> Vec<(String, Value)> {
    vec![
        ("/api/memory".into(), json!({"active": "built-in", "providers": [
            {"name": "built-in", "description": "Files on the gateway", "available": true, "configured": true, "status": "ready"},
            {"name": "vector-demo", "description": "Vector store", "available": true, "configured": false, "status": "needs_setup"}],
            "builtin_files": {"memory": 18200, "user": 2100}})),
        ("POST /api/memory/reset".into(), json!({"ok": true, "deleted": ["MEMORY.md"]})),
        ("/api/messaging/platforms".into(), json!({"platforms": [
            {"id": "slack", "name": "Slack", "enabled": true, "configured": true, "state": "connected", "error_message": null, "env_vars": [{"key": "SLACK_BOT_TOKEN", "required": true, "is_set": true}]},
            {"id": "telegram", "name": "Telegram", "enabled": true, "configured": true, "state": "startup_failed", "error_message": "Bot token was refused", "env_vars": [{"key": "TELEGRAM_BOT_TOKEN", "required": true, "is_set": true}]},
            {"id": "email", "name": "Email", "enabled": false, "configured": false, "state": "not_configured", "env_vars": [{"key": "EMAIL_PASSWORD", "required": true, "is_set": false}]}]})),
        ("/api/webhooks".into(), json!({"enabled": true, "base_url": "https://gw.example.test/webhooks", "subscriptions": [
            {"name": "deploys", "description": "Deploy finished", "events": ["deploy.done"], "deliver": "chat", "enabled": true, "secret_set": true, "url": "https://gw.example.test/webhooks/deploys"}]})),
        ("POST /api/webhooks/enable".into(), json!({"ok": true, "enabled": true, "needs_restart": true})),
        ("/api/ops/hooks".into(), json!({"hooks": [{"event": "pre_tool", "matcher": "shell", "command": "audit-hook --key demo0key0value0abcdef0123", "timeout": 10, "allowed": true, "executable": true}], "valid_events": ["pre_tool", "post_tool"]})),
        ("POST /api/ops/doctor".into(), json!({"ok": true, "pid": 201, "name": "doctor"})),
        ("POST /api/ops/dump".into(), json!({"ok": true, "pid": 202, "name": "dump"})),
        ("/api/actions/doctor/status?lines=400".into(), json!({"name": "doctor", "running": false, "exit_code": 0, "lines": [
            "Checking config ... ok", "Provider demo-cloud: key s\x6b-demo-0000000000000000 works", "Disk: 63% used", "1 warning: Telegram bot token refused"]})),
        ("/api/actions/dump/status?lines=400".into(), json!({"name": "dump", "running": false, "exit_code": 0, "lines": ["version 0.9.1", "DEMO_CLOUD_API_KEY set", "platforms: slack"]})),
        ("/api/actions/backup/status?lines=400".into(), json!({"name": "backup", "running": false, "exit_code": 0, "lines": ["Backup written: backups/demo-backup.zip"]})),
        ("/api/actions/import/status?lines=400".into(), json!({"name": "import", "running": false, "exit_code": 0, "lines": ["Restored 42 files"]})),
        ("/api/actions/config-migrate/status?lines=400".into(), json!({"name": "config-migrate", "running": false, "exit_code": 0, "lines": ["Config is current"]})),
    ]
}

fn plat_ok(s: &str) -> Option<bool> {
    match s { "connected" | "running" | "ok" => Some(true), "disabled" | "not_configured" | "pending_restart" | "gateway_stopped" | "" => None, _ => Some(false) }
}

/// Output of the last job started here; polls while it runs.
pub fn log_view(ui: &mut egui::Ui, cx: &mut Cx, st: &mut State) {
    let Some(name) = st.log else { return };
    if st.watch.iter().any(|pd| pd.log == Some(name)) { return } // a new run is starting
    let key = format!("sys:log:{name}");
    let now = ui.input(|i| i.time);
    let r = cx.gw.load(&key, || Req::get(format!("/api/actions/{name}/status?lines=400")));
    let mut close = false;
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Output: {name}")).strong());
            if let Some(Ok(v)) = &r {
                if b(v, "running") == Some(true) {
                    super::icon_t(ui, Icon::Spinner, cx.p.dim, cx.t);
                    if now - st.log_at > 2.0 { st.log_at = now; cx.gw.forget(&key); }
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                } else if let Some(c) = w::n(v, &["exit_code"]) {
                    ui.label(RichText::new(if c == 0.0 { "finished".to_string() } else { format!("failed ({c})") }).color(if c == 0.0 { cx.p.done } else { cx.p.blocked }));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = icons::button(ui, Icon::Close, "Close", false, cx.p, cx.t).clicked();
                if let Some(Ok(v)) = &r { if icons::button(ui, Icon::Copy, "Copy (secrets hidden)", false, cx.p, cx.t).clicked() { ui.ctx().copy_text(lines(v)); } }
            });
        });
        if let Some(v) = load(ui, cx, &r) {
            let mut t = lines(v);
            if t.is_empty() { none(ui, cx.p, "No output yet."); } else {
                egui::ScrollArea::vertical().id_salt("sys_log").max_height(180.0).stick_to_bottom(true).show(ui, |ui| {
                    ui.add(egui::TextEdit::multiline(&mut t).code_editor().interactive(false).desired_width(f32::INFINITY));
                });
            }
        }
    });
    if close { st.log = None; }
}

/// Job output lines, redacted.
pub fn lines(v: &Value) -> String {
    redact::text(&w::arr(v, "lines").iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n"))
}

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx, st: &mut State) {
    let p = cx.p;
    sec(ui, p, "Memory");
    let m = cx.gw.load(&format!("sys:ops:mem:{}", st.profile), || Req::get(format!("/api/memory{}", st.pq())));
    if let Some(v) = load(ui, cx, &m) {
        let active = w::s(v, &["active"]);
        let rows = w::arr(v, "providers");
        if rows.is_empty() { none(ui, p, "No memory providers."); }
        egui::Grid::new("sys_mem").num_columns(3).spacing([12.0, 2.0]).show(ui, |ui| for r in rows {
            let name = w::s(r, &["name"]);
            ui.horizontal(|ui| { dot(ui, p, Some(w::s(r, &["status"]) == "ready")); ui.label(name); if name == active { ui.label(RichText::new("active").color(p.accent)); } });
            ui.label(RichText::new(w::s(r, &["status"]).replace('_', " ")).color(p.dim));
            ui.label(RichText::new(w::s(r, &["description"])).color(p.dim));
            ui.end_row();
        });
        let f = &v["builtin_files"];
        ui.label(RichText::new(format!("Notes {} · user profile {}", bytes(w::n(f, &["memory"]).unwrap_or(0.0)), bytes(w::n(f, &["user"]).unwrap_or(0.0)))).color(p.dim));
        ui.horizontal(|ui| {
            let i = st.mem_target.min(MEM_TARGETS.len() - 1);
            egui::ComboBox::from_id_salt("sys_mem_t").selected_text(MEM_TARGETS[i].1).show_ui(ui, |ui| for (j, t) in MEM_TARGETS.iter().enumerate() {
                ui.selectable_value(&mut st.mem_target, j, t.1);
            });
            let erase = ui.add_enabled(!st.profile.is_empty(), egui::Button::new(RichText::new("Erase…").color(p.blocked))).on_disabled_hover_text("Pick a bot first");
            if erase.clicked() {
                let (t, label) = MEM_TARGETS[i];
                st.ask("Erase memory", format!("Erase {} of {} on the gateway? This cannot be undone.", label.to_lowercase(), st.bot()), "sys:act:memreset",
                    Req::post(format!("/api/memory/reset{}", st.pq()), json!({"target": t})), "sys:ops:mem*");
            }
        });
    }

    sec(ui, p, "Messaging");
    let mp = cx.gw.load("sys:ops:msg", || Req::get("/api/messaging/platforms"));
    if let Some(v) = load(ui, cx, &mp) {
        let rows = w::arr(v, "platforms");
        if rows.is_empty() { none(ui, p, "No messaging platforms."); }
        egui::Grid::new("sys_msg").num_columns(3).spacing([12.0, 2.0]).show(ui, |ui| for r in rows {
            let s = w::s(r, &["state"]);
            ui.horizontal(|ui| { dot(ui, p, plat_ok(s)); ui.label(w::s(r, &["name", "id"])); });
            let need = w::arr(r, "env_vars").iter().filter(|e| b(e, "required") == Some(true) && b(e, "is_set") != Some(true)).count();
            ui.label(RichText::new(format!("{}{}", s.replace('_', " "), if need > 0 { format!(" · {need} key missing") } else { String::new() })).color(p.dim));
            ui.label(RichText::new(redact::text(w::s(r, &["error_message"]))).color(p.blocked));
            ui.end_row();
        });
    }

    sec(ui, p, "Webhooks");
    let wh = cx.gw.load("sys:ops:wh", || Req::get("/api/webhooks"));
    if let Some(v) = load(ui, cx, &wh) {
        if b(v, "enabled") != Some(true) {
            ui.horizontal(|ui| {
                none(ui, p, "Webhooks are off.");
                if ui.button("Turn on").clicked() {
                    st.ask("Turn on webhooks", "Turn on the webhook platform? The gateway may need a restart.", "sys:act:whon", Req::post("/api/webhooks/enable", json!({})), "sys:ops:wh");
                }
            });
        }
        let subs = w::arr(v, "subscriptions");
        if subs.is_empty() { none(ui, p, "No webhook subscriptions."); }
        egui::Grid::new("sys_wh").num_columns(3).spacing([12.0, 2.0]).show(ui, |ui| for s in subs {
            ui.horizontal(|ui| { dot(ui, p, b(s, "enabled")); ui.label(w::s(s, &["name"])); });
            let ev: Vec<&str> = w::arr(s, "events").iter().filter_map(Value::as_str).collect();
            ui.label(RichText::new(format!("{} to {}", ev.join(", "), w::s(s, &["deliver"]))).color(p.dim));
            ui.label(RichText::new(if b(s, "secret_set") == Some(true) { "signed" } else { "unsigned" }).color(p.dim));
            ui.end_row();
        });
    }
    sec(ui, p, "Hooks");
    let hk = cx.gw.load("sys:ops:hooks", || Req::get("/api/ops/hooks"));
    if let Some(v) = load(ui, cx, &hk) {
        let hooks = w::arr(v, "hooks");
        if hooks.is_empty() { none(ui, p, "No hooks."); }
        egui::Grid::new("sys_hk").num_columns(3).spacing([12.0, 2.0]).show(ui, |ui| for h in hooks {
            ui.horizontal(|ui| { dot(ui, p, Some(b(h, "allowed") == Some(true))); ui.label(format!("{} {}", w::s(h, &["event"]), w::s(h, &["matcher"]))); });
            ui.label(RichText::new(redact::text(&super::tools::redact_args(w::s(h, &["command"])))).monospace().color(p.dim));
            ui.label(RichText::new(if b(h, "allowed") == Some(true) { "allowed" } else { "not approved" }).color(p.dim));
            ui.end_row();
        });
    }

    sec(ui, p, "Diagnostics");
    ui.horizontal(|ui| {
        if ui.button("Run doctor").on_hover_text("Check the gateway setup").clicked() {
            st.ask_log("Run doctor", "Run the gateway's self check now? It may take a minute.", "doctor", Req::post(format!("/api/ops/doctor{}", st.pq()), json!({})));
        }
        if ui.button("Debug dump").on_hover_text("Summary of versions and settings, keys shown as set / not set").clicked() {
            st.ask_log("Debug dump", "Collect a debug summary on the gateway?", "dump", Req::post(format!("/api/ops/dump{}", st.pq()), json!({})));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::Gw;
    use std::collections::HashMap;

    #[test]
    fn doctor_output_is_redacted() {
        let gw = Gw::fixed(demo().into_iter().collect::<HashMap<_, _>>());
        let v = gw.load("l", || Req::get("/api/actions/doctor/status?lines=400")).unwrap().unwrap();
        let t = lines(&v);
        assert!(!t.contains("sk-demo") && t.contains("Disk: 63% used") && t.lines().count() == 4, "{t}");
        assert_eq!(plat_ok("startup_failed"), Some(false));
    }

    #[test]
    fn job_flow_shows_log_after_confirm() {
        let gw = Gw::fixed(demo().into_iter().collect::<HashMap<_, _>>());
        let mut st = State::default();
        st.ask_log("Run doctor", "x", "doctor", Req::post("/api/ops/doctor", json!({})));
        let pd = st.confirm.take().unwrap();
        assert_eq!((pd.key.as_str(), pd.log), ("sys:act:doctor", Some("doctor")));
        st.confirm = Some(pd);
        st.start(&gw);
        st.poll(&gw);
        assert_eq!(st.note, Some((true, "Done.".into())));
        assert_eq!(st.log, Some("doctor"), "accepted job opens its output");
    }

    #[test]
    fn refused_job_keeps_old_log_closed() {
        // The gateway refuses the start (no answer = error); the previous run's status must not be shown.
        let gw = Gw::fixed(demo().into_iter().collect::<HashMap<_, _>>());
        let mut st = State { profile: "qa".into(), log: Some("doctor"), ..Default::default() };
        assert!(gw.load("sys:log:doctor", || Req::get("/api/actions/doctor/status?lines=400")).is_some(), "old run's status cached");
        st.ask_log("Run doctor", "x", "doctor", Req::post("/api/ops/doctor?profile=qa&x=refused", json!({})));
        st.start(&gw);
        st.poll(&gw);
        assert!(st.watch.is_empty());
        assert_eq!(st.note.as_ref().map(|n| n.0), Some(false));
        assert_eq!(st.log, None);
    }

    #[test]
    fn memory_reset_names_profile() {
        let mut st = State { profile: "build doctor".into(), ..Default::default() };
        st.ask("Erase memory", "x", "sys:act:memreset", Req::post(format!("/api/memory/reset{}", st.pq()), json!({"target": "all"})), "sys:ops:mem*");
        assert_eq!(st.confirm.unwrap().req, Req::post("/api/memory/reset?profile=build%20doctor", json!({"target": "all"})));
        assert_eq!(State::default().pq(), "");
    }
}
