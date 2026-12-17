//! D14 Desktop pets: active pet from `pet.info` (name, per-state frame counts, loop time), installed pets
//! from `pet.gallery` (switch with `pet.select`). The sprite sheet is WEBP, which egui here cannot decode,
//! so the pet is drawn in-page with the painter and animated per state.
use super::{w, Cx, Page, Req};
use crate::icons::{self, Icon};
use eframe::egui::{self, pos2, vec2, Color32, RichText, Stroke};
use serde_json::{json, Value};

#[derive(Default)]
pub struct Pets { state: String, note: Option<String> }

/// States the pet can show (frame count > 0), in a stable order; "idle" first.
fn states(info: &Value) -> Vec<String> {
    let mut v: Vec<String> = info["framesByState"].as_object().map(|m| m.iter().filter(|(_, n)| n.as_u64().unwrap_or(0) > 0).map(|(k, _)| k.clone()).collect()).unwrap_or_default();
    v.sort_by_key(|s| (s != "idle", s.clone()));
    v
}

/// Stable body colour from the pet's name.
fn hue(name: &str) -> Color32 {
    let h = name.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    let c = |s: u32| 90 + ((h >> s) % 140) as u8;
    Color32::from_rgb(c(0), c(8), c(16))
}

/// Paint the pet in `rect`. `t` = seconds (0 = still), `loop_s` = one animation cycle.
fn paint(p: &egui::Painter, rect: egui::Rect, name: &str, state: &str, t: f64, loop_s: f64, pal: &crate::theme::Palette) {
    let ph = ((t / loop_s.max(0.2)) % 1.0) as f32 * std::f32::consts::TAU;
    let r = rect.height().min(rect.width()) * 0.28;
    let (mut dx, mut dy) = (0.0, (ph.sin() * 0.04) * r);
    let mut body = hue(name);
    match state {
        "running" | "running-right" => dx = (ph.sin()) * r * 0.8,
        "running-left" => dx = -(ph.sin()) * r * 0.8,
        "jumping" => dy = -(ph.sin().abs()) * r * 0.9,
        "failed" => body = pal.dim,
        _ => {}
    }
    let c = rect.center() + vec2(dx, dy);
    let foot = pos2(rect.center().x + dx, rect.center().y + r * 1.15);
    p.rect_filled(egui::Rect::from_center_size(foot, vec2(r * 1.4, r * 0.18)), r * 0.09, pal.border); // shadow
    p.circle_filled(c, r, body);
    p.circle_filled(c + vec2(-r * 0.55, -r * 0.85), r * 0.28, body); // ears
    p.circle_filled(c + vec2(r * 0.55, -r * 0.85), r * 0.28, body);
    let eye = |x: f32| c + vec2(x * r, -r * 0.15);
    let ink = Color32::from_gray(30);
    let blink = state == "waiting" && ph.sin() > 0.9;
    for x in [-0.35, 0.35] {
        if state == "failed" {
            let e = eye(x); let k = r * 0.1;
            p.line_segment([e + vec2(-k, -k), e + vec2(k, k)], Stroke::new(2.0, ink));
            p.line_segment([e + vec2(-k, k), e + vec2(k, -k)], Stroke::new(2.0, ink));
        } else if blink { p.line_segment([eye(x) + vec2(-r * 0.1, 0.0), eye(x) + vec2(r * 0.1, 0.0)], Stroke::new(2.0, ink)); }
        else { p.circle_filled(eye(x), r * 0.1, ink); }
    }
    if matches!(state, "waving" | "review") { // one arm up, swinging
        let a = c + vec2(r * 0.9, -r * 0.1);
        let ang = -1.2 + ph.sin() * 0.5;
        p.line_segment([a, a + vec2(ang.cos(), ang.sin()) * r * 0.7], Stroke::new(r * 0.18, body));
    }
}

