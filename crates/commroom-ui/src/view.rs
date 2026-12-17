//! egui drawing. Thin; logic lives in `vm`, tokens in `theme`, glyphs in `icons`, pure maths in `layout`.
//! Dialogs, strips and the status chip are in `dialogs.rs`; Markdown drawing is in `mdview.rs`.
use crate::icons::{self, Icon};
use crate::layout::{self as lay, panel_open};
use crate::theme::{self, mix, Palette, R_LG, R_MD, S1, S2, S3, S4};
use crate::{avatar, backend::*, fonts, markdown, mdview, notify, single, vm::*};
use eframe::egui::{self, text::LayoutJob, vec2, Align, Color32, FontId, Id, Key, Layout, Margin, Modifiers, Pos2, Rect, Rounding, Sense, Stroke, Vec2};
use std::sync::Arc;

const TOAST_SECS: f64 = 4.0;

/// A modal-style box over the app. One at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Dialog { None, Rename { id: String, text: String }, Delete { id: String }, ClearGoal, Attach { text: String }, Inbox }

pub struct CommroomApp {
    pub(crate) vm: ViewModel,
    waker_set: bool,
    /// `None` = automatic (open when the window is wide); `Some` = the user chose.
    rooms_pref: Option<bool>,
    jobs_pref: Option<bool>,
    was_wide: bool,
    pub(crate) search: Option<String>,
    toast: Option<(String, f64)>,
    last_status: String,
    /// (room, message count) of the previous frame: only messages added while the room stays open fade in.
    seen: (Option<String>, usize),
    fonts: Option<fonts::Installed>,
    /// The fonts were installed in an earlier frame (egui applies them one frame later: the bold family must not be used before).
    fonts_live: bool,
    single: Option<single::Guard>,
    pub(crate) dialog: Dialog,
    focus_search: bool,
    focus_composer: bool,
    /// Approval ids whose dialog the user closed with Esc (the strip stays).
    pub(crate) dismissed: std::collections::HashSet<String>,
    /// Typed answers to bot questions, per card id.
    pub(crate) answer_text: std::collections::HashMap<String, String>,
    zoom_target: Option<f32>,
    last_scale: f32,
    last_flush: f64,
    /// After "load older": scroll the message at this index back into view.
    anchor: Option<usize>,
    pages: Vec<Box<dyn crate::pages::Page>>,
    /// I4: command palette (query, highlighted row) while open.
    pub(crate) palette: Option<(String, usize)>,
    /// K5: time of the last health read.
    health_at: f64,
    /// A35: subagent output shown in the panel (id, text).
    agent_tail: Option<(String, String)>,
    steer_text: String,
    /// A35: subagent whose Stop waits for the second click.
    stop_armed: Option<String>,
}

impl CommroomApp {
    pub fn new(backend: Box<dyn Backend>) -> Self { Self::from_vm(ViewModel::new(backend)) }
    pub fn from_vm(vm: ViewModel) -> Self {
        Self { vm, waker_set: false, rooms_pref: None, jobs_pref: None, was_wide: true, search: None, toast: None, last_status: String::new(), seen: (None, 0),
            fonts: None, fonts_live: false, single: None, dialog: Dialog::None, focus_search: false, focus_composer: false, dismissed: Default::default(), answer_text: Default::default(), zoom_target: None, last_scale: 0.0, last_flush: 0.0, anchor: None, pages: crate::pages::all(), palette: None, health_at: -1e9, agent_tail: None, steer_text: String::new(), stop_armed: None }
    }
    /// Hand over the single-instance guard: a second launch then raises this window.
    pub fn set_single(&mut self, g: single::Guard) { self.single = Some(g); }
    pub fn vm(&self) -> &ViewModel { &self.vm }
    pub fn vm_mut(&mut self) -> &mut ViewModel { &mut self.vm }
}

/// "Ctrl" or "⌘" for tooltips.
pub(crate) fn cmd() -> &'static str { if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" } }

/// One line of text, cut with an ellipsis at `width`.
pub(crate) fn line(ui: &egui::Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping { max_width: width.max(1.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    ui.fonts(|f| f.layout_job(job))
}

pub(crate) fn wrapped(ui: &egui::Ui, text: &str, font: FontId, color: Color32, width: f32, rows: usize) -> Arc<egui::Galley> {
    let mut job = LayoutJob::simple(text.to_owned(), font, color, width.max(1.0));
    job.wrap.max_rows = rows;
    job.wrap.overflow_character = Some('…');
    ui.fonts(|f| f.layout_job(job))
}

pub(crate) fn body() -> FontId { FontId::proportional(theme::T_BODY) }
pub(crate) fn small() -> FontId { FontId::proportional(theme::T_SMALL) }

/// Soft expanding ring behind a working bot (the "pulse").
fn pulse(p: &egui::Painter, c: Pos2, r: f32, col: Color32, t: f64) {
    let ph = ((t * 0.9) % 1.0) as f32;
    p.circle_stroke(c, r + 5.0 * ph, Stroke::new(1.5, col.gamma_multiply((1.0 - ph) * 0.7)));
}

pub(crate) fn panel_frame(p: &Palette) -> egui::Frame { egui::Frame::none().fill(p.panel).inner_margin(Margin::same(S2)) }

impl eframe::App for CommroomApp {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) { self.frame(ctx) }
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) { self.vm.flush_drafts(); self.vm.persist(); }
}

impl CommroomApp {
    /// One frame (split from `update` so tests need no `eframe::Frame`).
    pub fn frame(&mut self, ctx: &egui::Context) {
        self.fonts_live = self.fonts.is_some();
        if !self.waker_set { // backend threads wake the UI; otherwise it sleeps until input
            let c = ctx.clone();
            self.vm.backend.set_waker(Arc::new(move || c.request_repaint()));
            if let Some(g) = &self.single { let c = ctx.clone(); g.set_waker(Arc::new(move || c.request_repaint())); }
            self.fonts = Some(fonts::install(ctx));
            ctx.request_repaint(); // one more frame: the new fonts apply then
            self.waker_set = true;
        }
        let now = ctx.input(|i| i.time);
        self.sync_window(ctx);
        self.shortcuts(ctx);
        for f in ctx.input(|i| i.raw.dropped_files.clone()) { if let Some(p) = f.path { self.vm.attach_path(&p); } }
        let changed = self.vm.pump();
        for n in self.vm.take_notifications() { notify::send(&n); }
        theme::set_reduced(ctx, self.vm.reduced_motion);
        theme::apply(ctx, self.vm.dark);
        let mut p = *theme::palette(self.vm.dark);
        if self.vm.high_contrast { p.dim = p.text; p.border = p.text; } // M6: no grey text, solid outlines
        let t = if self.vm.reduced_motion { 0.0 } else { now }; // motion off: spinners and pulses hold still
        // Repaint only after a state change or while something animates; idle = zero frames.
        if changed { ctx.request_repaint(); }
        if self.vm.animating() { ctx.request_repaint_after(std::time::Duration::from_millis(33)); }
        // drafts: write at most every 2 s while typing, and ask for one more frame only while unsaved text exists
        if self.vm.drafts_dirty() {
            if now - self.last_flush >= 2.0 { self.vm.flush_drafts(); self.last_flush = now; }
            else { ctx.request_repaint_after(std::time::Duration::from_secs_f64(2.0 - (now - self.last_flush) + 0.05)); }
        }

        let width = ctx.screen_rect().width();
        let wide = width >= lay::NARROW;
        if wide != self.was_wide { self.rooms_pref = None; self.jobs_pref = None; self.was_wide = wide; } // crossing the breakpoint resets
        let (rooms_open, jobs_open) = (panel_open(width, self.rooms_pref), panel_open(width, self.jobs_pref));
        self.track_status(now);
        if now - self.health_at > 60.0 { self.vm.gw.forget("/api/health"); self.health_at = now; }
        let in_room = self.vm.screen == Screen::Room;

        egui::SidePanel::left("rail").exact_width(lay::RAIL_W).resizable(false)
            .frame(egui::Frame::none().fill(p.bg).inner_margin(Margin::symmetric(S2, S3)))
            .show(ctx, |ui| self.rail(ui, &p, t, rooms_open));

        let rw = ctx.animate_value_with_time(Id::new("rooms_w"), if rooms_open { lay::ROOMS_W } else { 0.0 }, theme::dur(ctx, 0.18));
        if rw > 1.0 {
            egui::SidePanel::left("rooms").exact_width(rw).resizable(false).frame(panel_frame(&p))
                .show(ctx, |ui| { if rw > lay::ROOMS_W * 0.8 { self.rooms(ui, &p, t) } });
        }

        if in_room {
            let jw = ctx.animate_value_with_time(Id::new("jobs_w"), if jobs_open { lay::JOBS_W } else { lay::STRIP_W }, theme::dur(ctx, 0.18));
            egui::SidePanel::right("jobs").exact_width(jw).resizable(false).frame(panel_frame(&p))
                .show(ctx, |ui| self.jobs(ui, &p, t, jobs_open, jw));
        }

        egui::CentralPanel::default().frame(egui::Frame::none().fill(p.bg)).show(ctx, |ui| match self.vm.screen {
            Screen::Settings => self.settings_screen(ui, &p, t),
            Screen::Room => self.room(ui, &p, t),
            Screen::Page(i) => {
                let gw = self.vm.backend.gw();
                if let Some(pg) = self.pages.get_mut(i) {
                    egui::Frame::none().inner_margin(Margin::same(S3)).show(ui, |ui| pg.ui(ui, &mut crate::pages::Cx { vm: &mut self.vm, gw: &gw, p: &p, t }));
                } else { self.vm.screen = Screen::Room; }
            }
        });
        self.dialogs(ctx, &p);
        self.hide_confirm(ctx, &p);
        self.palette_box(ctx, &p);
        self.draw_toast(ctx, &p, now);
    }

    /// B10: Hide is sent to the gateway and this app has no way to show the chat again, so it asks first.
    fn hide_confirm(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(id) = self.vm.confirm_hide.clone() else { return };
        let title = self.vm.rooms.iter().find(|r| r.id == id).map(|r| r.title.clone()).unwrap_or_default();
        let (mut close, mut hide) = (false, false);
        egui::Window::new("Hide chat?").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(egui::Frame::window(&ctx.style()).fill(p.card).stroke(Stroke::new(1.0, p.border)).rounding(Rounding::same(R_MD)).inner_margin(Margin::same(S4)))
            .show(ctx, |ui| {
                ui.set_width(320.0);
                ui.label(format!("Hide “{title}”? It leaves the chat list on every device, and Commroom cannot show it again."));
                ui.add_space(S2);
                ui.horizontal(|ui| {
                    let cancel = ui.button("Cancel"); // focus starts on the safe choice
                    if !ui.memory(|m| m.focused().is_some()) { cancel.request_focus(); }
                    close = cancel.clicked();
                    hide = ui.button(egui::RichText::new("Hide").color(p.blocked)).clicked();
                });
            });
        if hide { self.vm.hide(&id); }
        if hide || close { self.vm.confirm_hide = None; }
    }

