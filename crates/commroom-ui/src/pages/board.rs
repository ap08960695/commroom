//! E2-E6, E9, E21 Work board: kanban plugin REST under `/api/plugins/kanban/`.
//! Current columns, History ("Show more"), dependency Graph, Blocked map; card detail with comments, assign, move,
//! reclaim, estimate, history, runs, delivery review (revision compare, reviewed usage) and post-mortem.
//! Writes are one at a time under [`ACT`], then the board is fetched again. Every write that changes a card's state
//! is behind a confirm; a comment is the one write sent directly (it only adds a note, and its text is kept until it lands).
use super::{w, Cx, Page, Req};
use crate::{icons::{self, Icon}, theme::{self, Palette}};
use commroom_core::role_label;
use eframe::egui::{self, Color32, RichText, Sense};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

const K: &str = "/api/plugins/kanban";
/// Cache key of the one running write.
const ACT: &str = "board-act";
const CUR: &str = "/api/plugins/kanban/board?history_done_limit=0&include_links=true";

#[derive(Clone, Copy, PartialEq, Default)]
enum Tab { #[default] Current, History, Graph, Blocked }

/// A write waiting for the owner's OK.
#[derive(Clone, PartialEq, Debug)]
enum Ask { Dispatch, Reclaim(String), Assign { id: String, to: String, running: bool }, Move { id: String, to: String, running: bool }, Estimate(String), Comment { id: String, body: String } }

impl Ask {
    fn text(&self) -> String {
        match self {
            Ask::Dispatch => "Start ready work now (up to 8 workers)?".into(),
            Ask::Reclaim(_) => "Stop the running worker and put this card back in the queue?".into(),
            Ask::Assign { to, running, .. } => format!("Assign to {}{}?", label(Some(to)), if *running { " (stops the running worker first)" } else { "" }),
            Ask::Move { to, running, .. } => format!("Move this card to {}{}?", col_label(to), if *running { " (stops the running worker first)" } else { "" }),
            Ask::Estimate(_) => "Ask the model for a rough size estimate? This uses tokens.".into(),
            Ask::Comment { .. } => "Post this comment?".into(),
        }
    }
    /// The card this write is for (None: board-wide).
    fn card(&self) -> Option<&str> {
        match self {
            Ask::Dispatch => None,
            Ask::Reclaim(id) | Ask::Estimate(id) | Ask::Assign { id, .. } | Ask::Move { id, .. } | Ask::Comment { id, .. } => Some(id),
        }
    }
    fn req(&self) -> Req {
        let t = |id: &str| format!("{K}/tasks/{}", w::enc(id));
        match self {
            Ask::Dispatch => Req::post(format!("{K}/dispatch?max=8"), json!({})),
            Ask::Reclaim(id) => Req::post(format!("{}/reclaim", t(id)), json!({"reason": "Reclaimed from Commroom"})),
            Ask::Assign { id, to, running } => Req::post(format!("{}/reassign", t(id)), json!({"profile": to, "reclaim_first": running})),
            Ask::Move { id, to, .. } => Req::patch(t(id), json!({"status": to})),
            Ask::Estimate(id) => Req::post(format!("{}/estimate", t(id)), json!({})),
            Ask::Comment { id, body } => Req::post(format!("{}/comments", t(id)), json!({"body": body})),
        }
    }
}

pub struct Board {
    tab: Tab,
    hist: u32,
    sel: Option<String>,
    comment: String,
    assign: String,
    ask: Option<Ask>,
    /// Last write sent (to word its result) and the plain result line.
    sent: Option<Ask>,
    note: Option<String>,
    diff: Option<(String, i64, i64)>,
    usage: bool,
    /// Blocked tab: cursors of the extra pages the owner asked for ("Show more").
    more: Vec<String>,
}

impl Default for Board {
    fn default() -> Self { Board { tab: Tab::Current, hist: 20, sel: None, comment: String::new(), assign: String::new(), ask: None, sent: None, note: None, diff: None, usage: false, more: vec![] } }
}

/// Readable role label for a raw assignee (never the raw profile id).
pub(crate) fn label(a: Option<&str>) -> String {
    match a { Some(a) if !a.trim().is_empty() => role_label(a), _ => "Unassigned".into() }
}

pub(crate) fn col_label(key: &str) -> String {
    match key { "needs_owner" => "Needs you".into(), k => { let mut c = k.replace('_', " "); if let Some(f) = c.get(..1) { c.replace_range(..1, &f.to_uppercase()); } c } }
}

pub(crate) fn status_color(s: &str, p: &Palette) -> Color32 {
    match s { "running" => p.working, "blocked" | "needs_owner" | "triage" => p.blocked, "done" => p.done, "review" => p.accent, _ => p.idle }
}

/// "5m", "3h", "2d" since an epoch-seconds time.
pub(crate) fn ago(at: Option<f64>) -> String {
    let Some(at) = at.filter(|a| *a > 0.0) else { return String::new() };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(at);
    let s = (now - at).max(0.0);
    if s < 3600.0 { format!("{}m", (s / 60.0) as u64) } else if s < 86400.0 { format!("{}h", (s / 3600.0) as u64) } else { format!("{}d", (s / 86400.0) as u64) }
}

/// Board columns in order with their cards. Empty columns are kept (drawn as a thin header).
fn columns(v: &Value) -> Vec<(String, &[Value])> {
    w::arr(v, "columns").iter().map(|c| (w::s(c, &["name"]).to_string(), w::arr(c, "tasks"))).collect()
}

fn find<'v>(v: &'v Value, id: &str) -> Option<&'v Value> {
    columns(v).into_iter().flat_map(|(_, t)| t.iter()).find(|t| w::s(t, &["id"]) == id)
}

fn edges(v: &Value) -> Vec<(String, String)> {
    w::arr(v, "links").iter().map(|l| (w::s(l, &["parent_id"]).to_string(), w::s(l, &["child_id"]).to_string())).collect()
}

