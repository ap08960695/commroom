//! Config tab: H16 setup status, H17 shared-metrics consent (state only), H9 config view (`config.show`, masked),
//! one-value change through `config.set` (validated, confirm), raw config (redacted, read-only), environment keys
//! (names and set/not set only, never values), H15 backup / import / schema update (confirm).
use super::{b, dot, kv, load, none, redact, sec, yn, Cx, State};
use crate::pages::{w, Req};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

/// Keys `config.set` takes that make sense gateway-wide, with their allowed values (empty = free text).
pub const KEYS: [(&str, &str, &[&str]); 11] = [
    ("approvals.mode", "Approvals", &["manual", "smart", "off"]),
    ("busy", "When busy", &["queue", "steer", "interrupt"]),
    ("reasoning", "Reasoning effort", &["low", "medium", "high"]),
    ("details_mode", "Details", &["hidden", "collapsed", "expanded"]),
    ("thinking_mode", "Thinking", &["collapsed", "truncated", "full"]),
    ("theme", "Theme", &["auto", "light", "dark"]),
    ("display.message_reactions", "Reactions", &["on", "off"]),
    ("display.in_app_tips", "Tips", &["on", "off"]),
    ("display.in_app_tours", "Tours", &["on", "off"]),
    ("model", "Model", &[]),
    ("personality", "Personality", &[]),
];

/// Validate a value for `config.set`: allowed word for fixed keys, a short single line otherwise.
pub fn check(key: &str, val: &str) -> Result<Value, String> {
    let (_, label, allowed) = KEYS.iter().find(|k| k.0 == key).ok_or("Unknown setting.")?;
    let v = val.trim();
    if v.is_empty() { return Err(format!("{label}: enter a value.")); }
    if !allowed.is_empty() && !allowed.contains(&v) { return Err(format!("{label}: use one of {}.", allowed.join(", "))); }
    if v.len() > 120 || v.contains(['\n', '\r']) { return Err(format!("{label}: one short line only.")); }
    if redact::text(v) != v { return Err(format!("{label}: that looks like a secret; not sent.")); }
    Ok(Value::String(v.into()))
}

