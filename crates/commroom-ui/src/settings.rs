//! Persisted settings (JSON) and the grant file, in the per-user config dir.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub gateway_url: String,
    pub dark: bool,
    /// Optional PEM file with the CA that signed a private gateway's certificate. Empty = public roots only.
    pub extra_ca_path: String,
    /// Text and UI zoom (1.0 = normal).
    pub font_scale: f32,
    /// Tighter rows and bubbles.
    pub compact: bool,
    /// `None` = follow the OS hint.
    pub reduced_motion: Option<bool>,
    /// Desktop notifications (text never holds prompts, see `notify`).
    pub notifications: bool,
    /// A24 / A23: thinking blocks start unfolded; tool rows show in the feed.
    pub show_reasoning: bool,
    pub show_tools: bool,
    /// B16: open the last chat again at start; `last_room` = its id (local only).
    pub reopen_last: bool,
    pub last_room: String,
    /// M6: stronger text and borders.
    pub high_contrast: bool,
    /// H4: shell language, "en" (default) or "th".
    pub lang: String,
    /// K1: gateways signed in to before (addresses only; the sign-in itself stays in the keychain).
    pub gateways: Vec<String>,
}
impl Default for Settings {
    fn default() -> Self {
        Self { gateway_url: String::new(), dark: true, extra_ca_path: String::new(), font_scale: 1.0, compact: false, reduced_motion: None, notifications: true,
            show_reasoning: false, show_tools: true, reopen_last: true, last_room: String::new(), high_contrast: false, lang: "en".into(), gateways: vec![] }
    }
}
pub const SCALE_MIN: f32 = 0.8;
pub const SCALE_MAX: f32 = 1.6;
impl Settings {
    /// Clamp values a hand-edited file could break.
    pub fn sane(mut self) -> Self {
        self.font_scale = if self.font_scale.is_finite() { self.font_scale.clamp(SCALE_MIN, SCALE_MAX) } else { 1.0 };
        self
    }
}

/// Load the extra CA named by `path` (blank = none). The Err text is shown to the user as is.
pub fn load_tls(path: &str) -> Result<commroom_core::TlsConfig, String> {
    let path = path.trim();
    if path.is_empty() { return Ok(commroom_core::TlsConfig::default()); }
    commroom_core::TlsConfig::from_pem_file(Path::new(path)).map_err(|e| e.to_string())
}

/// `$XDG_CONFIG_HOME/commroom`, else `$HOME/.config/commroom`. Empty values count as unset.
pub fn config_dir_from(xdg: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    let set = |v: Option<&str>| v.filter(|s| !s.is_empty()).map(PathBuf::from);
    Some(set(xdg).or_else(|| set(home).map(|h| h.join(".config")))?.join("commroom"))
}
pub fn config_dir() -> Option<PathBuf> {
    config_dir_from(std::env::var("XDG_CONFIG_HOME").ok().as_deref(), std::env::var("HOME").ok().as_deref())
}

impl Settings {
    /// Missing or unreadable file -> defaults (a corrupt file must not block start-up).
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<Self>(&t).ok()).unwrap_or_default().sane()
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let go = || -> std::io::Result<()> {
            if let Some(d) = path.parent() { std::fs::create_dir_all(d)?; }
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)?;
            std::fs::rename(tmp, path)
        };
        go().map_err(|e| format!("Could not save settings ({})", e.kind()))
    }
}

pub fn settings_path(dir: &Path) -> PathBuf { dir.join("settings.json") }

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("commroom-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }
    #[test]
    fn dir_rules() {
        assert_eq!(config_dir_from(Some("/x"), Some("/h")), Some(PathBuf::from("/x/commroom")));
        assert_eq!(config_dir_from(Some(""), Some("/h")), Some(PathBuf::from("/h/.config/commroom")));
        assert_eq!(config_dir_from(None, None), None);
    }
    #[test]
    fn roundtrip_missing_and_corrupt() {
        let d = tmp("settings");
        let p = settings_path(&d);
        assert_eq!(Settings::load(&p), Settings::default());
        let s = Settings { gateway_url: "https://gw.example.test".into(), dark: false, extra_ca_path: "/some/ca.pem".into(), font_scale: 1.25, compact: true, reduced_motion: Some(true), notifications: false, lang: "th".into(), gateways: vec!["https://b.example.test".into()], ..Default::default() };
        s.save(&p).unwrap(); // creates the directory
        assert_eq!(Settings::load(&p), s);
        std::fs::write(&p, "{not json").unwrap();
        assert_eq!(Settings::load(&p), Settings::default());
        std::fs::write(&p, r#"{"dark":false}"#).unwrap(); // older/partial file
        assert_eq!(Settings::load(&p), Settings { dark: false, ..Settings::default() });
        std::fs::write(&p, r#"{"font_scale":99.0}"#).unwrap(); // hand-edited nonsense is clamped
        assert_eq!(Settings::load(&p).font_scale, SCALE_MAX);
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test]
    fn extra_ca_field_validation() {
        assert!(!load_tls("  ").unwrap().has_extra_ca());
        assert!(load_tls("/no/such/file.pem").unwrap_err().contains("could not be read"));
        let d = tmp("ca");
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("x.pem");
        std::fs::write(&f, "not a certificate").unwrap();
        assert!(load_tls(f.to_str().unwrap()).unwrap_err().contains("no certificate"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
