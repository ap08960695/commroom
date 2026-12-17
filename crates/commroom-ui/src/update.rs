//! In-app update check (L1). The user sets a release manifest URL in Settings, presses Check, then Download,
//! then Open. Nothing is downloaded, saved or opened without a click, and nothing is ever run by the app:
//! "Open" hands the saved file to the OS (Software installer for .deb, Finder mounts a .dmg, ...).
//!
//! Manifest (JSON, at most 64 KiB), served over `https://` (or `file://` for local tests and offline mirrors):
//! ```json
//! { "version": "1.2.0",
//!   "notes": "Short text shown on hover.",
//!   "assets": {
//!     "linux-x86_64":  { "url": "commroom_1.2.0_amd64.deb",            "sha256": "<64 hex>" },
//!     "macos-aarch64": { "url": "commroom_1.2.0_macos_arm64.dmg",      "sha256": "<64 hex>" },
//!     "macos-x86_64":  { "url": "https://host/commroom_1.2.0_macos_x86_64.dmg", "sha256": "<64 hex>" } } }
//! ```
//! - Asset key = `<os>-<arch>` as Rust names them (`std::env::consts::{OS, ARCH}`); see [`platform_key`].
//! - `url` may be relative to the manifest URL. A `file://` asset is only accepted from a `file://` manifest.
//! - `sha256` is the hex digest of the file (the `SHA256SUMS` line the build scripts write).
//! - Version compare: numeric dot parts, a leading `v` and `+build` are ignored, `1.2.0-rc1` < `1.2.0`.
//!
//! The file is checked in memory before anything is written; a mismatch writes nothing. The saved file goes
//! to Downloads with a new name if one is taken (never overwrites).
//! The URL lives in its own file `<config dir>/update.json` (`{"manifest_url": ".."}`), not in settings.json.
//! Private-CA servers are not supported here: only the public web roots are trusted.
use crate::icons::{self, Icon};
use eframe::egui;
use crate::theme::Palette;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const MAX_MANIFEST: usize = 64 * 1024;
const MAX_FILE: usize = 512 * 1024 * 1024;

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub assets: BTreeMap<String, Asset>,
}
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Asset {
    pub url: String,
    pub sha256: String,
}

/// A newer release for this computer, ready to download.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub version: String,
    pub notes: String,
    pub url: Url,
    pub sha256: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Check {
    UpToDate(String),
    Available(Found),
}

pub fn platform_key() -> String { format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH) }

/// The only package type the updater saves and opens for a platform key. Anything else (a `.command`,
/// `.desktop`, script, ...) could run code when handed to the OS opener, so it is refused.
/// Windows has none yet: opening and the Downloads folder are not wired up there.
fn installer_ext(key: &str) -> Option<&'static str> {
    match key.split('-').next()? { "linux" => Some(".deb"), "macos" => Some(".dmg"), _ => None }
}
fn is_installer(name: &str, key: &str) -> bool {
    installer_ext(key).is_some_and(|ext| name.to_ascii_lowercase().ends_with(ext))
}

/// `(numbers, is_release)`; None when the text is not a version.
fn parse_version(v: &str) -> Option<(Vec<u64>, bool)> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let v = v.split('+').next()?;
    let (core, release) = match v.split_once('-') { Some((c, _)) => (c, false), None => (v, true) };
    let n = core.split('.').map(|p| p.parse().ok()).collect::<Option<Vec<u64>>>()?;
    Some((n, release))
}

/// True when `remote` is a later version than `local`. None when either is not a version.
pub fn is_newer(remote: &str, local: &str) -> Option<bool> {
    let (mut a, ra) = parse_version(remote)?;
    let (mut b, rb) = parse_version(local)?;
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    Some((a, ra) > (b, rb))
}

fn parse_url(u: &str) -> Result<Url, String> {
    let url = Url::parse(u.trim()).map_err(|_| "The update address is not a valid web address.".to_string())?;
    match url.scheme() {
        "https" | "file" => Ok(url),
        _ => Err("The update address must start with https://.".into()),
    }
}