impl Page for Pets {
    fn title(&self) -> &'static str { "Pets" }
    fn icon(&self) -> Icon { Icon::Paw }
    fn demo(&self) -> Vec<(String, Value)> {
        vec![
            ("pet.info".into(), json!({"enabled": true, "slug": "pebble", "displayName": "Pebble", "mime": "image/webp", "frameW": 192, "frameH": 208, "framesPerState": 6, "loopMs": 1100, "scale": 0.33,
                "framesByState": {"idle": 6, "running": 6, "waving": 4, "jumping": 5, "failed": 3, "waiting": 6, "review": 4}})),
            ("pet.gallery".into(), json!({"enabled": true, "active": "pebble", "pets": [
                {"slug": "pebble", "displayName": "Pebble", "installed": true}, {"slug": "mossy", "displayName": "Mossy", "installed": true}, {"slug": "ember", "displayName": "Ember", "installed": false}]})),
        ]
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        if w::header(ui, "Pets", cx.p, cx.t) { cx.gw.forget("pet:*"); }
        if let Some(r) = cx.gw.take("pet-act") { match r { Err(e) => self.note = Some(e), Ok(_) => { self.note = None; cx.gw.forget("pet:*"); } } }
        if let Some(n) = &self.note { ui.label(RichText::new(n).color(cx.p.blocked)); }
        let r = cx.gw.load("pet:info", || Req::rpc("pet.info", json!({})));
        if let Some(info) = w::loaded(ui, &r, cx.p, cx.t) {
            if info["enabled"].as_bool() != Some(true) { icons::empty(ui, Icon::Dot, "No pet is shown right now", cx.p); }
            else {
                let name = w::s(info, &["displayName", "slug"]).to_string();
                let sts = states(info);
                if !sts.contains(&self.state) { self.state = sts.first().cloned().unwrap_or_else(|| "idle".into()); }
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(140.0, 140.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, crate::theme::R_MD, cx.p.card);
                    let loop_s = w::n(info, &["loopMs"]).unwrap_or(1100.0) / 1000.0;
                    paint(ui.painter(), rect, &name, &self.state, cx.t, loop_s, cx.p);
                    if cx.t > 0.0 { ui.ctx().request_repaint_after(std::time::Duration::from_millis(40)); }
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&name).strong().size(crate::theme::T_TITLE));
                        ui.horizontal_wrapped(|ui| for s in &sts {
                            if ui.selectable_label(*s == self.state, s.replace('-', " ")).clicked() { self.state = s.clone(); }
                        });
                    });
                });
            }
        }
        ui.add_space(crate::theme::S2);
        let g = cx.gw.load("pet:gallery", || Req::rpc("pet.gallery", json!({"localOnly": true})));
        let Some(g) = w::loaded(ui, &g, cx.p, cx.t) else { return };
        let pets: Vec<&Value> = w::arr(g, "pets").iter().filter(|p| p["installed"].as_bool() == Some(true)).collect();
        if pets.is_empty() { return; }
        ui.label(RichText::new("Installed").color(cx.p.dim));
        let active = w::s(g, &["active"]);
        let busy = cx.gw.busy("pet-act");
        ui.horizontal_wrapped(|ui| for p in pets {
            let slug = w::s(p, &["slug"]);
            if ui.selectable_label(slug == active, w::s(p, &["displayName", "slug"])).on_hover_text("Show this pet").clicked() && slug != active && !busy {
                cx.gw.run("pet-act", Req::act("pet.select", json!({"slug": slug})));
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
    fn states_from_info() {
        let gw = Gw::fixed(Pets::default().demo().into_iter().collect::<HashMap<_, _>>());
        let info = gw.load("i", || Req::rpc("pet.info", json!({}))).unwrap().unwrap();
        let s = states(&info);
        assert_eq!(s[0], "idle");
        assert_eq!(s.len(), 7);
        assert!(states(&json!({"framesByState": {"idle": 0, "waving": 2}})) == vec!["waving".to_string()]);
        assert_eq!(hue("Pebble"), hue("Pebble"));
        assert_ne!(hue("Pebble"), hue("Mossy"));
    }
}
