//! C1-C4 Projects page: projects manager (`projects.*` RPC: list/create/update/folders/archive/delete/active),
//! chats of a project (`projects.project_sessions`), a folder picker (`/api/fs/list`, `/api/fs/default-cwd`),
//! "new chat in this folder" and "move the open chat here" (`session.workspace.move`).
use super::{w, Cx, Gw, Page, Req};
use crate::icons::{self, Icon};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

/// Action results, outside the `proj:` data prefix that a success forgets.
const ACT: &str = "projact";

#[derive(Default)]
pub struct Projects {
    sel: Option<String>,
    name: String,
    rename: String,
    folder: String,
    browse: bool,
    show_archived: bool,
    confirm: Option<(String, Req)>,
    note: String,
    /// The running action moves a chat: refresh the room list when it lands.
    moved: bool,
    /// The running action creates a project: clear the typed name only when it succeeds.
    created: bool,
    seeded: bool,
}

/// `session.workspace.move`: re-home a stored chat (by its stored id) to `cwd`. `profile` = the chat's bot profile
/// (empty = the default one); the gateway looks the chat up in that profile's store.
pub fn move_req(session_key: &str, cwd: &str, profile: &str) -> Req {
    let mut p = json!({"session_key": session_key, "cwd": cwd});
    if !profile.is_empty() { p["profile"] = json!(profile); }
    Req::act("session.workspace.move", p)
}

/// Profile name from a room's route query (`profile=<form-encoded>`, empty = default bot).
pub fn profile_of(q: &str) -> String {
    let Some(v) = q.split('&').find_map(|kv| kv.strip_prefix("profile=")) else { return String::new() };
    let (b, mut out, mut i) = (v.as_bytes(), vec![], 0);
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => match v.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                Some(x) => { out.push(x); i += 2; }
                None => out.push(b'%'),
            },
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parent folder ("/a/b" -> "/a", "/a" -> "/").
pub fn parent(path: &str) -> String {
    let t = path.trim_end_matches('/');
    match t.rfind('/') { Some(0) | None => "/".into(), Some(i) => t[..i].into() }
}

/// Chats of one project from a `projects.project_sessions` answer: (id, title), de-duplicated, in order.
pub fn chats(v: &Value) -> Vec<(String, String)> {
    let pr = &v["project"];
    let mut out: Vec<(String, String)> = vec![];
    let rows = w::arr(pr, "repos").iter().flat_map(|r| w::arr(r, "groups")).flat_map(|g| w::arr(g, "sessions")).chain(w::arr(pr, "previewSessions"));
    for s in rows {
        let id = w::s(s, &["id"]);
        if !id.is_empty() && !out.iter().any(|(x, _)| x == id) {
            let t = match w::s(s, &["title", "preview"]) { "" => "Untitled chat", t => t };
            out.push((id.into(), t.into()));
        }
    }
    out
}

impl Projects {
    fn settle(&mut self, cx: &mut Cx) {
        let Some(r) = cx.gw.take(ACT) else { return };
        match r {
            Ok(v) => {
                self.note = match w::s(&v, &["cwd"]) { "" => "Done.".into(), c => format!("Chat now works in {c}") };
                if v.get("projects").is_some() && self.sel.as_ref().is_some_and(|id| !w::arr(&v, "projects").iter().any(|p| w::s(p, &["id"]) == id)) { self.sel = None; }
                cx.gw.forget("proj:*");
                if std::mem::take(&mut self.moved) { cx.vm.refresh(); }
                if std::mem::take(&mut self.created) { self.name.clear(); }
            }
            Err(e) => { self.note = e; self.moved = false; self.created = false; }
        }
    }

    /// Start an action. Callers only offer this while no action runs (one shared result slot).
    fn run(&mut self, gw: &Gw, r: Req) {
        let m = match &r { Req::Rpc { method, .. } => method.as_str(), _ => "" };
        (self.moved, self.created) = (m == "session.workspace.move", m == "projects.create");
        gw.run(ACT, r);
    }

    fn move_to(cx: &Cx, id: &str, folder: &str) -> Req { move_req(id, folder, &profile_of(&cx.vm.backend.room_query(id))) }

    /// C4: start a chat, then move it to `folder`. Only moves when a new chat really got selected.
    fn new_chat_in(&mut self, cx: &mut Cx, folder: &str) {
        let before = cx.vm.selected_room().map(|r| r.id.clone());
        cx.vm.new_chat();
        match cx.vm.selected_room().map(|r| r.id.clone()) {
            Some(id) if Some(&id) != before.as_ref() => { let r = Self::move_to(cx, &id, folder); self.run(cx.gw, r); }
            _ => self.note = "Could not start a new chat.".into(),
        }
    }