fn read_capped(mut r: impl Read, cap: usize) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    r.by_ref().take(cap as u64 + 1).read_to_end(&mut buf)?;
    Ok(buf)
}

/// Bytes at `url` (https or file), refused when over `cap`.
fn fetch(url: &Url, cap: usize) -> Result<Vec<u8>, String> {
    let too_big = || "The update file is larger than expected and was not downloaded.".to_string();
    let data = if url.scheme() == "file" {
        let p = url.to_file_path().map_err(|_| "The update address is not a valid file path.".to_string())?;
        let f = std::fs::File::open(p).map_err(|_| "The update file could not be read.".to_string())?;
        read_capped(f, cap).map_err(|_| "The update file could not be read.".to_string())?
    } else {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| "Could not start the download.".to_string())?;
        rt.block_on(async {
            let unreachable = |_| "Could not reach the update server. Check the address and your connection.".to_string();
            let c = reqwest::Client::builder().https_only(true).timeout(std::time::Duration::from_secs(600)).build().map_err(unreachable)?;
            let mut r = c.get(url.clone()).send().await.map_err(unreachable)?;
            if !r.status().is_success() { return Err(format!("The update server answered with error {}.", r.status().as_u16())); }
            if r.content_length().is_some_and(|n| n > cap as u64) { return Err(too_big()); }
            let mut buf = Vec::new();
            while let Some(chunk) = r.chunk().await.map_err(unreachable)? {
                buf.extend_from_slice(&chunk);
                if buf.len() > cap { return Err(too_big()); }
            }
            Ok(buf)
        })?
    };
    if data.len() > cap { return Err(too_big()); }
    Ok(data)
}

/// Pick this platform's asset from a manifest found at `base`.
pub fn evaluate(m: &Manifest, base: &Url, local: &str, key: &str) -> Result<Check, String> {
    let newer = is_newer(&m.version, local).ok_or("The update file has no valid version.")?;
    if !newer { return Ok(Check::UpToDate(m.version.trim().into())); }
    let a = m.assets.get(key).ok_or_else(|| format!("Version {} is out, but not for this computer yet.", m.version.trim()))?;
    let sha = a.sha256.trim().to_ascii_lowercase();
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) { return Err("The update file has a broken checksum.".into()); }
    let url = base.join(a.url.trim()).map_err(|_| "The update file has a broken download address.".to_string())?;
    let url = parse_url(url.as_str())?;
    if url.scheme() == "file" && base.scheme() != "file" { return Err("The update file points at this computer; it was ignored.".into()); }
    let name = crate::files::safe_name(url.path_segments().and_then(|mut s| s.next_back()).unwrap_or(""));
    if !is_installer(&name, key) { return Err("The update file is not an installer for this computer; it was ignored.".into()); }
    Ok(Check::Available(Found { version: m.version.trim().into(), notes: m.notes.trim().into(), url, sha256: sha, name }))
}

/// Read the manifest at `manifest_url` and compare with `local`.
pub fn check(manifest_url: &str, local: &str) -> Result<Check, String> {
    if manifest_url.trim().is_empty() { return Err("Set the update address first.".into()); }
    let base = parse_url(manifest_url)?;
    let data = fetch(&base, MAX_MANIFEST)?;
    let m: Manifest = serde_json::from_slice(&data).map_err(|_| "The update file is not a valid release manifest.".to_string())?;
    evaluate(&m, &base, local, &platform_key())
}

pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// Download, verify, then save into `dir`. Nothing is written when the checksum is wrong.
pub fn download(f: &Found, dir: &Path) -> Result<PathBuf, String> {
    let data = fetch(&f.url, MAX_FILE)?;
    if sha256_hex(&data) != f.sha256 { return Err("The download did not match its checksum and was thrown away.".into()); }
    crate::files::write_new(dir, &f.name, &data)
}

