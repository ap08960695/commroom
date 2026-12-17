//! F4 internal file viewer (shared by the Files and Spaces pages, not a rail page): markdown, text, PNG images;
//! other types show their metadata with Save / Open. Also the local-file helpers both pages use: data URLs,
//! saving inside Downloads (never overwriting), opening with the system viewer, reading a file to upload.
use super::{w, Cx};
use crate::icons::{self, Icon};
use base64::Engine as _;
use eframe::egui::{self, RichText};
use std::path::{Path, PathBuf};

/// Largest local file an upload may send. The app's JSON write limit is 64 KB (`commroom-core` AUTH_LIMIT) and
/// base64 grows data by 4/3, so the raw file must stay well below it. ponytail: core cap; raise there, not here.
pub const UPLOAD_MAX: u64 = 44 * 1024;
/// Images bigger than this on either side are shrunk before upload to the GPU.
const TEX_MAX: u32 = 2048;

/// A file opened in the viewer: name, MIME type and the bytes the gateway sent.
#[derive(Clone, Debug, PartialEq)]
pub struct Doc { pub name: String, pub mime: String, pub bytes: Vec<u8>, pub size: Option<u64>, pub note: String, /// Bytes are only a preview: Save/Open are off.
    pub partial: bool }

impl Doc {
    pub fn text(name: &str, mime: &str, text: &str) -> Doc {
        Doc { name: name.into(), mime: mime.into(), bytes: text.as_bytes().to_vec(), size: Some(text.len() as u64), note: String::new(), partial: false }
    }
    fn ext(&self) -> String { self.name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default() }
    pub fn is_markdown(&self) -> bool { self.mime == "text/markdown" || matches!(self.ext().as_str(), "md" | "markdown") }
    pub fn is_png(&self) -> bool { self.bytes.starts_with(b"\x89PNG\r\n\x1a\n") }
    pub fn is_image(&self) -> bool { self.mime.starts_with("image/") || crate::attach::kind_of(&self.name) == crate::backend::AttachKind::Image }
    /// Readable as text: valid UTF-8 with no NUL bytes near the start.
    pub fn as_text(&self) -> Option<&str> {
        if self.is_image() || self.bytes[..self.bytes.len().min(4096)].contains(&0) { return None; }
        std::str::from_utf8(&self.bytes).ok()
    }
}

/// `data:<mime>;base64,<data>` -> (mime, bytes). Plain error text, never the input.
pub fn decode_data_url(url: &str) -> Result<(String, Vec<u8>), String> {
    let bad = || "The gateway sent a file the app could not read.".to_string();
    let (head, data) = url.strip_prefix("data:").and_then(|r| r.split_once(',')).ok_or_else(bad)?;
    let mime = head.strip_suffix(";base64").ok_or_else(bad)?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data.trim()).map_err(|_| bad())?;
    Ok((if mime.is_empty() { "application/octet-stream".into() } else { mime.into() }, bytes))
}