    fn browser(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let (gw, p, t) = (cx.gw, cx.p, cx.t);
        if self.folder.trim().is_empty() { self.folder = "/".into(); }
        let dir = self.folder.trim().to_string();
        let r = gw.load(&format!("proj:fs:{dir}"), || Req::get(format!("/api/fs/list?path={}", w::enc(&dir))));
        ui.horizontal(|ui| {
            if icons::button(ui, Icon::Back, "Up one folder", false, p, t).clicked() { self.folder = parent(&dir); }
        });
        let Some(v) = w::loaded(ui, &r, p, t) else { return };
        if let Some(e) = v.get("error").and_then(Value::as_str) { ui.label(RichText::new(format!("Cannot open this folder ({e}).")).color(p.blocked)); }
        let dirs: Vec<&Value> = w::arr(v, "entries").iter().filter(|e| e["isDirectory"].as_bool() == Some(true)).collect();
        if dirs.is_empty() { ui.label(RichText::new("No sub-folders.").color(p.dim)); }
        egui::ScrollArea::vertical().id_salt("proj_fs").max_height(140.0).show(ui, |ui| {
            for e in dirs {
                if ui.selectable_label(false, format!("{}/", w::s(e, &["name"]))).clicked() { self.folder = w::s(e, &["path"]).to_string(); }
            }
        });
    }
}

impl Page for Projects {
    fn title(&self) -> &'static str { "Projects" }
    fn icon(&self) -> Icon { Icon::Briefcase }

