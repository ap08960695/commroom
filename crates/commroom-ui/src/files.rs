//! Result files from a server: safe local names, no overwriting, no auto-open of runnable types.
use std::path::{Path, PathBuf};

/// Server names are untrusted: keep the last path part, drop control chars, no leading dots.
pub fn safe_name(raw: &str) -> String {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let s: String = last.chars().filter(|c| !c.is_control() && !matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|')).collect();
    let s = s.trim().trim_start_matches('.').trim().to_string();
    let s: String = s.chars().take(120).collect();
    if s.is_empty() { "result".into() } else { s }
}

/// `dir/name`, or `dir/name (2)` ... when taken. Never overwrites.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() { return first; }
    let (stem, ext) = match name.rsplit_once('.') { Some((s, e)) if !s.is_empty() => (s, format!(".{e}")), _ => (name, String::new()) };
    (2..).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !p.exists()).unwrap()
}

/// Only document-like types open with the system viewer. Scripts, launchers and programs are saved, not run.
pub fn openable(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    ["txt", "md", "json", "csv", "log", "pdf", "png", "jpg", "jpeg", "gif", "webp"].contains(&ext.as_str())
}

/// `~/Downloads` when it exists, else the home folder.
pub fn downloads_dir() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").filter(|h| !h.is_empty())?);
    let d = home.join("Downloads");
    Some(if d.is_dir() { d } else { home })
}

pub fn write_new(dir: &Path, name: &str, data: &[u8]) -> Result<PathBuf, String> {
    use std::io::Write;
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not save the file ({})", e.kind()))?;
    let name = safe_name(name);
    for _ in 0..50 { // create_new: another process cannot make us overwrite
        let p = unique_path(dir, &name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(mut f) => { f.write_all(data).map_err(|e| format!("Could not save the file ({})", e.kind()))?; return Ok(p); }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Could not save the file ({})", e.kind())),
        }
    }
    Err("Could not save the file".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_are_cleaned() {
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("..\\win\\evil.exe"), "evil.exe");
        assert_eq!(safe_name(".bashrc"), "bashrc");
        assert_eq!(safe_name("a\nb:c.txt"), "abc.txt");
        assert_eq!(safe_name("../"), "result");
        assert_eq!(safe_name("รายงาน.md"), "รายงาน.md");
        assert!(safe_name(&"x".repeat(999)).len() <= 120);
    }
    #[test]
    fn never_overwrites() {
        let d = std::env::temp_dir().join(format!("commroom-test-{}-files", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let a = write_new(&d, "n.md", b"1").unwrap();
        let b = write_new(&d, "n.md", b"2").unwrap();
        let c = write_new(&d, "../n.md", b"3").unwrap();
        assert_eq!([a.file_name().unwrap(), b.file_name().unwrap(), c.file_name().unwrap()], ["n.md", "n (2).md", "n (3).md"]);
        assert_eq!(std::fs::read(&a).unwrap(), b"1");
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test]
    fn only_documents_open() {
        assert!(openable("a.PDF") && openable("x.md"));
        for n in ["a.sh", "a.desktop", "a.exe", "a", "a.AppImage", "a.html", "a.svg", "a.svg.sh"] { assert!(!openable(n), "{n}"); }
    }
}
