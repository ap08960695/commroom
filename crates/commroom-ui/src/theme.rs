//! Design system: spacing scale, radii, type scale, light/dark palettes, state colours.
use crate::backend::BotState;
use eframe::egui::{self, Color32, FontFamily, FontId, TextStyle};

/// Spacing scale (px). Use only these.
pub const S1: f32 = 4.0;
pub const S2: f32 = 8.0;
pub const S3: f32 = 12.0;
pub const S4: f32 = 16.0;
/// Corner radii: controls / cards / pills.
pub const R_SM: f32 = 6.0;
pub const R_MD: f32 = 10.0;
pub const R_LG: f32 = 18.0;
/// Type scale: exactly three sizes.
pub const T_SMALL: f32 = 12.0;
pub const T_BODY: f32 = 14.0;
pub const T_TITLE: f32 = 18.0;

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub card: Color32,
    pub card_hover: Color32,
    pub border: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub bubble_bot: Color32,
    pub working: Color32,
    pub blocked: Color32,
    pub done: Color32,
    pub idle: Color32,
}

const fn c(r: u8, g: u8, b: u8) -> Color32 { Color32::from_rgb(r, g, b) }

pub const LIGHT: Palette = Palette {
    bg: c(0xF3, 0xF4, 0xF8), panel: c(0xFF, 0xFF, 0xFF), card: c(0xFF, 0xFF, 0xFF), card_hover: c(0xE9, 0xEC, 0xF3),
    border: c(0xD5, 0xDA, 0xE3), text: c(0x1A, 0x1E, 0x27), dim: c(0x58, 0x61, 0x70),
    accent: c(0x35, 0x56, 0xD6), on_accent: c(0xFF, 0xFF, 0xFF), bubble_bot: c(0xE7, 0xEA, 0xF1),
    working: c(0x0B, 0x6E, 0x99), blocked: c(0xA8, 0x4E, 0x00), done: c(0x13, 0x78, 0x3A), idle: c(0x5F, 0x68, 0x77),
};
pub const DARK: Palette = Palette {
    bg: c(0x0E, 0x11, 0x16), panel: c(0x15, 0x19, 0x20), card: c(0x1B, 0x20, 0x29), card_hover: c(0x25, 0x2B, 0x37),
    border: c(0x2B, 0x32, 0x3F), text: c(0xE7, 0xEA, 0xF0), dim: c(0x9C, 0xA5, 0xB5),
    accent: c(0x8B, 0xA6, 0xFF), on_accent: c(0x0B, 0x10, 0x22), bubble_bot: c(0x22, 0x28, 0x33),
    working: c(0x4F, 0xC3, 0xF0), blocked: c(0xF2, 0xA9, 0x3B), done: c(0x4C, 0xCB, 0x82), idle: c(0x8F, 0x98, 0xA8),
};

pub fn palette(dark: bool) -> &'static Palette { if dark { &DARK } else { &LIGHT } }

impl Palette {
    pub fn state(&self, s: BotState) -> Color32 {
        match s { BotState::Idle => self.idle, BotState::Working => self.working, BotState::Blocked => self.blocked, BotState::Done => self.done }
    }
}

fn lin(v: u8) -> f64 { let v = v as f64 / 255.0; if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } }
fn luminance(c: Color32) -> f64 { 0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b()) }
/// WCAG 2.x contrast ratio (1..21).
pub fn contrast(a: Color32, b: Color32) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Linear blend of two colours, `t` in 0..1.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// Animation length: zero when the user turned motion off (the view keeps this flag in the context each frame).
pub fn dur(ctx: &egui::Context, secs: f32) -> f32 {
    if reduced(ctx) { 0.0 } else { secs }
}
pub fn reduced(ctx: &egui::Context) -> bool { ctx.data(|d| d.get_temp::<bool>(egui::Id::new("reduced-motion"))).unwrap_or(false) }
pub fn set_reduced(ctx: &egui::Context, on: bool) { ctx.data_mut(|d| d.insert_temp(egui::Id::new("reduced-motion"), on)); }

