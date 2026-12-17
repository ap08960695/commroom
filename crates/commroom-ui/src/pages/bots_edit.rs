//! Bot editor (D6, D9, D10, H7, H19). Reads: `profiles.describe` (instructions, description), `profiles.workflow.get`
//! (role pairing + model + effort + revision), `/api/model/options?profile=`, `profiles.list` ui_meta (title, look).
//! Writes (RPC, never PUT): `profiles.configure` (instructions, description, ui_meta with per-key revision check),
//! `profiles.workflow.configure` (pairing + model + effort, revision fenced, expensive-model confirm),
//! `PATCH /api/profiles/{id}` (rename), `image.generate` + `profiles.set_asset` (portrait).
use super::{bots::{self, label, look, meta_of, took, SHAPES}, w, Cx, Req};
use crate::{backend::BotState, icons::{self, Icon}, roles::role_label};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

pub const FAMILIES: [(&str, &str); 5] = [("claude", "Claude"), ("gpt", "GPT"), ("agy", "AGY"), ("nim", "NIM"), ("web", "Web")];

#[derive(Default)]
pub struct Editor {
    pub name: String,
    title: String, title0: String, desc: String, soul: String, id_loaded: bool, save_meta: bool,
    role: String, mode: String, family: String, counterpart: String,
    provider: String, model: String, effort: String, revision: String, pair: String, efforts: Vec<String>, limit: String, wf_loaded: bool,
    /// (provider, model) the `efforts` list belongs to.
    efforts_for: (String, String),
    /// Model sent with the last workflow save, and the expensive-model warning tied to it.
    sent_model: Value,
    confirm: Option<(String, Value)>,
    shape: usize, hue: u64, look_loaded: bool,
    new_name: String, rename_ask: bool,
    prompt: String,
    msg: String,
}

/// `ui_meta` update that sets the bot title while keeping the other `hermes-bots` fields, plus its expected revision.
pub fn title_meta(row: Option<&Value>, title: &str) -> (Value, Value) {
    let mut hb = row.and_then(|r| r["ui_meta"]["hermes-bots"].as_object().cloned()).unwrap_or_default();
    if title.trim().is_empty() { hb.remove("title"); } else { hb.insert("title".into(), json!(title.trim())); }
    let rev = row.and_then(|r| r["ui_meta_revisions"]["hermes-bots"].as_u64()).unwrap_or(0);
    (json!({"hermes-bots": hb}), json!({"hermes-bots": rev}))
}

/// `profiles.configure` answers `ok` even when a section failed: check each one we sent.
pub fn not_saved(v: &Value, sections: &[&str]) -> Option<String> {
    let a = &v["applied"];
    if a["ui_meta_conflicts"].as_object().is_some_and(|c| !c.is_empty()) { return Some("Changed elsewhere. Reload and try again.".into()); }
    let bad: Vec<&str> = sections.iter().filter(|s| a[**s].as_bool() != Some(true))
        .map(|s| match *s { "soul" => "instructions", "ui_meta" => "title/look", o => o }).collect();
    (!bad.is_empty()).then(|| format!("Not saved: {}.", bad.join(", ")))
}

pub fn effort_label(e: &str) -> String {
    match e { "" => "Default".into(), "xhigh" => "Extra high".into(), e => role_label(e) }
}

impl Editor {
    pub fn new(name: &str) -> Self { Editor { name: name.into(), new_name: name.into(), ..Default::default() } }
    fn key(&self, k: &str) -> String { format!("bots:{k}:{}", self.name) }

    /// Fill the pairing/model form from a `profiles.workflow.get` / `.configure` snapshot.
    pub fn fill_wf(&mut self, v: &Value) {
        let wf = &v["workflow"];
        self.role = w::s(wf, &["role"]).into();
        self.mode = match w::s(wf, &["mode"]) { "" => "think".into(), m => m.into() };
        self.family = match w::s(wf, &["family"]) { "" => "claude".into(), f => f.into() };
        self.counterpart = w::s(wf, &["counterpart"]).into();
        let m = &v["model"];
        self.provider = w::s(m, &["provider"]).into();
        self.model = w::s(m, &["model"]).into();
        self.effort = w::s(m, &["requested_effort", "effort"]).into();
        self.efforts = w::arr(m, "supported_efforts").iter().filter_map(Value::as_str).map(String::from).collect();
        self.limit = w::s(m, &["effort_limit"]).into();
        self.efforts_for = (self.provider.clone(), self.model.clone());
        self.revision = w::s(v, &["revision"]).into();
        self.pair = w::s(v, &["pair_status"]).into();
        self.wf_loaded = true;
    }

