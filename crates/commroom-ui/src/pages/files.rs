//! Files page. F8/F5: the gateway's managed output files (`/api/files`, folders, Up). C8: the workspace file browser
//! (`/api/fs/default-cwd` + `/api/fs/list`). F4: opening a file shows it in the internal viewer (`/api/files/read`,
//! `/api/fs/read-data-url`). F6: upload a small local file into the current output folder (`POST /api/files/upload`,
//! never overwrites). B11: export the open chat as JSON into Downloads (`/api/sessions/{id}/export`).
use super::{viewer::{self, Doc, Viewer}, w, Cx, Page, Req};
use crate::icons::{self, Icon};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

#[derive(Default, Clone, Copy, PartialEq)]
enum Mode { #[default] Outputs, Workspace }

#[derive(Default)]
pub struct Files {
    mode: Mode,
    /// Current folder per mode; `None` = the gateway's default.
    out_path: Option<String>,
    ws_path: Option<String>,
    view: Viewer,
    upload: String,
    msg: String,
    saved: Option<std::path::PathBuf>,
    /// File name stem of the chat being exported, taken when Export is clicked (not when the answer arrives).
    export_title: String,
}

/// One listing row, from either `/api/files` (snake_case) or `/api/fs/list` (camelCase).
#[derive(Debug, PartialEq)]
pub struct Entry { pub name: String, pub path: String, pub dir: bool, pub size: Option<u64> }

/// Parse a folder listing. `/api/fs/list` reports failures as 200 + `error`: turn that into plain text.
pub fn entries(v: &Value) -> Result<Vec<Entry>, String> {
    if let Some(code) = v.get("error").and_then(Value::as_str) {
        return Err(match code {
            "ENOENT" => "Folder not found.", "EACCES" => "No permission to read this folder.", "ENOTDIR" => "This is not a folder.",
            _ => "Could not read this folder.",
        }.into());
    }
    Ok(w::arr(v, "entries").iter().map(|e| Entry {
        name: w::s(e, &["name"]).into(),
        path: w::s(e, &["path"]).into(),
        dir: e.get("is_directory").or_else(|| e.get("isDirectory")).and_then(Value::as_bool).unwrap_or(false),
        size: w::n(e, &["size"]).map(|n| n as u64),
    }).filter(|e| !e.name.is_empty() && !e.path.is_empty()).collect())
}

/// Parent folder of a workspace path (`/a/b` -> `/a`, `/a` -> `/`, `/` -> none).
pub fn parent_of(path: &str) -> Option<String> {
    let t = path.trim_end_matches('/');
    if t.is_empty() { return None; }
    let (head, _) = t.rsplit_once('/')?;
    Some(if head.is_empty() { "/".into() } else { head.into() })
}

/// File contents from an open answer (`/api/files/read` or `/api/fs/read-data-url`).
pub fn doc_from(v: &Value, fallback_name: &str) -> Result<Doc, String> {
    let (mime, bytes) = viewer::decode_data_url(w::s(v, &["data_url", "dataUrl"]))?;
    let name = match w::s(v, &["name"]) { "" => fallback_name.rsplit('/').next().unwrap_or(fallback_name), n => n }.to_string();
    let size = w::n(v, &["size"]).map(|n| n as u64).or(Some(bytes.len() as u64));
    Ok(Doc { name, mime, bytes, size, note: String::new(), partial: false })
}

/// Downloads file name for an exported chat: the title with path separators replaced (`a/b` stays one name).
fn export_name(title: &str) -> String {
    let t = title.trim().replace(['/', '\\'], "-");
    format!("{}.json", if t.is_empty() { "chat" } else { &t })
}

fn list_req(mode: Mode, path: &str) -> Req {
    match (mode, path.is_empty()) {
        (Mode::Outputs, true) => Req::get("/api/files"),
        (Mode::Outputs, false) => Req::get(format!("/api/files?path={}", w::enc(path))),
        (Mode::Workspace, _) => Req::get(format!("/api/fs/list?path={}", w::enc(path))),
    }
}

fn open_req(mode: Mode, path: &str) -> Req {
    match mode {
        Mode::Outputs => Req::get(format!("/api/files/read?path={}", w::enc(path))),
        Mode::Workspace => Req::get(format!("/api/fs/read-data-url?path={}", w::enc(path))),
    }
}

impl Files {
    /// Deliver finished actions. Returns true when one arrived (the caller repaints).
    fn take_results(&mut self, cx: &mut Cx) -> bool {
        let mut got = false;
        if let Some(r) = cx.gw.take("files:open") { got = true;
            match r.and_then(|v| doc_from(&v, "file")) { Ok(d) => self.view.open(d), Err(e) => self.msg = e }
        }
        if let Some(r) = cx.gw.take("files:upload") { got = true;
            match r { Ok(_) => { self.msg = "Uploaded.".into(); self.upload.clear(); cx.gw.forget("files:o:*"); } Err(e) => self.msg = e }
        }
        if let Some(r) = cx.gw.take("files:export") { got = true;
            match r.and_then(|v| serde_json::to_vec_pretty(&*v).map_err(|_| "Could not export this chat.".to_string()))
                .and_then(|b| viewer::save("", &export_name(&self.export_title), &b)) {
                Ok(p) => { self.msg = format!("Chat saved to {}", p.display()); self.saved = Some(p); }
                Err(e) => self.msg = format!("Could not export this chat: {e}"),
            }
        }
        got
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let (p, t) = (cx.p, cx.t);
        ui.horizontal(|ui| {
            for (m, label) in [(Mode::Outputs, "Outputs"), (Mode::Workspace, "Workspace")] {
                if ui.selectable_label(self.mode == m, label).clicked() { self.mode = m; self.msg.clear(); }
            }
            ui.separator();
            let room = cx.vm.selected.clone();
            let busy = cx.gw.busy("files:export");
            let b = ui.add_enabled_ui(room.is_some() && !busy, |ui| icons::button(ui, Icon::Chat, "Export current chat (JSON to Downloads)", false, p, t)).inner;
            if b.clicked() { if let Some(id) = room {
                self.export_title = cx.vm.selected_room().map(|r| r.title.clone()).unwrap_or_default();
                let q = cx.vm.backend.room_query(&id);
                cx.gw.run("files:export", Req::get(format!("/api/sessions/{}/export{}{q}", w::enc(&id), if q.is_empty() { "" } else { "?" })));
            } }
            if let Some(dir) = self.saved.as_ref().and_then(|s| s.parent()).map(|d| d.to_path_buf()) {
                if icons::button(ui, Icon::More, "Open containing folder", false, p, t).clicked() { if let Err(e) = viewer::open_path(&dir) { self.msg = e; } }
            }
        });
        if !self.msg.is_empty() { ui.label(RichText::new(&self.msg).size(crate::theme::T_SMALL).color(p.dim)); }
    }
}

impl Page for Files {
    fn title(&self) -> &'static str { "Files" }
    fn icon(&self) -> Icon { Icon::Folder }

