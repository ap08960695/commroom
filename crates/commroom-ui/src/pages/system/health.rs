//! Health tab: K5 health/idle, gateway status and components, K3 memory/disk pressure, J5 platform states
//! (Slack etc., read-only), K2 execution backends (SSH) and K4 gateway restart/drain/stop (confirm).
use super::{b, dot, kv, load, none, sec, Cx, State};
use crate::pages::{w, Req};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

pub fn demo() -> Vec<(String, Value)> {
    vec![
        ("/api/health".into(), json!({"ok": true, "version": "0.9.1", "displayVersion": "0.9.1", "commit": "a1b2c3d", "auth_required": true})),
        ("/api/health/idle".into(), json!({"ok": true, "idle": false, "reason": "2 active sessions"})),
        ("/api/status".into(), json!({"version": "0.9.1", "config_version": 12, "latest_config_version": 12, "gateway_running": true, "gateway_state": "running",
            "overall": "ok", "active_sessions": 2, "active_agents": 1, "gateway_busy": true, "gateway_drainable": true,
            "components": {"gateway": {"status": "ok", "state": "running"}, "dashboard": {"status": "ok"}, "storage": {"status": "ok"}, "platforms": {"status": "degraded", "configured": 2, "connected": 1}},
            "gateway_platforms": {"slack": {"state": "connected"}, "telegram": {"state": "startup_failed"}},
            "memory": {"pressure": "normal", "percent": 41.0}, "disk": {"pressure": "normal", "percent": 63.5}})),
        ("/api/tools/terminal/backends".into(), json!({"active": "local", "backends": [
            {"name": "local", "label": "Local", "active": true, "status": "ready", "detail": ""},
            {"name": "ssh", "label": "SSH", "active": false, "status": "needs_setup", "detail": "Set a host and user"},
            {"name": "docker", "label": "Docker", "active": false, "status": "unavailable", "detail": "Docker not found"}]})),
        ("POST /api/gateway/restart".into(), json!({"ok": true, "pid": 4242, "name": "gateway-restart"})),
        ("POST /api/gateway/drain".into(), json!({"ok": true})),
        ("POST /api/gateway/stop".into(), json!({"ok": true})),
    ]
}

