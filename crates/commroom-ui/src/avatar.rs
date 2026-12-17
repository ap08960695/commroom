//! Procedural bot avatars: one shape + colour per role, animated by state. No image assets.
use crate::backend::BotState;
use crate::roles::ROLES;
use eframe::egui::{self, ecolor::Hsva, Color32, Pos2, Stroke, Vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shape { Circle, Square, Diamond, Triangle, Hexagon }
const SHAPES: [Shape; 5] = [Shape::Circle, Shape::Square, Shape::Diamond, Shape::Triangle, Shape::Hexagon];
const HUES: u64 = 8;

/// Stable look for a role label. Known roles get consecutive slots (always distinct); others hash.
pub fn style_for(role: &str) -> (Shape, u64) {
    let mut uniq: Vec<&str> = vec![];
    for (_, l) in ROLES { if !uniq.contains(l) { uniq.push(l); } }
    let slot = uniq.iter().position(|l| *l == role).map_or_else(
        || role.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)) >> 8,
        |i| i as u64);
    (SHAPES[(slot % SHAPES.len() as u64) as usize], (slot / SHAPES.len() as u64 + slot) % HUES)
}

pub fn colour(hue_slot: u64) -> Color32 { Hsva::new(hue_slot as f32 / HUES as f32, 0.55, 0.85, 1.0).into() }

/// Polygon outline (circle = 24 points), centre `c`, radius `r`, rotated by `rot` radians.
pub fn outline(shape: Shape, c: (f32, f32), r: f32, rot: f32) -> Vec<(f32, f32)> {
    let (n, off, k) = match shape {
        Shape::Circle => (24, 0.0, 1.0),
        Shape::Square => (4, std::f32::consts::FRAC_PI_4, 1.0),
        Shape::Diamond => (4, 0.0, 1.0),
        Shape::Triangle => (3, -std::f32::consts::FRAC_PI_2, 1.1),
        Shape::Hexagon => (6, 0.0, 1.0),
    };
    (0..n).map(|i| {
        let a = off + rot + i as f32 * std::f32::consts::TAU / n as f32;
        (c.0 + r * k * a.cos(), c.1 + r * k * a.sin())
    }).collect()
}

/// Per-state motion: (x shake, y bob, rotation). Idle and Done are still, so they cost no repaints.
pub fn motion(s: BotState, t: f32) -> (f32, f32, f32) {
    match s {
        BotState::Working => (0.0, 1.5 * (t * 6.0).sin(), 0.15 * (t * 3.0).sin()),
        BotState::Blocked => (1.5 * (t * 14.0).sin(), 0.0, 0.0),
        BotState::Idle | BotState::Done => (0.0, 0.0, 0.0),
    }
}

pub fn draw(ui: &mut egui::Ui, role: &str, state: BotState, t: f64, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    draw_at(ui.painter(), rect, role, state, t);
}

pub fn draw_at(p: &egui::Painter, rect: egui::Rect, role: &str, state: BotState, t: f64) {
    let size = rect.width();
    let (shape, hue) = style_for(role);
    let (dx, dy, rot) = motion(state, t as f32);
    let c = rect.center() + Vec2::new(dx, dy);
    let (body, edge) = (colour(hue), Color32::from_black_alpha(160));
    let pts: Vec<Pos2> = outline(shape, (c.x, c.y), size * 0.42, rot).into_iter().map(|(x, y)| Pos2::new(x, y)).collect();
    p.add(egui::Shape::convex_polygon(pts, body, Stroke::new(1.5, edge)));
    let eye = size * 0.09;
    for sx in [-0.16f32, 0.16] {
        let e = c + Vec2::new(sx * size, -0.04 * size);
        match state {
            BotState::Blocked => p.rect_filled(egui::Rect::from_center_size(e, Vec2::new(eye * 2.0, eye * 0.8)), 0.0, edge),
            _ => p.circle_filled(e, eye, edge),
        };
    }
    if state == BotState::Done { // small smile
        let m = c + Vec2::new(0.0, 0.16 * size);
        p.add(egui::Shape::line(vec![m + Vec2::new(-0.12 * size, -0.03 * size), m, m + Vec2::new(0.12 * size, -0.03 * size)], Stroke::new(1.5, edge)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn known_roles_look_distinct() {
        let uniq: std::collections::HashSet<_> = ROLES.iter().map(|(_, l)| *l).collect();
        let seen: std::collections::HashSet<_> = uniq.iter().map(|l| style_for(l)).collect();
        assert_eq!(seen.len(), uniq.len());
        assert_eq!(style_for("Mystery Bot"), style_for("Mystery Bot")); // stable
    }
    #[test]
    fn shapes_and_motion() {
        assert_eq!(outline(Shape::Triangle, (0.0, 0.0), 1.0, 0.0).len(), 3);
        assert_eq!(outline(Shape::Hexagon, (0.0, 0.0), 1.0, 0.0).len(), 6);
        assert_eq!(motion(BotState::Idle, 1.0), (0.0, 0.0, 0.0));
        assert_eq!(motion(BotState::Done, 1.0), (0.0, 0.0, 0.0));
        assert_ne!(motion(BotState::Working, 0.2), (0.0, 0.0, 0.0));
        assert_ne!(motion(BotState::Blocked, 0.1).0, 0.0);
    }
}