    /// Zoom (text size), window focus, second-launch raise.
    fn sync_window(&mut self, ctx: &egui::Context) {
        const EPS: f32 = 1e-3;
        let z = ctx.zoom_factor();
        if let Some(t) = self.zoom_target { if (z - t).abs() < EPS { self.zoom_target = None; } }
        else if (self.vm.font_scale - self.last_scale).abs() > EPS { // the setting changed (or first frame): push it to egui
            self.last_scale = self.vm.font_scale;
            ctx.set_zoom_factor(self.vm.font_scale);
            self.zoom_target = Some(self.vm.font_scale);
        } else if (z - self.vm.font_scale).abs() > EPS { // Ctrl+plus / Ctrl+minus: keep the setting in step
            self.vm.font_scale = z.clamp(crate::settings::SCALE_MIN, crate::settings::SCALE_MAX);
            self.last_scale = self.vm.font_scale;
            if (self.vm.font_scale - z).abs() > EPS { ctx.set_zoom_factor(self.vm.font_scale); self.zoom_target = Some(self.vm.font_scale); }
            self.vm.persist();
        }
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if focused && !self.vm.focused { self.vm.on_focus_gained(); } else { self.vm.focused = focused; }
        if self.single.as_ref().is_some_and(|g| g.take_raise()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    /// Global keys. Taken before any widget sees them, so a focused text box cannot swallow them.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        let popup = ctx.memory(|m| m.any_popup_open()); // egui closes a popup on Esc itself
        let (k, f, w, n, comma, esc) = ctx.input_mut(|i| (
            i.consume_key(Modifiers::COMMAND, Key::K), i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::F), i.consume_key(Modifiers::COMMAND, Key::W),
            i.consume_key(Modifiers::COMMAND, Key::N) | i.consume_key(Modifiers::COMMAND, Key::T),
            i.consume_key(Modifiers::COMMAND, Key::Comma), !popup && i.consume_key(Modifiers::NONE, Key::Escape)));
        if k { self.palette = if self.palette.is_some() { None } else { Some((String::new(), 0)) }; }
        if f { self.vm.screen = Screen::Room; self.rooms_pref = Some(true); self.search.get_or_insert_with(String::new); self.focus_search = true; }
        if w { if let Some(id) = self.vm.selected.clone() { self.vm.close_tab(&id); } }
        if n { self.vm.new_chat(); self.focus_composer = true; }
        if comma { self.vm.screen = if self.vm.screen == Screen::Settings { Screen::Room } else { Screen::Settings }; }
        if esc { self.escape(); }
    }

    /// Esc closes the innermost thing: dialog, approval box, search, settings; at last it stops the running turn.
    pub(crate) fn escape(&mut self) {
        if self.palette.is_some() { self.palette = None; }
        else if self.dialog != Dialog::None { self.dialog = Dialog::None; }
        else if self.vm.confirm_hide.is_some() { self.vm.confirm_hide = None; }
        else if let Some(a) = self.vm.pending_approval().filter(|a| !self.dismissed.contains(&a.id)) { let id = a.id.clone(); self.dismissed.insert(id); }
        else if self.search.is_some() { self.search = None; }
        else if self.vm.screen != Screen::Room { self.vm.screen = Screen::Room; }
        else if self.vm.running() { self.vm.stop(); }
    }

    /// A new status text becomes a toast; the vm string stays as the source of truth.
    fn track_status(&mut self, t: f64) {
        if self.vm.status != self.last_status {
            self.last_status = self.vm.status.clone();
            if !self.vm.status.is_empty() { self.toast = Some((self.vm.status.clone(), t)); }
        }
    }
    pub(crate) fn toast(&mut self, text: impl Into<String>) { self.vm.status = text.into(); }

