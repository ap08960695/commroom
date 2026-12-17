//! Procedural vector icons drawn with the egui Painter. No font, no assets.
use crate::theme::{self, Palette};
use eframe::egui::{self, vec2, Color32, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Vec2};
use std::f32::consts::{PI, TAU};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Rooms, Bot, Jobs, Send, Settings, SignIn, SignOut, Sun, Moon, Search, Add, Refresh,
    Check, Blocked, Spinner, Back, ChevronLeft, ChevronRight, Dot, Close, Chat,
    More, Pin, Stop, Attach, Copy, File, Save, Inbox,
    Chart, Board, Flag, Clock, Loop, Folder, Stack, Gear, People, Pulse, Screen, Paw, Branch, Briefcase,
}

/// All icons, for tests and galleries.
pub const ALL: [Icon; 43] = [
    Icon::Rooms, Icon::Bot, Icon::Jobs, Icon::Send, Icon::Settings, Icon::SignIn, Icon::SignOut, Icon::Sun, Icon::Moon,
    Icon::Search, Icon::Add, Icon::Refresh, Icon::Check, Icon::Blocked, Icon::Spinner, Icon::Back, Icon::ChevronLeft,
    Icon::ChevronRight, Icon::Dot, Icon::Close, Icon::Chat,
    Icon::More, Icon::Pin, Icon::Stop, Icon::Attach, Icon::Copy, Icon::File, Icon::Save, Icon::Inbox,
    Icon::Chart, Icon::Board, Icon::Flag, Icon::Clock, Icon::Loop, Icon::Folder, Icon::Stack, Icon::Gear, Icon::People, Icon::Pulse, Icon::Screen, Icon::Paw, Icon::Branch, Icon::Briefcase,
];

fn arc(c: Pos2, r: f32, a0: f32, a1: f32) -> Vec<Pos2> {
    let n = (((a1 - a0).abs() / TAU) * 28.0).ceil().max(3.0) as usize;
    (0..=n).map(|i| { let a = a0 + (a1 - a0) * i as f32 / n as f32; c + r * vec2(a.cos(), a.sin()) }).collect()
}

