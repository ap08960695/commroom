//! Bots page (D1-D7, D9, D10, H7, H10, H19). A bot is a gateway profile (`/api/profiles`). Cards with the origami
//! avatar, readable role, live state, search + provider group filter; create, delete (confirmed), "use for new chats"
//! (`/api/profiles/active`). The editor (identity, instructions, model, effort, role pairing, look) is `bots_edit`.
//! Writes never use PUT: the core REST sender maps unknown methods to DELETE, so PUT-only routes go through RPC.
use super::{bots_edit::Editor, w, Cx, Gw, Page, Req};
use crate::{avatar::{self, Shape}, backend::{Bot, BotState}, icons::{self, Icon}, roles::role_label, vm::Screen};
use eframe::egui::{self, RichText, Vec2};
use serde_json::{json, Value};

pub const LIST: &str = "bots:list";
const CARD_W: f32 = 240.0;
pub const ACTIVE: &str = "bots:active";
/// `profiles.list` (RPC): `ui_meta`, its revisions and `has_avatar` per profile. Optional: cards work without it.
pub const META: &str = "bots:meta";

pub fn list_req() -> Req { Req::get("/api/profiles") }
pub fn meta_req() -> Req { Req::rpc("profiles.list", json!({})) }

/// Readable name: bot title > display name > role label of the id. The raw id is never shown.
pub fn label(p: &Value) -> String {
    let t = w::s(p, &["bot_title"]).trim();
    if !t.is_empty() { return t.into(); }
    let d = w::s(p, &["display_name"]);
    role_label(if d.trim().is_empty() { w::s(p, &["name"]) } else { d })
}

/// Group = model provider ("Anthropic", "Openai Codex", "No model").
pub fn group(p: &Value) -> String {
    match w::s(p, &["provider"]).trim() { "" => "No model".into(), s => role_label(s) }
}

/// Distinct groups with counts, most bots first.
pub fn groups(list: &[Value]) -> Vec<(String, usize)> {
    let mut g: Vec<(String, usize)> = vec![];
    for p in list {
        let k = group(p);
        match g.iter_mut().find(|(n, _)| *n == k) { Some(e) => e.1 += 1, None => g.push((k, 1)) }
    }
    g.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    g
}

/// Search (label, id, description, model; case-insensitive) and group filter ("" = all). Default bot first, then by label.
pub fn visible<'a>(list: &'a [Value], q: &str, grp: &str) -> Vec<&'a Value> {
    let q = q.trim().to_lowercase();
    let mut v: Vec<&Value> = list.iter().filter(|p| {
        (grp.is_empty() || group(p) == grp)
            && (q.is_empty() || [label(p).as_str(), w::s(p, &["name"]), w::s(p, &["description"]), w::s(p, &["model"])]
                .iter().any(|s| s.to_lowercase().contains(&q)))
    }).collect();
    v.sort_by_key(|p| (!p["is_default"].as_bool().unwrap_or(false), label(p).to_lowercase()));
    v
}

/// Live state from the room list, if this bot has a chat. Rooms carry the role label of the profile id
/// (not the title), so match on `role_label(id)`.
pub fn state(bots: &[Bot], name: &str) -> Option<BotState> {
    let key = role_label(name);
    bots.iter().find(|b| role_label(&b.role) == key).map(|b| b.state)
}

/// Profile id rule of the gateway: `[a-z0-9][a-z0-9_-]{0,63}`, not reserved.
pub fn check_name(n: &str) -> Result<(), &'static str> {
    let ok = n.len() <= 64 && n.bytes().next().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if !ok { return Err("Use lowercase letters, digits, - or _ (max 64)."); }
    if ["hermes", "default", "test", "tmp", "root", "sudo"].contains(&n) { return Err("That name is reserved."); }
    Ok(())
}

/// `profiles.list` row for `name`.
pub fn meta_of<'a>(meta: Option<&'a Value>, name: &str) -> Option<&'a Value> {
    meta.and_then(|m| w::arr(m, "profiles").iter().find(|p| w::s(p, &["name"]) == name))
}

pub const SHAPES: [Shape; 5] = [Shape::Circle, Shape::Square, Shape::Diamond, Shape::Triangle, Shape::Hexagon];

/// Own look saved in `ui_meta.commroom` (`{shape: 0..5, hue: 0..8}`), else the role's default look.
pub fn look(row: Option<&Value>, lbl: &str) -> (Shape, u64) {
    let c = row.map(|r| &r["ui_meta"]["commroom"]);
    match (c.and_then(|c| c["shape"].as_u64()), c.and_then(|c| c["hue"].as_u64())) {
        (Some(s), Some(h)) => (SHAPES[(s % 5) as usize], h % 8),
        _ => avatar::style_for(lbl),
    }
}

