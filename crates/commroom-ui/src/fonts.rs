//! System fonts, loaded at run time (nothing bundled, nothing downloaded):
//! a Thai font as the last fallback of every family, and a bold family when a bold sans exists.
use eframe::egui::{self, FontData, FontDefinitions, FontFamily};
use std::path::{Path, PathBuf};

/// First match wins. egui draws glyphs without shaping (no GSUB/GPOS), so a tone mark over an upper vowel (ที่ นี่ น้ำ ปั้น) only
/// shows when the font bakes the raised mark into its plain glyphs: the tlwg fonts do, Noto Sans Thai does not (it drops the mark
/// onto the vowel). So tlwg first, Ayuthaya (macOS) next, Noto last.
/// Thonburi is NOT listed: it builds ที่ นี่ น้ำ from combining marks egui cannot position, so each mark sits on a dotted circle (seen on a Mac).
const THAI: &[&str] = &[
    "Garuda.ttf", "Loma.ttf", "Waree.ttf", "Laksaman.ttf", "Sawasdee.ttf", "Umpush.ttf", "Garuda.otf", "Loma.otf", "Waree.otf", "Laksaman.otf",
    "Norasi.ttf", "Ayuthaya.ttf", "Silom.ttf", "THSarabunNew.ttf", "NotoSansThai-Regular.ttf", "NotoSansThaiUI-Regular.ttf", "NotoLoopedThai-Regular.ttf", "NotoSerifThai-Regular.ttf",
];
const BOLD: &[&str] = &["NotoSans-Bold.ttf", "DejaVuSans-Bold.ttf", "LiberationSans-Bold.ttf", "Arial Bold.ttf", "Helvetica.ttc"];

pub fn system_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = ["/usr/share/fonts", "/usr/local/share/fonts", "/System/Library/Fonts", "/Library/Fonts"].map(PathBuf::from).into();
    if let Some(h) = std::env::var_os("HOME").filter(|h| !h.is_empty()) { v.push(PathBuf::from(h).join("Library/Fonts")); }
    v
}

fn walk(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() { if depth > 0 { walk(&p, depth - 1, out); } } else { out.push(p); }
    }
}

/// Cheap check that a file starts like a font (egui panics on data it cannot parse).
fn looks_like_font(p: &Path) -> bool {
    use std::io::Read;
    let mut h = [0u8; 4];
    std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut h)).is_ok() && [&[0u8, 1, 0, 0][..], b"OTTO", b"true", b"ttcf"].contains(&&h[..])
}

/// First of `names` (in priority order) found under `dirs` that looks like a font. Names compare case-insensitively.
pub fn find(dirs: &[PathBuf], names: &[&str]) -> Option<PathBuf> {
    let mut files = vec![];
    for d in dirs { walk(d, 5, &mut files); }
    names.iter().find_map(|n| files.iter().find(|f| f.file_name().is_some_and(|x| x.to_string_lossy().eq_ignore_ascii_case(n)) && looks_like_font(f)).cloned())
}

/// `Foo-Regular.ttf` / `Foo.ttf` -> `Foo-Bold.ttf` if it sits next to it.
fn bold_sibling(p: &Path) -> Option<PathBuf> {
    let stem = p.file_stem()?.to_string_lossy().into_owned();
    let ext = p.extension()?.to_string_lossy().into_owned();
    let base = stem.strip_suffix("-Regular").unwrap_or(&stem);
    let b = p.with_file_name(format!("{base}-Bold.{ext}"));
    b.is_file().then_some(b)
}

#[derive(Clone, Debug, Default)]
pub struct Installed { pub thai: Option<String>, pub bold: bool }

pub fn bold_family() -> FontFamily { FontFamily::Name("bold".into()) }

fn load(p: &Path) -> Option<FontData> { std::fs::read(p).ok().map(FontData::from_owned) }