/// Install fonts sizes, spacing and colours for the current theme. Cheap; called every frame.
pub fn apply(ctx: &egui::Context, dark: bool) {
    let p = palette(dark);
    let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = p.panel;
    v.window_fill = p.card;
    v.extreme_bg_color = p.card;
    v.faint_bg_color = p.bg;
    v.override_text_color = Some(p.text);
    v.hyperlink_color = p.accent;
    v.selection.bg_fill = mix(p.accent, p.panel, 0.55);
    v.selection.stroke = egui::Stroke::new(2.0, p.accent); // visible keyboard focus on every widget
    v.window_stroke.color = p.border;
    let r = egui::Rounding::same(R_SM);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.rounding = r;
    }
    v.widgets.noninteractive.bg_stroke.color = p.border;
    v.widgets.inactive.bg_fill = p.card;
    v.widgets.inactive.weak_bg_fill = p.card;
    v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, p.border);
    v.widgets.hovered.bg_fill = p.card_hover;
    v.widgets.hovered.weak_bg_fill = p.card_hover;
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, p.accent);
    v.widgets.active.bg_fill = p.card_hover;
    v.widgets.active.weak_bg_fill = p.card_hover;
    v.widgets.active.bg_stroke = egui::Stroke::new(1.0, p.accent);
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(S2, S1);
        s.spacing.button_padding = egui::vec2(S3, S1 + 1.0);
        s.spacing.interact_size.y = 28.0;
        let f = |size| FontId::new(size, FontFamily::Proportional);
        s.text_styles = [
            (TextStyle::Small, f(T_SMALL)), (TextStyle::Body, f(T_BODY)), (TextStyle::Button, f(T_BODY)),
            (TextStyle::Heading, f(T_TITLE)), (TextStyle::Monospace, FontId::new(T_BODY, FontFamily::Monospace)),
        ].into();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contrast_math() {
        assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 1e-6);
        assert!((contrast(Color32::WHITE, Color32::WHITE) - 1.0).abs() < 1e-9);
    }
    #[test]
    fn text_meets_wcag_aa() {
        for (n, p) in [("light", &LIGHT), ("dark", &DARK)] {
            for (what, fg, bg) in [
                ("text/bg", p.text, p.bg), ("text/panel", p.text, p.panel), ("text/card", p.text, p.card),
                ("text/hover", p.text, p.card_hover), ("text/bot bubble", p.text, p.bubble_bot),
                ("dim/bg", p.dim, p.bg), ("dim/panel", p.dim, p.panel), ("dim/card", p.dim, p.card),
                ("dim/bot bubble", p.dim, p.bubble_bot), ("dim/hover", p.dim, p.card_hover),
                ("on_accent/accent", p.on_accent, p.accent),
                ("accent/panel", p.accent, p.panel),
            ] {
                let r = contrast(fg, bg);
                assert!(r >= 4.5, "{n} {what}: {r:.2} < 4.5");
            }
        }
    }
    #[test]
    fn state_colours_readable_on_cards() {
        for (n, p) in [("light", &LIGHT), ("dark", &DARK)] {
            for s in [BotState::Idle, BotState::Working, BotState::Blocked, BotState::Done] {
                for bg in [p.panel, p.card, p.bg] {
                    let r = contrast(p.state(s), bg);
                    assert!(r >= 4.5, "{n} {s:?}: {r:.2}");
                }
            }
        }
    }
    #[test]
    fn states_are_distinct_and_scales_sane() {
        for p in [&LIGHT, &DARK] {
            let v = [p.idle, p.working, p.blocked, p.done];
            for i in 0..4 { for j in i + 1..4 { assert_ne!(v[i], v[j]); } }
        }
        assert!([S1, S2, S3, S4].windows(2).all(|w| w[0] < w[1]));
        assert_eq!(mix(Color32::BLACK, Color32::WHITE, 0.0), Color32::BLACK);
        assert_eq!(mix(Color32::BLACK, Color32::WHITE, 1.0), Color32::WHITE);
    }
}