/// Origami avatar with a chosen look (same drawing as `avatar::draw_at`).
pub fn draw_look(ui: &mut egui::Ui, (shape, hue): (Shape, u64), st: BotState, t: f64, size: f32) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::click());
    let (dx, dy, rot) = avatar::motion(st, t as f32);
    let c = rect.center() + Vec2::new(dx, dy);
    let edge = egui::Color32::from_black_alpha(160);
    let pts = avatar::outline(shape, (c.x, c.y), size * 0.42, rot).into_iter().map(|(x, y)| egui::pos2(x, y)).collect();
    ui.painter().add(egui::Shape::convex_polygon(pts, avatar::colour(hue), egui::Stroke::new(1.5, edge)));
    for sx in [-0.16f32, 0.16] { ui.painter().circle_filled(c + Vec2::new(sx * size, -0.04 * size), size * 0.09, edge); }
    r
}

/// Forget cached reads only. Action slots (`bots:act:*`) stay, so `busy()` still guards in-flight writes.
pub fn forget_data(gw: &Gw) {
    for k in [LIST, ACTIVE, META, "bots:desc:*", "bots:wf:*", "bots:opts:*", "bots:overlay:*"] { gw.forget(k); }
}

/// Delete is offered only once `/api/profiles/active` answered: never for the default, the sticky active profile,
/// or the one this gateway runs as. `act` = `(active, current)`, `None` while loading or failed.
pub fn can_delete(p: &Value, act: Option<(&str, &str)>) -> bool {
    let name = w::s(p, &["name"]);
    act.is_some_and(|(a, c)| !p["is_default"].as_bool().unwrap_or(false) && name != a && name != c)
}

/// Read a one-shot action result: `Some(Ok)` once on success, message set on error.
pub fn took(gw: &Gw, key: &str, msg: &mut String) -> Option<Value> {
    match gw.take(key)? {
        Ok(v) => Some((*v).clone()),
        Err(e) => { *msg = e; None }
    }
}

#[derive(Default)]
struct NewBot { name: String, title: String, desc: String, soul: String, clone_from: String }

#[derive(Default)]
pub struct Bots { q: String, grp: String, new: Option<NewBot>, del: Option<String>, ed: Option<Editor>, msg: String }

fn demo_profile(name: &str, title: &str, provider: &str, model: &str, desc: &str, default: bool, running: bool) -> Value {
    json!({"name": name, "path": "", "is_default": default, "model": model, "provider": provider, "has_env": true, "skill_count": 12,
           "gateway_running": running, "description": desc, "description_auto": false, "display_name": "", "bot_title": title})
}

