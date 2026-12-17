//! Boxes over the room: confirm dialogs, the approval box, plus the goal / approval strips and the status chip.
use crate::backend::*;
use crate::icons::{self, Icon};
use crate::theme::{self, Palette, R_MD, S1, S2, S3, S4};
use crate::vm::Screen;
use crate::view::{body, line, small, CommroomApp, Dialog};
use eframe::egui::{self, vec2, Align, Layout, Margin, Rounding, Sense, Stroke};

impl CommroomApp {
    /// Connection chip: dot + "Connected · This computer · role". Readable labels only; the host is in the tooltip.
    pub(crate) fn chip(&self, ui: &mut egui::Ui, p: &Palette, _t: f64) {
        let (st, text, host) = (self.vm.chip_state(), self.vm.chip_text(), self.vm.chip_host());
        let col = match st { ConnState::Connected => p.done, ConnState::Connecting | ConnState::Reconnecting => p.working, ConnState::NotConnected => p.blocked };
        let g = line(ui, &text, small(), p.dim, (ui.available_width() - 22.0).max(40.0));
        let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 20.0, 20.0), Sense::hover());
        ui.painter().circle_filled(rect.left_center() + vec2(5.0, 0.0), 4.0, col);
        ui.painter().galley(egui::pos2(rect.left() + 14.0, rect.center().y - g.size().y / 2.0), g, p.dim);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("Connection: {text}")));
        resp.on_hover_text(if host.is_empty() { text } else { format!("{text}\nGateway: {host}") });
    }

    /// Goal and approval strips under the room header.
    pub(crate) fn strips(&mut self, ui: &mut egui::Ui, p: &Palette, t: f64) {
        if let Some(g) = self.vm.goal.clone() {
            ui.add_space(S2);
            let mut act = None;
            let mut clear = false;
            egui::Frame::none().fill(p.card).stroke(Stroke::new(1.0, p.border)).rounding(Rounding::same(R_MD)).inner_margin(Margin::symmetric(S3, S2)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Goal").size(theme::T_SMALL).color(p.dim));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Clear").on_hover_text("Clear this goal").clicked() { clear = true; }
                        match g.state {
                            GoalState::Active => if ui.button("Pause").clicked() { act = Some(GoalAction::Pause); },
                            GoalState::Paused => if ui.button("Resume").clicked() { act = Some(GoalAction::Resume); },
                            GoalState::Done => {}
                        }
                        if g.waiting && ui.button("Skip wait").on_hover_text("Stop waiting and let the bot continue").clicked() { act = Some(GoalAction::Unwait); }
                        let st = match g.state { GoalState::Active if g.waiting => "Waiting", GoalState::Active => "Active", GoalState::Paused => "Paused", GoalState::Done => "Done" };
                        ui.label(egui::RichText::new(format!("{st} · {} turns", g.turns)).size(theme::T_SMALL).color(p.dim));
                        let gal = line(ui, &g.text, body(), p.text, ui.available_width().max(40.0));
                        ui.add(egui::Label::new(egui::WidgetText::Galley(gal)).selectable(false)).on_hover_text(&g.text);
                    });
                });
            });
            if let Some(a) = act { self.vm.goal_action(a); }
            if clear { self.dialog = Dialog::ClearGoal; }
        }
        if let Some(a) = self.vm.pending_approval().cloned() {
            ui.add_space(S2);
            let mut review = false;
            egui::Frame::none().fill(theme::mix(p.card, p.blocked, 0.12)).stroke(Stroke::new(1.0, p.blocked)).rounding(Rounding::same(R_MD)).inner_margin(Margin::symmetric(S3, S2)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), Sense::hover());
                    icons::paint(ui.painter(), r, Icon::Blocked, p.blocked, t);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Review").clicked() { review = true; }
                        let gal = line(ui, &format!("{} {}: {}", a.role, if a.question { "has a question" } else { "needs your approval" }, if a.question { &a.detail } else { &a.what }), body(), p.text, ui.available_width().max(40.0));
                        ui.add(egui::Label::new(egui::WidgetText::Galley(gal)).selectable(false));
                    });
                });
            });
            if review { self.dismissed.remove(&a.id); }
        }
    }

    /// Dialogs are drawn last so they sit on top. Esc is handled in `escape()`.
    pub(crate) fn dialogs(&mut self, ctx: &egui::Context, p: &Palette) {
        let win = |title: &str| egui::Window::new(title).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(egui::Frame::window(&ctx.style()).fill(p.card).stroke(Stroke::new(1.0, p.border)).rounding(Rounding::same(R_MD)).inner_margin(Margin::same(S4)));
        let mut d = std::mem::replace(&mut self.dialog, Dialog::None);
        let mut keep = true;
        match &mut d {
            Dialog::None => keep = false,
            Dialog::Rename { id, text } => {
                win("Rename chat").show(ctx, |ui| {
                    ui.set_width(300.0);
                    let r = ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY).hint_text("Chat name"));
                    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Chat name"));
                    if !r.has_focus() && !r.lost_focus() { r.request_focus(); }
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.add_space(S2);
                    ui.horizontal(|ui| {
                        if (ui.button("Rename").clicked() || enter) && self.vm.rename(id, text) { keep = false; }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                });
            }
            Dialog::Delete { id } => {
                let title = self.vm.rooms.iter().find(|r| &r.id == id).map(|r| r.title.clone()).unwrap_or_default();
                win("Delete chat?").show(ctx, |ui| {
                    ui.set_width(320.0);
                    ui.label(format!("Delete “{title}”? The chat and its messages are removed and this cannot be undone."));
                    ui.add_space(S2);
                    ui.horizontal(|ui| {
                        let cancel = ui.button("Cancel"); // focus starts on the safe choice
                        if !cancel.has_focus() && !ui.memory(|m| m.focused().is_some()) { cancel.request_focus(); }
                        if cancel.clicked() { keep = false; }
                        if ui.button(egui::RichText::new("Delete").color(p.blocked)).clicked() { self.vm.delete(id); keep = false; }
                    });
                });
            }
            Dialog::ClearGoal => {
                win("Clear goal?").show(ctx, |ui| {
                    ui.set_width(320.0);
                    ui.label("Clear this goal? The bot stops working towards it.");
                    ui.add_space(S2);
                    ui.horizontal(|ui| {
                        let cancel = ui.button("Cancel");
                        if !ui.memory(|m| m.focused().is_some()) { cancel.request_focus(); }
                        if cancel.clicked() { keep = false; }
                        if ui.button(egui::RichText::new("Clear goal").color(p.blocked)).clicked() { self.vm.goal_action(GoalAction::Clear); keep = false; }
                    });
                });
            }
            Dialog::Inbox => {
                win("Waiting for you").show(ctx, |ui| {
                    ui.set_width(380.0);
                    if self.vm.inbox.is_empty() { ui.label(egui::RichText::new("Nothing is waiting for you.").color(p.dim)); }
                    let mut reply = None;
                    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                        for it in &self.vm.inbox {
                            egui::Frame::none().fill(p.bg).rounding(Rounding::same(R_MD)).inner_margin(Margin::same(S2)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(egui::RichText::new(format!("{} · {}", it.role, if it.kind == "approval" { "approval" } else { "question" })).size(theme::T_SMALL).color(p.dim));
                                ui.add(egui::Label::new(egui::RichText::new(&it.summary).color(p.text)).wrap());
                                if !it.decidable { ui.label(egui::RichText::new("Answer this one in its chat.").size(theme::T_SMALL).color(p.dim)); return; }
                                ui.horizontal_wrapped(|ui| {
                                    for (cid, label) in &it.choices { if ui.button(label).clicked() { reply = Some((it.id.clone(), InboxReply::Choice(cid.clone()))); } }
                                });
                                if it.free_text {
                                    let t = self.answer_text.entry(it.id.clone()).or_default();
                                    ui.horizontal(|ui| {
                                        let r = ui.add(egui::TextEdit::singleline(t).desired_width(240.0).margin(vec2(S2, S2)).hint_text("Type your answer"));
                                        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Your answer"));
                                        if ui.button("Send").clicked() && !t.trim().is_empty() { reply = Some((it.id.clone(), InboxReply::Text(t.trim().to_string()))); }
                                    });
                                }
                            });
                            ui.add_space(S1);
                        }
                    });
                    if let Some((id, r)) = reply { self.answer_text.remove(&id); self.vm.inbox_respond(&id, r); }
                    ui.add_space(S2);
                    ui.horizontal(|ui| {
                        if ui.button("Refresh").clicked() { self.vm.backend.inbox_refresh(); }
                        if ui.button("Close").clicked() { keep = false; }
                    });
                });
            }
            Dialog::Attach { text } => {
                win("Attach a file").show(ctx, |ui| {
                    ui.set_width(340.0);
                    ui.label(egui::RichText::new("Paste the path of an image or file. You can also drop files onto the window.").size(theme::T_SMALL).color(p.dim));
                    let r = ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY).hint_text("Path to a file"));
                    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "File path"));
                    if !r.has_focus() && !r.lost_focus() { r.request_focus(); }
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.add_space(S2);
                    ui.horizontal(|ui| {
                        if (ui.button("Attach").clicked() || enter) && !text.trim().is_empty() {
                            let clean = text.trim().trim_matches(|c| c == '"' || c == '\'');
                            let clean = clean.strip_prefix("file://").unwrap_or(clean);
                            self.vm.attach_path(std::path::Path::new(clean));
                            keep = false;
                        }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                });
            }
        }
        if keep { self.dialog = d; }

        // the approval box opens by itself for the open room; Esc closes it (the strip stays)
        if self.dialog == Dialog::None && self.vm.screen == Screen::Room {
            if let Some(a) = self.vm.pending_approval().filter(|a| !self.dismissed.contains(&a.id)).cloned() {
                let mut answer = None;
                let mut said: Option<String> = None;
                let title = if a.question { format!("{} has a question", a.role) } else { format!("{} needs your approval", a.role) };
                let typed = self.answer_text.entry(a.id.clone()).or_default();
                win(&title).show(ctx, |ui| {
                    ui.set_width(340.0);
                    ui.label(egui::RichText::new(&a.what).strong());
                    ui.add_space(S1);
                    egui::Frame::none().fill(p.bg).rounding(Rounding::same(R_MD)).inner_margin(Margin::same(S2)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let t = egui::RichText::new(&a.detail).color(p.text);
                        ui.add(egui::Label::new(if a.question { t } else { t.monospace() }).wrap());
                    });
                    ui.add_space(S2);
                    if a.question {
                        for o in &a.options { if ui.button(o).clicked() { said = Some(o.clone()); } }
                        let r = ui.add(egui::TextEdit::singleline(typed).desired_width(f32::INFINITY).margin(vec2(S2, S2)).hint_text("Type your answer"));
                        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Your answer"));
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        ui.add_space(S1);
                        ui.horizontal(|ui| {
                            if (ui.button("Send answer").clicked() || enter) && !typed.trim().is_empty() { said = Some(typed.trim().to_string()); }
                            if ui.button("Skip").clicked() { said = Some(String::new()); }
                        });
                    } else {
                        ui.horizontal(|ui| {
                            let deny = ui.button("Deny");
                            if !ui.memory(|m| m.focused().is_some()) { deny.request_focus(); } // never default to "allow"
                            if deny.clicked() { answer = Some(false); }
                            if ui.button(egui::RichText::new("Approve").color(p.done)).clicked() { answer = Some(true); }
                        });
                    }
                });
                if let Some(ok) = answer { self.vm.answer_approval(&a.id, ok); }
                if let Some(t) = said { self.answer_text.remove(&a.id); self.vm.answer_question(&a.id, &t); }
            }
        }
    }
}