    fn demo(&self) -> Vec<(String, Value)> {
        let a = "/work/demo-app";
        vec![
            ("projects.list".into(), json!({"active_id": "p_demo", "projects": [
                {"id": "p_demo", "slug": "demo-app", "name": "Demo app", "primary_path": a, "archived": false, "created_at": 1765000000,
                 "folders": [{"path": a, "is_primary": true}, {"path": "/work/demo-api", "is_primary": false}]},
                {"id": "p_site", "slug": "site", "name": "Website", "primary_path": "/work/site", "archived": false, "created_at": 1765100000,
                 "folders": [{"path": "/work/site", "is_primary": true}]},
                {"id": "p_old", "slug": "old", "name": "Old prototype", "primary_path": "/work/proto", "archived": true, "created_at": 1760000000, "folders": []}]})),
            ("projects.project_sessions".into(), json!({"project": {"id": "p_demo", "label": "Demo app", "repos": [{"id": "r1", "label": "demo-app", "groups": [
                {"id": "g1", "label": "main", "sessions": [{"id": "r1", "title": "Build triage"}, {"id": "r2", "title": "Release prep"}]}]}]}})),
            ("/api/fs/default-cwd".into(), json!({"cwd": a, "branch": "feature/login"})),
            (format!("/api/fs/list?path={}", w::enc(a)), json!({"entries": [
                {"name": "docs", "path": "/work/demo-app/docs", "isDirectory": true}, {"name": "src", "path": "/work/demo-app/src", "isDirectory": true},
                {"name": "README.md", "path": "/work/demo-app/README.md", "isDirectory": false}]})),
            (format!("/api/fs/list?path={}", w::enc("/work")), json!({"entries": [
                {"name": "demo-api", "path": "/work/demo-api", "isDirectory": true}, {"name": "demo-app", "path": a, "isDirectory": true}, {"name": "site", "path": "/work/site", "isDirectory": true}]})),
            ("session.workspace.move".into(), json!({"cwd": a, "branch": "feature/login", "git_repo_root": a})),
        ]
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let (gw, p, t) = (cx.gw, cx.p, cx.t);
        if w::header(ui, "Projects", p, t) { gw.forget("proj:*"); }
        self.settle(cx);
        let busy = gw.busy(ACT);
        if !self.seeded {
            // Start the folder field at the gateway's default working folder (once; the user may clear it).
            match gw.load("proj:cwd", || Req::get("/api/fs/default-cwd")) {
                Some(Ok(v)) => { self.folder = w::s(&v, &["cwd"]).to_string(); self.seeded = true; }
                Some(Err(_)) => self.seeded = true,
                None => {}
            }
        }
        // Folder bar: the folder used by "new project", "add folder" and "new chat here".
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.folder).hint_text("Folder").desired_width(300.0));
            if icons::button(ui, Icon::Search, "Browse folders", self.browse, p, t).clicked() { self.browse = !self.browse; }
            let ok = !self.folder.trim().is_empty() && !busy;
            if ui.add_enabled(ok, egui::Button::new("New chat here")).on_hover_text("Start a chat that works in this folder").clicked() {
                let f = self.folder.trim().to_string();
                self.new_chat_in(cx, &f);
            }
            let open = cx.vm.selected_room().map(|r| (r.id.clone(), r.title.clone()));
            if let Some((id, title)) = open {
                if ui.add_enabled(ok, egui::Button::new("Move open chat here")).on_hover_text(format!("Move \"{title}\" to this folder")).clicked() {
                    self.confirm = Some((format!("Move \"{title}\" to {}?", self.folder.trim()), Self::move_to(cx, &id, self.folder.trim())));
                }
            }
        });
        if self.browse { self.browser(ui, cx); }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.name).hint_text("New project name").desired_width(200.0));
            let ok = !self.name.trim().is_empty();
            if ok && ui.add_enabled_ui(!busy, |ui| icons::button(ui, Icon::Add, "Create project with the folder above", false, p, t)).inner.clicked() {
                let mut b = json!({"name": self.name.trim()});
                if !self.folder.trim().is_empty() { b["folders"] = json!([self.folder.trim()]); }
                self.run(gw, Req::act("projects.create", b));
            }
            ui.checkbox(&mut self.show_archived, "Archived");
        });
        if busy { let _ = w::loaded(ui, &None, p, t); }
        if !self.note.is_empty() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&self.note).color(p.dim));
                if icons::button(ui, Icon::Close, "Dismiss", false, p, t).clicked() { self.note.clear(); }
            });
        }
        if let Some((text, req)) = self.confirm.clone() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(text).strong().color(p.blocked));
                if ui.add_enabled(!busy, egui::Button::new("Yes")).clicked() { self.run(gw, req); self.confirm = None; }
                if ui.button("No").clicked() { self.confirm = None; }
            });
        }
        ui.separator();
        let r = gw.load("proj:list", || Req::rpc("projects.list", json!({})));
        let Some(v) = w::loaded(ui, &r, p, t) else { return };
        let active = w::s(v, &["active_id"]).to_string();
        let list: Vec<&Value> = w::arr(v, "projects").iter().filter(|x| self.show_archived || x["archived"].as_bool() != Some(true)).collect();
        if list.is_empty() { ui.label(RichText::new("No projects yet. Pick a folder and name one above.").color(p.dim)); return; }
        if self.sel.is_none() {
            let first = list.iter().find(|x| w::s(x, &["id"]) == active).or(list.first());
            self.sel = first.map(|x| w::s(x, &["id"]).to_string());
            self.rename = first.map(|x| w::s(x, &["name"]).to_string()).unwrap_or_default();
        }
        let mut act: Option<Req> = None;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(200.0);
                egui::ScrollArea::vertical().id_salt("proj_list").show(ui, |ui| for x in &list {
                    let id = w::s(x, &["id"]);
                    let mut label = RichText::new(w::s(x, &["name", "slug"]));
                    if x["archived"].as_bool() == Some(true) { label = label.color(p.dim).italics(); }
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                        if id == active { icons::paint(ui.painter(), rect, Icon::Dot, p.accent, t); }
                        if ui.selectable_label(self.sel.as_deref() == Some(id), label).clicked() {
                            self.sel = Some(id.to_string());
                            self.rename = w::s(x, &["name"]).to_string();
                        }
                    });
                });
            });
            ui.separator();
            let Some(x) = list.iter().find(|x| Some(w::s(x, &["id"])) == self.sel.as_deref()) else {
                ui.label(RichText::new("Pick a project.").color(p.dim));
                return;
            };
            let id = w::s(x, &["id"]).to_string();
            ui.vertical(|ui| {
                ui.add_enabled_ui(!busy, |ui| ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.rename).desired_width(200.0));
                    if ui.add_enabled(!self.rename.trim().is_empty() && self.rename.trim() != w::s(x, &["name"]), egui::Button::new("Rename")).clicked() {
                        act = Some(Req::act("projects.update", json!({"id": id, "name": self.rename.trim()})));
                    }
                    if id == active { ui.label(RichText::new("active").color(p.done)); }
                    else if ui.button("Make active").clicked() { act = Some(Req::act("projects.set_active", json!({"id": id}))); }
                    let archived = x["archived"].as_bool() == Some(true);
                    if ui.button(if archived { "Restore" } else { "Archive" }).clicked() { act = Some(Req::act("projects.archive", json!({"id": id, "restore": archived}))); }
                    if icons::button(ui, Icon::Close, "Delete project", false, p, t).clicked() {
                        self.confirm = Some((format!("Delete project \"{}\"? Files on disk are not touched.", w::s(x, &["name"])), Req::act("projects.delete", json!({"id": id}))));
                    }
                }));
                ui.label(RichText::new("Folders").strong());
                let folders = w::arr(x, "folders");
                if folders.is_empty() { ui.label(RichText::new("No folders.").color(p.dim)); }
                for f in folders {
                    let path = w::s(f, &["path"]);
                    ui.add_enabled_ui(!busy, |ui| ui.horizontal(|ui| {
                        ui.label(path);
                        if f["is_primary"].as_bool() == Some(true) { ui.label(RichText::new("primary").color(p.dim)); }
                        else if icons::button(ui, Icon::Pin, "Make primary", false, p, t).clicked() { act = Some(Req::act("projects.set_primary", json!({"id": id, "path": path}))); }
                        if icons::button(ui, Icon::Chat, "New chat in this folder", false, p, t).clicked() { self.folder = path.to_string(); self.new_chat_in(cx, path); }
                        if icons::button(ui, Icon::Close, "Remove folder from project", false, p, t).clicked() { act = Some(Req::act("projects.remove_folder", json!({"id": id, "path": path}))); }
                    }));
                }
                if ui.add_enabled(!self.folder.trim().is_empty() && !busy, egui::Button::new("Add folder above")).clicked() {
                    act = Some(Req::act("projects.add_folder", json!({"id": id, "path": self.folder.trim()})));
                }
                ui.add_space(crate::theme::S2);
                ui.label(RichText::new("Chats").strong());
                let r = gw.load(&format!("proj:chats:{id}"), || Req::rpc("projects.project_sessions", json!({"project_id": id, "session_limit": 50})));
                if let Some(v) = w::loaded(ui, &r, p, t) {
                    let cs = chats(v);
                    if cs.is_empty() { ui.label(RichText::new("No chats in this project.").color(p.dim)); }
                    egui::ScrollArea::vertical().id_salt("proj_chats").max_height(200.0).show(ui, |ui| for (cid, title) in cs {
                        let known = cx.vm.rooms.iter().any(|r| r.id == cid);
                        if ui.add_enabled(known, egui::SelectableLabel::new(false, &title)).on_disabled_hover_text("Not in the loaded chat list").clicked() { cx.vm.select(&cid); }
                    });
                }
            });
        });
        if let Some(r) = act { self.run(gw, r); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn parent_and_chats() {
        assert_eq!(parent("/work/demo-app/"), "/work");
        assert_eq!(parent("/work"), "/");
        let p = Projects::default();
        let gw = Gw::fixed(p.demo().into_iter().collect::<HashMap<_, _>>());
        let v = gw.load("c", || Req::rpc("projects.project_sessions", json!({"project_id": "p_demo"}))).unwrap().unwrap();
        assert_eq!(chats(&v), vec![("r1".to_string(), "Build triage".to_string()), ("r2".into(), "Release prep".into())]);
        let l = gw.load("proj:list", || Req::rpc("projects.list", json!({}))).unwrap().unwrap();
        assert_eq!(w::arr(&l, "projects").len(), 3);
        assert_eq!(l["active_id"], "p_demo");
    }

    #[test]
    fn move_is_effectful_rpc_with_stored_id() {
        assert_eq!(move_req("s1", "/work/x", ""), Req::Rpc { method: "session.workspace.move".into(), params: json!({"session_key": "s1", "cwd": "/work/x"}), effectful: true });
        assert_eq!(move_req("s1", "/w", "release captain"), Req::act("session.workspace.move", json!({"session_key": "s1", "cwd": "/w", "profile": "release captain"})));
        assert_eq!(profile_of("profile=release+captain%2Fx"), "release captain/x");
        assert_eq!(profile_of("a=1&profile=qa"), "qa");
        assert_eq!(profile_of(""), "");
        assert_eq!(profile_of("profile=50%"), "50%", "a stray % is kept");
        let gw = Gw::fixed(Projects::default().demo().into_iter().collect::<HashMap<_, _>>());
        gw.run(ACT, move_req("demo-1", "/work/demo-app", ""));
        assert_eq!(gw.take(ACT).unwrap().unwrap()["cwd"], "/work/demo-app");
        assert!(gw.take(ACT).is_none(), "one-shot");
    }

    #[test]
    fn typed_name_is_kept_until_create_succeeds() {
        let mut vm = crate::vm::ViewModel::new(Box::new(crate::backend::FakeBackend::default()));
        let gw = Gw::fixed([("projects.create".to_string(), json!({"project": {"id": "p_new"}}))].into_iter().collect::<HashMap<_, _>>());
        let mut pg = Projects { name: "New app".into(), ..Projects::default() };
        let mut cx = Cx { vm: &mut vm, gw: &gw, p: &crate::theme::DARK, t: 0.0 };
        pg.run(&gw, Req::act("projects.delete", json!({"id": "p_x"})));
        pg.settle(&mut cx);
        assert_eq!(pg.name, "New app", "another action (here failing) leaves the typed name");
        pg.run(&gw, Req::act("projects.create", json!({"name": "New app"})));
        assert!(pg.created && !pg.moved);
        pg.settle(&mut cx);
        assert!(pg.name.is_empty(), "cleared once the project exists");
        pg.run(&gw, move_req("s1", "/w", ""));
        assert!(pg.moved, "a move flags the room refresh");
    }
}