impl Bots {
    fn card(&mut self, ui: &mut egui::Ui, cx: &mut Cx, p: &Value, meta: Option<&Value>, act: Option<(&str, &str)>) {
        let active = act.map_or("", |a| a.0);
        let name = w::s(p, &["name"]).to_string();
        let lbl = label(p);
        let st = state(&cx.vm.bots, &name);
        let running = p["gateway_running"].as_bool().unwrap_or(false);
        let pal = cx.p;
        egui::Frame::none().fill(pal.card).rounding(crate::theme::R_MD).inner_margin(egui::Margin::same(crate::theme::S2)).show(ui, |ui| {
            ui.set_width(CARD_W);
            ui.vertical(|ui| {
            ui.horizontal(|ui| {
                if draw_look(ui, look(meta_of(meta, &name), &lbl), st.unwrap_or(BotState::Idle), cx.t, 40.0).on_hover_text("Edit").clicked() {
                    self.ed = Some(Editor::new(&name));
                }
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&lbl).strong().color(pal.text));
                        if name == active {
                            let (rect, r) = ui.allocate_exact_size(Vec2::splat(14.0), egui::Sense::hover());
                            icons::paint(ui.painter(), rect, Icon::Pin, pal.accent, 0.0);
                            r.on_hover_text("Used for new chats");
                        }
                    });
                    let sub = w::s(p, &["description"]).lines().next().unwrap_or("").trim();
                    let sub = if sub.is_empty() { w::s(p, &["model"]) } else { sub };
                    let short: String = sub.chars().take(30).collect();
                    ui.label(RichText::new(if short.len() < sub.len() { format!("{short}…") } else { short }).size(crate::theme::T_SMALL).color(pal.dim)).on_hover_text(sub);
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), egui::Sense::hover());
                        match st {
                            Some(s) => { icons::state_glyph(ui, rect, s, pal, cx.t); ui.label(RichText::new(s.label()).size(crate::theme::T_SMALL).color(pal.dim)); }
                            None => { icons::paint(ui.painter(), rect, Icon::Dot, if running { pal.done } else { pal.idle }, 0.0);
                                      ui.label(RichText::new(if running { "On" } else { "Off" }).size(crate::theme::T_SMALL).color(pal.dim)).on_hover_text(if running { "Gateway running" } else { "Gateway stopped" }); }
                        }
                    });
                });
            });
            ui.horizontal(|ui| {
                if icons::button_sized(ui, Icon::Chat, "Open chat", false, pal, cx.t, 26.0).clicked() {
                    let key = role_label(&name);
                    let room = cx.vm.rooms.iter().find(|r| role_label(&cx.vm.room_bot_role(r)) == key).map(|r| r.id.clone());
                    match room { Some(id) => { cx.vm.select(&id); cx.vm.screen = Screen::Room; } None => self.msg = format!("No chat with {lbl} yet.") }
                }
                if icons::button_sized(ui, Icon::Check, "Use for new chats", name == active, pal, cx.t, 26.0).clicked() && name != active {
                    cx.gw.run("bots:act:active", Req::post("/api/profiles/active", json!({"name": name})));
                }
                if icons::button_sized(ui, Icon::Settings, "Edit", false, pal, cx.t, 26.0).clicked() { self.ed = Some(Editor::new(&name)); }
                if can_delete(p, act) && icons::button_sized(ui, Icon::Close, "Delete", false, pal, cx.t, 26.0).clicked() {
                    self.del = Some(name.clone());
                }
            });
            });
        });
    }

    fn create_form(&mut self, ui: &mut egui::Ui, cx: &mut Cx, list: &[Value]) {
        let Some(f) = self.new.as_mut() else { return };
        let pal = cx.p;
        let mut cancel = false;
        egui::Frame::none().fill(pal.card).rounding(crate::theme::R_MD).inner_margin(egui::Margin::same(crate::theme::S3)).show(ui, |ui| {
            egui::Grid::new("bots_new").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                ui.label("Id"); ui.add(egui::TextEdit::singleline(&mut f.name).hint_text("release-helper").desired_width(220.0)); ui.end_row();
                ui.label("Title"); ui.add(egui::TextEdit::singleline(&mut f.title).hint_text(if f.name.is_empty() { "Shown on the card".into() } else { role_label(&f.name) }).desired_width(220.0)); ui.end_row();
                ui.label("Role"); ui.add(egui::TextEdit::singleline(&mut f.desc).hint_text("What this bot does").desired_width(320.0)); ui.end_row();
                ui.label("Copy from");
                egui::ComboBox::from_id_salt("bots_clone").selected_text(if f.clone_from.is_empty() { "Nothing (fresh)".to_string() } else { list.iter().find(|p| w::s(p, &["name"]) == f.clone_from).map_or_else(|| "?".into(), label) })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut f.clone_from, String::new(), "Nothing (fresh)");
                        for p in list { ui.selectable_value(&mut f.clone_from, w::s(p, &["name"]).to_string(), label(p)); }
                    });
                ui.end_row();
                ui.label("Instructions"); ui.add(egui::TextEdit::multiline(&mut f.soul).hint_text("Optional. Who the bot is and how it works.").desired_rows(3).desired_width(320.0)); ui.end_row();
            });
            let err = check_name(f.name.trim()).err();
            if let (Some(e), false) = (err, f.name.is_empty()) { ui.label(RichText::new(e).color(pal.blocked).size(crate::theme::T_SMALL)); }
            ui.horizontal(|ui| {
                let busy = cx.gw.busy("bots:act:new");
                if ui.add_enabled(err.is_none() && !busy, egui::Button::new("Create")).clicked() {
                    cx.gw.run("bots:act:new", Req::post("/api/profiles", create_body(f)));
                }
                if ui.button("Cancel").clicked() { cancel = true; }
            });
        });
        if cancel { self.new = None; }
    }
}

/// `POST /api/profiles` body (empty optional fields left out). The title goes to `ui_meta` after create.
fn create_body(f: &NewBot) -> Value {
    let mut b = json!({"name": f.name.trim()});
    if !f.desc.trim().is_empty() { b["description"] = json!(f.desc.trim()); }
    if !f.soul.trim().is_empty() { b["soul"] = json!(f.soul); }
    if !f.clone_from.is_empty() { b["clone_from"] = json!(f.clone_from); }
    b
}

