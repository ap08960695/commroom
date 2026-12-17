//! Pure layout helpers (no egui): breakpoints, message grouping, room filter, clock text.
use crate::backend::{Author, Room};

/// Below this window width the rooms list and the jobs panel fold away.
pub const NARROW: f32 = 900.0;
pub const MIN_WINDOW: (f32, f32) = (640.0, 420.0);
pub const RAIL_W: f32 = 52.0;
pub const ROOMS_W: f32 = 216.0;
pub const JOBS_W: f32 = 248.0;
pub const STRIP_W: f32 = 44.0;

/// Is a side panel open? The user's choice wins; with none, open only when the window is wide.
pub fn panel_open(width: f32, user: Option<bool>) -> bool { user.unwrap_or(width >= NARROW) }

/// `true` for each message that starts a run of the same author (shows the author, bigger gap).
pub fn group_starts(authors: &[Author]) -> Vec<bool> {
    authors.iter().enumerate().map(|(i, a)| i == 0 || authors[i - 1] != *a).collect()
}

/// Widest bubble: 78% of the feed, never wider than 640 or narrower than 120.
pub fn bubble_max(avail: f32) -> f32 { (avail * 0.78).clamp(120.0, 640.0).min(avail.max(0.0)) }

/// Indices of rooms whose title contains `q` (case-insensitive); empty query keeps all.
pub fn filter_rooms(rooms: &[Room], q: &str) -> Vec<usize> {
    let q = q.trim().to_lowercase();
    (0..rooms.len()).filter(|&i| q.is_empty() || rooms[i].title.to_lowercase().contains(&q)).collect()
}

/// "HH:MM UTC" for unix seconds (no timezone database in the app).
pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64 % 86_400;
    format!("{:02}:{:02} UTC", s / 3600, s % 3600 / 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Author::{Bot, User};
    fn room(t: &str) -> Room { Room { id: t.into(), title: t.into(), bot_id: String::new() } }
    #[test]
    fn narrow_collapses_both_panels() {
        assert!(panel_open(1200.0, None) && panel_open(900.0, None));
        assert!(!panel_open(899.0, None) && !panel_open(MIN_WINDOW.0, None));
        assert!(panel_open(700.0, Some(true)) && !panel_open(1200.0, Some(false)));
    }
    #[test]
    fn groups_consecutive_authors() {
        assert_eq!(group_starts(&[User, User, Bot, Bot, Bot, User]), [true, false, true, false, false, true]);
        assert!(group_starts(&[]).is_empty());
    }
    #[test]
    fn bubble_width_bounds() {
        assert_eq!(bubble_max(2000.0), 640.0);
        assert_eq!(bubble_max(500.0), 390.0);
        assert_eq!(bubble_max(50.0), 50.0);
    }
    #[test]
    fn room_filter_and_clock() {
        let rs = [room("Build triage"), room("Release prep"), room("Scratch")];
        assert_eq!(filter_rooms(&rs, " REL "), [1]);
        assert_eq!(filter_rooms(&rs, ""), [0, 1, 2]);
        assert!(filter_rooms(&rs, "zzz").is_empty());
        assert_eq!(clock(3600.0 * 14.0 + 300.0), "14:05 UTC");
        assert_eq!(clock(-5.0), "00:00 UTC");
    }
}