/// Graph layers: depth = longest path from a root. Only cards with at least one link.
// ponytail: relaxation is O(nodes * edges); the board caps links, use a topological sort if graphs grow large.
fn layers(e: &[(String, String)]) -> Vec<Vec<String>> {
    let mut d: HashMap<&str, usize> = HashMap::new();
    for (a, b) in e { d.entry(a).or_insert(0); d.entry(b).or_insert(0); }
    for _ in 0..d.len() {
        let mut moved = false;
        for (a, b) in e { let n = d[a.as_str()] + 1; if n > d[b.as_str()] && n < d.len() + 1 { d.insert(b, n); moved = true; } }
        if !moved { break; }
    }
    let mut out: Vec<Vec<String>> = vec![vec![]; d.values().max().map_or(0, |m| m + 1)];
    let mut ids: Vec<_> = d.into_iter().collect();
    ids.sort();
    for (id, k) in ids { out[k].push(id.to_string()); }
    out
}

/// The card, everything it waits on and everything waiting on it.
fn related(id: &str, e: &[(String, String)]) -> HashSet<String> {
    let mut out = HashSet::from([id.to_string()]);
    for up in [true, false] {
        let mut todo = vec![id.to_string()];
        while let Some(x) = todo.pop() {
            for (a, b) in e {
                let (from, to) = if up { (b, a) } else { (a, b) };
                if *from == x && out.insert(to.clone()) { todo.push(to.clone()); }
            }
        }
    }
    out
}

/// Plain line for a finished write.
fn result_line(a: &Ask, v: &Value) -> String {
    let len = |k: &str| w::arr(v, k).len();
    match a {
        Ask::Dispatch => {
            let mut s = format!("Started {} worker{}.", len("spawned"), if len("spawned") == 1 { "" } else { "s" });
            if len("skipped_unassigned") > 0 { s += &format!(" {} ready card(s) have no assignee.", len("skipped_unassigned")); }
            if len("skipped_per_profile_capped") > 0 { s += &format!(" {} wait for a busy bot.", len("skipped_per_profile_capped")); }
            s
        }
        Ask::Estimate(_) if v["ok"] == false => format!("No estimate: {}.", w::s(v, &["reason"])),
        Ask::Estimate(_) => {
            let t = w::n(v, &["est_tokens"]).unwrap_or(0.0);
            format!("Size {} · about {}k tokens. {}", w::s(v, &["complexity"]).chars().next().map_or("?".into(), |c| c.to_string()), (t / 1000.0).round(), w::s(v, &["rationale"]))
        }
        Ask::Reclaim(_) => "Worker stopped; the card is back in the queue.".into(),
        Ask::Assign { to, .. } => format!("Assigned to {}.", label(Some(to))),
        Ask::Move { to, .. } => format!("Moved to {}.", col_label(to)),
        Ask::Comment { .. } => "Comment added.".into(),
    }
}

/// One page of the blocked map: the first, or the one after `cursor`.
fn blocked_path(cursor: Option<&str>) -> String {
    match cursor { None => format!("{K}/blocked?signals=true"), Some(c) => format!("{K}/blocked?signals=true&cursor={}", w::enc(c)) }
}

/// Plain line for one blocked-map wait.
fn wait_text(x: &Value) -> String {
    let n = |k: &str| w::n(x, &[k]).unwrap_or(0.0);
    match w::s(x, &["kind"]) {
        _ if x["hidden"] == true => "a card in another room".into(),
        "question" => "an answer from you".into(),
        "review" => "a review".into(),
        "review_overdue" => format!("a review, overdue {}h", n("hours")),
        "retry_stopped" => format!("a fix: stopped after {} failures", n("failures")),
        "blocked" => format!("unblock ({})", w::s(x, &["block_kind"]).replace('_', " ")).replace(" ()", ""),
        "block_loop" => "a fix: it keeps blocking".into(),
        "cooldown" => "a cool-down".into(),
        "unassigned" => "an assignee".into(),
        "runtime_near_limit" => "nothing: running near its time limit".into(),
        "card" | "dependency" | "" => format!("card {}", w::s(x, &["id"]).chars().take(8).collect::<String>()),
        k => k.replace('_', " "),
    }
}

fn chip(ui: &mut egui::Ui, text: &str, c: Color32) {
    egui::Frame::none().fill(theme::mix(c, Color32::TRANSPARENT, 0.85)).rounding(theme::R_SM).inner_margin(egui::Margin::symmetric(6.0, 1.0))
        .show(ui, |ui| ui.label(RichText::new(text).size(theme::T_SMALL).color(c)));
}

fn small(ui: &mut egui::Ui, t: impl Into<String>, p: &Palette) { ui.label(RichText::new(t.into()).size(theme::T_SMALL).color(p.dim)); }

