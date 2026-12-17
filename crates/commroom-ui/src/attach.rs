//! Attachment helpers (UI side): kind by extension, readable size.
use crate::backend::AttachKind;

pub fn kind_of(name: &str) -> AttachKind {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    if ["png", "jpg", "jpeg", "gif", "webp", "bmp"].contains(&ext.as_str()) { AttachKind::Image } else { AttachKind::File }
}

/// 1536 -> "1.5 KB".
pub fn size_text(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{:.1} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kinds_and_sizes() {
        assert_eq!(kind_of("Photo.PNG"), AttachKind::Image);
        assert_eq!(kind_of("notes.txt"), AttachKind::File);
        assert_eq!(kind_of("noext"), AttachKind::File);
        assert_eq!(size_text(1536), "1.5 KB");
        assert_eq!(size_text(5), "5 B");
    }
}