fn ok_word(s: &str) -> Option<bool> {
    match s { "ok" | "ready" | "running" | "connected" | "normal" => Some(true), "" | "unknown" => None, "degraded" | "needs_setup" | "disabled" | "not_configured" | "pending_restart" => None, _ => Some(false) }
}

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx, st: &mut State) {
    let p = cx.p;
    sec(ui, p, "Gateway");
    let h = cx.gw.load("sys:health", || Req::get("/api/health"));
    let idle = cx.gw.load("sys:idle", || Req::get("/api/health/idle"));
    let s = cx.gw.load("sys:status", || Req::get("/api/status"));
    if let Some(h) = load(ui, cx, &h) {
        egui::Grid::new("sys_health").num_columns(2).spacing([16.0, 3.0]).show(ui, |ui| {
            ui.label(RichText::new("Health").color(p.dim));
            ui.horizontal(|ui| { dot(ui, p, b(h, "ok")); ui.label(if b(h, "ok") == Some(true) { "OK" } else { "Not OK" }); });
            ui.end_row();
            kv(ui, p, "Version", w::s(h, &["displayVersion", "version"]));
            if let Some(Ok(i)) = &idle { kv(ui, p, "Load", format!("{} {}", if b(i, "idle") == Some(true) { "idle" } else { "busy ·" }, w::s(i, &["reason"])).trim().to_string()); }
            if let Some(Ok(s)) = &s {
                kv(ui, p, "State", format!("{} ({})", w::s(s, &["gateway_state"]), w::s(s, &["overall"])));
                kv(ui, p, "Sessions", format!("{} active, {} agents", w::n(s, &["active_sessions"]).unwrap_or(0.0), w::n(s, &["active_agents"]).unwrap_or(0.0)));
                let (cv, lv) = (w::n(s, &["config_version"]), w::n(s, &["latest_config_version"]));
                if let (Some(c), Some(l)) = (cv, lv) { kv(ui, p, "Config schema", if c < l { format!("{c} (update to {l} in Config)") } else { format!("{c} (current)") }); }
                for k in ["memory", "disk"] {
                    if let Some(m) = s.get(k).filter(|m| m.is_object()) {
                        let pr = w::s(m, &["pressure", "state", "status"]);
                        ui.label(RichText::new(if k == "memory" { "Memory" } else { "Disk" }).color(p.dim));
                        ui.horizontal(|ui| { dot(ui, p, ok_word(pr)); ui.label(format!("{pr} {}", w::n(m, &["percent"]).map(|x| format!("{x:.0}%")).unwrap_or_default())); });
                        ui.end_row();
                    }
                }
            }
        });
    }
    if let Some(Err(e)) = &s { ui.label(RichText::new(e).color(p.blocked)); }

    if let Some(Ok(s)) = &s {
        sec(ui, p, "Parts");
        egui::Grid::new("sys_parts").num_columns(2).spacing([16.0, 3.0]).show(ui, |ui| {
            if let Some(c) = s.get("components").and_then(Value::as_object) {
                for (k, v) in c {
                    let st = w::s(v, &["status", "state"]);
                    ui.horizontal(|ui| { dot(ui, p, ok_word(st)); ui.label(k); });
                    ui.label(RichText::new(st.replace('_', " ")).color(p.dim)); ui.end_row();
                }
            }
        });
        sec(ui, p, "Platforms");
        match s.get("gateway_platforms").and_then(Value::as_object).filter(|m| !m.is_empty()) {
            None => none(ui, p, "No messaging platforms."),
            Some(m) => { egui::Grid::new("sys_plat").num_columns(2).spacing([16.0, 3.0]).show(ui, |ui| for (k, v) in m {
                let st = if v.is_string() { v.as_str().unwrap_or("") } else { w::s(v, &["state", "status"]) };
                ui.horizontal(|ui| { dot(ui, p, ok_word(st)); ui.label(k); });
                ui.label(RichText::new(st.replace('_', " ")).color(p.dim)); ui.end_row();
            }); }
        }
    }

    sec(ui, p, "Execution");
    let be = cx.gw.load("sys:backends", || Req::get("/api/tools/terminal/backends"));
    if let Some(v) = load(ui, cx, &be) {
        let rows = w::arr(v, "backends");
        if rows.is_empty() { none(ui, p, "No execution backends."); }
        egui::Grid::new("sys_be").num_columns(3).spacing([16.0, 3.0]).show(ui, |ui| for r in rows {
            let st = w::s(r, &["status"]);
            ui.horizontal(|ui| { dot(ui, p, ok_word(st)); ui.label(w::s(r, &["label", "name"])); if b(r, "active") == Some(true) { ui.label(RichText::new("active").color(p.accent)); } });
            ui.label(RichText::new(st.replace('_', " ")).color(p.dim));
            ui.label(RichText::new(super::redact::text(w::s(r, &["detail"]))).color(p.dim));
            ui.end_row();
        });
    }

    sec(ui, p, "Control");
    ui.horizontal(|ui| {
        if ui.button("Restart").on_hover_text("Restart the gateway service").clicked() {
            st.ask("Restart gateway", "Restart the gateway now? Running replies stop and every client reconnects.", "sys:act:restart", Req::post("/api/gateway/restart", json!({})), "sys:*");
        }
        if ui.button("Drain").on_hover_text("Finish running work, take no new work").clicked() {
            st.ask("Drain gateway", "Stop taking new work and let running work finish?", "sys:act:drain", Req::post("/api/gateway/drain", json!({"action": "drain"})), "sys:*");
        }
        if ui.button("Cancel drain").clicked() {
            st.ask("Cancel drain", "Take new work again?", "sys:act:drain", Req::post("/api/gateway/drain", json!({"action": "cancel"})), "sys:*");
        }
        if ui.button(RichText::new("Stop").color(p.blocked)).on_hover_text("Stop the gateway service").clicked() {
            st.ask("Stop gateway", "Stop the gateway? This app loses its connection and cannot start it again from here.", "sys:act:stop", Req::post("/api/gateway/stop", json!({})), "sys:*");
        }
    });
}

#[cfg(test)]
mod tests {
    use crate::pages::{Gw, Req};
    use std::collections::HashMap;
    #[test]
    fn demo_status_parses() {
        let gw = Gw::fixed(super::demo().into_iter().collect::<HashMap<_, _>>());
        let s = gw.load("s", || Req::get("/api/status")).unwrap().unwrap();
        assert_eq!(s["components"].as_object().unwrap().len(), 4);
        assert_eq!(super::ok_word("startup_failed"), Some(false));
        assert_eq!(super::ok_word("connected"), Some(true));
        assert_eq!(super::ok_word("needs_setup"), None);
    }
}