    /// `profiles.workflow.configure` params. Empty role = no pairing (clears it).
    pub fn wf_body(&self, confirm: bool) -> Value {
        let workflow = if self.role.trim().is_empty() { json!({}) } else {
            json!({"role": self.role.trim(), "mode": self.mode, "family": self.family, "counterpart": self.counterpart})
        };
        let mut b = json!({"name": self.name, "workflow": workflow, "expected_revision": self.revision});
        if !self.provider.is_empty() && !self.model.is_empty() {
            b["model"] = json!({"provider": self.provider, "model": self.model, "effort": self.effort});
        }
        if confirm { b["confirm"] = json!(true); }
        b
    }

    /// The expensive-model warning, only while the form still holds the model it was given for.
    pub fn confirm_msg(&self) -> Option<&str> {
        self.confirm.as_ref().filter(|(_, m)| *m == self.wf_body(false)["model"]).map(|(c, _)| c.as_str())
    }

    /// Effort levels are known only for the route last loaded from the gateway.
    fn efforts_known(&self) -> bool { self.efforts_for == (self.provider.clone(), self.model.clone()) }

    /// `profiles.configure` params for Save identity. Title untouched: `ui_meta` is left out.
    fn id_body(&mut self, mrow: Option<&Value>) -> Value {
        let mut b = json!({"name": self.name, "soul": self.soul, "description": self.desc.trim()});
        self.save_meta = self.title.trim() != self.title0.trim();
        if self.save_meta {
            let (ui_meta, revs) = title_meta(mrow, &self.title);
            b["ui_meta"] = ui_meta; b["ui_meta_expected_revisions"] = revs;
        }
        b
    }

    fn send_wf(&mut self, gw: &super::Gw, confirm: bool) {
        let b = self.wf_body(confirm);
        self.sent_model = b["model"].clone();
        gw.run(&self.key("act:wf"), Req::act("profiles.workflow.configure", b));
    }

    fn results(&mut self, cx: &mut Cx) {
        let gw = cx.gw;
        if let Some(v) = took(gw, &self.key("act:save"), &mut self.msg) {
            let secs: &[&str] = if self.save_meta { &["soul", "description", "ui_meta"] } else { &["soul", "description"] };
            match not_saved(&v, secs) {
                Some(m) => self.msg = m, // keep what the user typed
                None => { self.msg = "Saved.".into(); self.id_loaded = false; }
            }
            gw.forget(bots::LIST); gw.forget(bots::META); gw.forget(&self.key("desc"));
        }
        if let Some(v) = took(gw, &self.key("act:look"), &mut self.msg) {
            self.msg = not_saved(&v, &["ui_meta"]).unwrap_or_else(|| "Look saved.".into());
            gw.forget(bots::META);
        }
        if let Some(v) = took(gw, &self.key("act:wf"), &mut self.msg) {
            if v["confirm_required"].as_bool() == Some(true) {
                let m = match w::s(&v, &["confirm_message"]) { "" => "This model may be expensive. Use it anyway?".into(), m => m.to_string() };
                self.confirm = Some((m, self.sent_model.clone()));
            } else {
                self.confirm = None;
                self.fill_wf(&v);
                self.msg = "Model and role saved.".into();
                gw.forget(bots::LIST); gw.forget(&self.key("wf"));
            }
        }
        // Revision fence: someone else saved this profile's config. Reload the form.
        if self.msg.contains("configuration changed") { gw.forget(&self.key("wf")); self.wf_loaded = false; self.msg = "Changed elsewhere. Reloaded; check and save again.".into(); }
        if let Some(v) = took(gw, &self.key("act:rename"), &mut self.msg) {
            let n = w::s(&v, &["name"]).to_string();
            bots::forget_data(gw);
            if !n.is_empty() { *self = Editor::new(&n); }
            self.msg = "Renamed.".into();
        }
        // Action keys carry the bot id, so a late result only ever lands in that bot's editor.
        if let Some(v) = took(gw, &self.key("act:img"), &mut self.msg) {
            match (v["available"].as_bool(), w::s(&v, &["image_data"])) {
                (Some(false), _) => self.msg = "Image generation is not set up on this gateway.".into(),
                (_, d) if !d.is_empty() => { gw.run(&self.key("act:asset"), Req::act("profiles.set_asset", json!({"name": self.name, "asset": "avatar", "data": d}))); self.msg = "Saving portrait…".into(); }
                _ => self.msg = match w::s(&v, &["error"]) { "" => "No image came back.".into(), e => format!("Portrait failed: {}", e.chars().take(120).collect::<String>()) },
            }
        }
        if took(gw, &self.key("act:asset"), &mut self.msg).is_some() { self.msg = "Portrait saved.".into(); gw.forget(bots::META); }
    }