pub fn data_url(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// MIME type from a file name (uploads; the gateway re-checks).
pub fn mime_of(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default().as_str() {
        "md" | "markdown" => "text/markdown", "txt" | "log" => "text/plain", "csv" => "text/csv", "json" => "application/json",
        "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif", "webp" => "image/webp", "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

/// A local file chosen for upload: (clean name, bytes). Refuses folders and files over [`UPLOAD_MAX`].
pub fn read_local(path: &str) -> Result<(String, Vec<u8>), String> {
    let p = Path::new(path.trim());
    let meta = std::fs::metadata(p).map_err(|_| "File not found.".to_string())?;
    if !meta.is_file() { return Err("That is a folder, not a file.".into()); }
    if meta.len() > UPLOAD_MAX { return Err(format!("File is too large (limit {}).", crate::attach::size_text(UPLOAD_MAX))); }
    let bytes = std::fs::read(p).map_err(|e| format!("Could not read the file ({}).", e.kind()))?;
    Ok((crate::files::safe_name(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), bytes))
}

/// `Downloads/<sub>` where `sub` is a relative folder typed by the user; each part is cleaned, `..` refused.
pub fn save_dir(sub: &str) -> Result<PathBuf, String> {
    let mut d = crate::files::downloads_dir().ok_or("No Downloads folder on this computer.")?;
    for part in sub.split(['/', '\\']).map(str::trim).filter(|s| !s.is_empty() && *s != ".") {
        if part == ".." { return Err("Folder must stay inside Downloads.".into()); }
        d.push(crate::files::safe_name(part));
    }
    Ok(d)
}

/// Save as a new file in `Downloads/<sub>` (never overwrites). Returns the path written.
pub fn save(sub: &str, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    crate::files::write_new(&save_dir(sub)?, name, bytes)
}

/// Open a saved file or folder with the system viewer (xdg-open / open).
pub fn open_path(p: &Path) -> Result<(), String> {
    crate::core_backend::open_browser(&p.to_string_lossy()).map_err(|_| "Could not open it (no system viewer found).".to_string())
}

/// How the open document is drawn, worked out once per document (not every frame).
enum Body { Png, Markdown(Vec<crate::markdown::Block>), Lines(Vec<std::ops::Range<usize>>), Other }

fn body_of(d: &Doc) -> Body {
    if d.is_png() { return Body::Png; }
    match d.as_text() {
        Some(t) if d.is_markdown() => Body::Markdown(crate::markdown::parse(t)),
        Some(t) => Body::Lines(line_ranges(t)),
        None => Body::Other,
    }
}

/// Byte ranges of each line (without the `\n`), so only the visible lines are laid out.
fn line_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut start = 0;
    let mut v: Vec<_> = text.match_indices('\n').map(|(i, _)| { let r = start..i; start = i + 1; r }).collect();
    if start < text.len() || v.is_empty() { v.push(start..text.len()); }
    v
}

/// Viewer state: the open document, its texture and the Save folder.
#[derive(Default)]
pub struct Viewer {
    pub doc: Option<Doc>,
    body: Option<Body>,
    tex: Option<egui::TextureHandle>,
    sub: String,
    saved: Option<PathBuf>,
    msg: String,
}

impl Viewer {
    pub fn open(&mut self, doc: Doc) { *self = Viewer { doc: Some(doc), sub: std::mem::take(&mut self.sub), ..Default::default() }; }
    pub fn is_open(&self) -> bool { self.doc.is_some() }

    fn save_now(&mut self, d: &Doc) -> Option<PathBuf> {
        match save(&self.sub, &d.name, &d.bytes) {
            Ok(p) => { self.msg = format!("Saved to {}", p.display()); self.saved = Some(p.clone()); Some(p) }
            Err(e) => { self.msg = e; None }
        }
    }

    /// Draw the viewer. Back closes it.
    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        // The doc is taken out for the frame (no per-frame copy of up to MBs) and put back unless Back was clicked.
        let Some(d) = self.doc.take() else { return };
        if self.draw(ui, cx, &d) { self.doc = Some(d); }
    }

    /// Returns false when Back was clicked.
    fn draw(&mut self, ui: &mut egui::Ui, cx: &mut Cx, d: &Doc) -> bool {
        let (p, t) = (cx.p, cx.t);
        let mut keep = true;
        ui.horizontal(|ui| {
            if icons::button(ui, Icon::Back, "Back", false, p, t).clicked() { keep = false; }
            ui.label(RichText::new(&d.name).strong().color(p.text));
            if let Some(n) = d.size { ui.label(RichText::new(crate::attach::size_text(n)).color(p.dim)); }
        });
        if !keep { return false; }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Downloads/").color(p.dim));
            ui.add(egui::TextEdit::singleline(&mut self.sub).hint_text("folder").desired_width(120.0));
            if d.partial { return; }
            if icons::button(ui, Icon::Save, "Save to Downloads (never overwrites)", false, p, t).clicked() { self.save_now(d); }
            if crate::files::openable(&d.name) && icons::button(ui, Icon::File, "Save and open with system viewer", false, p, t).clicked() {
                if let Some(path) = self.save_now(d) { if let Err(e) = open_path(&path) { self.msg = e; } }
            }
            if let Some(dir) = self.saved.as_ref().and_then(|s| s.parent()).map(Path::to_path_buf) {
                if icons::button(ui, Icon::More, "Open containing folder", false, p, t).clicked() { if let Err(e) = open_path(&dir) { self.msg = e; } }
            }
        });
        if !self.msg.is_empty() { ui.label(RichText::new(&self.msg).size(crate::theme::T_SMALL).color(p.dim)); }
        if !d.note.is_empty() { ui.label(RichText::new(&d.note).size(crate::theme::T_SMALL).color(p.dim)); }
        ui.separator();
        let body = self.body.get_or_insert_with(|| body_of(d));
        if let Body::Lines(lines) = body {
            // Plain text: lay out only the visible lines. ponytail: selection is per line; a whole-file copy needs Save.
            let h = ui.text_style_height(&egui::TextStyle::Monospace);
            egui::ScrollArea::both().auto_shrink([false, false]).show_rows(ui, h, lines.len(), |ui, rows| {
                for r in &lines[rows] {
                    let line = std::str::from_utf8(&d.bytes[r.clone()]).unwrap_or("");
                    ui.add(egui::Label::new(RichText::new(line).monospace().color(p.text)).selectable(true).extend());
                }
            });
            return true;
        }
        egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| match body {
            Body::Png => {
                if self.tex.is_none() { self.tex = texture(ui.ctx(), d); }
                match &self.tex {
                    Some(tex) => { ui.add(egui::Image::new(tex).max_width(ui.available_width()).fit_to_original_size(1.0)); }
                    None => { ui.label(RichText::new("Could not show this image. Save it to open it.").color(p.blocked)); }
                }
            }
            Body::Markdown(blocks) => { crate::mdview::render(ui, blocks, &crate::mdview::Style { p, bold_font: false, size: crate::theme::T_BODY, color: p.text }); }
            Body::Lines(_) => {}
            Body::Other => {
                let what = if d.is_image() { "No preview for this image type here. Save or open it with the system viewer." } else { "No preview for this file type. Save it to open it." };
                icons::empty(ui, Icon::File, what, p);
                ui.vertical_centered(|ui| ui.label(RichText::new(w_mime(d)).color(p.dim)));
            }
        });
        true
    }
}