/// Hand the saved installer to the OS. The app never runs it itself.
pub fn open(path: &Path) -> Result<(), String> {
    if !is_installer(&path.to_string_lossy(), &platform_key()) { return Err("Only an installer can be opened from here.".into()); }
    crate::core_backend::open_browser(&path.to_string_lossy()).map_err(|_| "Could not open the installer. Open it from your Downloads folder.".into())
}

#[derive(Serialize, Deserialize, Default)]
struct Stored { #[serde(default)] manifest_url: String }

pub fn load_url(dir: &Path) -> String {
    std::fs::read(dir.join("update.json")).ok().and_then(|b| serde_json::from_slice::<Stored>(&b).ok()).unwrap_or_default().manifest_url
}
pub fn save_url(dir: &Path, url: &str) -> Result<(), String> {
    let go = || -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join("update.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&Stored { manifest_url: url.trim().into() }).map_err(std::io::Error::other)?)?;
        std::fs::rename(tmp, dir.join("update.json"))
    };
    go().map_err(|e| format!("Could not save the update address ({})", e.kind()))
}

#[derive(Clone, Default)]
enum Phase {
    #[default]
    Idle,
    Busy(&'static str),
    Latest(String),
    Ready(Found),
    Saved(PathBuf),
    Failed(String),
}

struct State { url: String, loaded: bool, phase: Arc<Mutex<Phase>> }

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State { url: String::new(), loaded: false, phase: Default::default() }))
}

fn spawn(ctx: &egui::Context, phase: &Arc<Mutex<Phase>>, busy: &'static str, job: impl FnOnce() -> Phase + Send + 'static) {
    *phase.lock().unwrap() = Phase::Busy(busy);
    let (phase, ctx) = (phase.clone(), ctx.clone());
    std::thread::spawn(move || {
        let r = job();
        *phase.lock().unwrap() = r;
        ctx.request_repaint();
    });
}