    /// Returns false when the editor should close.
    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) -> bool {
        self.results(cx);
        let gw = cx.gw;
        let name = self.name.clone();
        let list = gw.load(bots::LIST, bots::list_req);
        let meta = gw.load(bots::META, bots::meta_req);
        // Title source settled (loaded or failed): only then fill the form, so a slow list never reads as "no title".
        let title_ready = list.is_some() && meta.is_some();
        let (list, meta) = (list.and_then(Result::ok), meta.and_then(Result::ok));
        let rows: Vec<Value> = list.as_deref().map(|l| w::arr(l, "profiles").to_vec()).unwrap_or_default();
        let row = rows.iter().find(|p| w::s(p, &["name"]) == name).cloned().unwrap_or_else(|| json!({"name": name}));
        let mrow = meta_of(meta.as_deref(), &name).cloned();
        let lbl = label(&row);
        let pal = cx.p;
        let mut open = true;
        ui.horizontal(|ui| {
            if icons::button(ui, Icon::Back, "Back to bots", false, pal, cx.t).clicked() { open = false; }
            bots::draw_look(ui, (SHAPES[self.shape % 5], self.hue), bots::state(&cx.vm.bots, &name).unwrap_or(BotState::Idle), cx.t, 32.0);
            ui.label(RichText::new(&lbl).size(crate::theme::T_TITLE).strong().color(pal.text));
            if mrow.as_ref().is_some_and(|m| m["has_avatar"].as_bool() == Some(true)) { ui.label(RichText::new("Portrait set").size(crate::theme::T_SMALL).color(pal.dim)); }
        });
        if !self.msg.is_empty() { ui.label(RichText::new(&self.msg).color(pal.dim)); }
        if !self.look_loaded && meta.is_some() {
            let (s, h) = look(mrow.as_ref(), &lbl);
            self.shape = SHAPES.iter().position(|x| *x == s).unwrap_or(0);
            self.hue = h;
            self.look_loaded = true;
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // Identity and instructions.
            ui.label(RichText::new("Identity").strong());
            let d = gw.load(&self.key("desc"), || Req::rpc("profiles.describe", json!({"name": name})));
            if let Some(v) = w::loaded(ui, &d, pal, cx.t) {
                if !self.id_loaded && title_ready {
                    self.desc = w::s(v, &["description"]).into();
                    self.soul = w::s(v, &["soul"]).into();
                    self.title = mrow.as_ref().map(|m| w::s(&m["ui_meta"]["hermes-bots"], &["title"]).to_string()).filter(|t| !t.is_empty()).unwrap_or_else(|| w::s(&row, &["bot_title"]).into());
                    self.title0 = self.title.clone();
                    self.id_loaded = true;
                }
                egui::Grid::new("bot_id").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                    ui.label("Title"); ui.add(egui::TextEdit::singleline(&mut self.title).hint_text(role_label(&name)).desired_width(260.0)); ui.end_row();
                    ui.label("Role"); ui.add(egui::TextEdit::singleline(&mut self.desc).hint_text("What this bot does").desired_width(420.0)); ui.end_row();
                    ui.label("Instructions"); ui.add(egui::TextEdit::multiline(&mut self.soul).desired_rows(5).desired_width(420.0)); ui.end_row();
                });
                if ui.add_enabled(self.id_loaded && !gw.busy(&self.key("act:save")), egui::Button::new("Save identity")).clicked() {
                    let b = self.id_body(mrow.as_ref());
                    gw.run(&self.key("act:save"), Req::act("profiles.configure", b));
                }
            }
            ui.separator();

            // Model, effort and role pairing.
            ui.label(RichText::new("Model and role").strong());
            let wf = gw.load(&self.key("wf"), || Req::rpc("profiles.workflow.get", json!({"name": name})));
            let opts = gw.load(&self.key("opts"), || Req::get(format!("/api/model/options?profile={}", w::enc(&name)))).and_then(Result::ok);
            if let Some(v) = w::loaded(ui, &wf, pal, cx.t) {
                if !self.wf_loaded { self.fill_wf(v); }
                let provs: Vec<Value> = opts.as_deref().map(|o| w::arr(o, "providers").iter().filter(|p| p["authenticated"].as_bool() != Some(false) || p["is_current"].as_bool() == Some(true)).cloned().collect()).unwrap_or_default();
                egui::Grid::new("bot_model").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                    ui.label("Provider");
                    let pname = provs.iter().find(|p| w::s(p, &["slug"]) == self.provider).map_or_else(|| if self.provider.is_empty() { "None".into() } else { role_label(&self.provider) }, |p| w::s(p, &["name"]).to_string());
                    egui::ComboBox::from_id_salt("bot_prov").selected_text(pname).show_ui(ui, |ui| {
                        for p in &provs {
                            let slug = w::s(p, &["slug"]).to_string();
                            if ui.selectable_label(self.provider == slug, w::s(p, &["name"])).clicked() && self.provider != slug {
                                self.model = w::arr(p, "models").first().and_then(Value::as_str).unwrap_or("").into();
                                self.provider = slug;
                                self.effort.clear(); // levels belong to the old route
                            }
                        }
                    });
                    ui.end_row();
                    ui.label("Model");
                    egui::ComboBox::from_id_salt("bot_model").selected_text(if self.model.is_empty() { "None" } else { &self.model }).show_ui(ui, |ui| {
                        if let Some(p) = provs.iter().find(|p| w::s(p, &["slug"]) == self.provider) {
                            for m in w::arr(p, "models").iter().filter_map(Value::as_str) {
                                if ui.selectable_label(self.model == m, m).clicked() && self.model != m { self.model = m.into(); self.effort.clear(); }
                            }
                        }
                    });
                    ui.end_row();
                    if !self.efforts_known() {
                        ui.label("Effort");
                        ui.label(RichText::new("Save the model, then pick an effort.").size(crate::theme::T_SMALL).color(pal.dim));
                        ui.end_row();
                    } else if !self.efforts.is_empty() {
                        ui.label("Effort");
                        ui.horizontal(|ui| {
                            // No "Default" entry: the gateway cannot clear a saved effort (empty effort is ignored).
                            egui::ComboBox::from_id_salt("bot_effort").selected_text(effort_label(&self.effort)).show_ui(ui, |ui| {
                                for e in self.efforts.clone() { let l = effort_label(&e); ui.selectable_value(&mut self.effort, e, l); }
                            });
                            if !self.limit.is_empty() { ui.label(RichText::new(format!("max {}", effort_label(&self.limit))).size(crate::theme::T_SMALL).color(pal.dim)); }
                        });
                        ui.end_row();
                    }
                    ui.label("Pair role"); ui.add(egui::TextEdit::singleline(&mut self.role).hint_text("e.g. release (empty = none)").desired_width(200.0)); ui.end_row();
                    if !self.role.trim().is_empty() {
                        ui.label("Mode");
                        ui.horizontal(|ui| { ui.selectable_value(&mut self.mode, "think".into(), "Think"); ui.selectable_value(&mut self.mode, "action".into(), "Act"); });
                        ui.end_row();
                        ui.label("Family");
                        ui.horizontal(|ui| for (k, l) in FAMILIES { ui.selectable_value(&mut self.family, k.into(), l); });
                        ui.end_row();
                        ui.label("Counterpart");
                        let cl = rows.iter().find(|p| w::s(p, &["name"]) == self.counterpart).map_or_else(|| "None".into(), label);
                        egui::ComboBox::from_id_salt("bot_cp").selected_text(cl).show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.counterpart, String::new(), "None");
                            for p in rows.iter().filter(|p| w::s(p, &["name"]) != name) { ui.selectable_value(&mut self.counterpart, w::s(p, &["name"]).to_string(), label(p)); }
                        });
                        ui.end_row();
                    }
                    ui.label("Pair");
                    ui.label(RichText::new(match self.pair.as_str() { "linked" => "Paired", "one_way" => "One-way", "incompatible" => "Mismatch", "missing" => "Counterpart missing", "invalid" => "Invalid", _ => "Not paired" }).color(pal.dim));
                    ui.end_row();
                });
                let valid_role = self.role.trim().is_empty() || (self.role.trim().bytes().next().is_some_and(|b| b.is_ascii_lowercase()) && self.role.trim().bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'));
                if !valid_role { ui.label(RichText::new("Pair role: lowercase letters, digits and -.").color(pal.blocked).size(crate::theme::T_SMALL)); }
                ui.horizontal(|ui| {
                    let busy = gw.busy(&self.key("act:wf"));
                    if ui.add_enabled(valid_role && !busy, egui::Button::new("Save model and role")).clicked() { self.send_wf(gw, false); }
                    if let Some(c) = self.confirm_msg().map(String::from) {
                        ui.label(RichText::new(c).color(pal.blocked));
                        if ui.add_enabled(valid_role && !busy, egui::Button::new("Use it")).clicked() { self.send_wf(gw, true); }
                    }
                });
            }
            ui.separator();

            // Look: origami shape + colour (ui_meta.commroom), generated portrait.
            ui.label(RichText::new("Look").strong());
            ui.horizontal(|ui| {
                for (i, s) in SHAPES.iter().enumerate() {
                    if bots::draw_look(ui, (*s, self.hue), BotState::Idle, 0.0, if i == self.shape { 34.0 } else { 26.0 }).on_hover_text("Shape").clicked() { self.shape = i; }
                }
                ui.add_space(crate::theme::S3);
                for h in 0..8u64 {
                    let (rect, r) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
                    ui.painter().circle_filled(rect.center(), if h == self.hue { 9.0 } else { 6.5 }, crate::avatar::colour(h));
                    if r.on_hover_text("Colour").clicked() { self.hue = h; }
                }
                if ui.add_enabled(!gw.busy(&self.key("act:look")), egui::Button::new("Save look")).clicked() {
                    let rev = mrow.as_ref().and_then(|m| m["ui_meta_revisions"]["commroom"].as_u64()).unwrap_or(0);
                    gw.run(&self.key("act:look"), Req::act("profiles.configure", json!({"name": name, "ui_meta": {"commroom": {"shape": self.shape, "hue": self.hue}}, "ui_meta_expected_revisions": {"commroom": rev}})));
                }
            });
            let ov = gw.load(&self.key("overlay"), || Req::get(format!("/api/profiles/{}/desktop-overlay", w::enc(&name)))).and_then(Result::ok);
            if ov.is_some_and(|o| o["exists"].as_bool() == Some(true)) { ui.label(RichText::new("Has an imported desktop look.").size(crate::theme::T_SMALL).color(pal.dim)); }
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.prompt).hint_text(format!("Portrait: e.g. friendly paper robot, {lbl}")).desired_width(320.0));
                let busy = gw.busy(&self.key("act:img")) || gw.busy(&self.key("act:asset"));
                if busy { let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover()); icons::paint(ui.painter(), rect, Icon::Spinner, pal.dim, cx.t); }
                if ui.add_enabled(!busy && !self.prompt.trim().is_empty(), egui::Button::new("Generate portrait")).clicked() {
                    gw.run(&self.key("act:img"), Req::act("image.generate", json!({"prompt": self.prompt.trim(), "aspect_ratio": "square", "max_bytes": 2_000_000})));
                }
            });
            ui.separator();

            // Id rename (moves the profile folder and stops its gateway).
            ui.horizontal(|ui| {
                ui.label(RichText::new("Id").strong());
                ui.add(egui::TextEdit::singleline(&mut self.new_name).desired_width(200.0));
                let new = self.new_name.trim().to_string();
                let err = if new == name { None } else { bots::check_name(&new).err() };
                if let Some(e) = err { ui.label(RichText::new(e).color(pal.blocked).size(crate::theme::T_SMALL)); }
                if !self.rename_ask && ui.add_enabled(err.is_none() && new != name, egui::Button::new("Rename")).clicked() { self.rename_ask = true; }
                if self.rename_ask {
                    ui.label(RichText::new("Renaming stops its gateway. Continue?").color(pal.blocked));
                    if ui.add_enabled(!gw.busy(&self.key("act:rename")), egui::Button::new("Rename")).clicked() {
                        gw.run(&self.key("act:rename"), Req::patch(format!("/api/profiles/{}", w::enc(&name)), json!({"new_name": new})));
                        self.rename_ask = false;
                    }
                    if ui.button("Cancel").clicked() { self.rename_ask = false; }
                }
            });
        });
        open
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::{bots::Bots, Gw, Page};
    use std::collections::HashMap;

    #[test]
    fn title_merge_keeps_other_fields() {
        let row = json!({"ui_meta": {"hermes-bots": {"title": "Old", "pinned": true}}, "ui_meta_revisions": {"hermes-bots": 3}});
        let (m, r) = title_meta(Some(&row), " Market Scout ");
        assert_eq!(m, json!({"hermes-bots": {"title": "Market Scout", "pinned": true}}));
        assert_eq!(r, json!({"hermes-bots": 3}));
        let (m, r) = title_meta(None, "");
        assert_eq!((m, r), (json!({"hermes-bots": {}}), json!({"hermes-bots": 0})));
    }

    #[test]
    fn applied_sections_are_checked() {
        let ok = json!({"ok": true, "applied": {"soul": true, "description": true, "ui_meta": true}});
        assert_eq!(not_saved(&ok, &["soul", "description", "ui_meta"]), None);
        let partial = json!({"ok": true, "applied": {"soul": true, "description": true, "ui_meta": false}});
        assert_eq!(not_saved(&partial, &["soul", "description", "ui_meta"]).unwrap(), "Not saved: title/look.");
        let conflict = json!({"ok": true, "applied": {"ui_meta": false, "ui_meta_conflicts": {"commroom": {"expected": 1, "actual": 2}}}});
        assert!(not_saved(&conflict, &["ui_meta"]).unwrap().starts_with("Changed elsewhere"));
    }

    #[test]
    fn workflow_round_trip_with_confirm() {
        let demo: HashMap<String, Value> = Bots::default().demo().into_iter().collect();
        let gw = Gw::fixed(demo.clone());
        let mut ed = Editor::new("release");
        let v = gw.load("bots:wf:release", || Req::rpc("profiles.workflow.get", json!({"name": "release"}))).unwrap().unwrap();
        ed.fill_wf(&v);
        assert_eq!((ed.role.as_str(), ed.mode.as_str(), ed.family.as_str(), ed.effort.as_str(), ed.revision.as_str()), ("release", "think", "claude", "medium", "r1"));
        assert_eq!(ed.efforts, ["low", "medium", "high", "xhigh"]);
        ed.effort = "high".into();
        let b = ed.wf_body(false);
        assert_eq!(b["model"], json!({"provider": "anthropic", "model": "claude-sonnet-5-5", "effort": "high"}));
        assert_eq!(b["expected_revision"], "r1");
        assert!(b.get("confirm").is_none());
        assert_eq!(ed.wf_body(true)["confirm"], true);
        ed.role.clear();
        assert_eq!(ed.wf_body(false)["workflow"], json!({}), "empty role clears pairing");
        // Expensive model: first answer asks to confirm, nothing saved.
        let mut answers = demo;
        answers.insert("profiles.workflow.configure".into(), json!({"confirm_required": true, "confirm_message": "Costs more", "revision": "r1"}));
        let gw = Gw::fixed(answers);
        ed.send_wf(&gw, false);
        let ctx = egui::Context::default();
        let mut vm = crate::vm::ViewModel::new(Box::new(crate::backend::FakeBackend::default()));
        let _ = ctx.run(Default::default(), |ctx| { egui::CentralPanel::default().show(ctx, |ui| {
            let mut cx = Cx { vm: &mut vm, gw: &gw, p: &crate::theme::DARK, t: 0.0 };
            assert!(ed.ui(ui, &mut cx));
        }); });
        assert_eq!(ed.confirm_msg(), Some("Costs more"));
        // Another model picked: the old warning must not confirm it.
        ed.model = "claude-opus-5-5".into();
        assert_eq!(ed.confirm_msg(), None);
        assert!(!ed.efforts_known(), "effort levels belong to the loaded route");
        ed.model = "claude-sonnet-5-5".into();
        assert_eq!(ed.confirm_msg(), Some("Costs more"));
    }

    fn frame(ed: &mut Editor, gw: &Gw) {
        let ctx = egui::Context::default();
        let mut vm = crate::vm::ViewModel::new(Box::new(crate::backend::FakeBackend::default()));
        let _ = ctx.run(Default::default(), |ctx| { egui::CentralPanel::default().show(ctx, |ui| {
            let mut cx = Cx { vm: &mut vm, gw, p: &crate::theme::DARK, t: 0.0 };
            ed.ui(ui, &mut cx);
        }); });
    }

    #[test]
    fn late_result_stays_with_its_bot() {
        let gw = Gw::fixed(Bots::default().demo().into_iter().collect());
        let a = Editor::new("builder");
        gw.run(&a.key("act:img"), Req::act("image.generate", json!({"prompt": "x"})));
        gw.run(&a.key("act:rename"), Req::patch("/api/profiles/builder", json!({"new_name": "builder-2"})));
        let mut b = Editor::new("release");
        frame(&mut b, &gw);
        assert_eq!(b.name, "release", "no jump to another bot's rename");
        assert!(!gw.busy("bots:act:asset:release") && gw.result("bots:act:asset:release").is_none(), "no portrait for B");
        assert!(gw.result("bots:act:img:builder").is_some(), "A's result waits for A");
    }

    #[test]
    fn title_kept_when_untouched_and_until_sources_settle() {
        let gw = Gw::fixed(Bots::default().demo().into_iter().collect());
        let mut ed = Editor::new("research");
        frame(&mut ed, &gw);
        assert_eq!(ed.title, "Market Scout");
        ed.soul = "New soul".into();
        let b = ed.id_body(None);
        assert!(b.get("ui_meta").is_none(), "title untouched: ui_meta not sent");
        // Save answer with no ui_meta section still reads as saved.
        let mut ans: HashMap<String, Value> = Bots::default().demo().into_iter().collect();
        ans.insert("profiles.configure".into(), json!({"ok": true, "applied": {"soul": true, "description": true}}));
        let gw = Gw::fixed(ans);
        gw.run(&ed.key("act:save"), Req::act("profiles.configure", b));
        frame(&mut ed, &gw);
        assert_eq!(ed.msg, "Saved.");
        ed.title = "Scout".into();
        assert_eq!(ed.id_body(None)["ui_meta"], json!({"hermes-bots": {"title": "Scout"}}));
        // describe answers, list and meta still loading: the form waits instead of reading an empty title.
        let ans: HashMap<String, Value> = Bots::default().demo().into_iter().collect();
        let exec: crate::pages::Exec = std::sync::Arc::new(move |r: Req| {
            let k = match &r { Req::Get(p) => p.clone(), Req::Rpc { method, .. } => method.clone(), Req::Send { method, path, .. } => format!("{method} {path}") };
            let v = ans.get(&k).cloned().ok_or_else(|| format!("no answer for {k}"));
            if k == "/api/profiles" || k == "profiles.list" { Box::pin(std::future::pending()) } else { Box::pin(async move { v }) }
        });
        let poll_once: crate::pages::Spawn = std::sync::Arc::new(|mut f| {
            let _ = f.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop()));
        });
        let gw = Gw::new(Some(exec), poll_once);
        let mut ed = Editor::new("research");
        frame(&mut ed, &gw);
        assert!(gw.result("bots:desc:research").is_some() && gw.busy(bots::META));
        assert!(!ed.id_loaded && ed.title.is_empty(), "no fill, Save stays off");
    }

    #[test]
    fn portrait_chain_and_effort_labels() {
        let gw = Gw::fixed(Bots::default().demo().into_iter().collect());
        let mut ed = Editor::new("builder");
        gw.run(&ed.key("act:img"), Req::act("image.generate", json!({"prompt": "x"})));
        let ctx = egui::Context::default();
        let mut vm = crate::vm::ViewModel::new(Box::new(crate::backend::FakeBackend::default()));
        for _ in 0..2 {
            let _ = ctx.run(Default::default(), |ctx| { egui::CentralPanel::default().show(ctx, |ui| {
                let mut cx = Cx { vm: &mut vm, gw: &gw, p: &crate::theme::DARK, t: 0.0 };
                ed.ui(ui, &mut cx);
            }); });
        }
        assert_eq!(ed.msg, "Portrait saved.");
        assert_eq!(ed.soul, "You build and package the app. Report what changed.");
        assert_eq!((ed.shape, ed.hue), (4, 2), "look from ui_meta");
        assert_eq!([effort_label(""), effort_label("xhigh"), effort_label("low")], ["Default", "Extra high", "Low"]);
    }
}