    fn draw_toast(&mut self, ctx: &egui::Context, p: &Palette, t: f64) {
        let Some((text, born)) = self.toast.clone() else { return };
        let age = t - born;
        if age > TOAST_SECS { self.toast = None; return; }
        let a = if self.vm.reduced_motion { 1.0 } else { (age / 0.2).min(1.0).min((TOAST_SECS - age) / 0.4).clamp(0.0, 1.0) as f32 };
        ctx.request_repaint_after(std::time::Duration::from_millis(if self.vm.reduced_motion { 250 } else { 33 }));
        let bad = text.contains("fail") || text.contains("Could not") || text.contains("must") || text.contains("cannot");
        egui::Area::new(Id::new("toast")).order(egui::Order::Tooltip).anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -S4 - 6.0 * (1.0 - a)))
            .interactable(false).show(ctx, |ui| {
                ui.set_opacity(a);
                egui::Frame::none().fill(mix(p.text, p.bg, 0.05)).rounding(Rounding::same(R_MD)).inner_margin(Margin::symmetric(S3, S2)).show(ui, |ui| {
                    ui.set_max_width(420.0);
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                        let col = if bad { p.blocked } else { p.done };
                        icons::paint(ui.painter(), r, if bad { Icon::Blocked } else { Icon::Check }, col, 0.0);
                        ui.label(egui::RichText::new(&text).color(p.bg));
                    });
                });
            });
    }

    fn rail(&mut self, ui: &mut egui::Ui, p: &Palette, t: f64, rooms_open: bool) {
        let vm = &mut self.vm;
        ui.spacing_mut().item_spacing.y = S2;
        let (unread, asks) = (vm.total_unread(), vm.approvals.len() as u32);
        let l = vm.lang;
        ui.vertical_centered(|ui| {
            let r = icons::button(ui, Icon::Rooms, &format!("{} · {}K: {}", l.t("Rooms"), cmd(), l.t("Command palette")), rooms_open && vm.screen == Screen::Room, p, t);
            badge(ui, r.rect, unread + asks, if asks > 0 { p.blocked } else { p.accent }, p);
            if r.clicked() { if vm.screen != Screen::Room { vm.screen = Screen::Room; } else { self.rooms_pref = Some(!rooms_open); } }
            // A14: click = default bot; right click (or Shift+F10) = pick the bot
            let r = icons::button(ui, Icon::Add, &format!("{} ({}N) · right click: pick a bot", l.t("New chat"), cmd()), false, p, t);
            let mid = r.id.with("bots");
            if r.clicked() { vm.new_chat(); self.focus_composer = true; }
            if r.secondary_clicked() || (r.has_focus() && ui.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F10))) { ui.memory_mut(|m| m.toggle_popup(mid)); }
            let mut pick: Option<String> = None;
            egui::popup::popup_below_widget(ui, mid, &r, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                ui.set_min_width(180.0);
                ui.label(egui::RichText::new(l.t("New chat with")).size(theme::T_SMALL).color(p.dim));
                for b in &vm.bots { if ui.button(&b.role).clicked() { pick = Some(b.id.clone()); } }
                if vm.bots.is_empty() { ui.label(egui::RichText::new("Default bot only").color(p.dim)); }
            });
            if let Some(b) = pick { vm.new_chat_with(Some(&b)); self.focus_composer = true; }
            let r = icons::button(ui, Icon::Inbox, l.t("Waiting for you (all chats)"), self.dialog == Dialog::Inbox, p, t);
            badge(ui, r.rect, vm.inbox.len() as u32, p.blocked, p);
            if r.clicked() { vm.backend.inbox_refresh(); self.dialog = Dialog::Inbox; }
            // Feature pages; scroll when the window is short (bottom buttons keep ~140 px).
            let pages = &self.pages;
            egui::ScrollArea::vertical().id_salt("rail_pages").max_height((ui.available_height() - 140.0).max(40.0)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = S2;
                for (i, pg) in pages.iter().enumerate() {
                    let on = vm.screen == Screen::Page(i);
                    if icons::button(ui, pg.icon(), pg.title(), on, p, t).clicked() { vm.screen = if on { Screen::Room } else { Screen::Page(i) }; }
                }
            });
        });
        ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.y = S2;
            if icons::button(ui, Icon::Settings, &format!("{} ({},)", l.t("Settings"), cmd()), vm.screen == Screen::Settings, p, t).clicked() {
                vm.screen = if vm.screen == Screen::Settings { Screen::Room } else { Screen::Settings };
            }
            let (ic, tip) = if vm.dark { (Icon::Sun, l.t("Light theme")) } else { (Icon::Moon, l.t("Dark theme")) };
            if icons::button(ui, ic, tip, false, p, t).clicked() { vm.dark = !vm.dark; vm.persist(); }
            match vm.auth {
                AuthState::SignedIn => if icons::button(ui, Icon::SignOut, l.t("Sign out"), false, p, t).clicked() { vm.sign_out(); },
                AuthState::Demo => {}
                _ => if icons::button(ui, Icon::SignIn, l.t("Sign in"), false, p, t).clicked() { vm.screen = Screen::Settings; },
            }
        });
    }

    fn rooms(&mut self, ui: &mut egui::Ui, p: &Palette, t: f64) {
        let vm = &mut self.vm;
        let l = vm.lang;
        ui.horizontal(|ui| {
            if icons::button(ui, Icon::Search, &format!("{} ({}Shift+F)", l.t("Search rooms"), cmd()), self.search.is_some(), p, t).clicked() {
                self.search = if self.search.is_some() { None } else { self.focus_search = true; Some(String::new()) };
            }
            if icons::button(ui, Icon::Refresh, l.t("Refresh"), false, p, t).clicked() { vm.refresh(); }
            // B13: group the list
            let name = |g: Group| match g { Group::None => "No groups", Group::Bot => "By bot", Group::Status => "By status" };
            let before = vm.group;
            egui::ComboBox::from_id_salt("group").width(96.0).selected_text(name(vm.group)).show_ui(ui, |ui| {
                for g in [Group::None, Group::Bot, Group::Status] { ui.selectable_value(&mut vm.group, g, name(g)); }
            }).response.on_hover_text(l.t("Group"));
            if vm.group != before { vm.persist(); }
        });
        if let Some(q) = &mut self.search {
            let r = ui.add(egui::TextEdit::singleline(q).id(Id::new("room_search")).hint_text("Search rooms · Enter searches all chats").desired_width(f32::INFINITY));
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Search rooms"));
            if self.focus_search || (!r.has_focus() && q.is_empty()) { r.request_focus(); self.focus_search = false; }
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) { vm.search_server(q); }
        }
        if vm.archived_count() > 0 {
            let n = vm.archived_count();
            ui.checkbox(&mut vm.show_archived, format!("Show archived ({n})"));
        }
        ui.add_space(S1);
        let shown = vm.room_order(self.search.as_deref().unwrap_or(""));
        let mut pick = None;
        let hits = server_hits(vm, self.search.as_deref(), &shown);
        if vm.rooms.is_empty() && hits.is_empty() { icons::empty(ui, Icon::Chat, l.t("No rooms yet"), p); return; }
        if shown.is_empty() && hits.is_empty() { icons::empty(ui, Icon::Search, l.t("No match"), p); return; }
        let mut heading: Option<String> = None;
        let mut hit_pick = None;
        let mut act: Option<(String, RoomAct)> = None;
        let row_h = if vm.compact { 36.0 } else { 44.0 };
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = S1;
            for i in shown {
                if let Some(g) = vm.group_of(i) { if heading.as_ref() != Some(&g) { ui.add_space(S1); ui.label(egui::RichText::new(&g).size(theme::T_SMALL).color(p.dim)); heading = Some(g); } }
                let r = &vm.rooms[i];
                let bot = vm.bot(&r.bot_id);
                let role = bot.map_or("Assistant".to_string(), |b| b.role.clone());
                let state = vm.room_state(r);
                let sel = vm.selected.as_deref() == Some(&r.id);
                let (unread, asks, pinned, archived) = (vm.unread_count(&r.id), vm.approvals_in(&r.id), vm.is_pinned(&r.id), vm.is_archived(&r.id));
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
                let dots_rect = Rect::from_center_size(rect.right_center() - vec2(S3 + 2.0, 0.0), Vec2::splat(24.0));
                let dots = ui.interact(dots_rect, resp.id.with("more"), Sense::click());
                let label = format!("{}{}", r.title, if unread > 0 { format!(", {unread} unread") } else { String::new() });
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
                dots.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("More actions for {}", r.title)));
                let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || resp.has_focus() || dots.has_focus(), theme::dur(ui.ctx(), 0.12));
                let bg = if sel { mix(p.panel, p.accent, 0.16) } else { mix(p.panel, p.card_hover, h) };
                let pt = ui.painter();
                pt.rect_filled(rect, R_MD, bg);
                if sel { pt.rect_filled(Rect::from_min_size(rect.left_center() - vec2(0.0, 10.0), vec2(3.0, 20.0)), 2.0, p.accent); }
                if resp.has_focus() { pt.rect_stroke(rect, R_MD, Stroke::new(2.0, p.accent)); }
                let av = Rect::from_center_size(rect.left_center() + vec2(S3 + 14.0, 0.0), Vec2::splat(28.0));
                if state == BotState::Working && !vm.reduced_motion { pulse(pt, av.center(), 14.0, p.working, t); }
                avatar::draw_at(pt, av, &role, state, t);
                let mut gx = av.right() + S2;
                if pinned { icons::paint(pt, Rect::from_center_size(Pos2::new(gx + 5.0, rect.center().y), Vec2::splat(12.0)), Icon::Pin, p.dim, 0.0); gx += 14.0; }
                let slot = Rect::from_center_size(rect.right_center() - vec2(S3 + 2.0, 0.0), Vec2::splat(24.0));
                let show_dots = resp.hovered() || resp.has_focus() || dots.has_focus() || dots.hovered() || ui.memory(|m| m.is_popup_open(resp.id.with("menu")));
                let badge_w = if unread > 0 { 26.0 } else { 0.0 };
                let g = line(ui, &r.title, body(), p.text, slot.left() - gx - badge_w - S2);
                ui.painter().galley(Pos2::new(gx, rect.center().y - g.size().y / 2.0), g, p.text);
                if show_dots { icons::paint(ui.painter(), slot.shrink(5.0), Icon::More, if dots.hovered() { p.text } else { p.dim }, 0.0); }
                else if asks > 0 { icons::paint(ui.painter(), slot.shrink(5.0), Icon::Blocked, p.blocked, 0.0); }
                else { icons::state_glyph(ui, slot.shrink(5.0), state, p, t); }
                if dots.has_focus() { ui.painter().rect_stroke(slot, R_MD, Stroke::new(2.0, p.accent)); }
                if unread > 0 { badge_at(ui, Pos2::new(slot.left() - 14.0, rect.center().y), unread, p.accent, p); }
                let proj = vm.backend.project(&r.id).map(|x| format!(" · {x}")).unwrap_or_default(); // C1
                let tip = format!("{role}{proj} · {}{}{}{}", state.label(), if asks > 0 { " · waiting for your approval" } else { "" }, if vm.has_draft(&r.id) { " · draft saved" } else { "" }, if archived { " · archived" } else { "" });
                let resp = resp.on_hover_text(tip);
                // menu: right click, the "more" button, Shift+F10; F2 renames and Delete deletes the focused row
                let mid = resp.id.with("menu");
                let key = |k: Key, m: Modifiers| resp.has_focus() && ui.input_mut(|i| i.consume_key(m, k));
                if resp.secondary_clicked() || dots.clicked() || key(Key::F10, Modifiers::SHIFT) { ui.memory_mut(|m| m.toggle_popup(mid)); }
                if key(Key::F2, Modifiers::NONE) { act = Some((r.id.clone(), RoomAct::Rename)); }
                if key(Key::Delete, Modifiers::NONE) { act = Some((r.id.clone(), RoomAct::Delete)); }
                egui::popup::popup_below_widget(ui, mid, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                    ui.set_min_width(170.0);
                    let mut item = |ui: &mut egui::Ui, label: &str, a: RoomAct| if ui.button(label).clicked() { act = Some((r.id.clone(), a)); };
                    item(ui, "Rename…", RoomAct::Rename);
                    item(ui, if pinned { "Unpin" } else { "Pin to top" }, RoomAct::Pin(!pinned));
                    item(ui, if archived { "Unarchive" } else { "Archive" }, RoomAct::Archive(!archived));
                    item(ui, "Mark as unread", RoomAct::Unread);
                    item(ui, l.t("Hide chat"), RoomAct::Hide);
                    ui.separator();
                    item(ui, "Delete…", RoomAct::Delete);
                });
                if resp.clicked() && !dots.hovered() { pick = Some(r.id.clone()); }
            }
            if !hits.is_empty() || vm.search_results.busy {
                ui.add_space(S2);
                ui.label(egui::RichText::new(if vm.search_results.busy { "Searching all chats…" } else { "Found on the server" }).size(theme::T_SMALL).color(p.dim));
                for h in &hits {
                    let sub = if h.snippet.is_empty() { h.bot.clone().unwrap_or_default() } else { h.snippet.clone() };
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
                    let label = format!("{}{}", h.title, if h.archived { " (archived)" } else { "" });
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
                    let hv = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || resp.has_focus(), theme::dur(ui.ctx(), 0.12));
                    ui.painter().rect_filled(rect, R_MD, mix(p.panel, p.card_hover, hv));
                    if resp.has_focus() { ui.painter().rect_stroke(rect, R_MD, Stroke::new(2.0, p.accent)); }
                    let g = line(ui, &label, body(), p.text, rect.width() - 2.0 * S3);
                    ui.painter().galley(Pos2::new(rect.left() + S3, rect.top() + 5.0), g, p.text);
                    let g = line(ui, &sub, small(), p.dim, rect.width() - 2.0 * S3);
                    ui.painter().galley(Pos2::new(rect.left() + S3, rect.top() + 24.0), g, p.dim);
                    if resp.clicked() { hit_pick = Some(h.id.clone()); }
                }
                if !vm.search_results.busy && hits.is_empty() { ui.label(egui::RichText::new("No other chats found").size(theme::T_SMALL).color(p.dim)); }
            }
            if vm.more_rooms {
                ui.add_space(S2);
                if ui.button("Load older chats").clicked() { vm.load_older_rooms(); }
            }
        });
        if let Some(id) = hit_pick { let q = self.search.clone().unwrap_or_default(); vm.open_hit_at(&id, &q); self.focus_composer = true; }
        if let Some(id) = pick { vm.select(&id); self.focus_composer = true; }
        if let Some((id, a)) = act {
            match a {
                RoomAct::Rename => { let text = vm.rooms.iter().find(|r| r.id == id).map(|r| r.title.clone()).unwrap_or_default(); self.dialog = Dialog::Rename { id, text }; }
                RoomAct::Delete => self.dialog = Dialog::Delete { id },
                RoomAct::Pin(on) => { vm.pin(&id, on); }
                RoomAct::Archive(on) => { vm.archive(&id, on); }
                RoomAct::Unread => { vm.mark_unread(&id); }
                RoomAct::Hide => vm.confirm_hide = Some(id),
            }
        }
    }

    fn jobs(&mut self, ui: &mut egui::Ui, p: &Palette, t: f64, open: bool, w: f32) {
        let sel = self.vm.selected.clone();
        let jobs: Vec<Job> = self.vm.jobs.iter().filter(|j| sel.as_ref().is_none_or(|s| s == &j.room_id)).cloned().collect();
        let files = self.vm.files.clone();
        let full = w > lay::JOBS_W * 0.8;
        let strip = w < lay::STRIP_W + 20.0;
        let toggle = |ui: &mut egui::Ui| icons::button(ui, if open { Icon::ChevronRight } else { Icon::ChevronLeft }, if open { "Hide jobs" } else { "Show jobs" }, false, p, t).clicked();
        if strip {
            ui.vertical_centered(|ui| {
                if toggle(ui) { self.jobs_pref = Some(!open); }
                let (r, resp) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                icons::paint(ui.painter(), r, Icon::Jobs, p.dim, t);
                resp.on_hover_text(format!("{} jobs", jobs.len()));
                ui.add_space(S1);
                for j in &jobs {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                    icons::state_glyph(ui, r, j.state, p, t);
                    resp.on_hover_text(format!("{} · {}", j.title, j.state.label()));
                }
                if !files.is_empty() {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                    icons::paint(ui.painter(), r, Icon::File, p.dim, 0.0);
                    resp.on_hover_text(format!("{} result files", files.len()));
                }
            });
        } else if full {
            ui.horizontal(|ui| {
                if toggle(ui) { self.jobs_pref = Some(!open); }
                let (r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                icons::paint(ui.painter(), r, Icon::Jobs, p.dim, t);
                ui.label(egui::RichText::new(jobs.len().to_string()).color(p.dim));
            });
            ui.add_space(S1);
            if jobs.is_empty() && files.is_empty() { icons::empty(ui, Icon::Jobs, "No jobs", p); return; }
            let mut file_act: Option<(usize, bool)> = None; // (index, true = open / false = save)
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = S2;
                for j in &jobs { self.job_card(ui, p, t, j); }
                if !files.is_empty() {
                    ui.add_space(S1);
                    ui.label(egui::RichText::new("Result files").size(theme::T_SMALL).color(p.dim));
                    for (i, f) in files.iter().enumerate() {
                        egui::Frame::none().fill(p.card).stroke(Stroke::new(1.0, p.border)).rounding(Rounding::same(R_MD)).inner_margin(Margin::same(S2)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                icons::paint(ui.painter(), r, Icon::File, p.dim, 0.0);
                                ui.vertical(|ui| {
                                    let g = line(ui, &f.name, body(), p.text, ui.available_width() - 64.0);
                                    ui.add(egui::Label::new(egui::WidgetText::Galley(g)).selectable(false)).on_hover_text(&f.name);
                                    ui.label(egui::RichText::new(crate::attach::size_text(f.size)).size(theme::T_SMALL).color(p.dim));
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if icons::button_sized(ui, Icon::Save, &format!("Save {} to Downloads", f.name), false, p, t, 28.0).clicked() { file_act = Some((i, false)); }
                                    if icons::button_sized(ui, Icon::File, &format!("Open {}", f.name), false, p, t, 28.0).clicked() { file_act = Some((i, true)); }
                                });
                            });
                        });
                    }
                }
            });
            if let Some((i, open)) = file_act { if open { self.vm.open_result(i); } else { self.vm.save_result(i); } }
        }
    }

    fn job_card(&self, ui: &mut egui::Ui, p: &Palette, t: f64, j: &Job) {
        let inner_w = ui.available_width() - 2.0 * S3;
        let title = line(ui, &j.title, FontId::proportional(theme::T_BODY), p.text, inner_w - 24.0);
        let res = j.result.as_deref().map(|r| wrapped(ui, r, small(), p.dim, inner_w, 2));
        let bar = j.state == BotState::Working;
        let h = 2.0 * S3 + title.size().y.max(16.0) + res.as_ref().map_or(0.0, |g| S1 + g.size().y) + if bar { S2 + 3.0 } else { 0.0 };
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        let hv = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), theme::dur(ui.ctx(), 0.12));
        let pt = ui.painter();
        pt.rect_filled(rect, R_MD, mix(p.card, p.card_hover, hv));
        pt.rect_stroke(rect, R_MD, Stroke::new(1.0, p.border));
        let mut y = rect.top() + S3;
        icons::state_glyph(ui, Rect::from_center_size(Pos2::new(rect.left() + S3 + 8.0, y + 8.0), Vec2::splat(16.0)), j.state, p, t);
        let ty = y + 8.0 - title.size().y / 2.0;
        ui.painter().galley(Pos2::new(rect.left() + S3 + 24.0, ty), title.clone(), p.text);
        y += title.size().y.max(16.0);
        if let Some(g) = res { y += S1; let hh = g.size().y; ui.painter().galley(Pos2::new(rect.left() + S3, y), g, p.dim); y += hh; }
        if bar { // indeterminate progress: a short segment sliding along the track
            let track = Rect::from_min_size(Pos2::new(rect.left() + S3, y + S2), vec2(inner_w, 3.0));
            ui.painter().rect_filled(track, 2.0, mix(p.card, p.working, 0.2));
            let ph = ((t * 0.8) % 1.0) as f32;
            let seg = inner_w * 0.3;
            let x0 = track.left() + (inner_w - seg) * (0.5 - 0.5 * (ph * std::f32::consts::TAU).cos());
            ui.painter().rect_filled(Rect::from_min_size(Pos2::new(x0, track.top()), vec2(seg, 3.0)), 2.0, p.working);
        }
        if let Some(r) = &j.result { resp.on_hover_text(r); }
    }

    fn room(&mut self, ui: &mut egui::Ui, p: &Palette, t: f64) {
        let Some(room) = self.vm.selected_room().cloned() else {
            icons::empty(ui, Icon::Chat, self.vm.lang.t("Pick a room"), p);
            return;
        };
        let bot = self.vm.bot(&room.bot_id).cloned();
        let role = bot.map_or("Assistant".to_string(), |b| b.role);
        let state = self.vm.room_state(&room);
        let bold_font = self.fonts_live && self.fonts.as_ref().is_some_and(|f| f.bold);
        // composer first (bottom), then header (top), then strips, then the feed fills the rest
        egui::TopBottomPanel::bottom("composer").frame(egui::Frame::none().fill(p.bg).inner_margin(Margin::symmetric(S4, S3))).show_inside(ui, |ui| self.composer(ui, p, t));
        let mut cmd_pick: Option<crate::chatcmd::Cmd> = None;
        egui::TopBottomPanel::top("room_head").frame(egui::Frame::none().fill(p.bg).inner_margin(Margin::symmetric(S4, S3))).show_inside(ui, |ui| {
            self.tabs_bar(ui, p, t);
            ui.horizontal(|ui| {
                let (r, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                avatar::draw_at(ui.painter(), r, &role, state, t);
                resp.on_hover_text(role.clone());
                ui.label(egui::RichText::new(&room.title).size(theme::T_TITLE).strong());
                let (r, resp) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                icons::state_glyph(ui, r, state, p, t);
                resp.on_hover_text(state.label());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // room actions (A17, A26, A35, B10)
                    let l = self.vm.lang;
                    let r = icons::button(ui, Icon::More, "Chat actions", false, p, t);
                    let mid = r.id.with("menu");
                    if r.clicked() { ui.memory_mut(|m| m.toggle_popup(mid)); }
                    egui::popup::popup_below_widget(ui, mid, &r, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                        use crate::chatcmd::Cmd;
                        ui.set_min_width(170.0);
                        if ui.button(l.t("Branch chat")).clicked() { cmd_pick = Some(Cmd::Branch); }
                        if ui.button(l.t("Compress context")).clicked() { cmd_pick = Some(Cmd::Compress(None)); }
                        if ui.button(l.t("Subagents")).clicked() { cmd_pick = Some(Cmd::Agents); }
                        ui.separator();
                        if ui.button(l.t("Hide chat")).clicked() { cmd_pick = Some(Cmd::Hide); }
                    });
                    self.health(ui, p);
                    self.chip(ui, p, t);
                });
            });
            self.strips(ui, p, t);
        });
        if let Some(c) = cmd_pick { self.vm.run_cmd(&room.id, c); }
        let mut quote: Option<String> = None;
        let mut toasts: Vec<String> = vec![];
        let mut older = false;
        let mut prefill: Option<String> = None;
        egui::CentralPanel::default().frame(egui::Frame::none().fill(p.bg).inner_margin(Margin::symmetric(S4, 0.0))).show_inside(ui, |ui| {
            let jump = self.vm.jump.take();
            let vm = &self.vm;
            if vm.messages.is_empty() && !vm.more_messages { prefill = welcome(ui, &role, vm.lang, p); return; }
            // fade in only what arrived while this room stayed open
            let first_new = if self.seen.0 == vm.selected { self.seen.1 } else { vm.messages.len() };
            self.seen = (vm.selected.clone(), vm.messages.len());
            let starts = lay::group_starts(&vm.messages.iter().map(|m| m.author).collect::<Vec<_>>());
            let anchor = self.anchor.take();
            egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(S2);
                if vm.more_messages {
                    ui.vertical_centered(|ui| { if ui.button("Load older messages").clicked() { older = true; } });
                    ui.add_space(S2);
                }
                for (i, m) in vm.messages.iter().enumerate() {
                    let id = Id::new(("msg", &room.id, i));
                    if i >= first_new { ui.ctx().animate_value_with_time(id, 0.0, 0.0); }
                    let a = ui.ctx().animate_value_with_time(id, 1.0, theme::dur(ui.ctx(), 0.2));
                    ui.add_space(if i == 0 { 0.0 } else if starts[i] { S3 } else { 2.0 });
                    let top = ui.cursor().top();
                    if m.author == Author::Tool && !vm.show_tools { continue; }
                    let o = message(ui, id, m, starts[i], &role, state, p, t, a, bold_font, vm.compact, vm.show_reasoning);
                    toasts.extend(o.toasts);
                    match o.act { Some(MsgAct::Copy(txt)) => { ui.ctx().copy_text(txt); toasts.push("Copied".into()); } Some(MsgAct::Quote(q)) => quote = Some(q), None => {} }
                    if jump == Some(i) { ui.scroll_to_rect(Rect::from_min_max(Pos2::new(ui.min_rect().left(), top), Pos2::new(ui.min_rect().right(), ui.cursor().top())), Some(Align::Center)); }
                    if anchor == Some(i) { ui.scroll_to_rect(Rect::from_min_max(Pos2::new(ui.min_rect().left(), top), Pos2::new(ui.min_rect().right(), top + 1.0)), Some(Align::TOP)); }
                }
                ui.add_space(S2);
            });
        });
        if older { let n = self.vm.messages.len(); self.vm.load_older_messages(); self.anchor = Some(self.vm.messages.len() - n); }
        if let Some(q) = quote {
            let q: String = q.lines().map(|l| format!("> {l}\n")).collect();
            self.vm.draft = format!("{q}\n{}", self.vm.draft);
            self.focus_composer = true;
        }
        if let Some(d) = prefill { self.vm.draft = d; self.focus_composer = true; self.vm.complete_slash(); }
        if let Some(t) = toasts.into_iter().next() { self.toast(t); }
    }

    fn composer(&mut self, ui: &mut egui::Ui, p: &Palette, t: f64) {
        self.note_card(ui, p, t);
        self.composer_extras(ui, p, t);
        let vm = &mut self.vm;
        let l = vm.lang;
        let can = !vm.draft.trim().is_empty();
        let running = vm.running();
        let mut send = false;
        let mut stop = false;
        let mut open_attach = false;
        let mut detach: Option<String> = None;
        let chips: Vec<Attachment> = vm.attachments().to_vec();
        if !chips.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for a in &chips {
                    egui::Frame::none().fill(p.card).stroke(Stroke::new(1.0, p.border)).rounding(Rounding::same(R_MD)).inner_margin(Margin::symmetric(S2, 2.0)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                            icons::paint(ui.painter(), r, if a.kind == AttachKind::Image { Icon::Attach } else { Icon::File }, p.dim, 0.0);
                            ui.label(egui::RichText::new(&a.name).size(theme::T_SMALL));
                            if icons::button_sized(ui, Icon::Close, &format!("Remove {}", a.name), false, p, t, 22.0).clicked() { detach = Some(a.id.clone()); }
                        });
                    });
                }
            });
            ui.add_space(S1);
        }
        egui::Frame::none().fill(p.card).stroke(Stroke::new(1.0, p.border)).rounding(Rounding::same(R_LG + 4.0))
            .inner_margin(Margin { left: S2, right: S2, top: S2, bottom: S2 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                if icons::button(ui, Icon::Attach, "Attach an image or file (or drop it on the window)", false, p, t).clicked() { open_attach = true; }
                let id = Id::new("composer_text");
                let focused = ui.ctx().memory(|m| m.has_focus(id));
                // A28: Tab takes the first completion; A20: Up/Down recall sent messages (empty draft or already recalling)
                if focused && !vm.slash.0.is_empty() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab)) { vm.accept_slash(0); self.focus_composer = true; }
                if focused && (vm.draft.trim().is_empty() || vm.recalling()) {
                    let (up, down) = ui.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown)));
                    if (up && vm.recall(true)) || (down && vm.recall(false)) {
                        ui.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Key { key: Key::ArrowUp | Key::ArrowDown, .. })));
                    }
                }
                // Enter sends, Shift+Enter keeps the newline: eat a plain Enter before the editor sees it.
                if ui.ctx().memory(|m| m.has_focus(id)) && can {
                    send = ui.input_mut(|i| {
                        let hit = i.key_pressed(egui::Key::Enter) && !i.modifiers.shift;
                        if hit { i.events.retain(|e| !matches!(e, egui::Event::Key { key: egui::Key::Enter, .. })); }
                        hit
                    });
                }
                let w = ui.available_width() - 36.0 - S2 - if running { 36.0 + S2 } else { 0.0 };
                egui::ScrollArea::vertical().max_height(110.0).min_scrolled_height(36.0).id_salt("composer_scroll").show(ui, |ui| {
                    let r = ui.add(egui::TextEdit::multiline(&mut vm.draft).id(id).frame(false).margin(Margin::symmetric(0.0, 9.0)).desired_rows(1).desired_width(w).lock_focus(!vm.slash.0.is_empty()) // Tab takes a completion, not the focus
                        .hint_text(format!("{} · {}", l.t("Message"), l.t("Type / for commands"))));
                    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Message"));
                    if r.changed() { vm.complete_slash(); }
                    if self.focus_composer { r.request_focus(); self.focus_composer = false; }
                });
                if running && icons::round_button(ui, Icon::Stop, l.t("Stop the running turn (Esc)"), true, p, t).clicked() { stop = true; }
                if icons::round_button(ui, Icon::Send, l.t("Send (Enter)"), can, p, t).clicked() { send = can; }
            });
        });
        if send { vm.send(); }
        if stop { vm.stop(); }
        if let Some(id) = detach { vm.detach(&id); }
        if open_attach { self.dialog = Dialog::Attach { text: String::new() }; }
    }

    /// A18: open chats as tabs (shown when two or more are open). Ctrl+W closes the current one.
    fn tabs_bar(&mut self, ui: &mut egui::Ui, p: &Palette, t: f64) {
        if self.vm.tabs.len() < 2 { return; }
        let (mut pick, mut close) = (None, None);
        egui::ScrollArea::horizontal().id_salt("tabs").show(ui, |ui| ui.horizontal(|ui| {
            for id in &self.vm.tabs {
                let on = self.vm.selected.as_deref() == Some(id.as_str());
                let title: String = self.vm.tab_title(id).chars().take(24).collect();
                egui::Frame::none().fill(if on { p.card } else { p.bg }).stroke(Stroke::new(1.0, if on { p.accent } else { p.border })).rounding(Rounding::same(R_MD))
                    .inner_margin(Margin::symmetric(S2, 1.0)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if ui.add(egui::Label::new(egui::RichText::new(&title).size(theme::T_SMALL).color(if on { p.text } else { p.dim })).sense(Sense::click())).clicked() { pick = Some(id.clone()); }
                            if icons::button_sized(ui, Icon::Close, &format!("Close tab {title} ({}W)", cmd()), false, p, t, 18.0).clicked() { close = Some(id.clone()); }
                        });
                    });
            }
        }));
        ui.add_space(S1);
        if let Some(id) = pick { self.vm.select(&id); }
        if let Some(id) = close { self.vm.close_tab(&id); }
    }

    /// K5: gateway health dot from `GET /api/health` (re-read every minute).
    fn health(&self, ui: &mut egui::Ui, p: &Palette) {
        let Some(r) = self.vm.gw.load("/api/health", || crate::pages::Req::get("/api/health")) else { return };
        let ok = r.as_ref().ok().and_then(|v| v.get("ok").and_then(|s| s.as_bool())).unwrap_or(false);
        let ver = r.as_ref().ok().and_then(|v| v.get("displayVersion").and_then(|s| s.as_str()).map(|s| format!(" · version {s}"))).unwrap_or_default();
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
        ui.painter().circle_stroke(rect.center(), 4.0, Stroke::new(1.5, if ok { p.done } else { p.blocked }));
        resp.on_hover_text(if ok { format!("Gateway health: OK{ver}") } else { format!("Gateway health: {}", r.err().unwrap_or_else(|| "not OK".into())) });
    }

    /// Command output card (A28) or the subagents panel (A35) over the composer.
    fn note_card(&mut self, ui: &mut egui::Ui, p: &Palette, t: f64) {
        let Some((title, text)) = self.vm.cmd_note.clone() else { self.stop_armed = None; return }; // panel gone: a later Stop asks again
        let room = self.vm.selected.clone().unwrap_or_default();
        let mut close = false;
        egui::Frame::none().fill(p.card).stroke(Stroke::new(1.0, p.border)).rounding(Rounding::same(R_MD)).inner_margin(Margin::symmetric(S3, S2)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(self.vm.lang.t(if title == "Subagents" { "Subagents" } else { "Command" })).size(theme::T_SMALL).color(p.dim));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| { if icons::button_sized(ui, Icon::Close, "Close", false, p, t, 22.0).clicked() { close = true; } });
            });
            egui::ScrollArea::vertical().max_height(180.0).id_salt("note").show(ui, |ui| {
                if title == "Subagents" { self.agents(ui, p, t, &room); }
                else { ui.add(egui::Label::new(egui::RichText::new(&text).monospace().size(theme::T_SMALL)).selectable(true)); }
            });
        });
        ui.add_space(S1);
        if close { self.vm.cmd_note = None; self.agent_tail = None; self.vm.gw.forget("agents:*"); }
    }

    /// A35: subagents of this chat: goal, state, output, steer, stop.
    fn agents(&mut self, ui: &mut egui::Ui, p: &Palette, t: f64, room: &str) {
        use crate::pages::Req;
        use serde_json::json;
        let gw = self.vm.gw.clone();
        let key = format!("agents:list:{room}");
        let Some(r) = gw.load(&key, || Req::rpc("subagent.list", json!({"room": room}))) else { ui.horizontal(|ui| { let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover()); icons::paint(ui.painter(), r, Icon::Spinner, p.working, t); ui.label("Loading"); }); return };
        let v = match r { Ok(v) => v, Err(e) => { ui.label(egui::RichText::new(format!("Could not load subagents: {e}")).color(p.blocked)); return } };
        let list = v.get("subagents").and_then(|x| x.as_array()).cloned().unwrap_or_default();
        if list.is_empty() { ui.label(egui::RichText::new("No subagents in this chat").color(p.dim)); }
        let s = |a: &serde_json::Value, k: &str| a.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        for a in &list {
            let id = s(a, "subagent_id");
            ui.horizontal(|ui| {
                let st = s(a, "status");
                let state = match st.as_str() { "running" | "working" => BotState::Working, "failed" | "error" => BotState::Blocked, "done" | "completed" => BotState::Done, _ => BotState::Idle };
                let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                icons::state_glyph(ui, r, state, p, t);
                let goal = s(a, "goal");
                let g = line(ui, if goal.is_empty() { "Subagent" } else { &goal }, body(), p.text, (ui.available_width() - 90.0).max(40.0));
                ui.add(egui::Label::new(egui::WidgetText::Galley(g)).selectable(false)).on_hover_text(format!("{goal}\n{st} · {} tools", a.get("tool_count").and_then(|x| x.as_u64()).unwrap_or(0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // two steps: Stop sits next to Show output and cuts the subagent's work off at once
                    if state == BotState::Working && self.stop_armed.as_deref() == Some(id.as_str()) {
                        if ui.small_button("Cancel").clicked() { self.stop_armed = None; }
                        if ui.small_button(egui::RichText::new("Stop").color(p.blocked)).on_hover_text("Stop this subagent now").clicked() { self.vm.stop_subagent(room, &id); self.stop_armed = None; }
                    } else if state == BotState::Working && icons::button_sized(ui, Icon::Stop, "Stop this subagent", false, p, t, 22.0).clicked() {
                        self.stop_armed = Some(id.clone());
                    }
                    if icons::button_sized(ui, Icon::File, "Show output", false, p, t, 22.0).clicked() {
                        gw.forget(&format!("agents:tail:{id}"));
                        self.agent_tail = Some((id.clone(), String::new()));
                    }
                });
            });
            if self.agent_tail.as_ref().is_some_and(|(x, _)| x == &id) {
                if let Some(r) = gw.load(&format!("agents:tail:{id}"), || Req::rpc("subagent.tail", json!({"room": room, "subagent_id": id}))) {
                    let txt = match r { Ok(v) => v.get("text").and_then(|x| x.as_str()).unwrap_or("").to_string(), Err(e) => format!("Could not read the output: {e}") };
                    ui.add(egui::Label::new(egui::RichText::new(if txt.is_empty() { "No output yet".into() } else { txt }).monospace().size(theme::T_SMALL)));
                }
                if a.get("accepting_steer").and_then(|x| x.as_bool()).unwrap_or(false) {
                    ui.horizontal(|ui| {
                        let r = ui.add(egui::TextEdit::singleline(&mut self.steer_text).hint_text("Steer this subagent").desired_width(ui.available_width() - 40.0));
                        let go = icons::button_sized(ui, Icon::Send, "Send to the subagent", false, p, t, 22.0).clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
                        if go && !self.steer_text.trim().is_empty() {
                            gw.run(&format!("agents:steer:{id}"), Req::act("subagent.steer", json!({"room": room, "subagent_id": id, "text": self.steer_text.trim()})));
                            self.steer_text.clear();
                            self.vm.status = "Sent to the subagent".into();
                        }
                    });
                }
            }
        }
    }

    /// Slash completions (A28), queued sends (A16) and parked drafts (A34) over the composer.
    fn composer_extras(&mut self, ui: &mut egui::Ui, p: &Palette, t: f64) {
        let vm = &mut self.vm;
        let l = vm.lang;
        if vm.draft.starts_with('/') && !vm.draft.contains(char::is_whitespace) { vm.complete_slash(); } else if !vm.slash.0.is_empty() { vm.slash = (vec![], 0); }
        let mut take = None;
        if !vm.slash.0.is_empty() {
            egui::Frame::none().fill(p.card).stroke(Stroke::new(1.0, p.border)).rounding(Rounding::same(R_MD)).inner_margin(Margin::same(S1)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().max_height(160.0).id_salt("slash").show(ui, |ui| {
                    for (i, c) in vm.slash.0.iter().enumerate() {
                        let r = ui.horizontal(|ui| {
                            let r = ui.selectable_label(i == 0, egui::RichText::new(&c.display).monospace());
                            if !c.meta.is_empty() { ui.label(egui::RichText::new(&c.meta).size(theme::T_SMALL).color(p.dim)); }
                            r
                        }).inner;
                        if r.clicked() { take = Some(i); }
                    }
                });
            });
            ui.add_space(S1);
        }
        if let Some(i) = take { vm.accept_slash(i); self.focus_composer = true; }
        let (queued, parked) = (vm.queued_here().to_vec(), vm.parked_here().to_vec());
        let can_park = !vm.draft.trim().is_empty();
        if queued.is_empty() && parked.is_empty() && !can_park { return; }
        let mut un = None;
        let mut park = false;
        ui.horizontal_wrapped(|ui| {
            if !queued.is_empty() {
                let r = ui.label(egui::RichText::new(format!("{} ({})", l.t("Queued"), queued.len())).size(theme::T_SMALL).color(p.working));
                r.on_hover_text(queued.join("\n—\n"));
            }
            for (i, d) in parked.iter().enumerate() {
                let short: String = d.chars().take(24).collect();
                if ui.button(egui::RichText::new(format!("Draft: {short}")).size(theme::T_SMALL)).on_hover_text(format!("Bring back this draft\n\n{d}")).clicked() { un = Some(i); }
            }
            if can_park && icons::button_sized(ui, Icon::Save, l.t("Park draft"), false, p, t, 22.0).clicked() { park = true; }
        });
        if park { vm.park(); }
        if let Some(i) = un { vm.unpark(i); self.focus_composer = true; }
    }

    /// I4: command palette (Ctrl+K): chats, pages and commands in one list.
    fn palette_box(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some((mut q, mut sel)) = self.palette.take() else { return };
        let l = self.vm.lang;
        enum Go { Room(String), Page(usize), New, Settings, Theme, Search }
        let ql = q.trim().to_lowercase();
        let hit = |s: &str| ql.is_empty() || s.to_lowercase().contains(&ql);
        let mut items: Vec<(String, Go)> = vec![];
        for (n, g) in [(l.t("New chat"), Go::New), (l.t("Settings"), Go::Settings), (if self.vm.dark { l.t("Light theme") } else { l.t("Dark theme") }, Go::Theme), (l.t("Search rooms"), Go::Search)] {
            if hit(n) { items.push((n.to_string(), g)); }
        }
        for (i, pg) in self.pages.iter().enumerate() { if hit(pg.title()) { items.push((pg.title().to_string(), Go::Page(i))); } }
        for i in self.vm.room_order("") { let r = &self.vm.rooms[i]; if hit(&r.title) { items.push((r.title.clone(), Go::Room(r.id.clone()))); } }
        items.truncate(40);
        sel = sel.min(items.len().saturating_sub(1));
        let (up, down, enter) = ctx.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::ArrowUp), i.consume_key(Modifiers::NONE, Key::ArrowDown), i.consume_key(Modifiers::NONE, Key::Enter)));
        if up { sel = sel.saturating_sub(1); }
        if down && sel + 1 < items.len() { sel += 1; }
        let mut go = if enter { Some(sel) } else { None };
        egui::Window::new(l.t("Command palette")).title_bar(false).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_TOP, [0.0, 60.0])
            .frame(egui::Frame::window(&ctx.style()).fill(p.card).stroke(Stroke::new(1.0, p.border)).rounding(Rounding::same(R_MD)).inner_margin(Margin::same(S3)))
            .show(ctx, |ui| {
                ui.set_width(420.0);
                let r = ui.add(egui::TextEdit::singleline(&mut q).id(Id::new("palette_q")).hint_text(l.t("Type to find chats, pages and commands")).desired_width(f32::INFINITY));
                r.request_focus();
                if r.changed() { sel = 0; }
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for (i, (n, g)) in items.iter().enumerate() {
                        let icon = match g { Go::Room(_) => Icon::Chat, Go::Page(i) => self.pages[*i].icon(), Go::New => Icon::Add, Go::Settings => Icon::Settings, Go::Theme => Icon::Sun, Go::Search => Icon::Search };
                        let r = ui.horizontal(|ui| {
                            let (rr, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                            icons::paint(ui.painter(), rr, icon, p.dim, 0.0);
                            ui.selectable_label(i == sel, n)
                        }).inner;
                        if i == sel && (up || down) { r.scroll_to_me(None); }
                        if r.clicked() { go = Some(i); }
                    }
                    if items.is_empty() { ui.label(egui::RichText::new(l.t("No match")).color(p.dim)); }
                });
            });
        match go.and_then(|i| items.into_iter().nth(i)).map(|x| x.1) {
            None => self.palette = Some((q, sel)),
            Some(Go::Room(id)) => { self.vm.screen = Screen::Room; self.vm.select(&id); self.focus_composer = true; }
            Some(Go::Page(i)) => self.vm.screen = Screen::Page(i),
            Some(Go::New) => { self.vm.screen = Screen::Room; self.vm.new_chat(); self.focus_composer = true; }
            Some(Go::Settings) => self.vm.screen = Screen::Settings,
            Some(Go::Theme) => { self.vm.dark = !self.vm.dark; self.vm.persist(); }
            Some(Go::Search) => { self.vm.screen = Screen::Room; self.rooms_pref = Some(true); self.search = Some(String::new()); self.focus_search = true; }
        }
    }

    /// Settings: a centred card. Add a field = one `field(..)` call in the marked block.
    fn settings_screen(&mut self, ui: &mut egui::Ui, p: &Palette, t: f64) {
        let w = ui.available_width().min(480.0) - 2.0 * S4;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let vm = &mut self.vm;
        ui.add_space(S4);
        ui.vertical_centered(|ui| {
            ui.allocate_ui(vec2(w.max(240.0), 0.0), |ui| {
                egui::Frame::none().fill(p.card).stroke(Stroke::new(1.0, p.border)).rounding(Rounding::same(R_LG)).inner_margin(Margin::same(S4)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.horizontal(|ui| {
                            if icons::button(ui, Icon::Back, "Back (Esc)", false, p, t).clicked() { vm.screen = Screen::Room; }
                            ui.label(egui::RichText::new("Settings").size(theme::T_TITLE).strong());
                        });
                        ui.add_space(S3);
                        // --- fields (one `field` call each) ---
                        field(ui, p, "Gateway URL", |ui| ui.add(egui::TextEdit::singleline(&mut vm.gateway_url).desired_width(f32::INFINITY).hint_text("https://")));
                        field(ui, p, "Private CA file (PEM)", |ui| ui.add(egui::TextEdit::singleline(&mut vm.extra_ca_path).desired_width(f32::INFINITY).hint_text("Optional: CA file of a private gateway")));
                        if matches!(vm.auth, AuthState::SignedOut | AuthState::Failed(_)) {
                            field(ui, p, "Pairing code", |ui| {
                                let r = ui.add(egui::TextEdit::singleline(&mut vm.pair_code).desired_width(f32::INFINITY).hint_text("9 digits from `hermes pair new` on the host"));
                                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) { vm.pair(); }
                                r
                            });
                        }
                        field(ui, p, "Text size", |ui| {
                            ui.scope(|ui| {
                                ui.visuals_mut().widgets.inactive.bg_fill = mix(p.card, p.text, 0.25); // the rail must show on the card
                                ui.spacing_mut().slider_width = 200.0;
                                // While dragging, only a local value moves: zooming the UI under the pointer would fight the drag.
                                let eid = Id::new("font_scale_edit");
                                let mut v: f32 = ui.data(|d| d.get_temp(eid)).unwrap_or(vm.font_scale);
                                let r = ui.add(egui::Slider::new(&mut v, crate::settings::SCALE_MIN..=crate::settings::SCALE_MAX).step_by(0.05)
                                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).custom_parser(|s| s.trim().trim_end_matches('%').parse::<f64>().ok().map(|v| v / 100.0)));
                                if r.dragged() { ui.data_mut(|d| d.insert_temp(eid, v)); }
                                else {
                                    ui.data_mut(|d| d.remove_temp::<f32>(eid));
                                    if (v - vm.font_scale).abs() > 1e-4 { vm.font_scale = v; vm.persist(); }
                                }
                                r
                            }).inner
                        });
                        ui.add_space(S2);
                        let mut compact = vm.compact;
                        if ui.checkbox(&mut compact, "Compact rows and bubbles").changed() { vm.compact = compact; vm.persist(); }
                        let mut reduced = vm.reduced_motion;
                        if ui.checkbox(&mut reduced, "Reduce motion (no pulses, spinners or fades)").changed() { vm.set_reduced_motion(reduced); vm.persist(); }
                        let mut note = vm.notifications;
                        if ui.checkbox(&mut note, "Desktop notifications (they never show message text)").changed() { vm.notifications = note; vm.persist(); }
                        let l = vm.lang;
                        let mut b = vm.show_reasoning;
                        if ui.checkbox(&mut b, l.t("Show thinking")).changed() { vm.show_reasoning = b; vm.persist(); }
                        let mut b = vm.show_tools;
                        if ui.checkbox(&mut b, l.t("Show tool rows")).changed() { vm.show_tools = b; vm.persist(); }
                        let mut b = vm.reopen_last;
                        if ui.checkbox(&mut b, l.t("Reopen the last chat at start")).changed() { vm.reopen_last = b; vm.persist(); }
                        let mut b = vm.high_contrast;
                        if ui.checkbox(&mut b, l.t("High contrast")).changed() { vm.high_contrast = b; vm.persist(); }
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(l.t("Language")).color(p.dim));
                            let before = vm.lang;
                            ui.selectable_value(&mut vm.lang, crate::i18n::Lang::En, "English");
                            ui.selectable_value(&mut vm.lang, crate::i18n::Lang::Th, "ไทย");
                            if vm.lang != before { vm.persist(); }
                        });
                        // K1: gateways used before; click fills the URL
                        let saved = vm.saved_gateways().to_vec();
                        if saved.len() > 1 || saved.first().is_some_and(|g| g != &vm.gateway_url) {
                            ui.add_space(S2);
                            ui.label(egui::RichText::new(l.t("Saved gateways")).size(theme::T_SMALL).color(p.dim));
                            let mut forget = None;
                            for g in &saved {
                                ui.horizontal(|ui| {
                                    if ui.selectable_label(g == &vm.gateway_url, g).on_hover_text("Use this gateway (then Save or Sign in)").clicked() { vm.gateway_url = g.clone(); }
                                    if icons::button_sized(ui, Icon::Close, "Forget this gateway", false, p, t, 20.0).clicked() { forget = Some(g.clone()); }
                                });
                            }
                            if let Some(g) = forget { vm.forget_gateway(&g); }
                        }
                        ui.add_space(S2); crate::update::section(ui, p, t);
                        // --- end fields ---
                        ui.add_space(S4);
                        ui.horizontal(|ui| {
                            let busy = vm.auth == AuthState::SigningIn;
                            let (ic, txt, col) = match &vm.auth {
                                AuthState::SignedIn => (Icon::Check, "Signed in", p.done),
                                AuthState::SigningIn => (Icon::Spinner, "Waiting for browser", p.working),
                                AuthState::Failed(_) => (Icon::Blocked, "Sign-in failed", p.blocked),
                                AuthState::Demo => (Icon::Bot, "Demo", p.dim),
                                AuthState::SignedOut => (Icon::Dot, "Signed out", p.idle),
                            };
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                            icons::paint(ui.painter(), r, ic, col, t);
                            let resp = ui.label(egui::RichText::new(txt).color(p.dim));
                            if let AuthState::Failed(e) = &vm.auth { resp.on_hover_text(e.clone()); }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if vm.auth == AuthState::SignedIn {
                                    if icons::button(ui, Icon::SignOut, "Sign out", false, p, t).clicked() { vm.sign_out(); }
                                } else if busy {
                                    if icons::button(ui, Icon::Close, "Cancel sign-in", false, p, t).clicked() { vm.sign_out(); }
                                } else if vm.auth != AuthState::Demo && primary(ui, p, Icon::SignIn, "Sign in").clicked() { vm.sign_in(); }
                                if !busy && !vm.pair_code.trim().is_empty() && primary(ui, p, Icon::SignIn, "Pair").clicked() { vm.pair(); }
                                if primary(ui, p, Icon::Check, "Save").clicked() { vm.save_settings(); }
                            });
                        });
                    });
                });
            });
        });
        });
    }
}

