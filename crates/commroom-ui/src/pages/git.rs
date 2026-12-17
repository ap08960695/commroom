//! C5-C7 Git page: repo status, branches, worktrees (add/remove), changed files with a coloured unified diff,
//! stage/unstage, commit / push / create PR. Routes: `/api/git/*` (gateway `hermes_cli/web_routers/git.py`).
//! Every write is a REST POST; commit, push, PR, revert, branch switch and worktree removal ask first.
use super::{w, Cx, Gw, Page, Req};
use crate::icons::{self, Icon};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

/// Action results live under their own key, outside the `git:` data prefix that a success forgets.
const ACT: &str = "gitact";

#[derive(Default, Clone, Copy, PartialEq)]
enum Tab { #[default] Changes, Branches, Worktrees }

#[derive(Default)]
pub struct Git {
    repo: String,
    typed: String,
    tab: Tab,
    branch_scope: bool,
    file: Option<(String, bool)>,
    msg: String,
    push: bool,
    wt_name: String,
    wt_branch: String,
    wt_base: String,
    wt_force: bool,
    confirm: Option<(String, Req)>,
    note: String,
    /// The running action is a commit: only its success clears the typed message.
    committing: bool,
}

/// `/api/git/<route>?path=<repo>&k=v..`, encoded. Used by `ui`, `demo` and tests so keys never drift.
pub fn q(route: &str, repo: &str, extra: &[(&str, &str)]) -> String {
    let mut s = format!("/api/git/{route}?path={}", w::enc(repo));
    for (k, v) in extra { s += &format!("&{k}={}", w::enc(v)); }
    s
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Line { Head, Hunk, Add, Del, Ctx }

/// Classify unified-diff lines. Header lines (`diff`, `index`, `---`, `+++`, ...) count only before a file's first
/// hunk, so a removed line whose text starts with "--" is still a removal.
pub fn classify(diff: &str) -> Vec<(Line, &str)> {
    let mut in_hunk = false;
    diff.lines().map(|l| {
        let k = if l.starts_with("diff ") { in_hunk = false; Line::Head }
            else if l.starts_with("@@") { in_hunk = true; Line::Hunk }
            else if !in_hunk { Line::Head }
            else if l.starts_with('+') { Line::Add }
            else if l.starts_with('-') { Line::Del }
            else { Line::Ctx };
        (k, l)
    }).collect()
}

/// One-line status: "main  2 ahead  3 changed  +10 -2".
pub fn summary(st: &Value) -> String {
    let b = if st["detached"].as_bool() == Some(true) { "detached".to_string() } else { w::s(st, &["branch"]).to_string() };
    let n = |k| w::n(st, &[k]).unwrap_or(0.0) as i64;
    let mut out = b;
    if n("ahead") > 0 { out += &format!("  {} ahead", n("ahead")); }
    if n("behind") > 0 { out += &format!("  {} behind", n("behind")); }
    if n("changed") == 0 { out += "  clean"; } else { out += &format!("  {} changed  +{} -{}", n("changed"), n("added"), n("removed")); }
    if n("conflicted") > 0 { out += &format!("  {} conflicts", n("conflicted")); }
    out
}

/// Repo folders to pick from: `/api/chat/workspaces` repos + project folders + default cwd, de-duplicated.
pub fn roots(ws: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    let mut add = |label: &str, path: &str| {
        if !path.is_empty() && !out.iter().any(|(_, p)| p == path) {
            let l = if label.is_empty() { path.rsplit('/').next().unwrap_or(path) } else { label };
            out.push((l.to_string(), path.to_string()));
        }
    };
    for p in w::arr(ws, "projects") {
        for f in w::arr(p, "folders") { add(w::s(p, &["name"]), w::s(f, &["path"])); }
    }
    for r in w::arr(ws, "repos") { add(w::s(r, &["label"]), w::s(r, &["root"])); }
    add("", w::s(ws, &["default_cwd"]));
    out
}

/// Files a commit takes: the staged ones when any are staged, else all (the gateway runs `git add -A` then).
pub fn commit_count(files: &[Value]) -> usize {
    match files.iter().filter(|f| f["staged"].as_bool() == Some(true)).count() { 0 => files.len(), n => n }
}

pub fn commit_req(repo: &str, message: &str, push: bool) -> Req { Req::post("/api/git/review/commit", json!({"path": repo, "message": message.trim(), "push": push})) }
fn file_req(op: &str, repo: &str, file: Option<&str>) -> Req {
    let mut b = json!({"path": repo});
    if let Some(f) = file { b["file"] = json!(f); }
    Req::post(format!("/api/git/review/{op}"), b)
}

impl Git {
    fn ask(&mut self, text: String, r: Req) { self.confirm = Some((text, r)); }

    /// Switch repo: a pending confirm holds the old repo's request, so drop it with the old note.
    fn set_repo(&mut self, repo: String) {
        self.repo = repo;
        self.file = None;
        self.confirm = None;
        self.note.clear();
    }

    /// Start a confirmed action. Callers only offer this while no action runs (one shared result slot).
    fn start(&mut self, gw: &Gw, r: Req) {
        self.committing = matches!(&r, Req::Send { path, .. } if path == "/api/git/review/commit");
        gw.run(ACT, r);
    }

    /// Read a finished action: on success refetch everything, else keep the plain error.
    fn settle(&mut self, gw: &Gw) {
        let Some(r) = gw.take(ACT) else { return };
        match r {
            Ok(v) => {
                self.note = match w::s(&v, &["url"]) { "" => "Done.".into(), u => format!("Pull request: {u}") };
                if v.get("removed").is_some() || v.get("branch").is_some() { self.file = None; }
                if std::mem::take(&mut self.committing) { self.msg.clear(); }
                gw.forget("git:*");
            }
            Err(e) => { self.note = e; self.committing = false; }
        }
    }

    fn changes(&mut self, ui: &mut egui::Ui, cx: &mut Cx, branch: &str) {
        let (gw, p, t, repo) = (cx.gw, cx.p, cx.t, self.repo.clone());
        let busy = gw.busy(ACT);
        ui.horizontal(|ui| {
            if ui.selectable_label(!self.branch_scope, "Uncommitted").clicked() { self.branch_scope = false; self.file = None; }
            if ui.selectable_label(self.branch_scope, "Whole branch").clicked() { self.branch_scope = true; self.file = None; }
        });
        let scope = if self.branch_scope { "branch" } else { "uncommitted" };
        let r = gw.load(&format!("git:list:{repo}:{scope}"), || Req::get(q("review/list", &repo, &[("scope", scope)])));
        let Some(v) = w::loaded(ui, &r, p, t) else { return };
        let files = w::arr(v, "files");
        // Keep the selected file's staged flag in step with the list (a stage/unstage changes which diff is right).
        if let Some((sel, st)) = self.file.as_mut() {
            if let Some(f) = files.iter().find(|f| w::s(f, &["path"]) == sel.as_str()) { *st = f["staged"].as_bool() == Some(true); }
        }
        if files.is_empty() { ui.label(RichText::new("No changes.").color(p.dim)); }
        let mut run: Option<Req> = None;
        let mut ask: Option<(String, Req)> = None;
        egui::ScrollArea::vertical().id_salt("git_files").max_height(180.0).show(ui, |ui| {
            for f in files {
                let (path, staged) = (w::s(f, &["path"]), f["staged"].as_bool() == Some(true));
                ui.horizontal(|ui| {
                    if !self.branch_scope {
                        let mut on = staged;
                        if ui.add_enabled(!busy, egui::Checkbox::new(&mut on, "")).on_hover_text(if staged { "Unstage" } else { "Stage" }).changed() {
                            run = Some(file_req(if on { "stage" } else { "unstage" }, &repo, Some(path)));
                        }
                    }
                    ui.label(RichText::new(w::s(f, &["status"])).monospace().color(p.dim));
                    let sel = self.file.as_ref().is_some_and(|(x, _)| x == path);
                    if ui.selectable_label(sel, path).clicked() { self.file = Some((path.to_string(), staged)); }
                    ui.label(RichText::new(format!("+{}", w::n(f, &["added"]).unwrap_or(0.0))).color(p.done));
                    ui.label(RichText::new(format!("-{}", w::n(f, &["removed"]).unwrap_or(0.0))).color(p.blocked));
                    if !self.branch_scope && ui.add_enabled_ui(!busy, |ui| icons::button(ui, Icon::Close, "Discard changes", false, p, t)).inner.clicked() {
                        ask = Some((format!("Discard all changes to {path}?"), file_req("revert", &repo, Some(path))));
                    }
                });
            }
        });
        if !self.branch_scope && !files.is_empty() {
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy, egui::Button::new("Stage all")).clicked() { run = Some(file_req("stage", &repo, None)); }
                if ui.add_enabled(!busy, egui::Button::new("Unstage all")).clicked() { run = Some(file_req("unstage", &repo, None)); }
            });
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.msg).hint_text("Commit message").desired_width(320.0));
                ui.checkbox(&mut self.push, "Push");
                let ok = !self.msg.trim().is_empty() && !busy;
                if ui.add_enabled(ok, egui::Button::new("Commit")).clicked() {
                    let to = if branch.is_empty() { String::new() } else { format!(" on {branch}") };
                    ask = Some((format!("Commit {} file(s){to}{}?", commit_count(files), if self.push { " and push" } else { "" }), commit_req(&repo, &self.msg, self.push)));
                }
            });
        }
        if let Some(r) = run { self.start(gw, r); }
        if let Some((s, r)) = ask { self.ask(s, r); }
        if let Some((file, staged)) = self.file.clone() {
            ui.separator();
            ui.label(RichText::new(&file).strong());
            let st = if staged && !self.branch_scope { "true" } else { "false" };
            let r = gw.load(&format!("git:diff:{repo}:{scope}:{st}:{file}"), || Req::get(q("review/diff", &repo, &[("file", &file), ("scope", scope), ("staged", st)])));
            if let Some(v) = w::loaded(ui, &r, p, t) {
                let d = w::s(v, &["diff"]);
                if d.trim().is_empty() { ui.label(RichText::new("No diff for this file.").color(p.dim)); }
                egui::ScrollArea::both().id_salt("git_diff").max_height(320.0).auto_shrink([false, true]).show(ui, |ui| {
                    for (k, l) in classify(d) {
                        let c = match k { Line::Add => p.done, Line::Del => p.blocked, Line::Hunk => p.working, Line::Head => p.dim, Line::Ctx => p.text };
                        ui.label(RichText::new(l).monospace().size(crate::theme::T_SMALL).color(c));
                    }
                });
            }
        }
    }

    fn ship(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let (gw, p, t, repo) = (cx.gw, cx.p, cx.t, self.repo.clone());
        let r = gw.load(&format!("git:ship:{repo}"), || Req::get(q("review/ship-info", &repo, &[])));
        let busy = gw.busy(ACT);
        ui.horizontal(|ui| {
            if ui.add_enabled(!busy, egui::Button::new("Push")).clicked() { self.ask("Push this branch?".into(), Req::post("/api/git/review/push", json!({"path": repo}))); }
            match r {
                None => { let _ = w::loaded(ui, &None, p, t); }
                Some(Err(e)) => { ui.label(RichText::new(e).color(p.blocked)); }
                Some(Ok(v)) if v["ghReady"].as_bool() != Some(true) => { ui.label(RichText::new("GitHub CLI not signed in on the gateway").color(p.dim)); }
                Some(Ok(v)) => match v.get("pr").filter(|x| !x.is_null()) {
                    Some(pr) => { ui.hyperlink_to(format!("PR #{} {}", w::n(pr, &["number"]).unwrap_or(0.0), w::s(pr, &["state"]).to_lowercase()), w::s(pr, &["url"])); }
                    None => if ui.add_enabled(!busy, egui::Button::new("Create PR")).clicked() { self.ask("Push and open a pull request for this branch?".into(), Req::post("/api/git/review/create-pr", json!({"path": repo}))); },
                },
            }
        });
    }

    fn branches(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let (gw, p, t, repo) = (cx.gw, cx.p, cx.t, self.repo.clone());
        let r = gw.load(&format!("git:branches:{repo}"), || Req::get(q("branches", &repo, &[])));
        let Some(v) = w::loaded(ui, &r, p, t) else { return };
        let list = w::arr(v, "branches");
        let busy = gw.busy(ACT);
        if list.is_empty() { ui.label(RichText::new("No branches.").color(p.dim)); }
        let mut ask = None;
        egui::Grid::new("git_branches").striped(true).num_columns(3).show(ui, |ui| {
            for b in list {
                let name = w::s(b, &["name"]);
                ui.label(name);
                let mut tags = vec![];
                if b["isDefault"].as_bool() == Some(true) { tags.push("default"); }
                if b["checkedOut"].as_bool() == Some(true) { tags.push("checked out"); }
                if b["isRemote"].as_bool() == Some(true) { tags.push("remote"); }
                ui.label(RichText::new(tags.join(", ")).color(p.dim));
                if b["checkedOut"].as_bool() != Some(true) && b["isRemote"].as_bool() != Some(true) && ui.add_enabled(!busy, egui::Button::new("Switch").small()).clicked() {
                    ask = Some((format!("Switch this folder to {name}?"), Req::post("/api/git/branch/switch", json!({"path": repo, "branch": name}))));
                }
                ui.end_row();
            }
        });
        if let Some((s, r)) = ask { self.ask(s, r); }
    }

    fn worktrees(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let (gw, p, t, repo) = (cx.gw, cx.p, cx.t, self.repo.clone());
        let r = gw.load(&format!("git:wt:{repo}"), || Req::get(q("worktrees", &repo, &[])));
        let Some(v) = w::loaded(ui, &r, p, t) else { return };
        let list = w::arr(v, "worktrees");
        let busy = gw.busy(ACT);
        if list.is_empty() { ui.label(RichText::new("No worktrees.").color(p.dim)); }
        let mut ask = None;
        egui::Grid::new("git_wt").striped(true).num_columns(3).show(ui, |ui| {
            for x in list {
                let path = w::s(x, &["path"]);
                ui.label(path);
                let mut tags = vec![if x["detached"].as_bool() == Some(true) { "detached".to_string() } else { w::s(x, &["branch"]).to_string() }];
                if x["isMain"].as_bool() == Some(true) { tags.push("main".into()); }
                if x["locked"].as_bool() == Some(true) { tags.push("locked".into()); }
                ui.label(RichText::new(tags.join(", ")).color(p.dim));
                if x["isMain"].as_bool() != Some(true) && ui.add_enabled_ui(!busy, |ui| icons::button(ui, Icon::Close, "Remove worktree", false, p, t)).inner.clicked() {
                    let force = self.wt_force;
                    ask = Some((format!("Remove worktree {path}{}?", if force { " (force, drops changes)" } else { "" }),
                        Req::post("/api/git/worktree/remove", json!({"path": repo, "worktreePath": path, "force": force}))));
                }
                ui.end_row();
            }
        });
        ui.checkbox(&mut self.wt_force, "Force remove (even with changes)");
        ui.add_space(crate::theme::S2);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.wt_name).hint_text("Name").desired_width(120.0));
            ui.add(egui::TextEdit::singleline(&mut self.wt_branch).hint_text("Branch (optional)").desired_width(140.0));
            ui.add(egui::TextEdit::singleline(&mut self.wt_base).hint_text("From (optional)").desired_width(120.0));
            if ui.add_enabled_ui(!busy, |ui| icons::button(ui, Icon::Add, "Add worktree", false, p, t)).inner.clicked() {
                let mut b = json!({"path": repo});
                for (k, val) in [("name", &self.wt_name), ("branch", &self.wt_branch), ("base", &self.wt_base)] {
                    if !val.trim().is_empty() { b[k] = json!(val.trim()); }
                }
                self.start(gw, Req::post("/api/git/worktree/add", b));
            }
        });
        if let Some((s, r)) = ask { self.ask(s, r); }
    }
}