impl Page for Bots {
    fn title(&self) -> &'static str { "Bots" }
    fn icon(&self) -> Icon { Icon::Bot }

    fn demo(&self) -> Vec<(String, Value)> {
        let list = vec![
            demo_profile("default", "", "anthropic", "claude-sonnet-5-5", "Everyday questions and small tasks", true, true),
            demo_profile("builder", "", "anthropic", "claude-sonnet-5-5", "Builds and packages the app", false, true),
            demo_profile("release", "", "openai-codex", "gpt-6", "Prepares and checks releases", false, true),
            demo_profile("research", "Market Scout", "anthropic", "claude-haiku-5-5", "Finds and compares sources", false, false),
            demo_profile("qa", "", "", "", "", false, false),
        ];
        let names: Vec<String> = list.iter().map(|p| w::s(p, &["name"]).to_string()).collect();
        let meta = json!({"profiles": [
            {"name": "builder", "ui_meta": {"commroom": {"shape": 4, "hue": 2}}, "ui_meta_revisions": {"commroom": 1}, "has_avatar": false},
            {"name": "research", "ui_meta": {"hermes-bots": {"title": "Market Scout", "pinned": true}}, "ui_meta_revisions": {"hermes-bots": 3}, "has_avatar": true}]});
        let opts = json!({"model": "claude-sonnet-5-5", "provider": "anthropic", "providers": [
            {"slug": "anthropic", "name": "Anthropic", "authenticated": true, "is_current": true, "models": ["claude-sonnet-5-5", "claude-haiku-5-5", "claude-opus-5-5"], "capabilities": {"default": {"reasoning": true, "fast": false}}},
            {"slug": "openai-codex", "name": "OpenAI Codex", "authenticated": true, "is_current": false, "models": ["gpt-6", "gpt-6-mini"], "capabilities": {"default": {"reasoning": true, "fast": false}}}]});
        let wf = json!({"workflow": {"role": "release", "mode": "think", "family": "claude", "counterpart": "qa"}, "revision": "r1", "pair_status": "one_way",
            "model": {"model": "claude-sonnet-5-5", "provider": "anthropic", "effort": "medium", "requested_effort": "medium", "effort_limit": null, "supported_efforts": ["low", "medium", "high", "xhigh"]}});
        let mut v = vec![
            ("/api/profiles".into(), json!({"profiles": list})),
            ("/api/profiles/active".into(), json!({"active": "default", "current": "default"})),
            ("profiles.list".into(), meta),
            ("profiles.describe".into(), json!({"name": "builder", "description": "Builds and packages the app", "soul": "You build and package the app. Report what changed.", "model": {"provider": "anthropic", "default": "claude-sonnet-5-5"}})),
            ("profiles.workflow.get".into(), wf.clone()),
            ("profiles.workflow.configure".into(), wf),
            ("profiles.configure".into(), json!({"ok": true, "applied": {"soul": true, "description": true, "ui_meta": true, "ui_meta_revisions": {"commroom": 2, "hermes-bots": 4}}})),
            ("image.generate".into(), json!({"available": true, "success": true, "image_data": "data:image/png;base64,iVBORw0KGgo="})),
            ("profiles.set_asset".into(), json!({"ok": true, "asset": "avatar", "size": 8})),
            ("POST /api/profiles".into(), json!({"ok": true, "name": "new-bot", "path": "", "model_set": false, "model_error": ""})),
            ("POST /api/profiles/active".into(), json!({"ok": true, "active": "builder"})),
        ];
        for n in &names {
            v.push((format!("/api/model/options?profile={n}"), opts.clone()));
            v.push((format!("DELETE /api/profiles/{n}"), json!({"ok": true, "path": ""})));
            v.push((format!("PATCH /api/profiles/{n}"), json!({"ok": true, "name": format!("{n}-2"), "path": ""})));
        }
        v
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        if let Some(ed) = self.ed.as_mut() {
            if !ed.ui(ui, cx) { self.ed = None; }
            return;
        }
        if w::header(ui, "Bots", cx.p, cx.t) { forget_data(cx.gw); }
        // One-shot action results.
        if took(cx.gw, "bots:act:active", &mut self.msg).is_some() { cx.gw.forget(ACTIVE); self.msg.clear(); }
        if took(cx.gw, "bots:act:del", &mut self.msg).is_some() { cx.gw.forget(LIST); cx.gw.forget(META); self.msg = "Bot deleted.".into(); }
        if let Some(v) = took(cx.gw, "bots:act:new", &mut self.msg) {
            let name = w::s(&v, &["name"]).to_string();
            let title = self.new.take().map(|f| f.title.trim().to_string()).unwrap_or_default();
            if !title.is_empty() && !name.is_empty() {
                cx.gw.run("bots:act:newtitle", Req::act("profiles.configure", json!({"name": name, "ui_meta": {"hermes-bots": {"title": title}}})));
            }
            cx.gw.forget(LIST); cx.gw.forget(META);
            self.msg = "Bot created.".into();
        }
        if let Some(v) = took(cx.gw, "bots:act:newtitle", &mut self.msg) {
            if v["applied"]["ui_meta"].as_bool() != Some(true) { self.msg = "Bot created; title not saved.".into(); }
            cx.gw.forget(LIST); cx.gw.forget(META);
        }

        let r = cx.gw.load(LIST, list_req);
        let act = cx.gw.load(ACTIVE, || Req::get("/api/profiles/active")).and_then(Result::ok);
        let act: Option<(String, String)> = act.as_deref().map(|v| (w::s(v, &["active"]).into(), w::s(v, &["current"]).into()));
        let meta = cx.gw.load(META, meta_req).and_then(Result::ok);
        let Some(v) = w::loaded(ui, &r, cx.p, cx.t) else { return };
        let list = w::arr(v, "profiles").to_vec();

        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::hover());
            icons::paint(ui.painter(), rect, Icon::Search, cx.p.dim, 0.0);
            ui.add(egui::TextEdit::singleline(&mut self.q).hint_text("Search bots").desired_width(200.0));
            egui::ComboBox::from_id_salt("bots_group").selected_text(if self.grp.is_empty() { "All groups".to_string() } else { self.grp.clone() }).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.grp, String::new(), format!("All groups ({})", list.len()));
                for (g, n) in groups(&list) { ui.selectable_value(&mut self.grp, g.clone(), format!("{g} ({n})")); }
            });
            if icons::button(ui, Icon::Add, "New bot", self.new.is_some(), cx.p, cx.t).clicked() {
                self.new = if self.new.is_some() { None } else { Some(NewBot::default()) };
            }
        });
        if !self.msg.is_empty() { ui.label(RichText::new(&self.msg).color(cx.p.dim)); }
        self.create_form(ui, cx, &list);
        if let Some(n) = self.del.clone() {
            let lbl = list.iter().find(|p| w::s(p, &["name"]) == n).map_or_else(|| "this bot".into(), label);
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Delete {lbl}? Its files, memory and chats are removed for good.")).color(cx.p.blocked));
                if ui.add_enabled(!cx.gw.busy("bots:act:del"), egui::Button::new("Delete")).clicked() {
                    cx.gw.run("bots:act:del", Req::delete(format!("/api/profiles/{}", w::enc(&n))));
                    self.del = None;
                }
                if ui.button("Cancel").clicked() { self.del = None; }
            });
        }
        ui.add_space(crate::theme::S2);
        let shown = visible(&list, &self.q, &self.grp);
        if shown.is_empty() {
            icons::empty(ui, Icon::Bot, if list.is_empty() { "No bots yet." } else { "No bots match." }, cx.p);
            return;
        }
        let meta = meta.as_deref();
        let gap = crate::theme::S2;
        let cols = ((ui.available_width() + gap) / (CARD_W + 2.0 * crate::theme::S2 + gap)).floor().max(1.0) as usize;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
            for row in shown.chunks(cols) {
                ui.horizontal_top(|ui| for p in row { self.card(ui, cx, p, meta, act.as_ref().map(|(a, c)| (a.as_str(), c.as_str()))); });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn demo() -> Gw { Gw::fixed(Bots::default().demo().into_iter().collect()) }

    #[test]
    fn labels_never_show_raw_ids() {
        let gw = demo();
        let v = gw.load(LIST, list_req).unwrap().unwrap();
        let l: Vec<String> = w::arr(&v, "profiles").iter().map(label).collect();
        assert_eq!(l, ["General Assistant", "Build Engineer", "Release Manager", "Market Scout", "QA Engineer"]);
        assert_eq!(label(&json!({"name": "3f2a9c1e-77ab-4c1d-9e0f-aa11bb22cc33"})), "Assistant");
        assert_eq!(label(&json!({"name": "x", "display_name": "night_owl"})), "Night Owl");
    }

    #[test]
    fn search_and_groups() {
        let gw = demo();
        let v = gw.load(LIST, list_req).unwrap().unwrap();
        let list = w::arr(&v, "profiles");
        assert_eq!(groups(list), [("Anthropic".to_string(), 3), ("No model".to_string(), 1), ("Openai Codex".to_string(), 1)]);
        assert_eq!(visible(list, "", "").len(), 5);
        assert_eq!(label(visible(list, "", "").first().unwrap()), "General Assistant", "default first");
        let names = |q, g| visible(list, q, g).iter().map(|p| w::s(p, &["name"]).to_string()).collect::<Vec<_>>();
        assert_eq!(names("SCOUT", ""), ["research"]);
        assert_eq!(names("sources", ""), ["research"]);
        assert_eq!(names("", "Openai Codex"), ["release"]);
        assert_eq!(names("gpt", "Anthropic"), Vec::<String>::new());
    }

    #[test]
    fn state_from_rooms_and_names() {
        let bots = vec![Bot { id: "b".into(), role: "Build Engineer".into(), state: BotState::Working }];
        assert_eq!(state(&bots, "builder"), Some(BotState::Working));
        assert_eq!(state(&bots, "qa"), None);
        // A titled bot still matches its rooms (rooms carry the role label of the id, not the title).
        let p = json!({"name": "builder", "display_name": "Night Builder", "bot_title": "Kiln"});
        assert_eq!(label(&p), "Kiln");
        assert_eq!(state(&bots, w::s(&p, &["name"])), Some(BotState::Working));
        assert!(check_name("release-helper_2").is_ok());
        for bad in ["", "Release", "-x", "a b", "default", &"x".repeat(65)] { assert!(check_name(bad).is_err(), "{bad}"); }
    }

    #[test]
    fn look_from_ui_meta_or_role() {
        let gw = demo();
        let m = gw.load(META, meta_req).unwrap().unwrap();
        assert_eq!(look(meta_of(Some(&m), "builder"), "Build Engineer"), (Shape::Hexagon, 2));
        assert_eq!(look(meta_of(Some(&m), "qa"), "QA Engineer"), avatar::style_for("QA Engineer"));
    }

    #[test]
    fn create_and_delete_round_trip() {
        let f = NewBot { name: " helper ".into(), soul: "Be brief.".into(), ..Default::default() };
        assert_eq!(create_body(&f), json!({"name": "helper", "soul": "Be brief."}));
        let gw = Gw::fixed(HashMap::from([
            ("POST /api/profiles".to_string(), json!({"ok": true, "name": "helper"})),
        ]));
        gw.run("bots:act:new", Req::post("/api/profiles", create_body(&f)));
        let mut msg = String::new();
        assert_eq!(took(&gw, "bots:act:new", &mut msg).unwrap()["name"], "helper");
        assert!(took(&gw, "bots:act:new", &mut msg).is_none(), "one-shot");
        gw.run("bots:act:del", Req::delete("/api/profiles/helper"));
        assert!(took(&gw, "bots:act:del", &mut msg).is_none());
        assert_eq!(msg, "no answer for DELETE /api/profiles/helper", "error text surfaces");
    }

    #[test]
    fn delete_needs_active_answer() {
        let p = json!({"name": "builder", "is_default": false});
        assert!(!can_delete(&p, None), "ACTIVE loading or failed: no delete");
        assert!(can_delete(&p, Some(("default", "default"))));
        assert!(!can_delete(&p, Some(("builder", "default"))), "sticky active");
        assert!(!can_delete(&p, Some(("default", "builder"))), "gateway runs as it");
        assert!(!can_delete(&json!({"name": "default", "is_default": true}), Some(("", ""))));
    }

    #[test]
    fn refresh_keeps_action_slots() {
        let gw = demo();
        gw.load(LIST, list_req);
        gw.run("bots:act:new", Req::post("/api/profiles", json!({"name": "x"})));
        forget_data(&gw);
        assert!(gw.result(LIST).is_none());
        assert!(gw.result("bots:act:new").is_some(), "action result survives refresh");
    }

    #[test]
    fn never_sends_put() {
        // The core REST sender turns any method other than POST/PATCH into DELETE: a PUT would delete the profile.
        let put = concat!("\"P", "UT\"");
        for src in [include_str!("bots.rs"), include_str!("bots_edit.rs")] { assert!(!src.contains(put)); }
    }
}