/// A36: empty chat. Returns a draft when a starter is picked.
fn welcome(ui: &mut egui::Ui, role: &str, l: crate::i18n::Lang, p: &Palette) -> Option<String> {
    let mut out = None;
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.3).max(S4));
        let (r, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
        avatar::draw_at(ui.painter(), r, role, BotState::Idle, 0.0);
        ui.add_space(S2);
        ui.label(egui::RichText::new(l.t("Start a conversation")).size(theme::T_TITLE).strong());
        ui.label(egui::RichText::new(format!("{role} · {} · {}", l.t("Type / for commands"), l.t("Drop a file to attach it"))).color(p.dim));
        ui.add_space(S3);
        ui.horizontal_wrapped(|ui| {
            for s in ["What can you do?", "Summarize where we are", "/help"] { if ui.button(s).clicked() { out = Some(s.to_string()); } }
        });
    });
    out
}

#[derive(Clone, Copy)]
enum RoomAct { Rename, Pin(bool), Archive(bool), Unread, Delete, Hide }

pub(crate) enum MsgAct { Copy(String), Quote(String) }
pub(crate) struct MsgOut { act: Option<MsgAct>, toasts: Vec<String> }

/// Small count pill at the top-right of `rect` (not drawn for 0).
/// Server hits for the current search text that are not already in the local list.
fn server_hits(vm: &ViewModel, search: Option<&str>, shown: &[usize]) -> Vec<SearchHit> {
    let q = search.unwrap_or("").trim();
    if q.is_empty() || vm.search_results.query != q { return vec![]; }
    vm.search_results.hits.iter().filter(|h| !shown.iter().any(|&i| vm.rooms[i].id == h.id)).cloned().collect()
}