impl Page for Git {
    fn title(&self) -> &'static str { "Git" }
    fn icon(&self) -> Icon { Icon::Branch }

    fn demo(&self) -> Vec<(String, Value)> {
        let a = "/work/demo-app";
        let diff = "diff --git a/src/main.rs b/src/main.rs\nindex 1a2b3c4..5d6e7f8 100644\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1,5 +1,6 @@\n use std::io;\n-fn main() {\n-    println!(\"hello\");\n+fn main() -> io::Result<()> {\n+    println!(\"hello, demo\");\n+    Ok(())\n }\n";
        vec![
            ("/api/fs/default-cwd".into(), json!({"cwd": a, "branch": "feature/login"})),
            ("/api/chat/workspaces".into(), demo_workspaces()),
            (q("status", a, &[]), json!({"branch": "feature/login", "defaultBranch": "main", "detached": false, "ahead": 2, "behind": 0, "staged": 1, "unstaged": 1, "untracked": 1, "conflicted": 0, "changed": 3, "added": 24, "removed": 6, "files": []})),
            (q("status", "/work/notes", &[]), Value::Null),
            (q("review/list", a, &[("scope", "uncommitted")]), json!({"base": null, "files": [
                {"path": "src/main.rs", "added": 3, "removed": 2, "status": "M", "staged": true},
                {"path": "src/login.rs", "added": 18, "removed": 4, "status": "M", "staged": false},
                {"path": "docs/login.md", "added": 3, "removed": 0, "status": "?", "staged": false}]})),
            (q("review/list", a, &[("scope", "branch")]), json!({"base": "main", "files": [{"path": "src/login.rs", "added": 40, "removed": 9, "status": "M", "staged": false}]})),
            (q("review/diff", a, &[("file", "src/main.rs"), ("scope", "uncommitted"), ("staged", "true")]), json!({"diff": diff})),
            (q("branches", a, &[]), json!({"branches": [
                {"name": "feature/login", "checkedOut": true, "isDefault": false, "isRemote": false, "worktreePath": a},
                {"name": "main", "checkedOut": false, "isDefault": true, "isRemote": false, "worktreePath": null},
                {"name": "origin/fix/typo", "checkedOut": false, "isDefault": false, "isRemote": true, "worktreePath": null}]})),
            (q("worktrees", a, &[]), json!({"worktrees": [
                {"path": a, "branch": "feature/login", "isMain": true, "detached": false, "locked": false},
                {"path": "/work/demo-app/.worktrees/spike", "branch": "hermes/spike", "isMain": false, "detached": false, "locked": false}]})),
            (q("review/ship-info", a, &[]), json!({"ghReady": true, "pr": null})),
        ]
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let (gw, p, t) = (cx.gw, cx.p, cx.t);
        if w::header(ui, "Git", p, t) { gw.forget("git:*"); }
        self.settle(gw);
        if self.repo.is_empty() {
            let r = gw.load("git:cwd", || Req::get("/api/fs/default-cwd"));
            let Some(v) = w::loaded(ui, &r, p, t) else { return };
            self.repo = w::s(v, &["cwd"]).to_string();
            if self.repo.is_empty() { ui.label(RichText::new("The gateway has no working folder.").color(p.dim)); return; }
        }
        // Repo picker: known folders + a typed path.
        let ws = gw.load("git:ws", || Req::get("/api/chat/workspaces"));
        let list = match &ws { Some(Ok(v)) => roots(v), _ => vec![] };
        ui.horizontal(|ui| {
            let shown = list.iter().find(|(_, x)| *x == self.repo).map(|(l, _)| l.clone()).unwrap_or_else(|| self.repo.clone());
            egui::ComboBox::from_id_salt("git_repo").selected_text(shown).width(220.0).show_ui(ui, |ui| {
                for (l, x) in &list {
                    if ui.selectable_label(*x == self.repo, l).on_hover_text(x).clicked() { self.set_repo(x.clone()); }
                }
            });
            ui.add(egui::TextEdit::singleline(&mut self.typed).hint_text("Folder path").desired_width(240.0));
            if ui.add_enabled(!self.typed.trim().is_empty(), egui::Button::new("Open")).clicked() { self.set_repo(self.typed.trim().to_string()); }
        });
        let busy = gw.busy(ACT);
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
                if ui.add_enabled(!busy, egui::Button::new("Yes")).clicked() { self.start(gw, req); self.confirm = None; }
                if ui.button("No").clicked() { self.confirm = None; }
            });
        }
        let repo = self.repo.clone();
        let r = gw.load(&format!("git:status:{repo}"), || Req::get(q("status", &repo, &[])));
        let Some(st) = w::loaded(ui, &r, p, t) else { return };
        if st.is_null() { ui.label(RichText::new("Not a git repository. Pick another folder.").color(p.dim)); return; }
        ui.label(RichText::new(summary(st)).strong());
        self.ship(ui, cx);
        ui.add_space(crate::theme::S2);
        ui.horizontal(|ui| for (tab, l) in [(Tab::Changes, "Changes"), (Tab::Branches, "Branches"), (Tab::Worktrees, "Worktrees")] {
            if ui.selectable_label(self.tab == tab, l).clicked() { self.tab = tab; }
        });
        ui.separator();
        let branch = w::s(st, &["branch"]).to_string();
        match self.tab {
            Tab::Changes => self.changes(ui, cx, &branch),
            Tab::Branches => self.branches(ui, cx),
            Tab::Worktrees => self.worktrees(ui, cx),
        }
    }
}