/// Paint `icon` centred in `rect` (designed on a 24-unit grid, scaled to the rect). `t` = seconds, for the spinner.
pub fn paint(p: &Painter, rect: Rect, icon: Icon, col: Color32, t: f64) {
    let k = rect.width().min(rect.height()) / 24.0;
    let c = rect.center();
    let q = |x: f32, y: f32| c + vec2(x, y) * k; // grid point relative to the centre
    let st = Stroke::new((1.8 * k).max(1.2), col);
    let line = |pts: Vec<Pos2>| { p.add(Shape::line(pts, st)); };
    let closed = |pts: Vec<Pos2>| { p.add(Shape::closed_line(pts, st)); };
    match icon {
        Icon::Rooms => { // 2x2 rounded tiles
            for (x, y) in [(-8.0, -8.0), (1.5, -8.0), (-8.0, 1.5), (1.5, 1.5)] {
                p.rect_stroke(Rect::from_min_size(q(x, y), Vec2::splat(6.5 * k)), 2.0 * k, st);
            }
        }
        Icon::Chat => {
            let r = Rect::from_min_max(q(-9.0, -8.0), q(9.0, 5.0));
            p.rect_stroke(r, 4.0 * k, st);
            line(vec![q(-3.0, 5.0), q(-5.0, 9.0), q(1.0, 5.0)]);
        }
        Icon::Bot => {
            p.rect_stroke(Rect::from_min_max(q(-8.0, -5.0), q(8.0, 8.0)), 3.5 * k, st);
            line(vec![q(0.0, -5.0), q(0.0, -9.0)]);
            p.circle_filled(q(0.0, -10.0), 1.4 * k, col);
            p.circle_filled(q(-3.2, 1.0), 1.5 * k, col);
            p.circle_filled(q(3.2, 1.0), 1.5 * k, col);
        }
        Icon::Jobs => { // checklist
            for (i, y) in [-6.0, 0.0, 6.0].into_iter().enumerate() {
                p.circle_filled(q(-8.0, y), 1.3 * k, col);
                line(vec![q(-3.5, y), q(if i == 1 { 5.0 } else { 9.0 }, y)]);
            }
        }
        Icon::Send => { // paper plane
            closed(vec![q(-9.0, -8.0), q(10.0, 0.0), q(-9.0, 8.0), q(-5.0, 0.0)]);
            line(vec![q(-5.0, 0.0), q(10.0, 0.0)]);
        }
        Icon::Settings => { // sliders
            for (y, x) in [(-6.0, -3.0), (0.0, 4.0), (6.0, -4.0)] {
                line(vec![q(-9.0, y), q(9.0, y)]);
                p.circle_filled(q(x, y), 2.4 * k, col);
            }
        }
        Icon::SignIn => {
            line(vec![q(-2.0, -8.0), q(8.0, -8.0), q(8.0, 8.0), q(-2.0, 8.0)]);
            line(vec![q(-9.0, 0.0), q(3.0, 0.0)]);
            line(vec![q(-1.0, -4.0), q(3.0, 0.0), q(-1.0, 4.0)]);
        }
        Icon::SignOut => {
            line(vec![q(2.0, -8.0), q(-8.0, -8.0), q(-8.0, 8.0), q(2.0, 8.0)]);
            line(vec![q(-3.0, 0.0), q(9.0, 0.0)]);
            line(vec![q(5.0, -4.0), q(9.0, 0.0), q(5.0, 4.0)]);
        }
        Icon::Sun => {
            p.circle_stroke(c, 4.2 * k, st);
            for i in 0..8 { let a = i as f32 * TAU / 8.0; let d = vec2(a.cos(), a.sin()); line(vec![c + d * 7.5 * k, c + d * 10.0 * k]); }
        }
        Icon::Moon => {
            let mut pts = arc(c, 8.5 * k, 0.55 * PI, 1.95 * PI); // outer arc
            let inner = arc(c + vec2(3.5, -3.0) * k, 7.0 * k, 1.4 * PI, 0.65 * PI);
            pts.extend(inner);
            line(pts);
        }
        Icon::Search => {
            p.circle_stroke(q(-2.0, -2.0), 6.5 * k, st);
            line(vec![q(3.0, 3.0), q(9.0, 9.0)]);
        }
        Icon::Add => { line(vec![q(-8.0, 0.0), q(8.0, 0.0)]); line(vec![q(0.0, -8.0), q(0.0, 8.0)]); }
        Icon::Close => { line(vec![q(-7.0, -7.0), q(7.0, 7.0)]); line(vec![q(7.0, -7.0), q(-7.0, 7.0)]); }
        Icon::Refresh => {
            line(arc(c, 8.0 * k, -0.2 * PI, 1.5 * PI));
            line(vec![q(8.0, -9.0), q(8.0, -3.0), q(2.5, -3.0)]);
        }
        Icon::Check => { line(vec![q(-8.0, 0.5), q(-3.0, 6.0), q(8.5, -6.5)]); }
        Icon::Blocked => { p.circle_stroke(c, 9.0 * k, st); line(vec![q(-6.0, 6.0), q(6.0, -6.0)]); }
        Icon::Spinner => { let a = t as f32 * 5.0; line(arc(c, 8.0 * k, a, a + 1.5 * PI)); }
        Icon::Back | Icon::ChevronLeft => line(vec![q(3.5, -8.0), q(-4.0, 0.0), q(3.5, 8.0)]),
        Icon::ChevronRight => line(vec![q(-3.5, -8.0), q(4.0, 0.0), q(-3.5, 8.0)]),
        Icon::Dot => { p.circle_filled(c, 4.0 * k, col); }
        Icon::More => { for x in [-7.0, 0.0, 7.0] { p.circle_filled(q(x, 0.0), 1.9 * k, col); } }
        Icon::Pin => { // thumbtack
            closed(vec![q(-4.0, -9.0), q(4.0, -9.0), q(3.0, -1.0), q(6.0, 2.0), q(-6.0, 2.0), q(-3.0, -1.0)]);
            line(vec![q(0.0, 2.0), q(0.0, 9.0)]);
        }
        Icon::Stop => { p.rect_filled(Rect::from_min_max(q(-6.5, -6.5), q(6.5, 6.5)), 2.0 * k, col); }
        Icon::Attach => { // paperclip
            line(vec![q(6.0, -3.0), q(-3.5, 6.0), q(-7.0, 2.5), q(3.5, -7.5), q(7.5, -3.5), q(-2.5, 7.0)]);
        }
        Icon::Copy => {
            p.rect_stroke(Rect::from_min_max(q(-3.0, -3.0), q(8.0, 8.5)), 2.0 * k, st);
            line(vec![q(-6.0, 4.0), q(-8.0, 4.0), q(-8.0, -8.0), q(4.0, -8.0), q(4.0, -6.0)]);
        }
        Icon::File => {
            closed(vec![q(-6.0, -9.0), q(2.0, -9.0), q(7.0, -4.0), q(7.0, 9.0), q(-6.0, 9.0)]);
            line(vec![q(2.0, -9.0), q(2.0, -4.0), q(7.0, -4.0)]);
        }
        Icon::Save => {
            line(vec![q(0.0, -8.0), q(0.0, 4.0)]);
            line(vec![q(-5.0, -1.0), q(0.0, 4.5), q(5.0, -1.0)]);
            line(vec![q(-8.0, 8.0), q(8.0, 8.0)]);
        }
        Icon::Chart => { // bars on a baseline
            line(vec![q(-9.0, 9.0), q(9.0, 9.0)]);
            for (x, h) in [(-6.0, 6.0), (0.0, 13.0), (6.0, 9.0)] { p.rect_stroke(Rect::from_min_max(q(x - 2.0, 9.0 - h), q(x + 2.0, 9.0)), 1.0 * k, st); }
        }
        Icon::Board => { // three columns, cards
            p.rect_stroke(Rect::from_min_max(q(-10.0, -9.0), q(10.0, 9.0)), 3.0 * k, st);
            line(vec![q(-3.3, -9.0), q(-3.3, 9.0)]); line(vec![q(3.3, -9.0), q(3.3, 9.0)]);
            for (x, y) in [(-6.6, -4.0), (0.0, -4.0), (0.0, 1.0), (6.6, -4.0)] { line(vec![q(x - 1.8, y), q(x + 1.8, y)]); }
        }
        Icon::Flag => {
            line(vec![q(-7.0, 10.0), q(-7.0, -9.0)]);
            closed(vec![q(-7.0, -9.0), q(8.0, -9.0), q(5.0, -4.5), q(8.0, 0.0), q(-7.0, 0.0)]);
        }
        Icon::Clock => {
            p.circle_stroke(c, 9.5 * k, st);
            line(vec![q(0.0, -6.0), q(0.0, 0.0), q(4.5, 3.0)]);
        }
        Icon::Loop => { // circular arrow
            line(arc(c, 8.0 * k, -PI * 0.35, PI * 1.45));
            let e = c + 8.0 * k * vec2((-PI * 0.35).cos(), (-PI * 0.35).sin());
            line(vec![e + vec2(-4.5, -1.0) * k, e, e + vec2(0.5, 4.5) * k]);
        }
        Icon::Folder => {
            closed(vec![q(-10.0, -7.0), q(-3.0, -7.0), q(-1.0, -4.5), q(10.0, -4.5), q(10.0, 8.0), q(-10.0, 8.0)]);
            line(vec![q(-10.0, -1.0), q(10.0, -1.0)]);
        }
        Icon::Stack => { // layers
            closed(vec![q(0.0, -9.0), q(10.0, -4.0), q(0.0, 1.0), q(-10.0, -4.0)]);
            line(vec![q(-10.0, 1.0), q(0.0, 6.0), q(10.0, 1.0)]);
            line(vec![q(-10.0, 5.5), q(0.0, 10.5), q(10.0, 5.5)]);
        }
        Icon::Gear => {
            p.circle_stroke(c, 3.2 * k, st);
            let pts: Vec<Pos2> = (0..=48).map(|i| { let a = i as f32 / 48.0 * TAU; let r = if (i / 3) % 2 == 0 { 9.5 } else { 7.0 }; c + r * k * vec2(a.cos(), a.sin()) }).collect();
            line(pts);
        }
        Icon::People => {
            p.circle_stroke(q(-4.0, -4.0), 3.5 * k, st); p.circle_stroke(q(5.0, -3.0), 3.0 * k, st);
            line(arc(q(-4.0, 9.0), 7.0 * k, PI, TAU)); line(arc(q(5.5, 9.0), 5.5 * k, PI * 1.15, TAU));
        }
        Icon::Pulse => { // heartbeat line
            line(vec![q(-10.0, 1.0), q(-5.0, 1.0), q(-2.5, -7.0), q(1.5, 8.0), q(4.0, -2.0), q(6.0, 1.0), q(10.0, 1.0)]);
        }
        Icon::Screen => {
            p.rect_stroke(Rect::from_min_max(q(-10.0, -8.0), q(10.0, 5.0)), 2.0 * k, st);
            line(vec![q(-4.0, 9.0), q(4.0, 9.0)]); line(vec![q(0.0, 5.0), q(0.0, 9.0)]);
        }
        Icon::Paw => {
            p.circle_stroke(q(0.0, 4.0), 4.5 * k, st);
            for (x, y) in [(-7.0, -2.0), (-3.0, -7.0), (3.0, -7.0), (7.0, -2.0)] { p.circle_filled(q(x, y), 2.0 * k, col); }
        }
        Icon::Branch => { // git branch
            p.circle_stroke(q(-5.0, -7.0), 2.3 * k, st); p.circle_stroke(q(-5.0, 7.5), 2.3 * k, st); p.circle_stroke(q(6.0, -4.0), 2.3 * k, st);
            line(vec![q(-5.0, -4.7), q(-5.0, 5.2)]);
            line(vec![q(6.0, -1.7), q(6.0, 0.5), q(-5.0, 4.0)]);
        }
        Icon::Briefcase => {
            p.rect_stroke(Rect::from_min_max(q(-10.0, -5.0), q(10.0, 8.0)), 2.5 * k, st);
            closed(vec![q(-4.0, -5.0), q(-4.0, -8.5), q(4.0, -8.5), q(4.0, -5.0)]);
            line(vec![q(-10.0, 1.0), q(10.0, 1.0)]);
        }
        Icon::Inbox => { // tray
            closed(vec![q(-9.0, 1.0), q(-6.0, -7.0), q(6.0, -7.0), q(9.0, 1.0), q(9.0, 8.0), q(-9.0, 8.0)]);
            line(vec![q(-9.0, 1.0), q(-3.5, 1.0), q(-2.0, 4.0), q(2.0, 4.0), q(3.5, 1.0), q(9.0, 1.0)]);
        }
    };
}