fn badge(ui: &egui::Ui, rect: Rect, n: u32, col: Color32, p: &Palette) {
    if n > 0 { badge_at(ui, rect.right_top() + vec2(-3.0, 5.0), n, col, p); }
}
fn badge_at(ui: &egui::Ui, c: Pos2, n: u32, col: Color32, p: &Palette) {
    let txt = if n > 99 { "99+".to_string() } else { n.to_string() };
    let g = ui.fonts(|f| f.layout_no_wrap(txt, FontId::proportional(10.5), contrast_text(col, p)));
    let size = vec2((g.size().x + 8.0).max(16.0), 16.0);
    let r = Rect::from_center_size(c, size);
    ui.painter().rect_filled(r, 8.0, col);
    ui.painter().galley(r.center() - g.size() / 2.0, g, contrast_text(col, p));
}
fn contrast_text(bg: Color32, p: &Palette) -> Color32 { if theme::contrast(p.on_accent, bg) >= theme::contrast(p.bg, bg) { p.on_accent } else { p.bg } }

/// Labelled control: the label is linked to the control so assistive tech reads it as the control's name.
fn field(ui: &mut egui::Ui, p: &Palette, label: &str, add: impl FnOnce(&mut egui::Ui) -> egui::Response) {
    let l = ui.label(egui::RichText::new(label).size(theme::T_SMALL).color(p.dim));
    let r = add(ui);
    r.labelled_by(l.id);
}