pub fn demo() -> Vec<(String, Value)> {
    vec![
        ("setup.status".into(), json!({"ok": true, "ready": true, "provider_configured": true, "inference_provider": "demo-cloud", "free_tier_account": false, "other_providers": true})),
        ("onboarding.state".into(), json!({"eligible": false, "run": false, "run_id": null, "session_id": null})),
        ("shared_metrics.status".into(), json!({"enabled": false, "send": false, "decided": true, "reask": false})),
        ("config.show".into(), json!({"sections": [
            {"title": "Model", "rows": [["Model", "demo-large"], ["Provider", "demo-cloud"], ["API key", "****9f2c"]]},
            {"title": "Agent", "rows": [["Max turns", "60"], ["Approvals", "smart"], ["Reasoning", "medium"]]}]})),
        ("config.set".into(), json!({"key": "busy", "value": "queue", "warning": null, "confirm_required": false, "info": "Saved."})),
        ("/api/config/raw".into(), json!({"path": "config.yaml", "yaml": "model: demo-large\nproviders:\n  demo-cloud:\n    api_key: s\x6b-demo-not-a-real-key-0000\n    base_url: https://api.example.test/v1\nagent:\n  max_turns: 60\n"})),
        ("/api/env".into(), json!({
            "DEMO_CLOUD_API_KEY": {"is_set": true, "redacted_value": "«redacted»", "category": "provider", "description": "Demo cloud key", "is_password": true},
            "DEMO_BASE_URL": {"is_set": false, "redacted_value": null, "category": "provider", "description": "Demo base URL", "is_password": false},
            "CHAT_BOT_TOKEN": {"is_set": true, "redacted_value": "«redacted»", "category": "messaging", "description": "Chat bot token", "is_password": true}})),
        ("POST /api/ops/backup".into(), json!({"ok": true, "pid": 101, "name": "backup"})),
        ("POST /api/ops/import".into(), json!({"ok": true, "pid": 102, "name": "import"})),
        ("POST /api/ops/config-migrate".into(), json!({"ok": true, "pid": 103, "name": "config-migrate"})),
    ]
}

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx, st: &mut State) {
    let p = cx.p;
    sec(ui, p, "Setup");
    let su = cx.gw.load("sys:cfg:setup", || Req::rpc("setup.status", json!({})));
    let ob = cx.gw.load("sys:cfg:onb", || Req::rpc("onboarding.state", json!({})));
    let sm = cx.gw.load("sys:cfg:metrics", || Req::rpc("shared_metrics.status", json!({})));
    if let Some(v) = load(ui, cx, &su) {
        egui::Grid::new("sys_setup").num_columns(2).spacing([16.0, 3.0]).show(ui, |ui| {
            ui.label(RichText::new("Ready").color(p.dim));
            ui.horizontal(|ui| { dot(ui, p, b(v, "ready")); ui.label(yn(b(v, "ready"))); });
            ui.end_row();
            kv(ui, p, "Provider", format!("{} ({})", w::s(v, &["inference_provider"]), if b(v, "provider_configured") == Some(true) { "set up" } else { "not set up" }));
            if b(v, "free_tier_account") == Some(true) { kv(ui, p, "Plan", "free tier"); }
            if let Some(Ok(o)) = &ob { kv(ui, p, "First-run setup", if b(o, "run") == Some(true) { "running" } else if b(o, "eligible") == Some(true) { "not done" } else { "done" }); }
            let e = w::s(v, &["error"]);
            if !e.is_empty() { kv(ui, p, "Problem", redact::text(e)); }
        });
    }

    sec(ui, p, "Usage metrics");
    if let Some(v) = load(ui, cx, &sm) {
        egui::Grid::new("sys_metrics").num_columns(2).spacing([16.0, 3.0]).show(ui, |ui| {
            kv(ui, p, "Gateway collects", yn(b(v, "enabled")));
            kv(ui, p, "Gateway sends", yn(b(v, "send")));
            kv(ui, p, "Decided", yn(b(v, "decided")));
            kv(ui, p, "This app", "sends nothing");
        });
    }

    sec(ui, p, "Settings");
    let cs = cx.gw.load("sys:cfg:show", || Req::rpc("config.show", json!({})));
    if let Some(v) = load(ui, cx, &cs) {
        let secs = w::arr(v, "sections");
        if secs.is_empty() { none(ui, p, "No settings."); }
        egui::Grid::new("sys_cfg").num_columns(2).spacing([16.0, 2.0]).striped(true).show(ui, |ui| for s in secs {
            ui.label(RichText::new(w::s(s, &["title"])).strong()); ui.label(""); ui.end_row();
            for r in w::arr(s, "rows") {
                let (k, val) = (r.get(0).and_then(Value::as_str).unwrap_or(""), r.get(1).map(|x| x.as_str().map(str::to_string).unwrap_or_else(|| x.to_string())).unwrap_or_default());
                let shown = if redact::secret_key(k) || k.to_ascii_lowercase().contains("key") { redact::MASK.to_string() } else { redact::text(&val) };
                kv(ui, p, k, shown);
            }
        });
    }

    ui.horizontal(|ui| {
        let (key, label, allowed) = KEYS[st.set_key.min(KEYS.len() - 1)];
        egui::ComboBox::from_id_salt("sys_set_key").selected_text(label).show_ui(ui, |ui| for (i, k) in KEYS.iter().enumerate() {
            if ui.selectable_value(&mut st.set_key, i, k.1).clicked() { st.set_val.clear(); }
        });
        if allowed.is_empty() {
            ui.add(egui::TextEdit::singleline(&mut st.set_val).desired_width(160.0).hint_text("value"));
        } else {
            egui::ComboBox::from_id_salt("sys_set_val").selected_text(if st.set_val.is_empty() { "choose" } else { st.set_val.as_str() }).show_ui(ui, |ui| for a in allowed {
                ui.selectable_value(&mut st.set_val, a.to_string(), *a);
            });
        }
        let chk = check(key, &st.set_val);
        if ui.add_enabled(chk.is_ok(), egui::Button::new("Set…")).clicked() {
            if let Ok(val) = chk.clone() {
                st.ask("Change setting", format!("Set {label} to \"{}\" on the gateway?", st.set_val.trim()), "sys:act:cfgset", Req::act("config.set", json!({"key": key, "value": val})), "sys:cfg*");
            }
        }
        if let (Err(e), false) = (&chk, st.set_val.is_empty()) { ui.label(RichText::new(e).color(p.blocked)); }
    });

    ui.add_space(crate::theme::S2);
    ui.horizontal(|ui| {
        ui.checkbox(&mut st.raw, "Raw file");
        ui.label(RichText::new("secrets hidden, read-only").color(p.dim).small());
    });
    if st.raw {
        let raw = cx.gw.load(&format!("sys:cfg:raw:{}", st.profile), || Req::get(format!("/api/config/raw{}", st.pq())));
        if let Some(v) = load(ui, cx, &raw) {
            let mut text = redact::text(w::s(v, &["yaml"]));
            if text.trim().is_empty() { none(ui, p, "Config file is empty."); } else {
                ui.add(egui::TextEdit::multiline(&mut text).code_editor().interactive(false).desired_width(f32::INFINITY).desired_rows(8));
            }
        }
    }

    let env = cx.gw.load(&format!("sys:cfg:env:{}", st.profile), || Req::get(format!("/api/env{}", st.pq())));
    if let Some(Ok(v)) = &env {
        let mut rows: Vec<(&String, &Value)> = v.as_object().map(|m| m.iter().collect()).unwrap_or_default();
        rows.sort_by_key(|(k, x)| (b(x, "is_set") != Some(true), w::s(x, &["category"]).to_string(), k.to_string()));
        let set = rows.iter().filter(|(_, x)| b(x, "is_set") == Some(true)).count();
        egui::CollapsingHeader::new(format!("Environment ({set} of {} set)", rows.len())).id_salt("sys_env").show(ui, |ui| {
            if rows.is_empty() { none(ui, p, "No environment keys."); }
            egui::Grid::new("sys_env_g").num_columns(3).spacing([12.0, 2.0]).show(ui, |ui| for (k, x) in rows {
                ui.horizontal(|ui| { dot(ui, p, Some(b(x, "is_set") == Some(true))); ui.label(RichText::new(k.as_str()).monospace()); });
                ui.label(RichText::new(if b(x, "is_set") == Some(true) { "set" } else { "not set" }).color(p.dim));
                ui.label(RichText::new(w::s(x, &["category"])).color(p.dim));
                ui.end_row();
            });
        });
    } else { load(ui, cx, &env); }

    sec(ui, p, "Backup");
    ui.horizontal(|ui| {
        if ui.button("Back up now").on_hover_text("Make a backup archive on the gateway").clicked() {
            st.ask_log("Back up", "Make a backup archive of the gateway's settings and data now?", "backup", Req::post(format!("/api/ops/backup{}", st.pq()), json!({})));
        }
        if ui.button("Update config").on_hover_text("Bring the config file to the current schema").clicked() {
            st.ask_log("Update config", "Rewrite the gateway config to the newest schema? A backup is made first by the gateway.", "config-migrate", Req::post(format!("/api/ops/config-migrate{}", st.pq()), json!({})));
        }
    });
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut st.import_path).desired_width(220.0).hint_text("archive path on the gateway"));
        let path = st.import_path.trim().to_string();
        let go = ui.add_enabled(!path.is_empty() && !st.profile.is_empty(), egui::Button::new("Restore…")).on_disabled_hover_text("Enter an archive path and pick a bot");
        if go.clicked() { ask_restore(st, &path); }
    });
}