    fn demo(&self) -> Vec<(String, Value)> {
        let f = |name: &str, path: &str, dir: bool, size: u64| json!({"name": name, "path": path, "is_directory": dir, "size": if dir { Value::Null } else { json!(size) }, "mime_type": null});
        let md = "# Weekly report\n\n- **3** builds fixed\n- `seed.json` restored\n\n| Area | State |\n|---|---|\n| CI | green |\n";
        let mut png = std::io::Cursor::new(Vec::new());
        let _ = image::RgbaImage::from_fn(64, 40, |x, y| image::Rgba([(x * 4) as u8, (y * 6) as u8, 180, 255])).write_to(&mut png, image::ImageFormat::Png);
        let room = |id: &str, title: &str| (format!("/api/sessions/{id}/export"), json!({"id": id, "title": title, "messages": [{"role": "user", "content": "Summarise the week."}, {"role": "assistant", "content": "Done: see the report."}]}));
        vec![
            ("/api/files".into(), json!({"path": "/work/outputs", "parent": null, "root": "/work/outputs", "entries": [
                f("reports", "/work/outputs/reports", true, 0), f("chart.png", "/work/outputs/chart.png", false, png.get_ref().len() as u64),
                f("notes.md", "/work/outputs/notes.md", false, md.len() as u64), f("bundle.zip", "/work/outputs/bundle.zip", false, 482_113)]})),
            (format!("/api/files?path={}", w::enc("/work/outputs/reports")), json!({"path": "/work/outputs/reports", "parent": "/work/outputs", "entries": [f("week-50.md", "/work/outputs/reports/week-50.md", false, md.len() as u64)]})),
            (format!("/api/files?path={}", w::enc("/work/outputs")), json!({"path": "/work/outputs", "parent": null, "entries": [f("reports", "/work/outputs/reports", true, 0), f("notes.md", "/work/outputs/notes.md", false, md.len() as u64)]})),
            (format!("/api/files/read?path={}", w::enc("/work/outputs/notes.md")), json!({"name": "notes.md", "size": md.len(), "mime_type": "text/markdown", "data_url": viewer::data_url("text/markdown", md.as_bytes())})),
            (format!("/api/files/read?path={}", w::enc("/work/outputs/reports/week-50.md")), json!({"name": "week-50.md", "size": md.len(), "mime_type": "text/markdown", "data_url": viewer::data_url("text/markdown", md.as_bytes())})),
            (format!("/api/files/read?path={}", w::enc("/work/outputs/chart.png")), json!({"name": "chart.png", "mime_type": "image/png", "data_url": viewer::data_url("image/png", png.get_ref())})),
            ("/api/fs/default-cwd".into(), json!({"cwd": "/work/project", "branch": "main"})),
            (format!("/api/fs/list?path={}", w::enc("/work/project")), json!({"entries": [
                {"name": "src", "path": "/work/project/src", "isDirectory": true}, {"name": "README.md", "path": "/work/project/README.md", "isDirectory": false}]})),
            (format!("/api/fs/list?path={}", w::enc("/work/project/src")), json!({"entries": [{"name": "main.rs", "path": "/work/project/src/main.rs", "isDirectory": false}]})),
            (format!("/api/fs/list?path={}", w::enc("/work")), json!({"entries": [], "error": "EACCES"})),
            (format!("/api/fs/read-data-url?path={}", w::enc("/work/project/README.md")), json!({"dataUrl": viewer::data_url("text/markdown", b"# Project\n\nSample workspace.")})),
            (format!("/api/fs/read-data-url?path={}", w::enc("/work/project/src/main.rs")), json!({"dataUrl": viewer::data_url("text/x-rust", b"fn main() {\n    println!(\"hello\");\n}\n")})),
            room("r1", "Build triage"), room("r2", "Release prep"), room("r3", "Scratch"),
        ]
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        self.take_results(cx);
        self.body(ui, cx);
        // Also read results at the end of the frame: answers that came back during this frame (fixed/demo gateway)
        // show now instead of being lost when the demo handle is rebuilt for the next frame.
        if self.take_results(cx) { ui.ctx().request_repaint(); }
    }
}

impl Files {
    fn body(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        if w::header(ui, "Files", cx.p, cx.t) { cx.gw.forget("files:o:*"); cx.gw.forget("files:w:*"); cx.gw.forget("files:cwd"); }
        self.toolbar(ui, cx);
        if self.view.is_open() { self.view.ui(ui, cx); return; }
        let (p, t, mode) = (cx.p, cx.t, self.mode);

        // Current folder: outputs start at the gateway's root, the workspace at its default folder.
        let cur = match mode {
            Mode::Outputs => self.out_path.clone().unwrap_or_default(),
            Mode::Workspace => match self.ws_path.clone() {
                Some(pth) => pth,
                None => {
                    let r = cx.gw.load("files:cwd", || Req::get("/api/fs/default-cwd"));
                    let Some(v) = w::loaded(ui, &r, p, t) else { return };
                    let cwd = w::s(v, &["cwd"]).to_string();
                    if cwd.is_empty() { icons::empty(ui, Icon::File, "No workspace folder", p); return; }
                    self.ws_path = Some(cwd.clone());
                    cwd
                }
            },
        };
        let key = format!("files:{}:{cur}", if mode == Mode::Outputs { "o" } else { "w" });
        let r = cx.gw.load(&key, || list_req(mode, &cur));

        // Path bar: Up + where we are. Outputs know their parent; the workspace walks up by path.
        let (shown, parent) = match (&r, mode) {
            (Some(Ok(v)), Mode::Outputs) => (w::s(v, &["path"]).to_string(), v.get("parent").and_then(Value::as_str).map(str::to_string)),
            (_, Mode::Workspace) => (cur.clone(), parent_of(&cur)),
            _ => (cur.clone(), None),
        };
        ui.horizontal(|ui| {
            let up = ui.add_enabled_ui(parent.is_some(), |ui| icons::button(ui, Icon::ChevronLeft, "Up", false, p, t)).inner;
            if up.clicked() {
                if let Some(pa) = parent.clone() { match mode { Mode::Outputs => self.out_path = Some(pa), Mode::Workspace => self.ws_path = Some(pa) } }
            }
            ui.label(RichText::new(&shown).size(crate::theme::T_SMALL).color(p.dim));
        });

        let Some(v) = w::loaded(ui, &r, p, t) else { return };
        let list = match entries(v) { Ok(l) => l, Err(e) => { ui.label(RichText::new(e).color(p.blocked)); return } };
        let busy = cx.gw.busy("files:open");
        let upload_h = if mode == Mode::Outputs { 34.0 } else { 0.0 };
        egui::ScrollArea::vertical().max_height((ui.available_height() - upload_h).max(60.0)).auto_shrink([false, true]).show(ui, |ui| {
            if list.is_empty() { icons::empty(ui, Icon::File, "Empty folder", p); }
            for e in &list {
                let (icon, detail) = if e.dir { (Icon::ChevronRight, String::new()) } else { (Icon::File, e.size.map(crate::attach::size_text).unwrap_or_default()) };
                if viewer::row(ui, icon, &e.name, &detail, false, cx).clicked() && !busy {
                    if e.dir {
                        match mode { Mode::Outputs => self.out_path = Some(e.path.clone()), Mode::Workspace => self.ws_path = Some(e.path.clone()) }
                    } else {
                        self.msg.clear();
                        cx.gw.run("files:open", open_req(mode, &e.path));
                    }
                }
            }
        });
        if busy { ui.label(RichText::new("Opening…").color(p.dim)); }

        // F6: upload a small local file into this output folder.
        if mode == Mode::Outputs {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.upload).hint_text("Local file path to upload here").desired_width(260.0));
                let go = ui.add_enabled_ui(!self.upload.trim().is_empty() && !cx.gw.busy("files:upload"), |ui| icons::button(ui, Icon::Attach, "Upload (small files, never overwrites)", false, p, t)).inner;
                if go.clicked() {
                    match viewer::read_local(&self.upload) {
                        Ok((name, bytes)) => {
                            let dir = shown.trim_end_matches('/');
                            cx.gw.run("files:upload", Req::post("/api/files/upload", json!({"path": format!("{dir}/{name}"), "data_url": viewer::data_url(viewer::mime_of(&name), &bytes), "overwrite": false})));
                        }
                        Err(e) => self.msg = e,
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::{Gw, Page};
    use std::collections::HashMap;

    fn gw() -> Gw { Gw::fixed(Files::default().demo().into_iter().collect()) }

    #[test]
    fn both_listing_shapes_parse() {
        let g = gw();
        let out = g.load("a", || list_req(Mode::Outputs, "")).unwrap().unwrap();
        let l = entries(&out).unwrap();
        assert_eq!(l[0], Entry { name: "reports".into(), path: "/work/outputs/reports".into(), dir: true, size: None });
        assert_eq!(l[3].size, Some(482_113));
        let ws = g.load("b", || list_req(Mode::Workspace, "/work/project")).unwrap().unwrap();
        let l = entries(&ws).unwrap();
        assert!(l[0].dir && !l[1].dir && l[1].name == "README.md");
    }

    #[test]
    fn fs_error_is_plain_text() {
        let v = gw().load("c", || list_req(Mode::Workspace, "/work")).unwrap().unwrap();
        assert_eq!(entries(&v).unwrap_err(), "No permission to read this folder.");
        assert_eq!(entries(&json!({"entries": [], "error": "weird"})).unwrap_err(), "Could not read this folder.");
    }

    #[test]
    fn open_decodes_both_routes() {
        let g = gw();
        let v = g.load("d", || open_req(Mode::Outputs, "/work/outputs/notes.md")).unwrap().unwrap();
        let d = doc_from(&v, "x").unwrap();
        assert!(d.name == "notes.md" && d.is_markdown() && d.as_text().unwrap().starts_with("# Weekly"));
        let v = g.load("e", || open_req(Mode::Workspace, "/work/project/src/main.rs")).unwrap().unwrap();
        let d = doc_from(&v, "/work/project/src/main.rs").unwrap();
        assert_eq!(d.name, "main.rs");
        let v = g.load("f", || open_req(Mode::Outputs, "/work/outputs/chart.png")).unwrap().unwrap();
        assert!(doc_from(&v, "x").unwrap().is_png());
    }

    #[test]
    fn parents() {
        assert_eq!(parent_of("/a/b/"), Some("/a".into()));
        assert_eq!(parent_of("/a"), Some("/".into()));
        assert_eq!(parent_of("/"), None);
    }

    #[test]
    fn export_names() {
        assert_eq!(export_name("Build triage"), "Build triage.json");
        assert_eq!(export_name("a/b\\c"), "a-b-c.json");
        assert_eq!(export_name("  "), "chat.json");
    }

    #[test]
    fn upload_and_export_requests() {
        // Writes go only to the fixed gateway: the POST key answers, the export is a plain GET.
        let g = Gw::fixed(HashMap::from([("POST /api/files/upload".to_string(), json!({"ok": true})), ("/api/sessions/r%201/export".to_string(), json!({"messages": []}))]));
        g.run("u", Req::post("/api/files/upload", json!({"path": "/x/a.txt", "data_url": viewer::data_url("text/plain", b"a"), "overwrite": false})));
        assert!(g.take("u").unwrap().is_ok());
        g.run("x", Req::get(format!("/api/sessions/{}/export", w::enc("r 1"))));
        assert!(g.take("x").unwrap().is_ok());
    }
}