fn w_mime(d: &Doc) -> String { format!("{} · {}", d.mime, crate::attach::size_text(d.bytes.len() as u64)) }

fn texture(ctx: &egui::Context, d: &Doc) -> Option<egui::TextureHandle> {
    let img = image::load_from_memory_with_format(&d.bytes, image::ImageFormat::Png).ok()?;
    let img = if img.width() > TEX_MAX || img.height() > TEX_MAX { img.thumbnail(TEX_MAX, TEX_MAX) } else { img };
    let rgba = img.to_rgba8();
    let ci = egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
    Some(ctx.load_texture(format!("viewer:{}", d.name), ci, Default::default()))
}

/// Clickable list row: icon + name + dim detail. Shared by the Files and Spaces pages.
pub fn row(ui: &mut egui::Ui, icon: Icon, name: &str, detail: &str, selected: bool, cx: &Cx) -> egui::Response {
    let r = ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
        icons::paint(ui.painter(), rect, icon, cx.p.dim, 0.0);
        let r = ui.selectable_label(selected, name);
        if !detail.is_empty() { ui.label(RichText::new(detail).size(crate::theme::T_SMALL).color(cx.p.dim)); }
        r
    });
    r.inner
}

/// Short "12 KB" for an optional JSON size.
pub fn size_of(v: &serde_json::Value, keys: &[&str]) -> String { w::n(v, keys).map(|n| crate::attach::size_text(n as u64)).unwrap_or_default() }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn data_urls_round_trip_and_fail_plainly() {
        let u = data_url("text/plain", b"hi there");
        assert_eq!(decode_data_url(&u).unwrap(), ("text/plain".into(), b"hi there".to_vec()));
        for bad in ["nope", "data:text/plain,hi", "data:x;base64,@@@"] {
            let e = decode_data_url(bad).unwrap_err();
            assert!(!e.contains(bad), "error must not echo input");
        }
    }
    #[test]
    fn doc_kinds() {
        assert!(Doc::text("a.md", "text/plain", "# x").is_markdown());
        let bin = Doc { name: "a.bin".into(), mime: "application/octet-stream".into(), bytes: vec![1, 0, 2], size: None, note: String::new(), partial: false };
        assert!(bin.as_text().is_none());
        let png = Doc { name: "x".into(), mime: "image/png".into(), bytes: b"\x89PNG\r\n\x1a\n...".to_vec(), size: None, note: String::new(), partial: false };
        assert!(png.is_png() && png.as_text().is_none());
    }
    #[test]
    fn lines_split_once_per_doc() {
        let t = "a\nbc\n\nd";
        let r = line_ranges(t);
        assert_eq!(r.iter().map(|r| &t[r.clone()]).collect::<Vec<_>>(), ["a", "bc", "", "d"]);
        assert_eq!(line_ranges("x\n").len(), 1);
        assert_eq!(line_ranges(""), vec![0..0]);
        assert!(matches!(body_of(&Doc::text("a.md", "text/markdown", "# x")), Body::Markdown(b) if !b.is_empty()));
        assert!(matches!(body_of(&Doc::text("a.txt", "text/plain", "1\n2")), Body::Lines(l) if l.len() == 2));
    }

    #[test]
    fn viewer_keeps_doc_until_back() {
        let mut v = Viewer::default();
        v.open(Doc::text("a.txt", "text/plain", "hello\nworld"));
        let gw = super::super::Gw::fixed(Default::default());
        let mut vm = crate::vm::ViewModel::new(Box::new(crate::backend::FakeBackend::default()));
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let _ = ctx.run(Default::default(), |ctx| { egui::CentralPanel::default().show(ctx, |ui| v.ui(ui, &mut Cx { vm: &mut vm, gw: &gw, p: &crate::theme::DARK, t: 0.0 })); });
        }
        assert!(v.is_open() && matches!(v.body, Some(Body::Lines(_))));
    }

    #[test]
    fn save_dir_stays_in_downloads() {
        assert!(save_dir("../x").is_err() || crate::files::downloads_dir().is_none());
        if let (Ok(d), Some(base)) = (save_dir(" a/./b\\c:d "), crate::files::downloads_dir()) {
            assert_eq!(d, base.join("a").join("b").join("cd"));
        }
    }
    #[test]
    fn png_decodes_to_texture_size() {
        // 1x1 red PNG, made with the image crate itself.
        let mut buf = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(3, 2, image::Rgba([255, 0, 0, 255])).write_to(&mut buf, image::ImageFormat::Png).unwrap();
        let d = Doc { name: "r.png".into(), mime: "image/png".into(), bytes: buf.into_inner(), size: None, note: String::new(), partial: false };
        let tex = texture(&egui::Context::default(), &d).unwrap();
        assert_eq!(tex.size(), [3, 2]);
    }
}