impl Board {
    fn card(&mut self, ui: &mut egui::Ui, t: &Value, p: &Palette) {
        let id = w::s(t, &["id"]);
        let on = self.sel.as_deref() == Some(id);
        let r = egui::Frame::none().fill(if on { p.card_hover } else { p.card }).stroke((1.0, if on { p.accent } else { p.border }))
            .rounding(theme::R_SM).inner_margin(theme::S2).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(w::s(t, &["title"])).color(p.text)).truncate());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = theme::S1;
                    small(ui, label(t["assignee"].as_str()), p);
                    let age = ago(w::n(t, &["completed_at", "current_run_started_at", "created_at"]));
                    if !age.is_empty() { small(ui, format!("· {age}"), p); }
                    if let Some(c) = w::n(t, &["comment_count"]).filter(|c| *c > 0.0) { small(ui, format!("· {c} notes"), p); }
                    if !w::arr(t, "diagnostics").is_empty() { chip(ui, "!", p.blocked); }
                });
            }).response.interact(Sense::click());
        if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() { self.pick(id); }
    }

    fn pick(&mut self, id: &str) {
        if self.sel.as_deref() != Some(id) { self.sel = Some(id.to_string()); self.diff = None; self.usage = false; self.assign.clear(); self.drop_card_ask(); }
    }

    /// A pending confirm for a card must never outlive that card's detail (its Yes would hit a card no longer shown).
    fn drop_card_ask(&mut self) {
        if self.ask.as_ref().and_then(Ask::card).is_some_and(|a| self.sel.as_deref() != Some(a)) { self.ask = None; }
    }

    /// A finished write: plain result line; the comment box is cleared only once its comment has landed.
    fn finish(&mut self, r: &super::Res) {
        self.note = Some(match (r, &self.sent) { (Ok(v), Some(a)) => result_line(a, v), (Ok(_), None) => "Done.".into(), (Err(e), _) => e.clone() });
        if let (Ok(_), Some(Ask::Comment { body, .. })) = (r, &self.sent) { if self.comment.trim() == body { self.comment.clear(); } }
        if r.is_ok() { self.more.clear(); }
    }

    fn current(&mut self, ui: &mut egui::Ui, v: &Value, p: &Palette) {
        let cols: Vec<_> = columns(v).into_iter().filter(|(n, _)| n != "done" && n != "archived").collect();
        let empty: Vec<_> = cols.iter().filter(|(_, t)| t.is_empty()).map(|(n, _)| col_label(n)).collect();
        if !empty.is_empty() { small(ui, format!("Empty: {}", empty.join(" · ")), p); }
        egui::ScrollArea::horizontal().id_salt("board_cols").show(ui, |ui| ui.horizontal_top(|ui| {
            for (name, tasks) in cols.into_iter().filter(|(_, t)| !t.is_empty()) {
                ui.vertical(|ui| {
                    ui.set_width(200.0);
                    ui.horizontal(|ui| { ui.label(RichText::new(col_label(&name)).strong().color(status_color(&name, p))); small(ui, tasks.len().to_string(), p); });
                    egui::ScrollArea::vertical().id_salt(("col", name.as_str())).show(ui, |ui| for t in tasks { self.card(ui, t, p); ui.add_space(theme::S1); });
                });
            }
        }));
    }

    fn graph(&mut self, ui: &mut egui::Ui, v: &Value, p: &Palette) {
        let e = edges(v);
        if e.is_empty() { return icons::empty(ui, Icon::Rooms, "No linked cards on the board.", p); }
        if v["links_truncated"] == true { small(ui, "Large graph: some links are not shown.", p); }
        let ls = layers(&e);
        let hot = self.sel.as_ref().map(|s| related(s, &e));
        let (cw, ch, nw, nh) = (200.0, 46.0, 170.0, 34.0);
        let rows = ls.iter().map(Vec::len).max().unwrap_or(1) as f32;
        egui::ScrollArea::both().id_salt("board_graph").show(ui, |ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ls.len() as f32 * cw, rows * ch), Sense::hover());
            let pos: HashMap<&str, egui::Rect> = ls.iter().enumerate().flat_map(|(x, col)| col.iter().enumerate().map(move |(y, id)| {
                (id.as_str(), egui::Rect::from_min_size(rect.min + egui::vec2(x as f32 * cw, y as f32 * ch), egui::vec2(nw, nh)))
            })).collect();
            let lit = |id: &str| hot.as_ref().map_or(true, |h| h.contains(id));
            for (a, b) in &e {
                let (ra, rb) = (pos[a.as_str()], pos[b.as_str()]);
                let (s, t) = (ra.right_center(), rb.left_center());
                let col = if lit(a) && lit(b) { p.accent } else { theme::mix(p.border, p.bg, 0.5) };
                ui.painter().add(egui::epaint::CubicBezierShape::from_points_stroke([s, s + egui::vec2(24.0, 0.0), t - egui::vec2(24.0, 0.0), t], false, Color32::TRANSPARENT, (1.5, col)));
            }
            for (id, r) in &pos {
                let t = find(v, id);
                let st = t.map_or("unknown", |t| w::s(t, &["status"]));
                let resp = ui.interact(*r, ui.id().with(("node", *id)), Sense::click());
                let dim = !lit(id);
                ui.painter().rect(*r, theme::R_SM, if resp.hovered() { p.card_hover } else { p.card }, (if self.sel.as_deref() == Some(*id) { 2.0 } else { 1.0 }, if dim { p.border } else { status_color(st, p) }));
                let title = t.map_or("Card", |t| w::s(t, &["title"]));
                let title: String = if title.chars().count() > 22 { title.chars().take(21).chain(['…']).collect() } else { title.to_string() };
                ui.painter().text(r.left_center() + egui::vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, title, egui::FontId::proportional(theme::T_SMALL), if dim { p.dim } else { p.text });
                if resp.on_hover_text(format!("{} · {}", col_label(st), label(t.and_then(|t| t["assignee"].as_str())))).clicked() { self.pick(id); }
            }
        });
    }

    fn blocked(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        // Page one, then each page the owner asked for; stop at the first page still loading or failed.
        let mut cards: Vec<Value> = vec![];
        let (mut next, mut done) = (None, true);
        for c in std::iter::once(None).chain(self.more.iter().cloned().map(Some)).collect::<Vec<_>>() {
            let r = cx.gw.load(&c.as_ref().map_or("board:blocked".into(), |c| format!("board:blocked:{c}")), || Req::get(blocked_path(c.as_deref())));
            let Some(v) = w::loaded(ui, &r, cx.p, cx.t) else { (next, done) = (None, false); break };
            cards.extend(w::arr(v, "cards").iter().cloned());
            next = v["next"].as_str().map(String::from);
        }
        if cards.is_empty() && next.is_none() { if done { icons::empty(ui, Icon::Check, "Nothing is waiting.", cx.p); } return; }
        let p = cx.p;
        egui::ScrollArea::vertical().id_salt("board_blocked").show(ui, |ui| { for c in &cards {
            let id = w::s(c, &["id"]);
            let r = egui::Frame::none().fill(p.card).rounding(theme::R_SM).inner_margin(theme::S2).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if c["root_blocker"] == true { chip(ui, "root", p.blocked); }
                    ui.add(egui::Label::new(RichText::new(w::s(c, &["title"])).color(p.text)).truncate());
                });
                let waits: Vec<_> = w::arr(c, "waits_on").iter().map(wait_text).collect();
                small(ui, format!("{} · {} · waits for {}", col_label(w::s(c, &["status"])), label(c["assignee"].as_str()), waits.join(", ")), p);
                let n = w::n(c, &["blocks_total"]).unwrap_or(0.0);
                if n > 0.0 { small(ui, format!("Holds up {n} card{}", if n == 1.0 { "" } else { "s" }), p); }
            }).response.interact(Sense::click());
            if r.clicked() { self.pick(id); }
            ui.add_space(theme::S1);
        }
        if let Some(n) = next {
            ui.horizontal(|ui| { small(ui, "More cards are waiting.", p); if ui.button("Show more").clicked() { self.more.push(n); } });
        } });
    }

    fn detail(&mut self, ui: &mut egui::Ui, cx: &mut Cx, id: &str, board: Option<&Value>, moves: Option<&Value>) {
        let p = cx.p;
        let key = format!("board:task:{id}");
        ui.horizontal(|ui| {
            ui.label(RichText::new("Card").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(ui, Icon::Close, "Close", false, p, cx.t).clicked() { self.sel = None; self.drop_card_ask(); }
            });
        });
        let r = cx.gw.load(&key, || Req::get(format!("{K}/tasks/{}", w::enc(id))));
        let Some(v) = w::loaded(ui, &r, p, cx.t) else { return };
        let t = &v["task"];
        let st = w::s(t, &["status"]).to_string();
        egui::ScrollArea::vertical().id_salt("board_detail").show(ui, |ui| {
            ui.label(RichText::new(w::s(t, &["title"])).size(theme::T_BODY + 1.0).strong().color(p.text));
            ui.horizontal_wrapped(|ui| { chip(ui, &col_label(&st), status_color(&st, p)); small(ui, label(t["assignee"].as_str()), p); small(ui, format!("· {}", ago(w::n(t, &["created_at"]))), p); });
            // Actions (each behind a confirm).
            ui.horizontal_wrapped(|ui| {
                if let Some(names) = board.map(|b| w::arr(b, "assignees")).filter(|a| !a.is_empty()) {
                    egui::ComboBox::from_id_salt("board_assign").width(130.0).selected_text(if self.assign.is_empty() { "Assign to…".into() } else { label(Some(&self.assign)) })
                        .show_ui(ui, |ui| for n in names.iter().filter_map(Value::as_str) { ui.selectable_value(&mut self.assign, n.to_string(), label(Some(n))); });
                    if !self.assign.is_empty() && ui.button("Assign").clicked() { self.ask = Some(Ask::Assign { id: id.into(), to: self.assign.clone(), running: st == "running" }); }
                }
                let to = moves.map(|m| w::arr(&m["manual"], &st)).unwrap_or(&[]);
                if !to.is_empty() { ui.menu_button("Move", |ui| for k in to.iter().filter_map(Value::as_str) {
                    if ui.button(col_label(k)).clicked() { self.ask = Some(Ask::Move { id: id.into(), to: k.into(), running: st == "running" }); ui.close_menu(); }
                }); }
                if st == "running" && ui.button("Reclaim").on_hover_text("Stop the worker and requeue").clicked() { self.ask = Some(Ask::Reclaim(id.into())); }
                if ui.button("Estimate").clicked() { self.ask = Some(Ask::Estimate(id.into())); }
            });
            let summary = w::s(t, &["latest_summary", "result"]);
            if !summary.is_empty() { ui.add_space(theme::S1); ui.label(RichText::new(summary.chars().take(1200).collect::<String>()).color(p.text)); }
            let body = w::s(&v["delivery"], &["brief"]);
            let body = if body.is_empty() { w::s(t, &["body"]) } else { body };
            if !body.is_empty() { egui::CollapsingHeader::new("Brief").id_salt("bd_brief").show(ui, |ui| ui.label(body.chars().take(4000).collect::<String>())); }
            for d in w::arr(t, "diagnostics") { ui.label(RichText::new(w::s(d, &["title", "kind"]).replace('_', " ")).color(p.blocked)); }
            self.delivery(ui, cx, id, &v["delivery"]);
            // Comments.
            let cs = w::arr(v, "comments");
            egui::CollapsingHeader::new(format!("Comments ({})", cs.len())).id_salt("bd_comments").default_open(true).show(ui, |ui| {
                for c in cs { small(ui, format!("{} · {}", match w::s(c, &["author"]) { "dashboard" => "You".into(), a => label(Some(a)) }, ago(w::n(c, &["created_at"]))), p); ui.label(w::s(c, &["body"])); }
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.comment).hint_text("Add a comment").desired_width(ui.available_width() - 40.0));
                    if icons::button(ui, Icon::Send, "Send comment", false, p, cx.t).clicked() && !self.comment.trim().is_empty() && !cx.gw.busy(ACT) {
                        let a = Ask::Comment { id: id.into(), body: self.comment.trim().into() };
                        cx.gw.run(ACT, a.req());
                        self.sent = Some(a); self.note = None;
                    }
                });
            });
            // History: runs and events.
            let runs = w::arr(v, "runs");
            egui::CollapsingHeader::new(format!("Runs ({})", runs.len())).id_salt("bd_runs").show(ui, |ui| for r in runs.iter().rev() {
                let dur = match (w::n(r, &["started_at"]), w::n(r, &["ended_at"])) { (Some(a), Some(b)) => format!(" · {}m", ((b - a) / 60.0).round()), _ => String::new() };
                small(ui, format!("#{} · {} · {}{}", w::n(r, &["id"]).unwrap_or(0.0), label(r["profile"].as_str()), w::s(r, &["outcome", "status"]).replace('_', " "), dur), p);
                let s = w::s(r, &["summary", "error"]);
                if !s.is_empty() { ui.label(s.chars().take(300).collect::<String>()); }
            });
            let ev = w::arr(v, "events");
            egui::CollapsingHeader::new(format!("History ({})", ev.len())).id_salt("bd_events").show(ui, |ui| for e in ev.iter().rev() {
                small(ui, format!("{} · {}", w::s(e, &["kind"]).replace('_', " "), ago(w::n(e, &["created_at"]))), p);
            });
            let kids = w::arr(v, "child_results");
            if !kids.is_empty() { egui::CollapsingHeader::new(format!("Steps ({})", kids.len())).id_salt("bd_kids").show(ui, |ui| for k in kids {
                if ui.link(format!("{} · {}", w::s(k, &["title"]), col_label(w::s(k, &["status"])))).clicked() { self.pick(w::s(k, &["id"])); }
            }); }
            if matches!(w::s(t, &["postmortem_state"]), "finished" | "failed") {
                egui::CollapsingHeader::new("Post-mortem").id_salt("bd_pm").show(ui, |ui| super::missions::postmortem(ui, cx, id));
            }
        });
    }

    /// E21: reviewed delivery, revision compare and reviewed usage.
    fn delivery(&mut self, ui: &mut egui::Ui, cx: &mut Cx, id: &str, d: &Value) {
        if !d.is_object() { return; }
        let p = cx.p;
        let ver = w::s(&d["verification"], &["status"]);
        let crit = w::arr(d, "criteria");
        let rev = &d["revision"];
        if crit.is_empty() && !rev.is_object() && ver == "missing" { return; }
        egui::CollapsingHeader::new(format!("Delivery · {}", ver.replace('_', " "))).id_salt("bd_delivery").show(ui, |ui| {
            for c in crit { small(ui, format!("• {}", w::s(c, &["description", "id"])), p); }
            for o in w::arr(d, "outputs") { small(ui, format!("{} · {}", w::s(o, &["name", "path"]), w::s(o, &["status"])), p); }
            if rev.is_object() {
                ui.label(RichText::new("Last change request").strong());
                let why = w::s(rev, &["reason"]);
                if !why.is_empty() { ui.label(why); }
                let (b, a) = (w::n(rev, &["before_run_id"]).unwrap_or(0.0) as i64, w::n(rev, &["after_run_id"]).unwrap_or(0.0) as i64);
                for f in w::arr(rev, "files") {
                    let name = w::s(f, &["name"]);
                    ui.horizontal(|ui| {
                        small(ui, format!("{name} · {}", w::s(f, &["status"])), p);
                        if w::s(f, &["status"]) == "changed" && a > 0 && ui.small_button("Compare").clicked() { self.diff = Some((name.into(), b, a)); }
                    });
                }
                for c in w::arr(rev, "criteria") {
                    let yn = |k: &str| if c[k] == true { "met" } else { "not met" };
                    small(ui, format!("{} · was {} · now {}", w::s(c, &["description", "id"]), yn("before"), yn("after")), p);
                }
            }
            if let Some((name, b, a)) = self.diff.clone() {
                let key = format!("board:diff:{id}:{name}:{b}:{a}");
                let r = cx.gw.load(&key, || Req::get(format!("{K}/tasks/{}/revision-diff?name={}&before={b}&after={a}", w::enc(id), w::enc(&name))));
                if let Some(v) = w::loaded(ui, &r, p, cx.t) {
                    match w::s(v, &["status"]) {
                        "available" => { egui::ScrollArea::both().id_salt("bd_diff").max_height(220.0).show(ui, |ui| ui.label(RichText::new(w::s(v, &["diff"])).monospace().size(theme::T_SMALL))); }
                        "stale" => small(ui, "This comparison is out of date.", p),
                        _ => small(ui, "No comparison for this file.", p),
                    }
                }
            }
            let review = w::n(&d["verification"]["receipt"], &["review_run_id"]);
            if let (true, Some(rv)) = (ver == "accepted", review) {
                if !self.usage { if ui.small_button("Show usage").clicked() { self.usage = true; } return; }
                let r = cx.gw.load(&format!("board:usage:{id}:{rv}"), || Req::get(format!("{K}/tasks/{}/reviewed-usage?review={rv}", w::enc(id))));
                let Some(v) = w::loaded(ui, &r, p, cx.t) else { return };
                usage_rows(ui, &v["usage"], p);
            }
        });
    }
}