/// Filled accent button with icon and short label.
fn primary(ui: &mut egui::Ui, p: &Palette, icon: Icon, label: &str) -> egui::Response {
    let g = line(ui, label, body(), p.on_accent, 200.0);
    let size = vec2(S3 + 16.0 + S1 + g.size().x + S3, 32.0);
    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let h = ui.ctx().animate_bool_with_time(r.id, r.hovered() || r.has_focus(), theme::dur(ui.ctx(), 0.12));
    let k = if r.is_pointer_button_down_on() { 0.97 } else { 1.0 };
    let rect = Rect::from_center_size(rect.center(), rect.size() * k);
    ui.painter().rect_filled(rect, R_MD, mix(p.accent, p.text, 0.12 * h));
    if r.has_focus() { ui.painter().rect_stroke(rect.expand(2.0), R_MD, Stroke::new(2.0, p.accent)); }
    icons::paint(ui.painter(), Rect::from_center_size(Pos2::new(rect.left() + S3 + 8.0, rect.center().y), Vec2::splat(16.0)), icon, p.on_accent, 0.0);
    ui.painter().galley(Pos2::new(rect.left() + S3 + 16.0 + S1, rect.center().y - g.size().y / 2.0), g, p.on_accent);
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Per-message "more" button (keyboard reachable) and its menu. Right click on the bubble opens it too.
fn msg_menu(ui: &mut egui::Ui, id: Id, btn: Rect, row_hover: bool, bubble: Rect, text: &str, p: &Palette) -> Option<MsgAct> {
    let r = ui.interact(btn, id.with("more"), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Message actions"));
    let mid = id.with("menu");
    let open = ui.memory(|m| m.is_popup_open(mid));
    let right_click = ui.input(|i| i.pointer.secondary_clicked()) && ui.rect_contains_pointer(bubble);
    if r.clicked() || right_click { ui.memory_mut(|m| m.toggle_popup(mid)); }
    if row_hover || r.has_focus() || open {
        ui.painter().rect_filled(btn, R_MD, mix(p.card, p.card_hover, if r.hovered() { 1.0 } else { 0.0 }));
        icons::paint(ui.painter(), btn.shrink(5.0), Icon::More, if r.hovered() { p.text } else { p.dim }, 0.0);
    }
    if r.has_focus() { ui.painter().rect_stroke(btn.expand(1.0), R_MD, Stroke::new(2.0, p.accent)); }
    let r = r.on_hover_text("Message actions");
    let mut act = None;
    egui::popup::popup_below_widget(ui, mid, &r, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        ui.set_min_width(150.0);
        if ui.button("Copy message").clicked() { act = Some(MsgAct::Copy(text.to_string())); }
        if ui.button("Quote in reply").clicked() { act = Some(MsgAct::Quote(text.to_string())); }
    });
    act
}

/// One chat bubble. Bot bubbles render Markdown and get the avatar at the start of a group; the time shows on hover only.
#[allow(clippy::too_many_arguments)]
fn message(ui: &mut egui::Ui, id: Id, m: &Message, start: bool, role: &str, state: BotState, p: &Palette, t: f64, alpha: f32, bold_font: bool, compact: bool, think: bool) -> MsgOut {
    if m.author == Author::Tool { tool_row(ui, id, m, p, alpha); return MsgOut { act: None, toasts: vec![] }; }
    let user = m.author == Author::User;
    let (avail, pad) = (ui.available_width(), if compact { vec2(S2, S1 + 2.0) } else { vec2(S3, S2 + 2.0) });
    let lead = if user { 0.0 } else { 28.0 + S2 };
    let max = lay::bubble_max(avail - lead - 30.0);
    let mut out = MsgOut { act: None, toasts: vec![] };
    let (bubble, row_top);
    if user {
        let g = wrapped(ui, &m.text, body(), p.on_accent, max - 2.0 * pad.x, usize::MAX);
        let size = g.size() + 2.0 * pad;
        let x = ui.max_rect().right() - size.x;
        let (row, _) = ui.allocate_exact_size(vec2(avail, size.y), Sense::hover());
        bubble = Rect::from_min_size(Pos2::new(x, row.top()), size);
        row_top = row.top();
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(row));
        c.set_opacity(alpha);
        c.painter().rect_filled(bubble, Rounding::same(R_LG - 2.0), p.accent);
        c.put(Rect::from_min_size(bubble.min + pad, g.size()), egui::Label::new(egui::WidgetText::Galley(g)).selectable(true));
    } else {
        let top_left = ui.cursor().min;
        row_top = top_left.y;
        bubble = ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(lead);
            ui.scope(|ui| {
                ui.set_opacity(alpha);
                ui.set_max_width(max);
                egui::Frame::none().fill(p.bubble_bot).rounding(Rounding::same(R_LG - 2.0)).inner_margin(Margin::symmetric(pad.x, pad.y)).show(ui, |ui| {
                    // blocks stack downwards (the row around this bubble runs left to right)
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        if let Some(r) = &m.reasoning { // A24: the bot's thinking, folded unless "Show thinking" is on
                            egui::CollapsingHeader::new(egui::RichText::new("Thinking").size(theme::T_SMALL).color(p.dim)).id_salt(id.with(("think", think))).default_open(think).show(ui, |ui| {
                                ui.label(egui::RichText::new(r).size(theme::T_SMALL).color(p.dim).italics());
                            });
                        }
                        let s = mdview::Style { p, bold_font, size: theme::T_BODY, color: p.text };
                        out.toasts = mdview::render(ui, &markdown::parse(&m.text), &s);
                    });
                }).response.rect
            }).inner
        }).inner;
        if start { avatar::draw_at(ui.painter(), Rect::from_min_size(top_left, Vec2::splat(28.0)), role, state, t); }
    }
    let row = Rect::from_min_max(Pos2::new(bubble.left() - 34.0, row_top), Pos2::new(bubble.right() + 34.0, bubble.bottom()));
    let hovered = ui.rect_contains_pointer(row);
    let bx = if user { bubble.left() - S1 - 24.0 } else { bubble.right() + S1 };
    out.act = msg_menu(ui, id, Rect::from_min_size(Pos2::new(bx, bubble.top()), Vec2::splat(24.0)), hovered, bubble, &m.text, p);
    if hovered {
        if let Some(at) = m.at {
            let tg = line(ui, &lay::clock(at), small(), p.dim, 120.0);
            let px = if user { bubble.left() - S2 - tg.size().x - 28.0 } else { bubble.right() + S2 + 28.0 };
            if px > 0.0 { ui.painter().galley(Pos2::new(px, bubble.bottom() - tg.size().y - 2.0), tg, p.dim); }
        }
    }
    out
}

