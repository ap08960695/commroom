//! Per-room unsent drafts, kept across room switches and restarts (`drafts.json` in the config dir).
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Drafts { map: BTreeMap<String, String>, written: Option<String> }

impl Drafts {
    /// Missing or corrupt file -> empty (never blocks start-up).
    pub fn load(path: &Path) -> Self {
        let map: BTreeMap<String, String> = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let written = serde_json::to_string(&map).ok();
        Self { map, written }
    }
    pub fn get(&self, room: &str) -> String { self.map.get(room).cloned().unwrap_or_default() }
    /// Blank text removes the entry.
    pub fn put(&mut self, room: &str, text: &str) {
        if text.trim().is_empty() { self.map.remove(room); } else if self.map.get(room).map(String::as_str) != Some(text) { self.map.insert(room.into(), text.into()); }
    }
    pub fn forget(&mut self, room: &str) { self.map.remove(room); }
    pub fn is_dirty(&self) -> bool { serde_json::to_string(&self.map).ok().as_deref() != Some(self.written.as_deref().unwrap_or("{}")) }
    /// Write only when something changed. The file holds what the user typed: owner-only on unix.
    pub fn save(&mut self, path: &Path) -> Result<(), String> {
        if !self.is_dirty() { return Ok(()); }
        let json = serde_json::to_string(&self.map).map_err(|e| e.to_string())?;
        let go = || -> std::io::Result<()> {
            if let Some(d) = path.parent() { std::fs::create_dir_all(d)?; }
            let tmp = path.with_extension("json.tmp");
            {
                use std::io::Write;
                let mut o = std::fs::OpenOptions::new();
                o.write(true).create(true).truncate(true);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
                o.open(&tmp)?.write_all(json.as_bytes())?;
            }
            std::fs::rename(tmp, path)
        };
        let r = go().map_err(|e| format!("Could not save drafts ({})", e.kind()));
        self.written = Some(json); // on failure too: no retry loop until the text changes again
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn put_get_blank_removes_and_survives_restart() {
        let dir = std::env::temp_dir().join(format!("commroom-test-{}-drafts-unit", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("drafts.json");
        let mut d = Drafts::load(&p); // missing file
        assert_eq!(d.get("r1"), "");
        d.put("r1", "half a thought\nline two");
        d.put("r2", "สวัสดี");
        d.put("r3", "  ");
        assert!(d.is_dirty());
        d.save(&p).unwrap();
        assert!(!d.is_dirty());
        let again = Drafts::load(&p); // "restart"
        assert_eq!((again.get("r1"), again.get("r2"), again.get("r3")), ("half a thought\nline two".to_string(), "สวัสดี".to_string(), String::new()));
        let mut d = again;
        d.put("r1", " "); // sent or cleared
        d.save(&p).unwrap();
        assert_eq!(Drafts::load(&p).get("r1"), "");
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&p).unwrap().permissions()) & 0o777, 0o600);
        // unwritable place: one error, then clean (no retry every 2 s while idle)
        let blocker = dir.join("file");
        std::fs::write(&blocker, "x").unwrap();
        let mut bad = Drafts::default();
        bad.put("r", "text");
        assert!(bad.save(&blocker.join("sub/drafts.json")).unwrap_err().starts_with("Could not save drafts"));
        assert!(!bad.is_dirty());
        std::fs::write(&p, "{broken").unwrap();
        assert_eq!(Drafts::load(&p).get("r2"), "");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