/// Reviewed usage per stage (tokens and provider-reported cost).
fn usage_rows(ui: &mut egui::Ui, u: &Value, p: &Palette) {
    let stages: Vec<_> = w::arr(u, "stages").iter().filter(|s| !w::arr(s, "runs").is_empty()).collect();
    if stages.is_empty() { return small(ui, "No usage recorded.", p); }
    egui::Grid::new("bd_usage").num_columns(4).spacing([12.0, 2.0]).show(ui, |ui| for s in stages {
        ui.label(col_label(w::s(s, &["stage"])));
        ui.label(format!("{} calls", w::n(s, &["api_calls"]).unwrap_or(0.0)));
        ui.label(format!("{:.1}k tok", (w::n(s, &["input_tokens"]).unwrap_or(0.0) + w::n(s, &["output_tokens"]).unwrap_or(0.0)) / 1000.0));
        ui.label(w::n(s, &["provider_reported_usd"]).map_or("–".into(), |c| format!("${c:.2}")));
        ui.end_row();
    });
    if w::s(u, &["coverage"]) == "partial" { small(ui, "Partial: some runs have no usage record.", p); }
}

impl Page for Board {
    fn title(&self) -> &'static str { "Board" }
    fn icon(&self) -> Icon { Icon::Board }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let p = cx.p;
        if let Some(r) = cx.gw.take(ACT) {
            self.finish(&r);
            if r.is_ok() { cx.gw.forget("board:*"); }
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Board").size(theme::T_TITLE).strong().color(p.text));
            for (t, l) in [(Tab::Current, "Current"), (Tab::History, "History"), (Tab::Graph, "Graph"), (Tab::Blocked, "Blocked")] {
                if ui.selectable_label(self.tab == t, l).clicked() { self.tab = t; }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(ui, Icon::Refresh, "Refresh", false, p, cx.t).clicked() { cx.gw.forget("board:*"); self.more.clear(); }
                if ui.add_enabled(!cx.gw.busy(ACT), egui::Button::new("Dispatch")).on_hover_text("Start ready work now").clicked() { self.ask = Some(Ask::Dispatch); }
                if let Some(Ok(wk)) = cx.gw.load("board:workers", || Req::get(format!("{K}/workers/active"))) {
                    let n = w::n(&wk, &["count"]).unwrap_or(0.0);
                    if n > 0.0 { chip(ui, &format!("{n} running"), p.working); }
                }
            });
        });
        if cx.gw.busy(ACT) { small(ui, "Working…", p); }
        if let Some(n) = self.note.clone() {
            ui.horizontal(|ui| { ui.label(RichText::new(&n).color(p.dim)); if ui.small_button("OK").clicked() { self.note = None; } });
        }
        ui.add_space(theme::S1);
        if let Some(a) = self.ask.clone() {
            egui::Window::new("Confirm").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ui.ctx(), |ui| {
                ui.label(a.text());
                ui.horizontal(|ui| {
                    if ui.add_enabled(!cx.gw.busy(ACT), egui::Button::new("Yes")).clicked() { cx.gw.run(ACT, a.req()); self.sent = Some(a.clone()); self.note = None; self.ask = None; }
                    if ui.button("Cancel").clicked() { self.ask = None; }
                });
            });
        }
        let cur = cx.gw.load("board:cur", || Req::get(CUR));
        let moves = cx.gw.load("board:wf", || Req::get(format!("{K}/workflow"))).and_then(Result::ok);
        if let Some(id) = self.sel.clone() {
            let b = cur.as_ref().and_then(|r| r.as_ref().ok()).cloned();
            egui::SidePanel::right("board_card").resizable(false).exact_width(340.0).frame(egui::Frame::none().fill(p.panel).inner_margin(theme::S2))
                .show_inside(ui, |ui| self.detail(ui, cx, &id, b.as_deref(), moves.as_deref()));
        }
        match self.tab {
            Tab::Current | Tab::Graph => {
                let Some(v) = w::loaded(ui, &cur, p, cx.t) else { return };
                let open: usize = columns(v).iter().filter(|(n, _)| n != "done" && n != "archived").map(|(_, t)| t.len()).sum();
                if self.tab == Tab::Graph { self.graph(ui, v, p); }
                else if open == 0 { icons::empty(ui, Icon::Rooms, "No open cards. See History for finished work.", p); }
                else { self.current(ui, v, p); }
            }
            Tab::History => {
                let n = self.hist;
                let r = cx.gw.load(&format!("board:hist:{n}"), || Req::get(format!("{K}/board?history_done_limit={n}&include_archived=true&history_archived_limit={n}")));
                let Some(v) = w::loaded(ui, &r, p, cx.t) else { return };
                let mut done: Vec<&Value> = columns(v).into_iter().filter(|(c, _)| c == "done" || c == "archived").flat_map(|(_, t)| t.iter()).collect();
                done.sort_by(|a, b| w::n(b, &["completed_at", "created_at"]).partial_cmp(&w::n(a, &["completed_at", "created_at"])).unwrap_or(std::cmp::Ordering::Equal));
                let total = v["history_counts"].as_object().map_or(0.0, |o| o.values().filter_map(Value::as_f64).sum());
                if done.is_empty() { return icons::empty(ui, Icon::Check, "No finished cards yet.", p); }
                small(ui, format!("Showing {} of {total}", done.len()), p);
                egui::ScrollArea::vertical().id_salt("board_hist").show(ui, |ui| {
                    ui.set_max_width(ui.available_width().min(520.0));
                    for t in &done { self.card(ui, t, p); ui.add_space(theme::S1); }
                    if done.len() < total as usize && ui.button("Show more").clicked() { self.hist += 20; }
                });
            }
            Tab::Blocked => self.blocked(ui, cx),
        }
    }

    fn demo(&self) -> Vec<(String, Value)> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
        let card = |id: &str, title: &str, st: &str, who: Option<&str>, ago_min: i64| json!({"id": id, "title": title, "status": st, "assignee": who,
            "created_at": now - ago_min * 60 - 600, "current_run_started_at": if st == "running" { json!(now - ago_min * 60) } else { Value::Null },
            "completed_at": if st == "done" { json!(now - ago_min * 60) } else { Value::Null }, "comment_count": if id == "t2" { 2 } else { 0 }});
        let mut warn = card("t4", "Fix flaky network test", "blocked", Some("qa-checker"), 50);
        warn["diagnostics"] = json!([{"kind": "repeated_failure", "severity": "warning", "title": "Failed 3 times in a row"}]);
        let cur = json!({"board_slug": "demo", "assignees": ["release-captain", "docs-writer", "qa-checker"],
            "columns": [{"name": "triage", "tasks": []}, {"name": "todo", "tasks": [card("t1", "Write release notes", "todo", Some("docs-writer"), 90)]},
                {"name": "ready", "tasks": [card("t5", "Tag the release", "ready", Some("release-captain"), 30)]},
                {"name": "running", "tasks": [card("t2", "Build installers", "running", Some("release-captain"), 12)]},
                {"name": "needs_owner", "tasks": []}, {"name": "blocked", "tasks": [warn]},
                {"name": "review", "tasks": [card("t3", "Check the changelog", "review", Some("qa-checker"), 20)]}, {"name": "done", "tasks": []}],
            "links": [{"parent_id": "t1", "child_id": "t3"}, {"parent_id": "t2", "child_id": "t5"}, {"parent_id": "t3", "child_id": "t5"}, {"parent_id": "t4", "child_id": "t2"}],
            "links_total": 4, "links_truncated": false, "history_counts": {"done": 0}});
        let hist = |n: u32| (format!("{K}/board?history_done_limit={n}&include_archived=true&history_archived_limit={n}"), json!({"columns": [
            {"name": "done", "tasks": (0..n.min(26)).map(|i| card(&format!("h{i}"), &format!("Finished task {}", i + 1), "done", Some(["docs-writer", "qa-checker"][i as usize % 2]), 60 * (i as i64 + 1))).collect::<Vec<_>>()},
            {"name": "archived", "tasks": []}], "history_counts": {"done": 26, "archived": 0}}));
        let task = |id: &str, title: &str, st: &str| (format!("{K}/tasks/{id}"), json!({"task": {"id": id, "title": title, "status": st, "assignee": "release-captain",
            "created_at": now - 3600, "body": "Build the Linux and macOS packages and check their checksums.", "latest_summary": "Linux package built; macOS build in progress.",
            "postmortem_state": if st == "done" { "finished" } else { "active" }},
            "comments": [{"author": "dashboard", "body": "Use the new signing key.", "created_at": now - 1800}, {"author": "release-captain", "body": "Noted.", "created_at": now - 1700}],
            "events": [{"kind": "created", "created_at": now - 3600}, {"kind": "claimed", "created_at": now - 720}],
            "runs": [{"id": 7, "profile": "release-captain", "outcome": "completed", "started_at": now - 3000, "ended_at": now - 2400, "summary": "First attempt built Linux only."}],
            "child_results": [],
            "delivery": {"brief": "Build the Linux and macOS packages and check their checksums.", "criteria": [{"id": "c1", "description": "Both packages build"}],
                "outputs": [], "verification": {"status": "accepted", "receipt": {"review_run_id": 9}},
                "revision": {"before_run_id": 7, "after_run_id": 8, "reason": "macOS package missing.", "files": [{"name": "SHA256SUMS", "status": "changed"}],
                    "criteria": [{"id": "c1", "description": "Both packages build", "before": false, "after": true}]}}}));
        let mut out = vec![(CUR.to_string(), cur), hist(20), hist(40),
            (format!("{K}/workflow"), json!({"manual": {"todo": ["ready", "triage"], "ready": ["todo", "blocked"], "running": ["blocked", "ready"], "blocked": ["ready", "todo"], "review": ["done", "ready"]}})),
            (format!("{K}/workers/active"), json!({"workers": [{"run_id": 8}], "count": 1})),
            (format!("{K}/blocked?signals=true"), json!({"cards": [
                {"id": "t4", "title": "Fix flaky network test", "status": "blocked", "assignee": "qa-checker", "waits_on": [{"kind": "retry_stopped", "failures": 3}], "blocks_total": 2, "root_blocker": true},
                {"id": "t5", "title": "Tag the release", "status": "ready", "assignee": null, "waits_on": [{"kind": "unassigned"}], "blocks_total": 0, "root_blocker": false}]})),
            (format!("POST {K}/dispatch?max=8"), json!({"spawned": [["t5", "release-captain", "/w"]], "skipped_unassigned": []})),
        ];
        for (id, title, st) in [("t1", "Write release notes", "todo"), ("t2", "Build installers", "running"), ("t3", "Check the changelog", "review"), ("t4", "Fix flaky network test", "blocked"), ("t5", "Tag the release", "ready")] {
            out.push(task(id, title, st));
        }
        out.extend((0..26).map(|i| task(&format!("h{i}"), &format!("Finished task {}", i + 1), "done")));
        let ids: Vec<String> = out.iter().filter_map(|(k, _)| k.strip_prefix(&format!("{K}/tasks/")).filter(|r| !r.contains('/')).map(String::from)).collect();
        for id in ids {
            out.push((format!("{K}/tasks/{id}/revision-diff?name=SHA256SUMS&before=7&after=8"), json!({"status": "available", "diff": "--- Run 7\n+++ Run 8\n@@ -1 +1,2 @@\n linux.deb\n+mac.dmg"})));
            for op in ["comments", "reassign", "reclaim"] { out.push((format!("POST {K}/tasks/{id}/{op}"), json!({"ok": true}))); }
            out.push((format!("PATCH {K}/tasks/{id}"), json!({"ok": true})));
            out.push((format!("POST {K}/tasks/{id}/estimate"), json!({"ok": true, "est_tokens": 42000, "complexity": "M", "rationale": "A few files and one build."})));
            out.push((format!("{K}/tasks/{id}/reviewed-usage?review=9"), json!({"usage": {"coverage": "partial", "stages": [{"stage": "work", "runs": [{}], "api_calls": 14, "input_tokens": 52000, "output_tokens": 8100, "provider_reported_usd": 0.61}]}})));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::Gw;

    fn demo_gw() -> Gw { Gw::fixed(Board::default().demo().into_iter().collect()) }

    #[test]
    fn columns_and_labels_from_board() {
        let gw = demo_gw();
        let v = gw.load("board:cur", || Req::get(CUR)).unwrap().unwrap();
        let cols = columns(&v);
        assert_eq!(cols.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["triage", "todo", "ready", "running", "needs_owner", "blocked", "review", "done"]);
        assert_eq!(cols[3].1.len(), 1);
        assert_eq!(col_label("needs_owner"), "Needs you");
        assert_eq!(label(Some("release-captain")), "Release Captain");
        assert_eq!(label(None), "Unassigned");
        assert_eq!(find(&v, "t4").map(|t| w::s(t, &["status"])), Some("blocked"));
    }

    #[test]
    fn graph_layers_and_highlight_path() {
        let e: Vec<(String, String)> = [("a", "b"), ("b", "c"), ("x", "c"), ("c", "d")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        assert_eq!(layers(&e), vec![vec!["a", "x"], vec!["b"], vec!["c"], vec!["d"]]);
        let r = related("b", &e);
        assert!(r.contains("a") && r.contains("c") && r.contains("d") && !r.contains("x"));
        // A cycle must end, not loop forever.
        let cyc: Vec<(String, String)> = vec![("p".into(), "q".into()), ("q".into(), "p".into())];
        assert!(layers(&cyc).iter().map(Vec::len).sum::<usize>() == 2);
    }

    #[test]
    fn writes_go_through_fixed_post_and_read_plainly() {
        let gw = demo_gw();
        let a = Ask::Dispatch;
        gw.run(ACT, a.req());
        let v = gw.take(ACT).unwrap().unwrap();
        assert_eq!(result_line(&a, &v), "Started 1 worker.");
        assert!(gw.result(ACT).is_none(), "take forgets");
        let e = Ask::Estimate("t2".into());
        gw.run(ACT, e.req());
        assert!(result_line(&e, &gw.take(ACT).unwrap().unwrap()).starts_with("Size M · about 42k tokens."));
        assert_eq!(result_line(&e, &json!({"ok": false, "reason": "a title is required to estimate"})), "No estimate: a title is required to estimate.");
        assert_eq!(Ask::Move { id: "a b".into(), to: "ready".into(), running: false }.req(), Req::patch(format!("{K}/tasks/a%20b"), json!({"status": "ready"})));
        assert_eq!(Ask::Assign { id: "t2".into(), to: "qa-checker".into(), running: true }.req(),
            Req::post(format!("{K}/tasks/t2/reassign"), json!({"profile": "qa-checker", "reclaim_first": true})));
    }

    #[test]
    fn move_of_running_card_warns_worker_stops() {
        assert_eq!(Ask::Move { id: "t2".into(), to: "done".into(), running: true }.text(), "Move this card to Done (stops the running worker first)?");
        assert_eq!(Ask::Move { id: "t1".into(), to: "ready".into(), running: false }.text(), "Move this card to Ready?");
    }

    #[test]
    fn confirm_for_a_card_is_dropped_when_another_card_is_picked() {
        let mut b = Board::default();
        b.pick("A");
        b.ask = Some(Ask::Reclaim("A".into()));
        b.pick("A");
        assert!(b.ask.is_some(), "same card keeps its confirm");
        b.pick("B");
        assert_eq!(b.ask, None, "Yes must never hit card A while B is shown");
        b.ask = Some(Ask::Dispatch);
        b.pick("C");
        assert_eq!(b.ask, Some(Ask::Dispatch), "board-wide confirm is not tied to a card");
        b.ask = Some(Ask::Move { id: "C".into(), to: "done".into(), running: false });
        b.sel = None;
        b.drop_card_ask();
        assert_eq!(b.ask, None, "closing the detail drops its confirm");
    }

    #[test]
    fn comment_text_kept_until_post_lands() {
        let gw = demo_gw();
        let mut b = Board { comment: "  long note ".into(), ..Board::default() };
        let a = Ask::Comment { id: "t2".into(), body: b.comment.trim().into() };
        assert_eq!(a.req(), Req::post(format!("{K}/tasks/t2/comments"), json!({"body": "long note"})));
        b.sent = Some(a.clone());
        b.finish(&Err("HTTP 400".into()));
        assert_eq!((b.comment.as_str(), b.note.as_deref()), ("  long note ", Some("HTTP 400")), "failed post keeps the text");
        gw.run(ACT, a.req());
        b.finish(&gw.take(ACT).unwrap());
        assert_eq!((b.comment.as_str(), b.note.as_deref()), ("", Some("Comment added.")));
        // Text typed while the post was in flight is not thrown away.
        b.comment = "next one".into();
        b.finish(&Ok(json!({"ok": true}).into()));
        assert_eq!(b.comment, "next one");
    }

    #[test]
    fn blocked_pages_follow_next_cursor() {
        assert_eq!(blocked_path(None), format!("{K}/blocked?signals=true"));
        assert_eq!(blocked_path(Some("a+b=")), format!("{K}/blocked?signals=true&cursor=a%2Bb%3D"));
        let gw = Gw::fixed([(blocked_path(None), json!({"cards": [{"id": "x"}], "next": "c1", "truncated": true})),
            (blocked_path(Some("c1")), json!({"cards": [{"id": "y"}], "next": null, "truncated": false}))].into_iter().collect());
        let one = gw.load("board:blocked", || Req::get(blocked_path(None))).unwrap().unwrap();
        assert_eq!(one["next"].as_str(), Some("c1"));
        let two = gw.load("board:blocked:c1", || Req::get(blocked_path(one["next"].as_str()))).unwrap().unwrap();
        assert_eq!(w::s(&w::arr(&two, "cards")[0], &["id"]), "y");
        // A finished write or a refresh starts the map again from page one.
        let mut b = Board { more: vec!["c1".into()], sent: Some(Ask::Dispatch), ..Board::default() };
        b.finish(&Ok(json!({"spawned": []}).into()));
        assert!(b.more.is_empty());
    }

    #[test]
    fn blocked_waits_read_plainly() {
        assert_eq!(wait_text(&json!({"kind": "retry_stopped", "failures": 3})), "a fix: stopped after 3 failures");
        assert_eq!(wait_text(&json!({"kind": "card", "hidden": true})), "a card in another room");
        assert_eq!(wait_text(&json!({"kind": "blocked", "block_kind": null})), "unblock");
        assert_eq!(wait_text(&json!({"kind": "blocked", "block_kind": "needs_input"})), "unblock (needs input)");
    }
}