/// Confirm a restore into the picked bot. Always `force`: the gateway's import runs without a terminal, so
/// its own "Continue? [y/N]" prompt would abort; this dialog is that prompt.
pub fn ask_restore(st: &mut State, path: &str) {
    let what = format!("Restore {} from {path}? Its existing settings and data are overwritten.", st.bot());
    st.ask_log("Restore backup", what, "import", Req::post(format!("/api/ops/import{}", st.pq()), json!({"archive": path, "force": true})));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::Gw;
    use std::collections::HashMap;

    #[test]
    fn set_validation() {
        assert_eq!(check("busy", "queue").unwrap(), "queue");
        assert!(check("busy", "later").is_err());
        assert!(check("model", "").is_err());
        assert!(check("model", "s\x6b-0123456789abcdefghij").is_err(), "secret-looking values are not sent");
        assert!(check("nope", "x").is_err());
        assert!(check("model", "demo-large").is_ok());
    }

    #[test]
    fn raw_config_is_redacted() {
        let gw = Gw::fixed(demo().into_iter().collect::<HashMap<_, _>>());
        let v = gw.load("r", || Req::get("/api/config/raw")).unwrap().unwrap();
        let shown = redact::text(w::s(&v, &["yaml"]));
        assert!(!shown.contains("s\x6b-demo") && shown.contains("max_turns: 60") && shown.contains("api_key: ••••"), "{shown}");
    }

    #[test]
    fn config_set_goes_through_confirm() {
        let gw = Gw::fixed(demo().into_iter().collect::<HashMap<_, _>>());
        let mut st = State::default();
        st.ask("t", "w", "sys:act:cfgset", Req::act("config.set", json!({"key": "busy", "value": "queue"})), "sys:cfg*");
        assert!(gw.result("sys:act:cfgset").is_none(), "nothing runs before confirm");
        st.start(&gw);
        st.poll(&gw);
        assert_eq!(st.note, Some((true, "Saved.".into())));
        assert!(st.watch.is_empty());
    }

    #[test]
    fn restore_always_forces_and_targets_profile() {
        let mut st = State { profile: "qa".into(), ..Default::default() };
        ask_restore(&mut st, "/b/x.zip");
        let pd = st.confirm.unwrap();
        assert_eq!(pd.req, Req::post("/api/ops/import?profile=qa", json!({"archive": "/b/x.zip", "force": true})));
        assert!(pd.what.contains("overwritten"), "{}", pd.what);
    }
}