/// Status glyph for a bot/job state: idle dot, spinner, blocked ring, check.
pub fn state_icon(s: crate::backend::BotState) -> Icon {
    use crate::backend::BotState::*;
    match s { Idle => Icon::Dot, Working => Icon::Spinner, Blocked => Icon::Blocked, Done => Icon::Check }
}

pub fn state_glyph(ui: &egui::Ui, rect: Rect, s: crate::backend::BotState, p: &Palette, t: f64) {
    paint(ui.painter(), rect, state_icon(s), p.state(s), t);
}

/// Icon-only button: tooltip, keyboard focus ring, hover/press transition. `active` = accent tint (a toggle that is on).
pub fn button(ui: &mut egui::Ui, icon: Icon, tip: &str, active: bool, p: &Palette, t: f64) -> Response {
    button_sized(ui, icon, tip, active, p, t, 32.0)
}

pub fn button_sized(ui: &mut egui::Ui, icon: Icon, tip: &str, active: bool, p: &Palette, t: f64, size: f32) -> Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), tip));
    let h = ui.ctx().animate_bool_with_time(r.id, r.hovered() || r.has_focus(), theme::dur(ui.ctx(), 0.12));
    let down = r.is_pointer_button_down_on();
    let inner = rect.shrink(size * 0.22) * 1.0;
    let scale = if down { 0.9 } else { 1.0 };
    let inner = Rect::from_center_size(inner.center(), inner.size() * scale);
    let (bg, fg) = if active { (theme::mix(p.card, p.accent, 0.18 + 0.12 * h), p.accent) } else { (theme::mix(p.panel, p.card_hover, h), theme::mix(p.dim, p.text, h)) };
    let fg = if ui.is_enabled() { fg } else { theme::mix(fg, p.panel, 0.6) };
    ui.painter().rect_filled(rect, theme::R_MD, bg);
    if r.has_focus() { ui.painter().rect_stroke(rect.expand(1.0), theme::R_MD, Stroke::new(2.0, p.accent)); }
    paint(ui.painter(), inner, icon, fg, t);
    r.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Round accent button (send).