/// Build the definitions: Thai at the END of Proportional and Monospace (Latin keeps egui's fonts).
pub fn definitions(dirs: &[PathBuf]) -> (FontDefinitions, Installed) {
    let mut fd = FontDefinitions::default();
    let mut info = Installed::default();
    let thai = find(dirs, THAI).and_then(|p| load(&p).map(|d| (p, d)));
    if let Some((p, d)) = &thai {
        fd.font_data.insert("system-thai".into(), d.clone());
        for fam in [FontFamily::Proportional, FontFamily::Monospace] { fd.families.entry(fam).or_default().push("system-thai".into()); }
        info.thai = p.file_name().map(|n| n.to_string_lossy().into_owned());
    }
    if let Some(bp) = find(dirs, BOLD).filter(|p| p.extension().is_some_and(|e| e != "ttc")).and_then(|p| load(&p)) {
        fd.font_data.insert("system-bold".into(), bp);
        let mut list = vec!["system-bold".to_string()];
        if let Some(tb) = thai.as_ref().and_then(|(p, _)| bold_sibling(p)).and_then(|p| load(&p)) {
            fd.font_data.insert("system-thai-bold".into(), tb);
            list.push("system-thai-bold".into());
        }
        list.extend(fd.families[&FontFamily::Proportional].iter().cloned()); // glyphs the bold fonts lack
        fd.families.insert(bold_family(), list);
        info.bold = true;
    }
    (fd, info)
}

/// Call once. Takes effect on the next frame.
pub fn install(ctx: &egui::Context) -> Installed {
    let (fd, info) = definitions(&system_dirs());
    ctx.set_fonts(fd);
    info
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{text::LayoutJob, Color32, FontId};

    fn ctx_with(fd: FontDefinitions) -> egui::Context {
        let ctx = egui::Context::default();
        ctx.set_fonts(fd);
        let _ = ctx.run(Default::default(), |_| {}); // fonts apply at the start of a pass
        let _ = ctx.run(Default::default(), |_| {});
        ctx
    }

    #[test]
    fn finder_respects_priority_and_missing() {
        let d = std::env::temp_dir().join(format!("commroom-test-{}-fonts", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        let fake = b"\0\x01\0\0fake";
        std::fs::write(d.join("a/b/Loma.ttf"), fake).unwrap();
        std::fs::write(d.join("a/Garuda.ttf"), fake).unwrap();
        std::fs::write(d.join("a/Waree.ttf"), b"not a font").unwrap();
        assert_eq!(find(std::slice::from_ref(&d), &["Garuda.ttf", "Loma.ttf"]).unwrap().file_name().unwrap(), "Garuda.ttf");
        assert_eq!(find(std::slice::from_ref(&d), &["nothing.ttf", "LOMA.TTF"]).unwrap().file_name().unwrap(), "Loma.ttf");
        assert!(find(std::slice::from_ref(&d), &["nothing.ttf"]).is_none());
        assert!(find(std::slice::from_ref(&d), &["Waree.ttf"]).is_none()); // junk file is not taken for a font
        assert!(find(&[PathBuf::from("/no/such/dir")], THAI).is_none());
        // no Thai font on the machine: definitions stay valid and untouched
        let (fd, info) = definitions(&[d.join("nope")]);
        assert!(info.thai.is_none() && !info.bold && !fd.font_data.contains_key("system-thai"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Needs a Thai font on the host (skips quietly without one). Long Thai text without spaces must wrap on any
    /// column and must never start a row with a combining mark (vowel above/below, tone mark).
    #[test]
    fn thai_renders_and_wraps_without_orphan_marks() {
        let (fd, info) = definitions(&system_dirs());
        let Some(name) = info.thai else { eprintln!("no system Thai font: skipped"); return };
        let ctx = ctx_with(fd);
        let text = "ที่นี่น้ำปั้นสะอาดมากเลยครับ".repeat(12) + " สวัสดีครับ ช่วยสรุปงานวันนี้เป็นภาษาไทยหน่อย";
        let mark = |c: char| matches!(c as u32, 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E);
        for width in [90.0, 137.0, 200.0, 333.0] {
            let mut job = LayoutJob::simple(text.clone(), FontId::proportional(14.0), Color32::WHITE, width);
            job.wrap.break_anywhere = false;
            let g = ctx.fonts(|f| {
                assert!(f.has_glyphs(&FontId::proportional(14.0), &text), "{name}: Thai glyphs missing from the Proportional family");
                assert!(f.has_glyph(&FontId::monospace(14.0), 'ก'));
                f.layout_job(job)
            });
            assert!(g.rows.len() > 1, "width {width}: no wrap");
            assert!(g.size().x <= width + 1.0, "width {width}: overflow {}", g.size().x);
            for (n, row) in g.rows.iter().enumerate().skip(1) {
                let first = row.glyphs.first().map(|g| g.chr);
                assert!(!first.is_some_and(mark), "width {width}: row {n} starts with a combining mark {first:?}");
            }
        }
    }
}
