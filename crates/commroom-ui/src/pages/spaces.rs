//! F7 Spaces: shared collections of pages and imported files (`/api/spaces*`). List spaces with their bot members
//! (role labels), list items, open an item in the internal viewer, add a space / page, import a small file,
//! move an item to the trash (`PATCH .../items/{iid}` with its revision).
use super::{viewer::{self, Doc, Viewer}, w, Cx, Page, Req};
use crate::icons::{self, Icon};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

#[derive(Default)]
pub struct Spaces {
    sel: Option<String>,
    view: Viewer,
    new_space: String,
    page_title: String,
    page_text: String,
    writing: bool,
    /// Creation key of the draft being saved: kept across retries so a lost answer cannot make two pages.
    key: String,
    /// Fingerprint of (space, title, text) the key was made for: an edited draft gets a new key (the gateway answers 409
    /// when one key is reused for different content).
    key_for: u64,
    /// Item armed for "Move to trash" by a first click; a second click on it sends the PATCH.
    armed: Option<String>,
    /// Item whose trash PATCH is in flight (result key `spaces:del:{iid}`).
    deleting: Option<String>,
    import: String,
    msg: String,
}

/// Bot members as readable role labels (never raw profile ids).
pub fn members(space: &Value) -> String {
    w::arr(space, "members").iter().filter_map(Value::as_str).map(crate::roles::role_label).collect::<Vec<_>>().join(", ")
}

/// An item detail answer -> viewer document. Pages are markdown; files carry a data URL or a text preview.
pub fn doc_from_item(v: &Value) -> Result<Doc, String> {
    let title = w::s(v, &["title"]);
    let size = w::n(v, &["byte_size"]).map(|n| n as u64);
    if w::s(v, &["kind"]) == "page" {
        let name = if title.contains('.') { title.to_string() } else { format!("{title}.md") };
        return Ok(Doc { size, ..Doc::text(&name, "text/markdown", w::s(v, &["text"])) });
    }
    let pv = &v["preview"];
    let mime = w::s(v, &["mime"]).to_string();
    if let Some(u) = pv.get("dataUrl").and_then(Value::as_str) {
        let (m, bytes) = viewer::decode_data_url(u)?;
        return Ok(Doc { name: title.into(), mime: m, size, bytes, note: String::new(), partial: false });
    }
    let text = pv.get("text").and_then(Value::as_str).filter(|_| pv.get("binary").and_then(Value::as_bool) != Some(true));
    let truncated = pv.get("truncated").and_then(Value::as_bool) == Some(true);
    Ok(match text {
        // The gateway's text preview is decoded lossily (and only the start is checked for binary): never save it as the file.
        Some(t) => Doc { name: title.into(), mime, size, bytes: t.as_bytes().to_vec(), note: if truncated { "Preview only (file is long).".into() } else { "Text preview only; saving is off.".into() }, partial: true },
        None => Doc { name: title.into(), mime, size, bytes: vec![], note: "No preview for this file.".into(), partial: true },
    })
}

/// Fingerprint of a page draft (same trimmed title as sent).
fn draft_print(sid: &str, title: &str, text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (sid, title.trim(), text).hash(&mut h);
    h.finish()
}

/// New page creation key (gateway pattern `[A-Za-z0-9_-]{16,64}`).
fn creation_key() -> String {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("page-{n:020}")
}

impl Spaces {
    /// Creation key for saving the current draft into `sid`: the same key while the draft is unchanged (safe retry),
    /// a new one once the space, title or text changed.
    fn page_key(&mut self, sid: &str) -> String {
        let fp = draft_print(sid, &self.page_title, &self.page_text);
        if self.key.is_empty() || self.key_for != fp { self.key = creation_key(); self.key_for = fp; }
        self.key.clone()
    }

    /// Trash button click on `iid`: the first click arms it (returns false), a second click on the same item fires.
    fn trash_click(&mut self, iid: &str) -> bool {
        if self.armed.as_deref() == Some(iid) { self.armed = None; return true; }
        self.armed = Some(iid.to_string());
        self.msg = "Click again to move to trash.".into();
        false
    }

