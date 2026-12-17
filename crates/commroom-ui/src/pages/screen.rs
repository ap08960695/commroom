//! D13 Bot Screen + A33 voice. Screen: `display.status` / `display.thumbnail` metadata, Start/Stop
//! (`display.start/stop`), computer-use readiness. The thumbnail is a JPEG data URL and egui here has no
//! JPEG decoder, so only its size is shown. Voice: `voice.toggle` status/on/off/tts and `voice.tts` speak;
//! the gateway host does the audio.
use super::groups::dot;
use super::{w, Cx, Page, Req};
use crate::icons::{self, Icon};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

#[derive(Default)]
pub struct Screen { say: String, note: Option<String>, confirm_stop: bool, /// Text of the in-flight `voice.tts`.
    speaking: Option<String> }

/// What the thumbnail answer means for the user.
fn thumb_text(v: &Value) -> String {
    if v.get("suppressed").and_then(Value::as_str).is_some() { return "Hidden while a person has control".into(); }
    match v.get("data_url").and_then(Value::as_str) {
        Some(u) => {
            let b64 = u.split_once(',').map(|x| x.1).unwrap_or("");
            let kb = b64.len() * 3 / 4 / 1024;
            let kind = if u.starts_with("data:image/jpeg") { "JPEG" } else if u.starts_with("data:image/png") { "PNG" } else { "image" };
            format!("Snapshot ready ({kind}, {kb} KB) — preview not shown in this app yet")
        }
        None => "No snapshot (screen is off)".into(),
    }
}

fn running(st: &Value) -> bool { !st["pid"].is_null() || !st["display"].is_null() }

impl Page for Screen {
    fn title(&self) -> &'static str { "Screen" }
    fn icon(&self) -> Icon { Icon::Screen }
    fn demo(&self) -> Vec<(String, Value)> {
        vec![
            ("display.status".into(), json!({"installed": true, "missing": [], "pid": 3131, "display": ":7", "geometry": "1280x800", "placement": "gateway",
                "memory_available_mb": 6100, "memory_limit_mb": 8192, "blocker": null, "lease": {"holder": "agent", "since": 1.7e9, "reason": "", "epoch": 3}})),
            ("display.thumbnail".into(), json!({"data_url": format!("data:image/jpeg;base64,{}", "A".repeat(40_000))})),
            ("/api/tools/computer-use/status".into(), json!({"platform": "linux", "platform_supported": true, "installed": true, "ready": true, "version": "1.2", "error": null})),
            ("voice.toggle".into(), json!({"enabled": true, "tts": false, "record_key": "ctrl+b", "available": true, "audio_available": true, "stt_available": true, "details": ""})),
            ("voice.tts".into(), json!({"status": "speaking"})),
        ]
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        if w::header(ui, "Bot Screen", cx.p, cx.t) { cx.gw.forget("scr:*"); }
        if let Some(r) = cx.gw.take("scr-act") { if self.settle(r) { cx.gw.forget("scr:*"); } }
        if let Some(n) = &self.note { ui.label(RichText::new(n).color(cx.p.blocked)); }
        let busy = cx.gw.busy("scr-act");
        let r = cx.gw.load("scr:status", || Req::rpc("display.status", json!({})));
        if let Some(st) = w::loaded(ui, &r, cx.p, cx.t) {
            let on = running(st);
            ui.horizontal(|ui| {
                dot(ui, if on { cx.p.done } else { cx.p.dim });
                ui.label(RichText::new(if on { "Running" } else { "Off" }).color(if on { cx.p.done } else { cx.p.dim }));
                if !on && st["installed"].as_bool() == Some(true) && icons::button(ui, Icon::Send, "Start screen", false, cx.p, cx.t).clicked() && !busy {
                    cx.gw.run("scr-act", Req::act("display.start", json!({})));
                }
                if on {
                    let human = w::s(&st["lease"], &["holder"]) == "human";
                    if self.confirm_stop {
                        if ui.button(RichText::new(if human { "Stop (a person is using it)" } else { "Stop" }).color(cx.p.blocked)).clicked() && !busy {
                            self.confirm_stop = false;
                            cx.gw.run("scr-act", Req::act("display.stop", json!({"force": human})));
                        }
                        if ui.button("Keep").clicked() { self.confirm_stop = false; }
                    } else if icons::button(ui, Icon::Stop, "Stop screen", false, cx.p, cx.t).clicked() { self.confirm_stop = true; }
                }
            });
            egui::Grid::new("scr_meta").num_columns(2).spacing([16.0, 2.0]).show(ui, |ui| {
                let mut row = |l: &str, v: String| if !v.is_empty() { ui.label(RichText::new(l).color(cx.p.dim)); ui.label(v); ui.end_row(); };
                row("Size", w::s(st, &["geometry"]).into());
                row("Runs on", w::s(st, &["placement"]).into());
                row("Control", match w::s(&st["lease"], &["holder"]) { "human" => "A person".into(), "agent" => "The bot".into(), _ => String::new() });
                if let (Some(a), Some(l)) = (w::n(st, &["memory_available_mb"]), w::n(st, &["memory_limit_mb"])) { row("Memory", format!("{:.1} / {:.1} GB free", a / 1024.0, l / 1024.0)); }
                let missing: Vec<&str> = w::arr(st, "missing").iter().filter_map(Value::as_str).collect();
                if st["installed"].as_bool() == Some(false) || !missing.is_empty() { row("Missing", if missing.is_empty() { "screen tools".into() } else { missing.join(", ") }); }
                row("Blocked", w::s(st, &["blocker"]).into());
            });
            if on {
                let t = cx.gw.load("scr:thumb", || Req::rpc("display.thumbnail", json!({})));
                if let Some(v) = w::loaded(ui, &t, cx.p, cx.t) { ui.label(RichText::new(thumb_text(v)).color(cx.p.dim)); }
            }
        }
        let cu = cx.gw.load("scr:cu", || Req::get("/api/tools/computer-use/status"));
        if let Some(Ok(v)) = &cu {
            let ready = v["ready"].as_bool() == Some(true);
            ui.label(RichText::new(if ready { "Computer use: ready" } else if v["installed"].as_bool() == Some(true) { "Computer use: installed, not ready" } else { "Computer use: not installed" })
                .color(if ready { cx.p.done } else { cx.p.dim }));
        }
        ui.separator();
        self.voice(ui, cx, busy);
    }
}