/// Settings block: address field, Check, then Download / Open as they apply. Hook-up = one call in the
/// Settings field list: `crate::update::section(ui, p, t);`
pub fn section(ui: &mut egui::Ui, p: &Palette, t: f64) {
    let mut st = state().lock().unwrap();
    let dir = crate::settings::config_dir();
    if !st.loaded { st.loaded = true; st.url = dir.as_deref().map(load_url).unwrap_or_default(); }
    let phase_arc = st.phase.clone();
    let phase = phase_arc.lock().unwrap().clone();
    let busy = matches!(phase, Phase::Busy(_));
    ui.label(egui::RichText::new("Updates").small().color(p.dim));
    ui.horizontal(|ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut st.url).desired_width(ui.available_width() - 40.0).hint_text("https://…/commroom-update.json"));
        if r.lost_focus() {
            if let Some(d) = &dir { if let Err(e) = save_url(d, &st.url) { *phase_arc.lock().unwrap() = Phase::Failed(e); } }
        }
        if ui.add_enabled_ui(!busy, |ui| icons::button(ui, Icon::Refresh, &format!("Check for updates (this is {CURRENT})"), false, p, t)).inner.clicked() {
            let url = st.url.clone();
            if let Some(d) = &dir { let _ = save_url(d, &url); }
            spawn(ui.ctx(), &phase_arc, "Checking", move || match check(&url, CURRENT) {
                Ok(Check::UpToDate(v)) => Phase::Latest(v),
                Ok(Check::Available(f)) => Phase::Ready(f),
                Err(e) => Phase::Failed(e),
            });
        }
    });
    ui.horizontal(|ui| {
        let line = |ui: &mut egui::Ui, ic: Icon, col, txt: &str| {
            let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
            icons::paint(ui.painter(), r, ic, col, t);
            ui.label(egui::RichText::new(txt).color(p.dim))
        };
        match &phase {
            Phase::Idle => { line(ui, Icon::Dot, p.idle, &format!("Version {CURRENT}")); }
            Phase::Busy(what) => { line(ui, Icon::Spinner, p.working, what); }
            Phase::Latest(v) => { line(ui, Icon::Check, p.done, &format!("Up to date ({v})")); }
            Phase::Failed(e) => { line(ui, Icon::Blocked, p.blocked, e); }
            Phase::Saved(path) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                line(ui, Icon::Check, p.done, &format!("Saved {name} to Downloads"));
                if icons::button_sized(ui, Icon::File, "Open installer", false, p, t, 28.0).clicked() {
                    if let Err(e) = open(path) { *phase_arc.lock().unwrap() = Phase::Failed(e); }
                }
            }
            Phase::Ready(f) => {
                let r = line(ui, Icon::Add, p.accent, &format!("Version {} is out", f.version));
                if !f.notes.is_empty() { r.on_hover_text(f.notes.clone()); }
                if icons::button_sized(ui, Icon::Save, &format!("Download {} to Downloads", f.name), false, p, t, 28.0).clicked() {
                    let f = f.clone();
                    spawn(ui.ctx(), &phase_arc, "Downloading", move || match crate::files::downloads_dir() {
                        None => Phase::Failed("No Downloads folder found.".into()),
                        Some(d) => match download(&f, &d) { Ok(p) => Phase::Saved(p), Err(e) => Phase::Failed(e) },
                    });
                }
            }
        }
    });
    if busy { ui.ctx().request_repaint_after(std::time::Duration::from_millis(100)); } // spinner
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("commroom-test-{}-upd-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn file_url(p: &Path) -> String { Url::from_file_path(p).unwrap().to_string() }
    /// Writes an installer and a manifest for this platform; returns the manifest URL.
    fn release(d: &Path, version: &str, body: &[u8], sha: &str) -> String {
        let name = format!("pkg_9{}", installer_ext(&platform_key()).unwrap_or(".deb"));
        std::fs::write(d.join(&name), body).unwrap();
        let m = serde_json::json!({ "version": version, "notes": "Fixes.", "assets": { platform_key(): { "url": name, "sha256": sha } } });
        std::fs::write(d.join("m.json"), m.to_string()).unwrap();
        file_url(&d.join("m.json"))
    }

    #[test]
    fn version_order() {
        assert_eq!(is_newer("1.2.0", "1.1.9"), Some(true));
        assert_eq!(is_newer("v1.10", "1.9.3"), Some(true));
        assert_eq!(is_newer("1.0", "1.0.0"), Some(false));
        assert_eq!(is_newer("1.0.0", "1.0.0-rc1"), Some(true));
        assert_eq!(is_newer("1.0.0-rc2", "1.0.0"), Some(false));
        assert_eq!(is_newer("1.0.0+abc", "1.0.0"), Some(false));
        assert_eq!(is_newer("0.9", "1.0.0"), Some(false));
        assert_eq!(is_newer("next", "1.0.0"), None);
    }

    #[test]
    fn newer_release_downloads_verified_file() {
        let (d, out) = (tmp("ok"), tmp("ok-out"));
        let body = b"installer bytes";
        let url = release(&d, "99.0.0", body, &sha256_hex(body).to_uppercase());
        let Check::Available(f) = check(&url, "1.0.0").unwrap() else { panic!("must offer the update") };
        assert_eq!((f.version.as_str(), f.notes.as_str()), ("99.0.0", "Fixes."));
        assert!(f.name.starts_with("pkg_9."));
        let p = download(&f, &out).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), body);
        let p2 = download(&f, &out).unwrap(); // second save never overwrites
        assert_ne!(p, p2);
        let _ = (std::fs::remove_dir_all(&d), std::fs::remove_dir_all(&out));
    }

    #[test]
    fn same_or_older_is_up_to_date() {
        let d = tmp("same");
        assert_eq!(check(&release(&d, CURRENT, b"x", &sha256_hex(b"x")), CURRENT).unwrap(), Check::UpToDate(CURRENT.into()));
        assert_eq!(check(&release(&d, "0.0.1", b"x", &sha256_hex(b"x")), CURRENT).unwrap(), Check::UpToDate("0.0.1".into()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn wrong_checksum_writes_nothing() {
        let (d, out) = (tmp("bad"), tmp("bad-out"));
        let url = release(&d, "99.0.0", b"tampered", &sha256_hex(b"original"));
        let Check::Available(f) = check(&url, "1.0.0").unwrap() else { panic!() };
        assert!(download(&f, &out).unwrap_err().contains("checksum"));
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
        let _ = (std::fs::remove_dir_all(&d), std::fs::remove_dir_all(&out));
    }

    #[test]
    fn refused_inputs() {
        let d = tmp("refuse");
        assert!(check("http://example.test/m.json", "1.0.0").unwrap_err().contains("https://"));
        assert!(check("", "1.0.0").unwrap_err().contains("Set the update address"));
        assert!(check(&release(&d, "99.0.0", b"x", "abc"), "1.0.0").unwrap_err().contains("checksum"));
        std::fs::write(d.join("m.json"), "{not json").unwrap();
        assert!(check(&file_url(&d.join("m.json")), "1.0.0").unwrap_err().contains("not a valid"));
        std::fs::write(d.join("m.json"), vec![b' '; MAX_MANIFEST + 10]).unwrap();
        assert!(check(&file_url(&d.join("m.json")), "1.0.0").unwrap_err().contains("larger"));
        // Other platform only.
        let m: Manifest = serde_json::from_value(serde_json::json!({"version": "99.0.0", "assets": {"plan9-mips": {"url": "x", "sha256": "0".repeat(64)}}})).unwrap();
        let base = Url::parse("https://example.test/rel/m.json").unwrap();
        assert!(evaluate(&m, &base, "1.0.0", &platform_key()).unwrap_err().contains("not for this computer"));
        // A web manifest may not point at a local file; relative names resolve against the manifest.
        let m: Manifest = serde_json::from_value(serde_json::json!({"version": "99.0.0", "assets": {"k": {"url": "file:///etc/passwd", "sha256": "0".repeat(64)}}})).unwrap();
        assert!(evaluate(&m, &base, "1.0.0", "k").is_err());
        let m: Manifest = serde_json::from_value(serde_json::json!({"version": "99.0.0", "assets": {"macos-x86_64": {"url": "../a/b c.dmg", "sha256": "0".repeat(64)}}})).unwrap();
        let Check::Available(f) = evaluate(&m, &base, "1.0.0", "macos-x86_64").unwrap() else { panic!() };
        assert_eq!(f.url.as_str(), "https://example.test/a/b%20c.dmg");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_installers_for_the_platform() {
        let base = Url::parse("https://example.test/rel/m.json").unwrap();
        let ev = |key: &str, url: &str| {
            let m: Manifest = serde_json::from_value(serde_json::json!({"version": "99.0.0", "assets": {key: {"url": url, "sha256": "0".repeat(64)}}})).unwrap();
            evaluate(&m, &base, "1.0.0", key)
        };
        assert!(ev("linux-x86_64", "commroom_9_amd64.deb").is_ok());
        assert!(ev("macos-aarch64", "commroom_9.DMG").is_ok());
        for (key, url) in [("macos-aarch64", "Commroom.command"), ("macos-aarch64", "x.app"), ("linux-x86_64", "commroom.desktop"),
                           ("linux-x86_64", "install.sh"), ("linux-x86_64", "x.dmg"), ("linux-x86_64", "x.deb/"), ("windows-x86_64", "commroom_9.zip")] {
            assert!(ev(key, url).unwrap_err().contains("not an installer"), "{key} {url}");
        }
        assert!(open(Path::new("/nonexistent/evil.command")).unwrap_err().contains("Only an installer"));
        assert!(open(Path::new("/nonexistent/evil.desktop")).unwrap_err().contains("Only an installer"));
    }

    #[test]
    fn url_file_roundtrip() {
        let d = tmp("cfg");
        assert_eq!(load_url(&d), "");
        save_url(&d, " https://example.test/m.json ").unwrap();
        assert_eq!(load_url(&d), "https://example.test/m.json");
        let _ = std::fs::remove_dir_all(&d);
    }
}