    /// Deliver finished actions. Returns true when one arrived (the caller repaints).
    fn take_results(&mut self, cx: &mut Cx) -> bool {
        let mut got = false;
        if let Some(r) = cx.gw.take("spaces:open") { got = true;
            match r.and_then(|v| doc_from_item(&v)) { Ok(d) => self.view.open(d), Err(e) => self.msg = e }
        }
        let del = self.deleting.as_ref().map(|i| format!("spaces:del:{i}")).unwrap_or_default();
        for (k, ok) in [("spaces:create", "Space added."), ("spaces:page", "Page added."), ("spaces:import", "File imported."), (del.as_str(), "Moved to trash.")] {
            if k.is_empty() { continue; }
            if let Some(r) = cx.gw.take(k) { got = true;
                if k == del { self.deleting = None; }
                match r {
                    Ok(_) => {
                        self.msg = ok.into();
                        if k == "spaces:create" { self.new_space.clear(); cx.gw.forget("spaces:list"); }
                        if k == "spaces:page" { self.page_title.clear(); self.page_text.clear(); self.key.clear(); self.writing = false; }
                        if k == "spaces:import" { self.import.clear(); }
                        cx.gw.forget("spaces:items:*");
                    }
                    Err(e) => self.msg = e,
                }
            }
        }
        got
    }

    fn list(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let (p, t) = (cx.p, cx.t);
        let r = cx.gw.load("spaces:list", || Req::get("/api/spaces"));
        let Some(v) = w::loaded(ui, &r, p, t) else { return };
        let spaces = w::arr(v, "spaces");
        if spaces.is_empty() { ui.label(RichText::new("No spaces yet").color(p.dim)); }
        egui::ScrollArea::vertical().id_salt("spaces_list").max_height(ui.available_height() - 34.0).show(ui, |ui| {
            for s in spaces {
                let id = w::s(s, &["id"]);
                let r = viewer::row(ui, Icon::Inbox, w::s(s, &["title"]), "", self.sel.as_deref() == Some(id), cx);
                let m = members(s);
                let r = if m.is_empty() { r } else { r.on_hover_text(format!("Bots: {m}")) };
                if r.clicked() { self.sel = Some(id.to_string()); self.writing = false; self.armed = None; self.msg.clear(); }
            }
        });
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.new_space).hint_text("New space").desired_width(130.0));
            let ok = !self.new_space.trim().is_empty() && !cx.gw.busy("spaces:create");
            if ui.add_enabled_ui(ok, |ui| icons::button(ui, Icon::Add, "Add space", false, p, t)).inner.clicked() {
                cx.gw.run("spaces:create", Req::post("/api/spaces", json!({"title": self.new_space.trim(), "members": []})));
            }
        });
    }

    fn items(&mut self, ui: &mut egui::Ui, cx: &mut Cx, sid: &str) {
        let (p, t) = (cx.p, cx.t);
        let space = cx.gw.result("spaces:list").and_then(Result::ok)
            .and_then(|v| w::arr(&v, "spaces").iter().find(|s| w::s(s, &["id"]) == sid).cloned()).unwrap_or(Value::Null);
        ui.horizontal(|ui| {
            ui.label(RichText::new(w::s(&space, &["title"])).strong().color(p.text));
            let m = members(&space);
            ui.label(RichText::new(if m.is_empty() { "No bots".to_string() } else { m }).size(crate::theme::T_SMALL).color(p.dim));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(ui, Icon::Add, "New page", self.writing, p, t).clicked() { self.writing = !self.writing; }
            });
        });
        if self.writing {
            ui.add(egui::TextEdit::singleline(&mut self.page_title).hint_text("Page title").desired_width(f32::INFINITY));
            ui.add(egui::TextEdit::multiline(&mut self.page_text).hint_text("Markdown text").desired_rows(5).desired_width(f32::INFINITY));
            let ok = !self.page_title.trim().is_empty() && !cx.gw.busy("spaces:page");
            if ui.add_enabled_ui(ok, |ui| icons::button(ui, Icon::Save, "Save page", false, p, t)).inner.clicked() {
                let key = self.page_key(sid);
                cx.gw.run("spaces:page", Req::post(format!("/api/spaces/{}/pages", w::enc(sid)), json!({"title": self.page_title.trim(), "text": self.page_text, "creation_key": key})));
            }
            ui.separator();
        }
        let key = format!("spaces:items:{sid}");
        let r = cx.gw.load(&key, || Req::get(format!("/api/spaces/{}/items", w::enc(sid))));
        let Some(v) = w::loaded(ui, &r, p, t) else { return };
        let items = w::arr(v, "items");
        let busy = cx.gw.busy("spaces:open");
        egui::ScrollArea::vertical().id_salt("spaces_items").max_height(ui.available_height() - 34.0).auto_shrink([false, true]).show(ui, |ui| {
            if items.is_empty() { icons::empty(ui, Icon::Inbox, "Nothing in this space yet", p); }
            for it in items {
                let iid = w::s(it, &["id"]);
                let page = w::s(it, &["kind"]) == "page";
                ui.horizontal(|ui| {
                    let detail = if page { "page".to_string() } else { viewer::size_of(it, &["byte_size"]) };
                    if viewer::row(ui, if page { Icon::Chat } else { Icon::File }, w::s(it, &["title"]), &detail, false, cx).clicked() && !busy {
                        self.armed = None; self.msg.clear();
                        cx.gw.run("spaces:open", Req::get(format!("/api/spaces/{}/items/{}", w::enc(sid), w::enc(iid))));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let armed = self.armed.as_deref() == Some(iid);
                        let tip = if armed { "Click again to move to trash" } else { "Move to trash" };
                        if icons::button(ui, Icon::Close, tip, armed, p, t).clicked() && self.deleting.is_none() && self.trash_click(iid) {
                            self.deleting = Some(iid.to_string());
                            cx.gw.run(&format!("spaces:del:{iid}"), Req::patch(format!("/api/spaces/{}/items/{}", w::enc(sid), w::enc(iid)), json!({"revision": w::n(it, &["revision"]).unwrap_or(1.0) as u64, "deleted": true})));
                        }
                    });
                });
            }
            if v.get("limited").and_then(Value::as_bool) == Some(true) { ui.label(RichText::new("Showing the newest 1000 items.").color(p.dim)); }
        });
        if busy { ui.label(RichText::new("Opening…").color(p.dim)); }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.import).hint_text("Local file path to import").desired_width(240.0));
            let ok = !self.import.trim().is_empty() && !cx.gw.busy("spaces:import");
            if ui.add_enabled_ui(ok, |ui| icons::button(ui, Icon::Attach, "Import file (small files)", false, p, t)).inner.clicked() {
                match viewer::read_local(&self.import) {
                    Ok((name, bytes)) => cx.gw.run("spaces:import", Req::post(format!("/api/spaces/{}/files", w::enc(sid)), json!({"filename": name, "data_url": viewer::data_url(viewer::mime_of(&name), &bytes)}))),
                    Err(e) => self.msg = e,
                }
            }
        });
    }
}