pub fn round_button(ui: &mut egui::Ui, icon: Icon, tip: &str, enabled: bool, p: &Palette, t: f64) -> Response {
    let size = 36.0;
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(size), if enabled { Sense::click() } else { Sense::hover() });
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, tip));
    let h = ui.ctx().animate_bool_with_time(r.id, enabled && (r.hovered() || r.has_focus()), theme::dur(ui.ctx(), 0.12));
    let k = if enabled && r.is_pointer_button_down_on() { 0.92 } else { 1.0 };
    let base = if enabled { p.accent } else { theme::mix(p.card_hover, p.dim, 0.25) };
    let bg = theme::mix(base, p.text, 0.12 * h);
    ui.painter().circle_filled(rect.center(), size / 2.0 * k, bg);
    if r.has_focus() { ui.painter().circle_stroke(rect.center(), size / 2.0 + 2.0, Stroke::new(2.0, p.accent)); }
    paint(ui.painter(), Rect::from_center_size(rect.center() + vec2(1.0, 0.0), Vec2::splat(18.0 * k)), icon, if enabled { p.on_accent } else { p.panel }, t);
    r.on_hover_text(tip)
}

/// Empty state: one icon and one short line, centred in the free space.
pub fn empty(ui: &mut egui::Ui, icon: Icon, line: &str, p: &Palette) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.35).max(theme::S4));
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
        paint(ui.painter(), rect, icon, theme::mix(p.dim, p.panel, 0.35), 0.0);
        ui.add_space(theme::S2);
        ui.label(egui::RichText::new(line).color(p.dim));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Every icon must put ink on the canvas inside its box (headless: run through a Context and inspect shapes).
    #[test]
    fn every_icon_paints_inside_its_box() {
        let box_ = Rect::from_min_size(egui::pos2(10.0, 10.0), Vec2::splat(24.0));
        for ic in ALL {
            let ctx = egui::Context::default();
            let out = ctx.run(Default::default(), |ctx| paint(&ctx.layer_painter(egui::LayerId::background()), box_, ic, Color32::WHITE, 1.0));
            assert!(!out.shapes.is_empty(), "{ic:?} drew nothing");
            for s in &out.shapes {
                let r = s.shape.visual_bounding_rect();
                assert!(box_.expand(2.0).contains_rect(r), "{ic:?} leaks outside box: {r:?}");
            }
        }
    }
    #[test]
    fn state_icons_map() {
        use crate::backend::BotState::*;
        assert_eq!([Idle, Working, Blocked, Done].map(state_icon), [Icon::Dot, Icon::Spinner, Icon::Blocked, Icon::Check]);
    }
}