/// A23: one tool row, folded to a single dim line ("tool · first line"); click unfolds the output (first 60 lines).
fn tool_row(ui: &mut egui::Ui, id: Id, m: &Message, p: &Palette, alpha: f32) {
    let open_id = id.with("open");
    let open = ui.data(|d| d.get_temp::<bool>(open_id).unwrap_or(false));
    let name = m.tool.clone().unwrap_or_else(|| "Tool".into());
    let first = m.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let head = if first.is_empty() { name.clone() } else { format!("{name} · {first}") };
    ui.add_space(2.0);
    let r = ui.horizontal(|ui| {
        ui.set_opacity(alpha);
        ui.add_space(28.0 + S2);
        let (ir, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
        icons::paint(ui.painter(), ir, if open { Icon::ChevronLeft } else { Icon::ChevronRight }, p.dim, 0.0);
        let g = line(ui, &head, small(), p.dim, (ui.available_width() - 40.0).max(40.0));
        ui.add(egui::Label::new(egui::WidgetText::Galley(g)).selectable(false).sense(Sense::click()))
    }).inner;
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Tool output: {name}")));
    if r.has_focus() { ui.painter().rect_stroke(r.rect.expand(2.0), R_MD, Stroke::new(2.0, p.accent)); }
    if r.clicked() && !m.text.trim().is_empty() { ui.data_mut(|d| d.insert_temp(open_id, !open)); }
    if open {
        let body: String = m.text.lines().take(60).collect::<Vec<_>>().join("\n");
        ui.horizontal(|ui| {
            ui.add_space(28.0 + S2 + 14.0);
            egui::Frame::none().fill(p.card).stroke(Stroke::new(1.0, p.border)).rounding(Rounding::same(R_MD)).inner_margin(Margin::same(S2)).show(ui, |ui| {
                ui.set_max_width(lay::bubble_max(ui.available_width()));
                ui.add(egui::Label::new(egui::RichText::new(body).monospace().size(theme::T_SMALL).color(p.text)).selectable(true));
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(app: &mut CommroomApp, ctx: &egui::Context, w: f32, h: f32) -> egui::FullOutput {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, h))), ..Default::default() };
        ctx.run(input, |ctx| app.frame(ctx))
    }
    /// Smoke: every screen/theme/width lays out without panicking, and an idle frame asks for no repaint.
    #[test]
    fn frames_run_in_all_modes() {
        for dark in [true, false] {
            for (w, settings) in [(1100.0, false), (700.0, false), (640.0, true), (1100.0, true)] {
                let mut app = CommroomApp::new(Box::new(FakeBackend::default()));
                app.vm.dark = dark;
                if settings { app.vm.screen = Screen::Settings; }
                let ctx = egui::Context::default();
                for _ in 0..3 {
                    let out = run(&mut app, &ctx, w, 420.0);
                    assert!(!out.shapes.is_empty());
                }
            }
        }
    }
    #[test]
    fn markdown_thai_dialogs_menus_and_compact_lay_out() {
        for (room, compact, motion) in [("r1", false, false), ("r3", true, true), ("r2", false, false)] {
            let mut app = CommroomApp::new(Box::new(FakeBackend::default()));
            app.vm.select(room);
            app.vm.compact = compact;
            app.vm.reduced_motion = motion;
            app.vm.font_scale = 1.3;
            let ctx = egui::Context::default();
            for _ in 0..4 { run(&mut app, &ctx, 1100.0, 700.0); }
            for d in [Dialog::Rename { id: "r1".into(), text: "x".into() }, Dialog::Delete { id: "r1".into() }, Dialog::ClearGoal, Dialog::Attach { text: String::new() }] {
                app.dialog = d;
                run(&mut app, &ctx, 1100.0, 700.0);
            }
            app.dialog = Dialog::None;
            app.search = Some("rel".into());
            run(&mut app, &ctx, 700.0, 500.0);
        }
    }
    /// Idle = no frames asked: with reduced motion and nothing queued, a frame schedules no repaint.
    #[test]
    fn idle_frame_requests_no_repaint() {
        let mut app = CommroomApp::new(Box::new(FakeBackend::default()));
        app.vm.reduced_motion = true;
        let ctx = egui::Context::default();
        let mut out = None;
        for n in 0..40 { // 4 s of simulated time lets every ease and scroll settle
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))), time: Some(n as f64 * 0.1), ..Default::default() };
            out = Some(ctx.run(input, |ctx| app.frame(ctx)));
        }
        let v = out.unwrap().viewport_output.values().next().unwrap().repaint_delay;
        assert!(v > std::time::Duration::from_secs(3600), "idle frame wants a repaint in {v:?}");
    }
    fn key(k: Key, m: Modifiers) -> egui::Event { egui::Event::Key { key: k, physical_key: Some(k), pressed: true, repeat: false, modifiers: m } }
    fn run_keys(app: &mut CommroomApp, ctx: &egui::Context, ev: Vec<egui::Event>) {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100.0, 700.0))), events: ev, modifiers: Modifiers::NONE, ..Default::default() };
        let _ = ctx.run(input, |ctx| app.frame(ctx));
    }
    #[test]
    fn composer_recall_slash_agents_contrast_and_thai() {
        let mut app = CommroomApp::new(Box::new(FakeBackend::default()));
        let ctx = egui::Context::default();
        app.vm.select("r1");
        let last = app.vm.messages.iter().rev().find(|m| m.author == Author::User).map(|m| m.text.clone()).expect("demo has a user line");
        app.focus_composer = true;
        for _ in 0..3 { run(&mut app, &ctx, 1100.0, 700.0); }
        run_keys(&mut app, &ctx, vec![key(Key::ArrowUp, Modifiers::NONE)]);
        assert_eq!(app.vm.draft, last);
        app.vm.draft = "/he".into();
        for _ in 0..2 { run(&mut app, &ctx, 1100.0, 700.0); }
        assert!(!app.vm.slash.0.is_empty());
        run_keys(&mut app, &ctx, vec![key(Key::Tab, Modifiers::NONE)]);
        assert!(app.vm.draft.starts_with('/') && app.vm.draft.ends_with(' '));
        assert!(ctx.memory(|m| m.has_focus(Id::new("composer_text"))), "Tab accept keeps the caret in the composer");
        app.vm.run_cmd("r1", crate::chatcmd::Cmd::Agents);
        app.vm.high_contrast = true;
        app.vm.lang = crate::i18n::Lang::Th;
        for _ in 0..3 { run(&mut app, &ctx, 1100.0, 700.0); }
        assert!(app.vm.cmd_note.is_some());
        app.vm.screen = Screen::Settings;
        for _ in 0..2 { run(&mut app, &ctx, 1100.0, 700.0); }
    }
    #[test]
    fn shortcuts_search_new_chat_settings_and_esc_order() {
        let mut app = CommroomApp::new(Box::new(FakeBackend::default()));
        let ctx = egui::Context::default();
        for _ in 0..3 { run(&mut app, &ctx, 1100.0, 700.0); }
        let n = app.vm.rooms.len();
        run_keys(&mut app, &ctx, vec![key(Key::N, Modifiers::COMMAND)]);
        assert_eq!(app.vm.rooms.len(), n + 1);
        // Ctrl+K: palette; typing filters, Enter runs the row, Esc closes it first
        run_keys(&mut app, &ctx, vec![key(Key::K, Modifiers::COMMAND)]);
        assert!(app.palette.is_some());
        run_keys(&mut app, &ctx, vec![egui::Event::Text("new chat".into())]);
        run_keys(&mut app, &ctx, vec![key(Key::Enter, Modifiers::NONE)]);
        assert!(app.palette.is_none());
        assert_eq!(app.vm.rooms.len(), n + 2);
        run_keys(&mut app, &ctx, vec![key(Key::K, Modifiers::COMMAND)]);
        run_keys(&mut app, &ctx, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(app.palette.is_none() && app.vm.screen == Screen::Room);
        // Ctrl+W closes the open tab
        let open = app.vm.tabs.len();
        run_keys(&mut app, &ctx, vec![key(Key::W, Modifiers::COMMAND)]);
        assert_eq!(app.vm.tabs.len(), open - 1);
        run_keys(&mut app, &ctx, vec![key(Key::F, Modifiers::COMMAND | Modifiers::SHIFT)]);
        assert!(app.search.is_some());
        run_keys(&mut app, &ctx, vec![key(Key::Comma, Modifiers::COMMAND)]);
        assert_eq!(app.vm.screen, Screen::Settings);
        // Esc order: settings first (search is still open but settings is on top? no: search closes first)
        run_keys(&mut app, &ctx, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(app.search.is_none() && app.vm.screen == Screen::Settings);
        run_keys(&mut app, &ctx, vec![key(Key::Escape, Modifiers::NONE)]);
        assert_eq!(app.vm.screen, Screen::Room);
        // dialog beats everything; running turn stops last
        app.dialog = Dialog::ClearGoal;
        app.vm.select("r1");
        app.vm.draft = "go".into();
        app.vm.send();
        for _ in 0..3 { run(&mut app, &ctx, 1100.0, 700.0); }
        assert!(app.vm.running());
        run_keys(&mut app, &ctx, vec![key(Key::Escape, Modifiers::NONE)]);
        assert_eq!(app.dialog, Dialog::None);
        assert!(app.vm.running());
        // Hide asks first; Esc cancels without hiding
        app.vm.confirm_hide = Some("r1".into());
        for _ in 0..2 { run(&mut app, &ctx, 1100.0, 700.0); }
        run_keys(&mut app, &ctx, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(app.vm.confirm_hide.is_none() && !app.vm.hidden.contains("r1") && app.vm.running());
        run_keys(&mut app, &ctx, vec![key(Key::Escape, Modifiers::NONE)]);
        for _ in 0..3 { run(&mut app, &ctx, 1100.0, 700.0); }
        assert!(!app.vm.running());
    }
    #[test]
    fn copy_goes_to_the_clipboard_output() {
        let mut app = CommroomApp::new(Box::new(FakeBackend::default()));
        let ctx = egui::Context::default();
        for _ in 0..3 { run(&mut app, &ctx, 1100.0, 700.0); }
        let out = ctx.run(egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100.0, 700.0))), ..Default::default() }, |ctx| {
            ctx.copy_text("hello".into());
        });
        assert_eq!(out.platform_output.copied_text, "hello");
    }
}