impl Page for Spaces {
    fn title(&self) -> &'static str { "Spaces" }
    fn icon(&self) -> Icon { Icon::Stack }

    fn demo(&self) -> Vec<(String, Value)> {
        let page = "# Launch checklist\n\n- [x] Notes reviewed\n- [ ] Final sign-off\n";
        let csv = "week,builds,failures\n49,40,3\n50,44,1\n";
        vec![
            ("/api/spaces".into(), json!({"spaces": [
                {"id": "sp1", "title": "Release notes", "members": ["writer", "release"], "revision": 3, "updated": 1_765_980_000.0},
                {"id": "sp2", "title": "Research", "members": ["research"], "revision": 1, "updated": 1_765_970_000.0}]})),
            ("/api/spaces/sp1/items".into(), json!({"limited": false, "items": [
                {"id": "i1", "space_id": "sp1", "title": "Launch checklist", "kind": "page", "mime": "text/markdown", "byte_size": page.len(), "revision": 2},
                {"id": "i2", "space_id": "sp1", "title": "builds.csv", "kind": "file", "mime": "text/csv", "byte_size": csv.len(), "revision": 1},
                {"id": "i3", "space_id": "sp1", "title": "slides.pdf", "kind": "file", "mime": "application/pdf", "byte_size": 912_004, "revision": 1}]})),
            ("/api/spaces/sp2/items".into(), json!({"limited": false, "items": []})),
            ("/api/spaces/sp1/items/i1".into(), json!({"id": "i1", "title": "Launch checklist", "kind": "page", "mime": "text/markdown", "revision": 2, "byte_size": page.len(), "text": page})),
            ("/api/spaces/sp1/items/i2".into(), json!({"id": "i2", "title": "builds.csv", "kind": "file", "mime": "text/csv", "revision": 1, "byte_size": csv.len(), "preview_state": "ready",
                "preview": {"text": csv, "binary": false, "truncated": false, "byteSize": csv.len(), "mimeType": "text/csv"}})),
            ("/api/spaces/sp1/items/i3".into(), json!({"id": "i3", "title": "slides.pdf", "kind": "file", "mime": "application/pdf", "revision": 1, "byte_size": 912_004, "preview_state": "too_large"})),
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

impl Spaces {
    fn body(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        if w::header(ui, "Spaces", cx.p, cx.t) { cx.gw.forget("spaces:*"); }
        if !self.msg.is_empty() { ui.label(RichText::new(&self.msg).size(crate::theme::T_SMALL).color(cx.p.dim)); }
        if self.view.is_open() { self.view.ui(ui, cx); return; }
        let h = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(220.0, h), egui::Layout::top_down(egui::Align::Min), |ui| self.list(ui, cx));
            ui.separator();
            ui.vertical(|ui| match self.sel.clone() {
                Some(sid) => self.items(ui, cx, &sid),
                None => icons::empty(ui, Icon::Inbox, "Pick a space", cx.p),
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::Gw;
    use std::collections::HashMap;

    fn gw() -> Gw { Gw::fixed(Spaces::default().demo().into_iter().collect()) }

    #[test]
    fn members_are_role_labels() {
        let v = gw().load("l", || Req::get("/api/spaces")).unwrap().unwrap();
        assert_eq!(members(&w::arr(&v, "spaces")[0]), "Technical Writer, Release Manager");
    }

    #[test]
    fn items_open_as_documents() {
        let g = gw();
        let d = doc_from_item(&g.load("a", || Req::get("/api/spaces/sp1/items/i1")).unwrap().unwrap()).unwrap();
        assert!(d.name == "Launch checklist.md" && d.is_markdown() && !d.partial);
        let d = doc_from_item(&g.load("b", || Req::get("/api/spaces/sp1/items/i2")).unwrap().unwrap()).unwrap();
        // Text previews are lossy: shown, but never saved as the file.
        assert!(d.as_text().unwrap().starts_with("week,") && d.partial);
        let d = doc_from_item(&g.load("c", || Req::get("/api/spaces/sp1/items/i3")).unwrap().unwrap()).unwrap();
        assert!(d.partial && d.bytes.is_empty());
        let png = json!({"title": "p.png", "kind": "file", "mime": "image/png", "preview": {"dataUrl": viewer::data_url("image/png", b"\x89PNG\r\n\x1a\nxx")}});
        assert!(doc_from_item(&png).unwrap().is_png());
    }

    #[test]
    fn page_key_follows_the_draft() {
        let mut s = Spaces { page_title: "Notes".into(), page_text: "a".into(), ..Default::default() };
        let k1 = s.page_key("sp1");
        assert_eq!(s.page_key("sp1"), k1, "unchanged draft retries with the same key");
        s.page_title = " Notes ".into();
        assert_eq!(s.page_key("sp1"), k1, "the trimmed title is what is sent");
        std::thread::sleep(std::time::Duration::from_micros(2));
        s.page_text = "ab".into();
        let k2 = s.page_key("sp1");
        assert_ne!(k2, k1, "edited draft gets a new key");
        std::thread::sleep(std::time::Duration::from_micros(2));
        assert_ne!(s.page_key("sp2"), k2, "another space gets a new key");
    }

    #[test]
    fn trash_needs_two_clicks_on_the_same_item() {
        let mut s = Spaces::default();
        assert!(!s.trash_click("i1") && s.msg.contains("again"));
        assert!(!s.trash_click("i2"), "a click on another item re-arms, never fires");
        assert!(s.trash_click("i2") && s.armed.is_none());
        assert!(!s.trash_click("i2"), "fired once: the next click arms again");
    }

    #[test]
    fn writes_use_fixed_gateway_only() {
        let g = Gw::fixed(HashMap::from([("POST /api/spaces/sp1/pages".to_string(), json!({"id": "i9"})), ("PATCH /api/spaces/sp1/items/i1".to_string(), json!({"ok": true}))]));
        g.run("p", Req::post("/api/spaces/sp1/pages", json!({"title": "t", "text": "", "creation_key": creation_key()})));
        assert!(g.take("p").unwrap().is_ok());
        g.run("d", Req::patch("/api/spaces/sp1/items/i1", json!({"revision": 2, "deleted": true})));
        assert!(g.take("d").unwrap().is_ok());
        let k = creation_key();
        assert!((16..=64).contains(&k.len()) && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }
}