/// Invented workspaces answer, shared with the projects page demo.
pub fn demo_workspaces() -> Value {
    json!({"projects": [{"id": "p_demo", "name": "Demo app", "folders": [{"path": "/work/demo-app", "is_primary": true}]}],
        "repos": [{"root": "/work/demo-app", "label": "demo-app", "sessions": 4}, {"root": "/work/notes", "label": "notes", "sessions": 1}],
        "default_cwd": "/work/demo-app", "home": "/work", "scan_enabled": false})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn diff_lines_are_classified() {
        let d = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@\n keep\n--- old dashes\n+new\ndiff --git a/y b/y\n--- a/y\n";
        let k: Vec<Line> = classify(d).into_iter().map(|(k, _)| k).collect();
        use Line::*;
        assert_eq!(k, vec![Head, Head, Head, Hunk, Ctx, Del, Add, Head, Head]);
    }

    #[test]
    fn status_summary_and_roots() {
        let st = json!({"branch": "main", "ahead": 1, "behind": 0, "changed": 2, "added": 5, "removed": 1});
        assert_eq!(summary(&st), "main  1 ahead  2 changed  +5 -1");
        assert_eq!(summary(&json!({"detached": true, "changed": 0})), "detached  clean");
        let r = roots(&demo_workspaces());
        assert_eq!(r, vec![("Demo app".to_string(), "/work/demo-app".to_string()), ("notes".into(), "/work/notes".into())]);
    }

    #[test]
    fn demo_keys_match_queries_and_actions_settle() {
        let g = Git::default();
        let gw = Gw::fixed(g.demo().into_iter().chain([("POST /api/git/review/commit".to_string(), json!({"ok": true}))]).collect::<HashMap<_, _>>());
        let st = gw.load("git:status", || Req::get(q("status", "/work/demo-app", &[]))).unwrap().unwrap();
        assert_eq!(summary(&st), "feature/login  2 ahead  3 changed  +24 -6");
        assert!(gw.load("n", || Req::get(q("status", "/work/notes", &[]))).unwrap().unwrap().is_null());
        // Commit: runs only through the action key; a success refetches the data keys.
        let mut g = Git::default();
        assert_eq!(commit_req("/r", " fix login ", true), Req::post("/api/git/review/commit", json!({"path": "/r", "message": "fix login", "push": true})));
        gw.run(ACT, commit_req("/work/demo-app", "fix", false));
        g.settle(&gw);
        assert_eq!(g.note, "Done.");
        assert!(gw.result("git:status").is_none(), "data refetched after a write");
        gw.run(ACT, Req::post("/api/git/review/push", json!({"path": "/r"})));
        g.settle(&gw);
        assert!(g.note.contains("no answer"), "error kept as plain text: {}", g.note);
    }

    #[test]
    fn only_a_commit_clears_the_typed_message() {
        let ok = json!({"ok": true});
        let gw = Gw::fixed([("POST /api/git/review/stage", ok.clone()), ("POST /api/git/review/commit", ok)].map(|(k, v)| (k.to_string(), v)).into_iter().collect::<HashMap<_, _>>());
        let mut g = Git { msg: "fix login".into(), ..Git::default() };
        g.start(&gw, file_req("stage", "/r", Some("a.rs")));
        g.settle(&gw);
        assert_eq!(g.msg, "fix login", "stage answers ok:true too; the message stays");
        g.start(&gw, file_req("unstage", "/r", None));
        g.settle(&gw);
        assert_eq!(g.msg, "fix login", "a failed action keeps the message");
        g.start(&gw, commit_req("/r", &g.msg.clone(), false));
        g.settle(&gw);
        assert!(g.msg.is_empty(), "a finished commit clears it");
    }

    #[test]
    fn switching_repo_drops_a_pending_confirm() {
        let mut g = Git { repo: "/a".into(), note: "Done.".into(), ..Git::default() };
        g.ask("Push this branch?".into(), Req::post("/api/git/review/push", json!({"path": "/a"})));
        g.set_repo("/b".into());
        assert!(g.confirm.is_none() && g.note.is_empty());
        assert_eq!(g.repo, "/b");
    }

    #[test]
    fn commit_count_follows_staged_files() {
        let f = |s: bool| json!({"path": "x", "staged": s});
        assert_eq!(commit_count(&[f(true), f(false), f(false)]), 1);
        assert_eq!(commit_count(&[f(false), f(false)]), 2);
        assert_eq!(commit_count(&[]), 0);
    }
}