impl Screen {
    /// Apply a finished `scr-act`; true on success. The Speak text is cleared only once `voice.tts` succeeded.
    fn settle(&mut self, r: super::Res) -> bool {
        let spoke = self.speaking.take();
        match r {
            Err(e) => { self.note = Some(e); false }
            Ok(_) => {
                self.note = None;
                if spoke.is_some_and(|t| self.say.trim() == t) { self.say.clear(); }
                true
            }
        }
    }
    fn voice(&mut self, ui: &mut egui::Ui, cx: &mut Cx, busy: bool) {
        ui.label(RichText::new("Voice").strong());
        let r = cx.gw.load("scr:voice", || Req::rpc("voice.toggle", json!({"action": "status"})));
        let Some(v) = w::loaded(ui, &r, cx.p, cx.t) else { return };
        let (on, tts) = (v["enabled"].as_bool() == Some(true), v["tts"].as_bool() == Some(true));
        ui.horizontal(|ui| {
            if ui.selectable_label(on, if on { "Voice on" } else { "Voice off" }).clicked() && !busy {
                cx.gw.run("scr-act", Req::act("voice.toggle", json!({"action": if on { "off" } else { "on" }})));
            }
            if ui.add_enabled(on, egui::SelectableLabel::new(tts, "Read replies aloud")).clicked() && !busy {
                cx.gw.run("scr-act", Req::act("voice.toggle", json!({"action": "tts"})));
            }
        });
        if v["audio_available"].as_bool() == Some(false) { ui.label(RichText::new("No audio device on the bot host").color(cx.p.dim)); }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.say).hint_text("Text to speak on the bot host").desired_width(260.0));
            if icons::button(ui, Icon::Send, "Speak", false, cx.p, cx.t).clicked() && !busy && !self.say.trim().is_empty() {
                cx.gw.run("scr-act", Req::act("voice.tts", json!({"text": self.say.trim()})));
                self.speaking = Some(self.say.trim().into());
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
    fn thumbnail_and_status_read() {
        let gw = Gw::fixed(Screen::default().demo().into_iter().collect::<HashMap<_, _>>());
        let t = gw.load("t", || Req::rpc("display.thumbnail", json!({}))).unwrap().unwrap();
        assert_eq!(thumb_text(&t), "Snapshot ready (JPEG, 29 KB) — preview not shown in this app yet");
        assert_eq!(thumb_text(&json!({"data_url": null, "suppressed": "human_has_control"})), "Hidden while a person has control");
        assert_eq!(thumb_text(&json!({"data_url": null})), "No snapshot (screen is off)");
        let st = gw.load("s", || Req::rpc("display.status", json!({}))).unwrap().unwrap();
        assert!(running(&st));
        assert!(!running(&json!({"pid": null, "display": null})));
    }

    #[test]
    fn speak_text_kept_until_tts_succeeds() {
        let mut s = Screen { say: "hello there".into(), speaking: Some("hello there".into()), ..Default::default() };
        assert!(!s.settle(Err("no audio device".into())));
        assert_eq!(s.say, "hello there");
        s.speaking = Some("hello there".into());
        assert!(s.settle(Ok(std::sync::Arc::new(json!({"status": "speaking"})))));
        assert!(s.say.is_empty());
        s.say = "keep me".into();
        assert!(s.settle(Ok(std::sync::Arc::new(json!({})))), "other action");
        assert_eq!(s.say, "keep me");
    }
}
