//! Headless view-model: all state transitions, no egui.
use crate::{backend::*, drafts::Drafts, notify, settings::Settings};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen { Room, Settings, /// Feature page, index into `pages::all()`.
    Page(usize) }

/// B13: rooms list grouping.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Group { #[default] None, Bot, Status }

/// One slash completion (A28): `text` replaces the draft from `from` on.
#[derive(Clone, Debug, PartialEq)]
pub struct Completion { pub text: String, pub display: String, pub meta: String }

/// Biggest file the composer accepts (the gateway has its own cap; this stops silly picks early).
pub const MAX_ATTACH: u64 = 50 * 1024 * 1024;

pub struct ViewModel {
    pub backend: Box<dyn Backend>,
    pub rooms: Vec<Room>,
    pub bots: Vec<Bot>,
    pub jobs: Vec<Job>,
    pub messages: Vec<Message>,
    pub selected: Option<String>,
    pub draft: String,
    pub dark: bool,
    pub screen: Screen,
    pub gateway_url: String,
    pub extra_ca_path: String,
    /// Typed pairing code; cleared after use and never saved.
    pub pair_code: String,
    pub status: String,
    pub auth: AuthState,
    pub meta: HashMap<String, RoomMeta>,
    /// Bot replies not yet seen, per room (this session).
    pub unread: HashMap<String, u32>,
    pub approvals: Vec<Approval>,
    pub goal: Option<Goal>,
    pub files: Vec<ResultFile>,
    /// Last server search (B2) and owner inbox (A30), re-read on every refresh.
    pub search_results: SearchResults,
    pub inbox: Vec<InboxEntry>,
    pub attached: HashMap<String, Vec<Attachment>>,
    pub more_rooms: bool,
    pub more_messages: bool,
    pub show_archived: bool,
    pub font_scale: f32,
    pub compact: bool,
    pub reduced_motion: bool,
    pub notifications: bool,
    /// A24: bot thinking blocks start unfolded. A23: tool rows are shown (folded) in the feed.
    pub show_reasoning: bool,
    pub show_tools: bool,
    /// B16: reopen the last chat at start.
    pub reopen_last: bool,
    /// M6: high contrast colours.
    pub high_contrast: bool,
    /// H4: shell language.
    pub lang: crate::i18n::Lang,
    /// A16: prompts sent while the room's bot was busy (shown as a queue until the turn ends), per room.
    pub queued: HashMap<String, Vec<String>>,
    /// A20: position in the sent-message history while recalling with Up/Down (`None` = not recalling).
    recall: Option<usize>,
    /// Output of the last chat command (title, text), shown over the composer until closed.
    pub cmd_note: Option<(String, String)>,
    /// B10: rooms hidden in this session (the gateway also keeps the flag).
    pub hidden: HashSet<String>,
    /// B10: room waiting for the user to confirm Hide (menu or `/hide`). The app cannot unhide, so it always asks.
    pub confirm_hide: Option<String>,
    /// B13: how the rooms list is grouped.
    pub group: Group,
    /// B17: message index to scroll to once (search hit, timeline).
    pub jump: Option<usize>,
    /// B17: text to find in the next loaded feed (a message search hit), then `jump` there.
    find: Option<String>,
    /// B16: the room to reopen once the list holds it (taken from settings at start).
    reopen: Option<String>,
    /// Gateway handle for chat commands (slash, side prompts, compress, branch, subagents, health).
    pub gw: crate::pages::Gw,
    /// A34: drafts parked aside per room (newest last).
    pub parked: HashMap<String, Vec<String>>,
    /// A18: open chat tabs (room ids, left to right).
    pub tabs: Vec<String>,
    /// Last slash completions (A28) and the column they replace from.
    pub slash: (Vec<Completion>, usize),
    /// Chat commands still running on the gateway: (Gw key, what, room).
    pending: Vec<(String, &'static str, String)>,
    /// Makes each chat-command key unique (never reuse a key whose command may still run).
    cmd_seq: u64,
    /// A28: a failed completion is retried after this instant (errors are never kept).
    slash_retry: Option<std::time::Instant>,
    /// Window has focus (the view sets this each frame).
    pub focused: bool,
    /// Room of the last notification: focus jumps there when the user comes back.
    pub route_to: Option<String>,
    outbox: Vec<notify::Notification>,
    /// Rooms whose finished reply was already counted from an `Event::Reply` (the refresh that follows must not count it again).
    replied: HashSet<String>,
    drafts: Drafts,
    drafts_path: Option<PathBuf>,
    reduced_touched: bool,
    settings: Settings,
    settings_path: Option<PathBuf>,
}

/// HTTPS only; plain http only for loopback (PLAN wire contract).
pub fn valid_gateway_url(s: &str) -> bool {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix("https://") { return rest.len() > 1 && !rest.starts_with('/'); }
    ["http://127.0.0.1", "http://localhost", "http://[::1]"].iter().any(|p| {
        s.strip_prefix(p).is_some_and(|r| r.is_empty() || r.starts_with(':') || r.starts_with('/'))
    })
}

impl ViewModel {
    pub fn new(backend: Box<dyn Backend>) -> Self { Self::with_settings(backend, Settings::default(), None) }
    pub fn with_settings(backend: Box<dyn Backend>, settings: Settings, settings_path: Option<PathBuf>) -> Self {
        let auth = backend.auth();
        let drafts_path = settings_path.as_deref().and_then(|p| p.parent()).map(|d| d.join("drafts.json"));
        let drafts = drafts_path.as_deref().map(Drafts::load).unwrap_or_default();
        let gw = backend.gw();
        let mut vm = Self { backend, rooms: vec![], bots: vec![], jobs: vec![], messages: vec![], selected: None, draft: String::new(),
            dark: settings.dark, screen: Screen::Room, gateway_url: settings.gateway_url.clone(), extra_ca_path: settings.extra_ca_path.clone(), pair_code: String::new(), status: String::new(),
            auth, meta: HashMap::new(), unread: HashMap::new(), approvals: vec![], goal: None, files: vec![], search_results: SearchResults::default(), inbox: vec![], attached: HashMap::new(),
            more_rooms: false, more_messages: false, show_archived: false,
            font_scale: settings.font_scale, compact: settings.compact, reduced_motion: settings.reduced_motion.unwrap_or(false), notifications: settings.notifications,
            show_reasoning: settings.show_reasoning, show_tools: settings.show_tools, reopen_last: settings.reopen_last, high_contrast: settings.high_contrast,
            lang: crate::i18n::Lang::from_code(&settings.lang), queued: HashMap::new(), recall: None, cmd_note: None, hidden: HashSet::new(), confirm_hide: None,
            group: Group::None, jump: None, find: None, reopen: Some(settings.last_room.clone()).filter(|r| settings.reopen_last && !r.is_empty()),
            gw, parked: HashMap::new(), tabs: vec![], slash: (vec![], 0), pending: vec![], cmd_seq: 0, slash_retry: None,
            focused: true, route_to: None, outbox: vec![], replied: HashSet::new(), drafts, drafts_path, reduced_touched: false, settings, settings_path };
        vm.refresh();
        // Nothing to show until the user connects: start on Settings.
        if matches!(vm.auth, AuthState::SignedOut | AuthState::Failed(_)) { vm.screen = Screen::Settings; }
        vm
    }
    /// Re-read lists from the backend; keep the selection if it still exists.
    pub fn refresh(&mut self) {
        let (prev_room, prev_len) = (self.selected.clone(), self.messages.len());
        let known: Vec<String> = self.approvals.iter().map(|a| a.id.clone()).collect();
        self.rooms = self.backend.list_rooms();
        self.bots = self.backend.list_bots();
        self.jobs = self.backend.list_jobs();
        self.meta = self.backend.meta();
        self.approvals = self.backend.approvals();
        self.search_results = self.backend.search_results();
        self.inbox = self.backend.inbox();
        self.more_rooms = self.backend.has_older_rooms();
        let keep = self.selected.clone().filter(|id| self.rooms.iter().any(|r| &r.id == id));
        // B16: the last chat of the previous run, looked for once, in the first list that has rooms
        let reopen = if self.rooms.is_empty() { None } else { self.reopen.take().filter(|id| self.rooms.iter().any(|r| &r.id == id)) };
        let keep = reopen.or(keep);
        match keep.or_else(|| self.rooms.first().map(|r| r.id.clone())) {
            Some(id) => { let screen = self.screen; self.select(&id); self.screen = screen; }
            None => { self.selected = None; self.messages.clear(); self.draft.clear(); }
        }
        // A backend that only says "refresh" (no per-message events) still gets reply and approval alerts:
        // new bot messages in the room that stayed open (not its first load), approvals we did not know before.
        if let (Some(a), Some(b)) = (prev_room, self.selected.clone()) {
            if a == b && prev_len > 0 && self.messages.len() > prev_len && self.messages[prev_len..].iter().any(|m| m.author == Author::Bot) && !self.replied.remove(&b) { self.bot_reply(&b); }
        }
        let fresh: Vec<String> = self.approvals.iter().filter(|a| !known.contains(&a.id)).map(|a| a.room_id.clone()).collect();
        for room in fresh { self.notify(notify::Kind::NeedsApproval, &room); }
    }
    /// A finished bot reply arrived in `room_id`: unread badge unless the user is looking at it, OS notice when away.
    fn bot_reply(&mut self, room_id: &str) {
        if self.selected.as_deref() != Some(room_id) || !self.focused { *self.unread.entry(room_id.to_string()).or_default() += 1; }
        self.notify(notify::Kind::Reply, room_id);
    }
    pub fn select(&mut self, room_id: &str) {
        // park the composer text of the room we leave (if it still exists), load the one we enter
        if let Some(old) = self.selected.clone().filter(|o| o != room_id && self.rooms.iter().any(|r| &r.id == o)) {
            self.drafts.put(&old, &self.draft);
            self.flush_drafts();
        }
        let switching = self.selected.as_deref() != Some(room_id);
        if switching { self.draft = self.drafts.get(room_id); self.recall = None; self.cmd_note = None; self.slash = (vec![], 0); }
        self.open_tab(room_id);
        self.messages = self.backend.load_messages(room_id);
        self.selected = Some(room_id.into());
        self.screen = Screen::Room;
        self.goal = self.backend.goal(room_id);
        self.files = self.backend.result_files(room_id);
        self.more_messages = self.backend.has_older_messages(room_id);
        self.find_now();
        if !switching { return; } // a refresh of the open room must not undo "mark unread"
        self.unread.remove(room_id);
        self.replied.remove(room_id);
        if self.meta.get(room_id).is_some_and(|m| m.unread) && self.backend.set_unread(room_id, false).is_ok() {
            self.meta.entry(room_id.into()).or_default().unread = false;
        }
    }
    pub fn bot(&self, id: &str) -> Option<&Bot> { self.bots.iter().find(|b| b.id == id) }
    pub fn room_bot_role(&self, room: &Room) -> String {
        self.bot(&room.bot_id).map_or("Assistant".into(), |b| b.role.clone())
    }
    pub fn selected_room(&self) -> Option<&Room> { self.rooms.iter().find(|r| Some(&r.id) == self.selected.as_ref()) }
    fn role_of_room(&self, room_id: &str) -> String {
        self.rooms.iter().find(|r| r.id == room_id).map_or("Assistant".into(), |r| self.room_bot_role(r))
    }
    /// The selected room's bot is mid-turn.
    pub fn running(&self) -> bool {
        self.selected_room().is_some_and(|r| self.room_state(r) == BotState::Working)
    }
    /// This room's own state (a bot role with many rooms must not spin in all of them); falls back to the bot's.
    pub fn room_state(&self, r: &Room) -> BotState {
        self.backend.room_state(&r.id).unwrap_or_else(|| self.bot(&r.bot_id).map_or(BotState::Idle, |b| b.state))
    }
    pub fn send(&mut self) {
        let (Some(room), text) = (self.selected.clone(), self.draft.trim().to_string()) else { return };
        if text.is_empty() { return; }
        self.recall = None;
        if let Some(c) = crate::chatcmd::parse(&text) {
            self.draft.clear();
            self.slash = (vec![], 0);
            self.run_cmd(&room, c);
            return;
        }
        let text = crate::chatcmd::unescape(&text).to_string();
        let busy = self.running();
        match self.backend.send_prompt(&room, &text) {
            Ok(()) => {
                if busy { self.queued.entry(room.clone()).or_default().push(text.clone()); } // A16: runs after the current turn
                self.draft.clear(); self.status.clear(); self.messages = self.backend.load_messages(&room);
                self.attached.remove(&room);
                self.drafts.put(&room, "");
                self.flush_drafts();
            }
            Err(e) => self.status = format!("Send failed: {e}"), // draft kept for retry
        }
    }
    pub fn stop(&mut self) {
        let Some(room) = self.selected.clone() else { return };
        if let Err(e) = self.backend.stop(&room) { self.status = format!("Could not stop: {e}"); }
    }

    // ---- drafts (A19) ----
    /// Write drafts to disk if they changed. Current composer text counts.
    pub fn flush_drafts(&mut self) {
        if let Some(r) = self.selected.clone() { self.drafts.put(&r, &self.draft); }
        if let Some(p) = &self.drafts_path {
            if let Err(e) = self.drafts.save(p) { self.status = e; }
        }
    }
    pub fn drafts_dirty(&self) -> bool {
        self.drafts.is_dirty() || self.selected.as_deref().is_some_and(|r| self.drafts.get(r) != self.draft && !(self.draft.trim().is_empty() && self.drafts.get(r).is_empty()))
    }
    pub fn has_draft(&self, room_id: &str) -> bool {
        if self.selected.as_deref() == Some(room_id) { !self.draft.trim().is_empty() } else { !self.drafts.get(room_id).is_empty() }
    }

    // ---- rooms list ----
    pub fn is_pinned(&self, id: &str) -> bool { self.meta.get(id).is_some_and(|m| m.pinned) }
    pub fn is_archived(&self, id: &str) -> bool { self.meta.get(id).is_some_and(|m| m.archived) }
    pub fn unread_count(&self, id: &str) -> u32 {
        self.unread.get(id).copied().unwrap_or(0).max(self.meta.get(id).is_some_and(|m| m.unread) as u32)
    }
    pub fn total_unread(&self) -> u32 { self.rooms.iter().map(|r| self.unread_count(&r.id)).sum() }
    pub fn archived_count(&self) -> usize { self.rooms.iter().filter(|r| self.is_archived(&r.id)).count() }
    /// Indices into `rooms`: title filter, archived hidden unless asked, pinned first (stable).
    pub fn room_order(&self, query: &str) -> Vec<usize> {
        let mut v: Vec<usize> = crate::layout::filter_rooms(&self.rooms, query).into_iter()
            .filter(|&i| self.show_archived || !self.is_archived(&self.rooms[i].id))
            .filter(|&i| !self.hidden.contains(&self.rooms[i].id)).collect();
        v.sort_by_key(|&i| !self.is_pinned(&self.rooms[i].id));
        // B13: grouping keeps pinned first inside each group (stable sorts)
        match self.group {
            Group::None => {}
            Group::Bot => v.sort_by_key(|&i| self.room_bot_role(&self.rooms[i])),
            Group::Status => v.sort_by_key(|&i| match self.room_state(&self.rooms[i]) { BotState::Blocked => 0, BotState::Working => 1, BotState::Done => 2, BotState::Idle => 3 }),
        }
        v
    }
    /// B13: the group heading of a room in the current grouping (`None` = no headings).
    pub fn group_of(&self, i: usize) -> Option<String> {
        let r = &self.rooms[i];
        match self.group {
            Group::None => None,
            Group::Bot => Some(self.room_bot_role(r)),
            Group::Status => Some(match self.room_state(r) { BotState::Blocked => "Needs you", BotState::Working => "Working", BotState::Done => "Done", BotState::Idle => "Idle" }.into()),
        }
    }
    fn room_call(&mut self, r: Result<(), String>, what: &str) -> bool {
        match r {
            Ok(()) => { self.refresh(); true }
            Err(e) => { self.status = format!("Could not {what}: {e}"); false }
        }
    }
    pub fn new_chat(&mut self) { self.new_chat_with(None) }
    /// New chat with one bot (`Bot::id`), from the picker (A14).
    pub fn new_chat_with(&mut self, bot: Option<&str>) {
        match self.backend.new_chat(bot) {
            Ok(id) => { self.refresh(); self.select(&id); }
            Err(e) => self.status = format!("Could not start a new chat: {e}"),
        }
    }
    pub fn rename(&mut self, id: &str, title: &str) -> bool {
        let t = title.trim();
        if t.is_empty() { self.status = "A chat name cannot be empty".into(); return false; }
        let r = self.backend.rename_room(id, t);
        self.room_call(r, "rename the chat")
    }
    pub fn pin(&mut self, id: &str, on: bool) -> bool { let r = self.backend.set_pinned(id, on); self.room_call(r, "pin the chat") }
    pub fn archive(&mut self, id: &str, on: bool) -> bool { let r = self.backend.set_archived(id, on); self.room_call(r, "archive the chat") }
    pub fn mark_unread(&mut self, id: &str) -> bool {
        let r = self.backend.set_unread(id, true);
        self.room_call(r, "mark the chat unread") // stays unread until the user opens it again
    }
    pub fn delete(&mut self, id: &str) -> bool {
        let r = self.backend.delete_room(id);
        if r.is_ok() { self.drafts.forget(id); self.unread.remove(id); self.attached.remove(id); }
        self.room_call(r, "delete the chat")
    }
    pub fn load_older_rooms(&mut self) {
        match self.backend.load_older_rooms() {
            Ok(()) => self.refresh(),
            Err(e) => self.status = format!("Could not load older chats: {e}"),
        }
    }
    pub fn load_older_messages(&mut self) {
        let Some(room) = self.selected.clone() else { return };
        match self.backend.load_older_messages(&room) {
            Ok(mut older) => { older.append(&mut self.messages); self.messages = older; self.more_messages = self.backend.has_older_messages(&room); }
            Err(e) => self.status = format!("Could not load older messages: {e}"),
        }
    }

    // ---- approvals (A29) ----
    pub fn pending_approval(&self) -> Option<&Approval> {
        self.approvals.iter().find(|a| Some(&a.room_id) == self.selected.as_ref())
    }
    pub fn approvals_in(&self, room_id: &str) -> usize { self.approvals.iter().filter(|a| a.room_id == room_id).count() }
    pub fn answer_approval(&mut self, id: &str, allow: bool) {
        match self.backend.respond_approval(id, allow) {
            Ok(()) => self.approvals.retain(|a| a.id != id),
            Err(e) => { self.status = format!("Could not answer: {e}"); self.approvals = self.backend.approvals(); }
        }
    }

    /// Answer a bot question card (clarify) with text or one of its options.
    pub fn answer_question(&mut self, id: &str, text: &str) {
        match self.backend.answer_question(id, text.trim()) {
            Ok(()) => self.approvals.retain(|a| a.id != id),
            Err(e) => { self.status = format!("Could not answer: {e}"); self.approvals = self.backend.approvals(); }
        }
    }

    // ---- server search (B2) and owner inbox (A30) ----
    /// Ask the gateway (title, id and message text, archived included). The hits arrive with a refresh.
    pub fn search_server(&mut self, query: &str) {
        let q = query.trim();
        if q.chars().count() < 2 { return; }
        if let Err(e) = self.backend.search(q) { self.status = format!("Could not search: {e}"); }
        self.search_results = self.backend.search_results();
    }
    /// Open a hit, also one that is not in the loaded list.
    pub fn open_hit(&mut self, id: &str) {
        self.backend.open_hit(id);
        self.refresh();
        self.select(id);
    }
    pub fn inbox_respond(&mut self, id: &str, reply: InboxReply) {
        match self.backend.inbox_respond(id, reply) {
            Ok(()) => { self.status = "Answer sent".into(); self.inbox = self.backend.inbox(); }
            Err(e) => self.status = format!("Could not answer: {e}"),
        }
    }

    // ---- goal (E10/E11) ----
    pub fn goal_action(&mut self, a: GoalAction) {
        let Some(room) = self.selected.clone() else { return };
        match self.backend.goal_action(&room, a) {
            Ok(()) => self.goal = self.backend.goal(&room),
            Err(e) => self.status = format!("Could not change the goal: {e}"),
        }
    }

    // ---- result files (F2) ----
    /// Save into Downloads. Returns the saved file name for the toast.
    pub fn save_result(&mut self, idx: usize) -> Option<PathBuf> { self.fetch_result(idx, crate::files::downloads_dir()?, "Saved") }
    /// Save into a private temp folder, then open with the system viewer (document types only).
    pub fn open_result(&mut self, idx: usize) {
        let Some(f) = self.files.get(idx) else { return };
        if !crate::files::openable(&f.name) { self.status = "This file type is saved, not opened. Use Save, then open it yourself.".into(); return; }
        let dir = std::env::temp_dir().join(format!("commroom-results-{}", std::process::id()));
        if let Some(p) = self.fetch_result(idx, dir, "") {
            if let Err(e) = crate::core_backend::open_browser(&p.to_string_lossy()) { self.status = e; }
        }
    }
    fn fetch_result(&mut self, idx: usize, dir: PathBuf, verb: &str) -> Option<PathBuf> {
        let (room, f) = (self.selected.clone()?, self.files.get(idx)?.clone());
        if let Err(e) = std::fs::create_dir_all(&dir) { self.status = format!("Could not save the file ({})", e.kind()); return None; }
        let dest = crate::files::unique_path(&dir, &crate::files::safe_name(&f.name)); // the backend never overwrites
        match self.backend.save_result(&room, &f.id, &dest) {
            Ok(p) => { if !verb.is_empty() { self.status = format!("{verb} {}", p.file_name()?.to_string_lossy()); } Some(p) }
            Err(e) => { self.status = format!("Could not save the file: {e}"); None }
        }
    }

    // ---- attachments (A31, UI only) ----
    pub fn attach_path(&mut self, path: &Path) {
        let Some(room) = self.selected.clone() else { return };
        let Ok(md) = std::fs::metadata(path) else { self.status = "Could not read that file".into(); return };
        if !md.is_file() { self.status = "Only files can be attached".into(); return; }
        if md.len() > MAX_ATTACH { self.status = "That file is too big to attach (limit 50 MB)".into(); return; }
        match self.backend.attach(&room, path) {
            Ok(a) => self.attached.entry(room).or_default().push(a),
            Err(e) => self.status = format!("Could not attach: {e}"),
        }
    }
    pub fn detach(&mut self, id: &str) {
        let Some(room) = self.selected.clone() else { return };
        self.backend.detach(&room, id);
        if let Some(v) = self.attached.get_mut(&room) { v.retain(|a| a.id != id); }
    }
    pub fn attachments(&self) -> &[Attachment] { self.selected.as_ref().and_then(|r| self.attached.get(r)).map_or(&[], |v| v.as_slice()) }

    // ---- status chip (A9) ----
    /// "Connected · This computer · Build Engineer". Readable labels only.
    pub fn chip_text(&self) -> String {
        let c = self.backend.connection();
        let state = match c.state { ConnState::Connected => "Connected", ConnState::Connecting => "Connecting…", ConnState::Reconnecting => "Reconnecting…", ConnState::NotConnected => "Offline" };
        let profile = if c.profile.is_empty() { self.selected_room().map(|r| self.room_bot_role(r)).unwrap_or_default() } else { c.profile };
        [state.to_string(), c.device, profile].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
    }
    pub fn chip_state(&self) -> ConnState { self.backend.connection().state }
    pub fn chip_host(&self) -> String { self.backend.connection().host }

    // ---- notifications (J1-J3) ----
    fn notify(&mut self, kind: notify::Kind, room_id: &str) {
        // only a notification that really goes out may steer the app on return
        if self.notifications && !self.focused {
            self.outbox.push(notify::compose(kind, &self.role_of_room(room_id), room_id));
            self.route_to = Some(room_id.into());
        }
    }
    /// Notifications to hand to the OS (the view sends them).
    pub fn take_notifications(&mut self) -> Vec<notify::Notification> { std::mem::take(&mut self.outbox) }
    /// Window got focus back: clear the open room's unread count, follow a notification's route.
    pub fn on_focus_gained(&mut self) {
        self.focused = true;
        if let Some(r) = self.route_to.take() { if self.rooms.iter().any(|x| x.id == r) && self.selected.as_deref() != Some(&r) { self.select(&r); } }
        if let Some(r) = self.selected.clone() { self.unread.remove(&r); }
    }

    // ---- presentation settings (H5, M4) ----
    pub fn set_reduced_motion(&mut self, on: bool) { self.reduced_motion = on; self.reduced_touched = true; }

    /// Returns true if anything changed (caller repaints).
    pub fn pump(&mut self) -> bool {
        let evs = self.backend.poll_events();
        let mut changed = !evs.is_empty();
        let mut refresh = false;
        for e in evs {
            match e {
                Event::Message { room_id, message } => {
                    let open = self.selected.as_deref() == Some(&room_id);
                    if message.author == Author::Bot { self.bot_reply(&room_id); }
                    if open { self.messages.push(message) }
                }
                Event::BotState { bot_id, state } => if let Some(b) = self.bots.iter_mut().find(|b| b.id == bot_id) { b.state = state },
                Event::Job(j) => match self.jobs.iter_mut().find(|x| x.id == j.id) { Some(x) => *x = j, None => self.jobs.push(j) },
                Event::Refresh => refresh = true,
                Event::Reply { room_id } => { self.replied.insert(room_id.clone()); self.bot_reply(&room_id); }
                Event::RestoreDraft { room_id, text } => if self.selected.as_deref() == Some(&room_id) {
                    self.draft = if self.draft.trim().is_empty() { text } else { format!("{text}\n{}", self.draft) };
                } else {
                    let keep = self.drafts.get(&room_id);
                    self.drafts.put(&room_id, &if keep.trim().is_empty() { text } else { format!("{text}\n{keep}") });
                },
                Event::Notice(n) => self.status = n,
                Event::Approval(a) => if !self.approvals.iter().any(|x| x.id == a.id) {
                    let room = a.room_id.clone();
                    self.approvals.push(a);
                    self.notify(notify::Kind::NeedsApproval, &room);
                },
                Event::ApprovalGone { id } => self.approvals.retain(|a| a.id != id),
            }
        }
        if refresh { self.refresh(); }
        changed |= self.poll_cmds();
        if self.find.is_some() { self.find_now(); } // B17: messages of a search hit may arrive later
        // A16: a room whose bot is no longer busy has run its queue
        let idle: Vec<String> = self.queued.keys().filter(|id| self.rooms.iter().find(|r| &r.id == *id).is_none_or(|r| !matches!(self.room_state(r), BotState::Working | BotState::Blocked))).cloned().collect();
        for id in idle { self.queued.remove(&id); changed = true; }
        let auth = self.backend.auth();
        if auth != self.auth {
            changed = true;
            self.gw.forget("slash:*"); // answers from before sign-in/out are stale (errors included)
            if auth == AuthState::SignedIn { self.status.clear(); self.screen = Screen::Room; }
            self.auth = auth;
        }
        changed
    }
    /// True while something moves or waits on time: the view keeps repainting only then.
    pub fn animating(&self) -> bool {
        self.backend.busy() || self.auth == AuthState::SigningIn || !self.pending.is_empty()
            || (!self.reduced_motion && self.bots.iter().any(|b| matches!(b.state, BotState::Working | BotState::Blocked)))
    }
    /// Write current settings (saved gateway URL + theme). Status shows plain-English failure.
    pub fn persist(&mut self) -> bool {
        self.settings.dark = self.dark;
        self.settings.font_scale = self.font_scale;
        self.settings.compact = self.compact;
        self.settings.notifications = self.notifications;
        self.settings.show_reasoning = self.show_reasoning;
        self.settings.show_tools = self.show_tools;
        self.settings.reopen_last = self.reopen_last;
        self.settings.high_contrast = self.high_contrast;
        self.settings.lang = self.lang.code().into();
        self.settings.last_room = if self.reopen_last { self.selected.clone().unwrap_or_default() } else { String::new() };
        if self.reduced_touched { self.settings.reduced_motion = Some(self.reduced_motion); }
        let Some(p) = &self.settings_path else { return true };
        match self.settings.save(p) {
            Ok(()) => true,
            Err(e) => { self.status = e; false }
        }
    }
    pub fn save_settings(&mut self) -> bool {
        if !valid_gateway_url(&self.gateway_url) {
            self.status = "Gateway URL must start with https:// (http:// is only allowed for this computer)".into();
            return false;
        }
        if let Err(e) = crate::settings::load_tls(&self.extra_ca_path) {
            self.status = format!("Extra CA certificate: {e}");
            return false;
        }
        self.gateway_url = self.gateway_url.trim().to_string();
        self.extra_ca_path = self.extra_ca_path.trim().to_string();
        self.settings.gateway_url = self.gateway_url.clone();
        self.settings.extra_ca_path = self.extra_ca_path.clone();
        // K1: remember the gateway (newest first, 8 at most)
        let g = self.gateway_url.clone();
        if !g.is_empty() { self.settings.gateways.retain(|x| x != &g); self.settings.gateways.insert(0, g); self.settings.gateways.truncate(8); }
        if self.persist() { self.status = "Settings saved".into(); true } else { false }
    }
    /// K1: gateways saved before, newest first.
    pub fn saved_gateways(&self) -> &[String] { &self.settings.gateways }
    pub fn forget_gateway(&mut self, g: &str) { self.settings.gateways.retain(|x| x != g); self.persist(); }
    pub fn sign_in(&mut self) {
        if self.auth == AuthState::Demo { self.status = "Demo mode has no sign-in. Restart without --demo to connect.".into(); return; }
        if !self.save_settings() { return; }
        self.status.clear();
        self.backend.set_extra_ca(&self.extra_ca_path);
        self.backend.sign_in(&self.gateway_url);
        self.auth = self.backend.auth();
    }
    /// Sign in with the 9-digit code the owner minted on the gateway host.
    pub fn pair(&mut self) {
        if self.auth == AuthState::Demo { self.status = "Demo mode has no sign-in. Restart without --demo to connect.".into(); return; }
        if commroom_core::signin::clean_code(&self.pair_code).is_none() { self.status = "Type the 9-digit code from the host.".into(); return; }
        if !self.save_settings() { return; }
        self.status.clear();
        self.backend.set_extra_ca(&self.extra_ca_path);
        self.backend.pair(&self.gateway_url, &self.pair_code);
        self.pair_code.clear();
        self.auth = self.backend.auth();
    }
    pub fn sign_out(&mut self) {
        self.backend.sign_out();
        self.auth = self.backend.auth();
        self.status.clear();
    }
}

// ---- chat features of lane chat (A16-A35, B10-B17, I4) ----
impl ViewModel {
    // A18: tabs
    fn open_tab(&mut self, id: &str) {
        if !self.tabs.iter().any(|t| t == id) {
            self.tabs.push(id.to_string());
            if self.tabs.len() > 8 { self.tabs.remove(0); } // ponytail: 8 tabs, oldest closes first
        }
    }
    /// Close a tab; closing the open one moves to its neighbour.
    pub fn close_tab(&mut self, id: &str) {
        let Some(i) = self.tabs.iter().position(|t| t == id) else { return };
        self.tabs.remove(i);
        if self.selected.as_deref() == Some(id) {
            if let Some(next) = self.tabs.get(i.min(self.tabs.len().saturating_sub(1))).cloned() { self.select(&next); }
        }
    }
    pub fn tab_title(&self, id: &str) -> String { self.rooms.iter().find(|r| r.id == id).map_or_else(|| "Chat".into(), |r| r.title.clone()) }

    // A20: Up/Down recalls this room's sent messages into the composer
    /// `back` = Up (older). Returns false when there is nothing to recall (the key then moves the caret as usual).
    pub fn recall(&mut self, back: bool) -> bool {
        let sent: Vec<&str> = self.messages.iter().filter(|m| m.author == Author::User).map(|m| m.text.as_str()).collect();
        if sent.is_empty() || (self.recall.is_none() && (!back || !self.draft.trim().is_empty())) { return false; }
        let i = match (self.recall, back) {
            (None, _) => sent.len() - 1,
            (Some(i), true) => i.saturating_sub(1),
            (Some(i), false) if i + 1 < sent.len() => i + 1,
            (Some(_), false) => { self.recall = None; self.draft.clear(); return true; }
        };
        self.recall = Some(i);
        self.draft = sent[i].to_string();
        true
    }
    pub fn recalling(&self) -> bool { self.recall.is_some() }

    // A34: park the draft aside, bring it back later
    pub fn park(&mut self) {
        let (Some(room), t) = (self.selected.clone(), self.draft.trim().to_string()) else { return };
        if t.is_empty() { return; }
        self.parked.entry(room).or_default().push(t);
        self.draft.clear();
    }
    /// Put parked draft `i` back (the current text, if any, is parked in its place).
    pub fn unpark(&mut self, i: usize) {
        let Some(room) = self.selected.clone() else { return };
        let Some(v) = self.parked.get_mut(&room) else { return };
        if i >= v.len() { return; }
        let t = v.remove(i);
        let cur = std::mem::replace(&mut self.draft, t);
        if !cur.trim().is_empty() { v.push(cur); }
        if v.is_empty() { self.parked.remove(&room); }
    }
    pub fn parked_here(&self) -> &[String] { self.selected.as_ref().and_then(|r| self.parked.get(r)).map_or(&[], |v| v.as_slice()) }
    pub fn queued_here(&self) -> &[String] { self.selected.as_ref().and_then(|r| self.queued.get(r)).map_or(&[], |v| v.as_slice()) }

    // B10: hide a chat (gateway flag), gone from the list at once
    pub fn hide(&mut self, id: &str) -> bool {
        let r = self.backend.set_hidden(id, true);
        if r.is_ok() {
            self.hidden.insert(id.to_string());
            self.tabs.retain(|t| t != id);
            if self.selected.as_deref() == Some(id) { if let Some(i) = self.room_order("").first() { let n = self.rooms[*i].id.clone(); self.select(&n); } }
        }
        self.room_call(r, "hide the chat")
    }

    // B17: open a search hit at the first message holding the query
    pub fn open_hit_at(&mut self, id: &str, query: &str) {
        self.find = Some(query.trim().to_lowercase()).filter(|q| !q.is_empty());
        self.open_hit(id);
        self.find_now();
    }
    fn find_now(&mut self) {
        let Some(q) = self.find.clone() else { return };
        if let Some(i) = self.messages.iter().position(|m| m.text.to_lowercase().contains(&q)) { self.jump = Some(i); self.find = None; }
    }

    // A28: slash completion for the draft (`/` + word, no space yet)
    /// Ask the gateway for completions of the current draft; the last answer stays in `slash`.
    pub fn complete_slash(&mut self) {
        let d = self.draft.clone();
        if !d.starts_with('/') || d.starts_with("//") || d.contains(char::is_whitespace) { self.slash = (vec![], 0); return; }
        let key = format!("slash:{d}");
        // ponytail: answers stay cached per typed prefix (a few small entries); called every frame while the draft is a bare command
        let Some(r) = self.gw.load(&key, || crate::pages::Req::rpc("complete.slash", serde_json::json!({"text": d}))) else { return };
        let v = match r {
            Ok(v) => { self.slash_retry = None; v }
            Err(_) => { // signed out or not connected yet: ask again after a pause (each try wakes a frame: no tight loop)
                let now = std::time::Instant::now();
                match self.slash_retry {
                    Some(t) if now >= t => { self.gw.forget(&key); self.slash_retry = None; }
                    None => self.slash_retry = Some(now + std::time::Duration::from_secs(3)),
                    Some(_) => {}
                }
                return;
            }
        };
        {
            let items = v.get("items").and_then(|x| x.as_array()).into_iter().flatten().take(12).filter_map(|it| {
                let text = it.get("text")?.as_str()?.to_string();
                let s = |k: &str| it.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
                Some(Completion { display: Some(s("display")).filter(|x| !x.is_empty()).unwrap_or_else(|| text.clone()), meta: s("meta"), text })
            }).collect();
            let from = v.get("replace_from").and_then(|x| x.as_u64()).unwrap_or(0) as usize;
            self.slash = (items, from);
        }
    }
    /// Take completion `i` into the draft.
    pub fn accept_slash(&mut self, i: usize) {
        let Some(c) = self.slash.0.get(i).cloned() else { return };
        let cut = self.draft.char_indices().nth(self.slash.1).map_or(self.draft.len(), |(b, _)| b);
        self.draft.truncate(cut);
        self.draft.push_str(&c.text);
        if !self.draft.ends_with(' ') { self.draft.push(' '); }
        self.slash = (vec![], 0);
    }

    /// Run a chat command in `room` (A17, A26, A27, A28, A35, B10). Results come back through `poll_cmds`.
    pub fn run_cmd(&mut self, room: &str, c: crate::chatcmd::Cmd) {
        use crate::chatcmd::Cmd;
        use crate::pages::Req;
        use serde_json::json;
        let (what, req) = match c {
            Cmd::Background(t) => ("background", Req::act("prompt.background", json!({"room": room, "text": t}))),
            Cmd::Btw(t) => ("btw", Req::act("prompt.btw", json!({"room": room, "text": t}))),
            Cmd::Compress(f) => ("compress", Req::act("session.compress", match f { Some(f) => json!({"room": room, "focus_topic": f}), None => json!({"room": room}) })),
            Cmd::Branch => ("branch", Req::act("session.branch_stored", json!({"parent_room": room, "source": "desktop"}))),
            Cmd::Exec(line) => ("exec", Req::act("slash.exec", json!({"room": room, "command": line}))),
            Cmd::Hide => { self.confirm_hide = Some(room.to_string()); return; } // the view asks first
            Cmd::Agents => { self.cmd_note = Some(("Subagents".into(), String::new())); return; } // the view opens the panel
        };
        self.start_cmd(what, room, req);
    }

    /// A35: stop one subagent (the view confirms first). The answer reaches the status line through `poll_cmds`.
    pub fn stop_subagent(&mut self, room: &str, id: &str) {
        self.start_cmd("agent_stop", room, crate::pages::Req::act("subagent.interrupt", serde_json::json!({"room": room, "subagent_id": id})));
    }

    fn start_cmd(&mut self, what: &'static str, room: &str, req: crate::pages::Req) {
        self.cmd_seq += 1;
        let key = format!("cmd:{what}:{room}:{}", self.cmd_seq);
        self.gw.run(&key, req);
        self.pending.push((key, what, room.to_string()));
        self.poll_cmds();
    }

    /// Finished chat commands: status line, command output card, new branch room. True if anything finished.
    fn poll_cmds(&mut self) -> bool {
        let mut done = false;
        for (key, what, room) in std::mem::take(&mut self.pending) {
            let Some(r) = self.gw.take(&key) else { self.pending.push((key, what, room)); continue };
            done = true;
            let v = match r { Ok(v) => v, Err(e) => { self.status = format!("Could not run the command: {e}"); continue } };
            let txt = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
            match what {
                "background" => self.status = "Started in the background: the answer comes to this chat".into(),
                "btw" => self.status = "Asked on the side: the answer comes to this chat".into(),
                "agent_stop" => {
                    self.status = if v.get("found").and_then(|x| x.as_bool()) == Some(false) { "That subagent had already finished".into() } else { "Subagent stopped".into() };
                    self.gw.forget(&format!("agents:list:{room}")); // re-read the list only after the answer
                }
                "compress" => {
                    let n = |k: &str| v.get(k).and_then(|x| x.as_u64());
                    self.status = match (txt("status").as_str(), n("before_messages"), n("after_messages")) {
                        ("compressed", Some(a), Some(b)) => format!("Context compressed: {a} → {b} messages"),
                        ("compressed", ..) => "Context compressed".into(),
                        ("pending", ..) => "Compressing…".into(),
                        _ => "Nothing to compress right now".into(),
                    };
                    self.refresh();
                }
                "branch" => match v.get("stored_session_id").and_then(|x| x.as_str()) {
                    Some(id) => {
                        let (title, bot) = self.rooms.iter().find(|r| r.id == room).map_or(("Branch".to_string(), String::new()), |r| (format!("{} (branch)", r.title), r.bot_id.clone()));
                        self.backend.add_room(Room { id: id.into(), title, bot_id: bot });
                        self.refresh();
                        self.select(id);
                        self.status = "Branched into a new chat".into();
                    }
                    None => self.status = "Could not branch the chat: the gateway gave no new chat".into(),
                },
                _ => { // slash.exec: plain output, or a directive (`type`)
                    let out = [txt("output"), txt("display"), txt("notice"), txt("warning")].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join("\n\n");
                    match txt("type").as_str() {
                        "send" | "prefill" | "skill" => { if self.draft.trim().is_empty() { self.draft = txt("message"); } if !out.is_empty() { self.cmd_note = Some(("Command".into(), out)); } }
                        _ if out.is_empty() => self.status = "Done".into(),
                        _ => self.cmd_note = Some(("Command".into(), out)),
                    }
                }
            }
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    fn vm() -> ViewModel { ViewModel::new(Box::new(FakeBackend::default())) }

    #[test]
    fn selects_first_room_and_loads_feed() {
        let v = vm();
        assert_eq!(v.selected.as_deref(), Some("r1"));
        assert_eq!(v.messages.len(), 2);
    }
    #[test]
    fn send_flows_to_working_then_done() {
        let mut v = vm();
        v.draft = "hello".into();
        v.send();
        assert!(v.draft.is_empty());
        assert_eq!(v.messages.len(), 3);
        v.pump();
        assert_eq!(v.bot("b1").unwrap().state, BotState::Working);
        for _ in 0..130 { v.pump(); }
        assert_eq!(v.bot("b1").unwrap().state, BotState::Done);
        assert_eq!(v.messages.len(), 4);
    }
    #[test]
    fn empty_draft_ignored_and_roles_readable() {
        let mut v = vm();
        v.draft = "  ".into();
        v.send();
        assert_eq!(v.messages.len(), 2);
        let r = v.rooms[1].clone();
        assert_eq!(v.room_bot_role(&r), "Release Manager");
    }
    #[test]
    fn gateway_url_rules() {
        assert!(valid_gateway_url("https://gw.example.test"));
        assert!(valid_gateway_url("http://127.0.0.1:8080"));
        assert!(!valid_gateway_url("http://gw.example.test"));
        assert!(!valid_gateway_url("http://127.0.0.1.evil.test"));
        assert!(!valid_gateway_url("https://"));
    }

    /// Backend double: auth state is shared so a test can flip it like a background thread would.
    struct Scripted { auth: std::sync::Arc<std::sync::Mutex<AuthState>>, asked: std::sync::Arc<std::sync::Mutex<Vec<String>>> }
    impl Backend for Scripted {
        fn list_rooms(&mut self) -> Vec<Room> { vec![] }
        fn list_bots(&mut self) -> Vec<Bot> { vec![] }
        fn list_jobs(&mut self) -> Vec<Job> { vec![] }
        fn load_messages(&mut self, _: &str) -> Vec<Message> { vec![] }
        fn send_prompt(&mut self, _: &str, _: &str) -> Result<(), String> { Err("no".into()) }
        fn poll_events(&mut self) -> Vec<Event> { vec![] }
        fn auth(&self) -> AuthState { self.auth.lock().unwrap().clone() }
        fn sign_in(&mut self, g: &str) { self.asked.lock().unwrap().push(g.into()); *self.auth.lock().unwrap() = AuthState::SigningIn; }
    }
    fn scripted() -> (ViewModel, std::sync::Arc<std::sync::Mutex<AuthState>>, std::sync::Arc<std::sync::Mutex<Vec<String>>>, PathBuf) {
        let (auth, asked) = (std::sync::Arc::new(std::sync::Mutex::new(AuthState::SignedOut)), std::sync::Arc::new(std::sync::Mutex::new(vec![])));
        let dir = std::env::temp_dir().join(format!("commroom-test-{}-vm{}", std::process::id(), asked.as_ref() as *const _ as usize));
        let path = dir.join("settings.json");
        let vm = ViewModel::with_settings(Box::new(Scripted { auth: auth.clone(), asked: asked.clone() }), Settings::default(), Some(path));
        (vm, auth, asked, dir)
    }

    #[test]
    fn sign_in_flow_transitions() {
        let (mut v, auth, asked, dir) = scripted();
        assert_eq!(v.screen, Screen::Settings); // signed out: start on Settings
        v.gateway_url = "http://gw.example.test".into();
        v.sign_in();
        assert!(asked.lock().unwrap().is_empty() && v.status.contains("https://")); // rejected before the backend
        v.gateway_url = " https://gw.example.test ".into();
        v.sign_in();
        assert_eq!(*asked.lock().unwrap(), ["https://gw.example.test"]);
        assert_eq!(v.auth, AuthState::SigningIn);
        assert!(v.animating() && !v.pump()); // waiting: keeps repainting, nothing changed
        *auth.lock().unwrap() = AuthState::SignedIn;
        assert!(v.pump());
        assert_eq!((v.auth.clone(), v.screen), (AuthState::SignedIn, Screen::Room));
        assert!(!v.animating());
        *auth.lock().unwrap() = AuthState::Failed("Sign-in did not complete. Please try again.".into());
        assert!(v.pump() && v.auth.text().starts_with("Sign-in failed: "));
        // the saved URL survived in the settings file
        assert_eq!(Settings::load(&dir.join("settings.json")).gateway_url, "https://gw.example.test");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn demo_has_no_sign_in_and_animation_tracks_bot_state() {
        let mut v = vm();
        v.sign_in();
        assert!(v.status.contains("Demo"));
        assert!(v.animating()); // b2 is blocked: blocked animates
        v.bots.iter_mut().for_each(|b| b.state = BotState::Idle);
        assert!(!v.animating());
        v.bots[0].state = BotState::Working;
        assert!(v.animating());
        v.draft = "x".into();
        v.bots[0].state = BotState::Idle;
        v.send();
        assert!(v.animating()); // fake backend has queued events
    }
    #[test]
    fn invalid_url_not_persisted_and_theme_persists() {
        let (mut v, _, _, dir) = scripted();
        v.gateway_url = "ftp://x".into();
        assert!(!v.save_settings());
        assert!(!dir.join("settings.json").exists());
        v.dark = false;
        assert!(v.persist());
        assert!(!Settings::load(&dir.join("settings.json")).dark);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn failed_send_gives_text_back_to_draft() {
        let mut v = vm();
        v.draft = "later".into();
        let ev = |t: &str| Event::RestoreDraft { room_id: "r1".into(), text: t.into() };
        v.backend = Box::new(Queue(vec![ev("lost")]));
        v.pump();
        assert_eq!(v.draft, "lost\nlater");
        v.draft.clear();
        v.backend = Box::new(Queue(vec![ev("lost")]));
        v.pump();
        assert_eq!(v.draft, "lost");
        v.backend = Box::new(Queue(vec![Event::RestoreDraft { room_id: "other".into(), text: "x".into() }]));
        v.pump();
        assert_eq!(v.draft, "lost");
    }
    struct CaSpy(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
    impl Backend for CaSpy {
        fn list_rooms(&mut self) -> Vec<Room> { vec![] }
        fn list_bots(&mut self) -> Vec<Bot> { vec![] }
        fn list_jobs(&mut self) -> Vec<Job> { vec![] }
        fn load_messages(&mut self, _: &str) -> Vec<Message> { vec![] }
        fn send_prompt(&mut self, _: &str, _: &str) -> Result<(), String> { Ok(()) }
        fn poll_events(&mut self) -> Vec<Event> { vec![] }
        fn auth(&self) -> AuthState { AuthState::SignedOut }
        fn set_extra_ca(&mut self, p: &str) { self.0.lock().unwrap().push(format!("ca:{p}")); }
        fn sign_in(&mut self, g: &str) { self.0.lock().unwrap().push(format!("in:{g}")); }
    }
    #[test]
    fn extra_ca_is_validated_saved_and_passed_before_sign_in() {
        let log = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let dir = std::env::temp_dir().join(format!("commroom-test-{}-vmca", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json");
        let mut v = ViewModel::with_settings(Box::new(CaSpy(log.clone())), Settings::default(), Some(path.clone()));
        v.gateway_url = "https://gw.example.test".into();
        v.extra_ca_path = dir.join("missing.pem").to_string_lossy().into_owned();
        v.sign_in();
        assert!(log.lock().unwrap().is_empty() && v.status.starts_with("Extra CA certificate: ") && v.status.contains("could not be read"));
        assert!(!path.exists()); // nothing saved while the field is invalid
        v.extra_ca_path = "  ".into();
        v.sign_in(); // blank = no extra CA
        assert_eq!(*log.lock().unwrap(), ["ca:", "in:https://gw.example.test"]);
        log.lock().unwrap().clear();
        if let Some(ca) = commroom_core::testutil::TestCa::generate("ui") {
            let p = ca.ca_pem_path.to_string_lossy().into_owned();
            v.extra_ca_path = format!(" {p} ");
            v.sign_in();
            assert_eq!(*log.lock().unwrap(), [format!("ca:{p}"), "in:https://gw.example.test".to_string()]);
            assert_eq!(Settings::load(&path).extra_ca_path, p); // persisted, trimmed
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- client-side features ----
    fn tmp_vm(name: &str) -> (ViewModel, PathBuf) {
        let dir = std::env::temp_dir().join(format!("commroom-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json");
        (ViewModel::with_settings(Box::new(FakeBackend::default()), Settings::default(), Some(path)), dir)
    }
    #[test]
    fn drafts_are_per_room_and_survive_restart() {
        let (mut v, dir) = tmp_vm("drafts");
        v.draft = "for r1".into();
        v.select("r2");
        assert_eq!(v.draft, ""); // r2 has its own composer
        v.draft = "for r2".into();
        v.select("r1");
        assert_eq!(v.draft, "for r1");
        assert!(v.has_draft("r2") && v.has_draft("r1") && !v.has_draft("r3"));
        v.flush_drafts();
        // restart: a new view-model on the same dir
        let v2 = ViewModel::with_settings(Box::new(FakeBackend::default()), Settings::default(), Some(dir.join("settings.json")));
        assert_eq!((v2.draft.as_str(), v2.has_draft("r2")), ("for r1", true));
        let mut v2 = v2;
        v2.select("r2");
        assert_eq!(v2.draft, "for r2");
        v2.send(); // sending clears the stored draft too
        assert_eq!(Drafts::load(&dir.join("drafts.json")).get("r2"), "");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn failed_send_restores_into_other_rooms_draft() {
        let mut v = vm();
        v.backend = Box::new(Queue(vec![Event::RestoreDraft { room_id: "r2".into(), text: "lost".into() }]));
        v.pump();
        assert!(v.has_draft("r2"));
        v.select("r2");
        assert_eq!(v.draft, "lost");
    }
    #[test]
    fn replies_in_background_count_unread_and_notify_without_text() {
        let mut v = vm();
        v.focused = false;
        let reply = |room: &str| Event::Message { room_id: room.into(), message: Message { author: Author::Bot, text: "SECRET prompt text".into(), at: None, ..Default::default() } };
        v.backend = Box::new(Queue(vec![reply("r2"), reply("r2"), reply("r1")]));
        v.pump();
        assert_eq!((v.unread_count("r2"), v.unread_count("r1"), v.total_unread()), (2, 1, 3));
        let n = v.take_notifications();
        assert_eq!(n.len(), 3);
        assert!(n.iter().all(|n| !format!("{} {}", n.title, n.body).contains("SECRET")));
        assert_eq!(n[0].title, "Release Manager replied");
        assert!(v.take_notifications().is_empty());
        // coming back follows the notification route (last = r1, already open): count clears
        v.on_focus_gained();
        assert_eq!(v.unread_count("r1"), 0);
        v.select("r2");
        assert_eq!(v.unread_count("r2"), 0);
    }
    #[test]
    fn focused_window_gets_no_os_notification_and_user_messages_never_notify() {
        let mut v = vm();
        v.backend = Box::new(Queue(vec![Event::Message { room_id: "r2".into(), message: Message { author: Author::Bot, text: "x".into(), at: None, ..Default::default() } },
            Event::Message { room_id: "r2".into(), message: Message { author: Author::User, text: "y".into(), at: None, ..Default::default() } }]));
        v.pump();
        assert!(v.take_notifications().is_empty()); // focused: badge only
        assert_eq!(v.unread_count("r2"), 1);
        v.focused = false;
        v.notifications = false;
        v.backend = Box::new(Queue(vec![Event::Message { room_id: "r2".into(), message: Message { author: Author::Bot, text: "x".into(), at: None, ..Default::default() } }]));
        v.pump();
        assert!(v.take_notifications().is_empty()); // setting off
    }
    #[test]
    fn approval_flow() {
        let mut v = vm();
        assert!(v.pending_approval().is_none()); // r1 open
        assert_eq!(v.approvals_in("r2"), 1);
        v.select("r2");
        let id = v.pending_approval().unwrap().id.clone();
        v.answer_approval(&id, true);
        assert!(v.pending_approval().is_none());
        v.answer_approval(&id, true); // already answered: plain error, list re-read
        assert!(v.status.starts_with("Could not answer"));
        v.focused = false;
        let a = Approval::permission("z", "r3", "General Assistant", "w", "d");
        v.backend = Box::new(Queue(vec![Event::Approval(a.clone()), Event::Approval(a)]));
        v.pump();
        assert_eq!(v.approvals_in("r3"), 1); // duplicates ignored
        assert_eq!(v.take_notifications()[0].title, "General Assistant needs your approval");
        assert_eq!(v.route_to.as_deref(), Some("r3"));
        v.on_focus_gained();
        assert_eq!(v.selected.as_deref(), Some("r3"));
    }
    #[test]
    fn room_actions_pin_archive_rename_delete_unread() {
        let mut v = vm();
        assert!(v.pin("r3", true));
        assert_eq!(v.room_order("").iter().map(|&i| v.rooms[i].id.as_str()).collect::<Vec<_>>(), ["r3", "r1", "r2"]);
        assert!(v.archive("r2", true));
        assert_eq!(v.room_order("").len(), 2);
        v.show_archived = true;
        assert_eq!(v.room_order("").len(), 3);
        assert_eq!(v.archived_count(), 1);
        assert!(v.rename("r1", "  Nightly  "));
        assert_eq!(v.rooms.iter().find(|r| r.id == "r1").unwrap().title, "Nightly");
        assert!(!v.rename("r1", "  ") && v.status.contains("empty"));
        assert!(v.mark_unread("r3"));
        assert_eq!(v.unread_count("r3"), 1);
        v.select("r3"); // opening clears it, also on the backend
        assert_eq!(v.unread_count("r3"), 0);
        v.refresh();
        assert_eq!(v.unread_count("r3"), 0);
        v.draft = "keep?".into();
        v.select("r1");
        assert!(v.delete("r3"));
        assert!(v.rooms.iter().all(|r| r.id != "r3") && !v.has_draft("r3"));
        v.select("r1");
        assert!(v.delete("r1"));
        assert_ne!(v.selected.as_deref(), Some("r1")); // falls to another room
    }
    #[test]
    fn unsupported_backend_gives_plain_errors() {
        let (mut v, _a, _b, dir) = scripted();
        v.screen = Screen::Room;
        v.new_chat();
        assert!(v.status.starts_with("Could not start a new chat: Not available"));
        assert!(v.chip_text().starts_with("Offline"));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn new_chat_stop_older_goal_files_attach() {
        let mut v = vm();
        v.new_chat();
        assert_eq!(v.rooms[0].title, "New chat");
        assert_eq!(v.selected.as_deref(), Some(v.rooms[0].id.as_str()));
        // stop
        v.select("r1");
        v.draft = "go".into();
        v.send();
        v.pump();
        assert!(v.running());
        v.stop();
        v.pump();
        assert!(!v.running());
        // older rooms / messages
        let n = v.rooms.len();
        assert!(v.more_rooms);
        v.load_older_rooms();
        assert!(v.rooms.len() > n && !v.more_rooms);
        v.select("r1");
        let m = v.messages.len();
        assert!(v.more_messages);
        v.load_older_messages();
        assert_eq!((v.messages.len(), v.more_messages), (m + 2, false));
        assert_eq!(v.messages[0].text, "Start the nightly triage.");
        // goal
        assert_eq!(v.goal.as_ref().unwrap().state, GoalState::Active);
        v.goal_action(GoalAction::Pause);
        assert_eq!(v.goal.as_ref().unwrap().state, GoalState::Paused);
        v.goal_action(GoalAction::Clear);
        assert!(v.goal.is_none());
        // result file saved with a safe name, never over an existing one
        assert_eq!(v.files.len(), 1);
        let dir = std::env::temp_dir().join(format!("commroom-test-{}-res", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = v.fetch_result(0, dir.clone(), "Saved").unwrap();
        assert_eq!(std::fs::read(&p).unwrap().first(), Some(&b'#'));
        assert!(v.status.starts_with("Saved trace-notes"));
        // attach: UI check then backend stub; cleared by a send
        let f = dir.join("pic.png");
        std::fs::write(&f, [0u8; 4]).unwrap();
        v.attach_path(&f);
        v.attach_path(&dir.join("missing.txt"));
        assert!(v.status.contains("Could not read"));
        v.attach_path(&dir);
        assert!(v.status.contains("Only files"));
        assert_eq!((v.attachments().len(), v.attachments()[0].kind), (1, AttachKind::Image));
        v.draft = "see pic".into();
        v.send();
        assert!(v.attachments().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn new_chat_with_a_picked_bot() {
        let mut v = vm();
        v.new_chat_with(Some("b2"));
        assert_eq!((v.rooms[0].bot_id.as_str(), v.selected.as_deref()), ("b2", Some(v.rooms[0].id.as_str())));
        v.new_chat_with(Some("nope")); // unknown bot: the default one
        assert_eq!(v.rooms[0].bot_id, "b3");
    }
    #[test]
    fn queue_recall_and_parked_drafts() {
        let mut v = vm();
        v.draft = "first".into();
        v.send();
        v.pump(); // r1 working
        assert!(v.running());
        v.draft = "second".into();
        v.send();
        assert_eq!(v.queued_here(), ["second"]); // A16: sent while busy = queued
        for _ in 0..130 { v.pump(); }
        assert!(v.queued_here().is_empty(), "the turn ended: the queue ran");
        // A20: Up recalls sent messages newest first, Down walks back to an empty composer
        assert!(v.recall(true));
        assert_eq!(v.draft, "second");
        assert!(v.recall(true));
        assert_eq!(v.draft, "first");
        assert!(v.recall(false) && v.draft == "second");
        assert!(v.recall(false) && v.draft.is_empty() && !v.recalling());
        v.draft = "typing".into();
        assert!(!v.recall(true), "a typed draft is not replaced");
        // A34: park and bring back
        v.park();
        assert_eq!((v.draft.as_str(), v.parked_here().len()), ("", 1));
        v.draft = "other".into();
        v.unpark(0);
        assert_eq!((v.draft.as_str(), v.parked_here()), ("typing", &["other".to_string()][..]));
    }
    #[test]
    fn chat_commands_run_on_the_gateway() {
        let mut v = vm();
        v.draft = "/compress".into();
        v.send();
        assert_eq!(v.status, "Context compressed: 42 → 9 messages");
        assert!(v.draft.is_empty() && v.messages.len() == 2, "a command is not sent as a prompt");
        v.draft = "/bg tidy the logs".into();
        v.send();
        assert!(v.status.starts_with("Started in the background"));
        v.draft = "/help".into();
        v.send();
        assert!(v.cmd_note.as_ref().unwrap().1.contains("/compress"));
        v.draft = "/branch".into();
        v.send();
        assert_eq!((v.selected.as_deref(), v.rooms[0].title.as_str()), (Some("b1"), "Build triage (branch)"));
        assert_eq!(v.tabs, ["r1", "b1"]); // A18: both open as tabs
        v.close_tab("b1");
        assert_eq!(v.selected.as_deref(), Some("r1"));
        v.draft = "//etc".into(); // escaped: a prompt that starts with '/'
        v.send();
        assert_eq!(v.messages.last().unwrap().text, "/etc");
        // A28: completion from the gateway, accepted into the draft
        v.draft = "/co".into();
        v.complete_slash();
        assert_eq!(v.slash.0.len(), 6);
        v.accept_slash(2);
        assert_eq!(v.draft, "/compress ");
        v.complete_slash();
        assert!(v.slash.0.is_empty(), "after the command word: no popup");
    }
    #[test]
    fn cmd_keys_never_reused_while_running() {
        let mut v = vm();
        v.gw = crate::pages::Gw::new(Some(std::sync::Arc::new(|_| Box::pin(async { Ok(serde_json::json!({})) }))), std::sync::Arc::new(|_| {})); // never answers
        v.run_cmd("r1", crate::chatcmd::Cmd::Background("a".into()));
        v.run_cmd("r1", crate::chatcmd::Cmd::Background("b".into()));
        v.pending.remove(0); // a finished
        v.run_cmd("r1", crate::chatcmd::Cmd::Background("c".into()));
        assert_ne!(v.pending[0].0, v.pending[1].0);
    }
    #[test]
    fn slash_errors_are_retried_not_kept() {
        let mut v = vm();
        let good = v.gw.clone();
        v.gw = crate::pages::Gw::fixed(HashMap::new()); // every call fails
        v.draft = "/co".into();
        v.complete_slash();
        assert!(v.slash.0.is_empty() && v.slash_retry.is_some());
        v.slash_retry = Some(std::time::Instant::now() - std::time::Duration::from_secs(1)); // the pause is over
        v.complete_slash();
        assert!(v.gw.result("slash:/co").is_none(), "the error is dropped");
        v.gw = good;
        v.complete_slash();
        assert!(!v.slash.0.is_empty());
    }
    #[test]
    fn subagent_stop_reports_its_answer() {
        let mut v = vm();
        let mut a = HashMap::new();
        a.insert("subagent.interrupt".to_string(), serde_json::json!({"found": false, "subagent_id": "sa-1"}));
        v.gw = crate::pages::Gw::fixed(a);
        v.stop_subagent("r1", "sa-1");
        assert_eq!(v.status, "That subagent had already finished");
        v.gw = crate::pages::Gw::fixed(HashMap::new());
        v.stop_subagent("r1", "sa-1");
        assert!(v.status.starts_with("Could not run the command"));
    }
    #[test]
    fn hide_group_reopen_and_jump() {
        let (mut v, dir) = tmp_vm("reopen");
        v.run_cmd("r2", crate::chatcmd::Cmd::Hide); // `/hide` only asks: the view confirms, then calls `hide`
        assert_eq!(v.confirm_hide.as_deref(), Some("r2"));
        assert!(v.room_order("").iter().any(|&i| v.rooms[i].id == "r2"));
        assert!(v.hide("r2"));
        assert!(v.room_order("").iter().all(|&i| v.rooms[i].id != "r2"));
        v.group = Group::Bot;
        let roles: Vec<String> = v.room_order("").iter().map(|&i| v.room_bot_role(&v.rooms[i])).collect();
        assert_eq!(roles, ["Build Engineer", "General Assistant"]);
        assert_eq!(v.group_of(0).as_deref(), Some("Build Engineer"));
        // B16: the open chat is reopened at the next start
        v.select("r3");
        assert!(v.persist());
        let v2 = ViewModel::with_settings(Box::new(FakeBackend::default()), Settings::load(&dir.join("settings.json")), Some(dir.join("settings.json")));
        assert_eq!(v2.selected.as_deref(), Some("r3"));
        // B17: a hit opens at the first message holding the query
        let mut v3 = vm();
        v3.open_hit_at("r1", "FLAKY network");
        assert_eq!(v3.jump, Some(1));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn open_refuses_runnable_types() {
        let mut v = vm();
        v.files = vec![ResultFile { id: "f".into(), name: "run.sh".into(), size: 1 }];
        v.open_result(0);
        assert!(v.status.contains("saved, not opened"));
    }
    #[test]
    fn chip_has_no_raw_ids_and_reduced_motion_stops_repaints() {
        let mut v = vm();
        assert_eq!(v.chip_text(), "Connected · This computer · Demo workspace");
        assert!(v.animating()); // b2 blocked
        v.set_reduced_motion(true);
        assert!(!v.animating()); // no 30 fps timer for a pulse that is off
        v.draft = "x".into();
        v.send();
        assert!(v.animating()); // queued backend events still need polling
    }
    #[test]
    fn presentation_settings_persist() {
        let (mut v, dir) = tmp_vm("pres");
        v.font_scale = 1.3;
        v.compact = true;
        v.set_reduced_motion(true);
        v.notifications = false;
        assert!(v.persist());
        let s = Settings::load(&dir.join("settings.json"));
        assert_eq!((s.font_scale, s.compact, s.reduced_motion, s.notifications), (1.3, true, Some(true), false));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn route_follows_only_real_notifications() {
        let mut v = vm(); // focused, r1 open
        v.backend = Box::new(Queue(vec![Event::Message { room_id: "r2".into(), message: Message { author: Author::Bot, text: "x".into(), at: None, ..Default::default() } }]));
        v.pump();
        assert!(v.route_to.is_none());
        v.on_focus_gained();
        assert_eq!(v.selected.as_deref(), Some("r1")); // no surprise jump
        v.focused = false;
        v.notifications = false;
        v.backend = Box::new(Queue(vec![Event::Message { room_id: "r2".into(), message: Message { author: Author::Bot, text: "x".into(), at: None, ..Default::default() } }]));
        v.pump();
        assert!(v.route_to.is_none());
    }
    /// What `CoreBackend` does today: no message events, only `Refresh`. Alerts must still fire for the open room.
    struct RefreshOnly { msgs: std::sync::Arc<std::sync::Mutex<Vec<Message>>>, asks: std::sync::Arc<std::sync::Mutex<Vec<Approval>>> }
    impl Backend for RefreshOnly {
        fn list_rooms(&mut self) -> Vec<Room> { vec![Room { id: "r1".into(), title: "t".into(), bot_id: "b".into() }] }
        fn list_bots(&mut self) -> Vec<Bot> { vec![Bot { id: "b".into(), role: "Build Engineer".into(), state: BotState::Idle }] }
        fn list_jobs(&mut self) -> Vec<Job> { vec![] }
        fn load_messages(&mut self, _: &str) -> Vec<Message> { self.msgs.lock().unwrap().clone() }
        fn send_prompt(&mut self, _: &str, _: &str) -> Result<(), String> { Ok(()) }
        fn poll_events(&mut self) -> Vec<Event> { vec![] }
        fn approvals(&mut self) -> Vec<Approval> { self.asks.lock().unwrap().clone() }
    }
    #[test]
    fn refresh_only_backend_still_alerts_for_replies_and_approvals() {
        let (msgs, asks) = (std::sync::Arc::new(std::sync::Mutex::new(vec![])), std::sync::Arc::new(std::sync::Mutex::new(vec![])));
        let mut v = ViewModel::new(Box::new(RefreshOnly { msgs: msgs.clone(), asks: asks.clone() }));
        v.focused = false;
        let m = |a| Message { author: a, text: "SECRET".into(), at: None, ..Default::default() };
        msgs.lock().unwrap().push(m(Author::User));
        v.refresh(); // our own message coming back: nothing
        assert!(v.take_notifications().is_empty() && v.total_unread() == 0);
        msgs.lock().unwrap().push(m(Author::Bot));
        v.refresh();
        let n = v.take_notifications();
        assert_eq!((n.len(), v.unread_count("r1")), (1, 1));
        assert_eq!(n[0].title, "Build Engineer replied");
        v.refresh(); // nothing new
        assert!(v.take_notifications().is_empty());
        asks.lock().unwrap().push(Approval::permission("a", "r1", "x", "w", "d"));
        v.refresh();
        v.refresh();
        let n = v.take_notifications();
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].title, "Build Engineer needs your approval");
        assert!(!format!("{n:?}").contains("SECRET"));
    }
    /// A backend whose open room grows by one bot message when `grow` is set (what CoreBackend does after `message.complete`).
    struct Grows { grow: std::sync::Arc<std::sync::Mutex<usize>>, events: Vec<Event> }
    impl Backend for Grows {
        fn list_rooms(&mut self) -> Vec<Room> { vec![Room { id: "r1".into(), title: "t".into(), bot_id: "b".into() }, Room { id: "r2".into(), title: "u".into(), bot_id: "b".into() }] }
        fn list_bots(&mut self) -> Vec<Bot> { vec![Bot { id: "b".into(), role: "Build Engineer".into(), state: BotState::Idle }] }
        fn list_jobs(&mut self) -> Vec<Job> { vec![] }
        fn load_messages(&mut self, _: &str) -> Vec<Message> { (0..*self.grow.lock().unwrap()).map(|_| Message { author: Author::Bot, text: "SECRET".into(), at: None, ..Default::default() }).collect() }
        fn send_prompt(&mut self, _: &str, _: &str) -> Result<(), String> { Ok(()) }
        fn poll_events(&mut self) -> Vec<Event> { std::mem::take(&mut self.events) }
    }
    #[test]
    fn one_reply_event_and_its_refresh_count_once_and_a_first_load_counts_never() {
        let grow = std::sync::Arc::new(std::sync::Mutex::new(0usize));
        let mut v = ViewModel::new(Box::new(Grows { grow: grow.clone(), events: vec![] }));
        v.focused = false;
        *grow.lock().unwrap() = 3; // the open room's first load arrives: history, not a reply
        v.refresh();
        assert!(v.take_notifications().is_empty() && v.total_unread() == 0);
        // a reply finishes: Reply first, then the Refresh that carries its text
        *grow.lock().unwrap() = 4;
        v.backend = Box::new(Grows { grow: grow.clone(), events: vec![Event::Reply { room_id: "r1".into() }, Event::Refresh] });
        v.pump();
        assert_eq!((v.take_notifications().len(), v.unread_count("r1")), (1, 1));
        // the same for a room that is not open: counted by the event, the refresh does not see it
        v.backend = Box::new(Grows { grow: grow.clone(), events: vec![Event::Reply { room_id: "r2".into() }, Event::Refresh] });
        v.pump();
        let n = v.take_notifications();
        assert_eq!((n.len(), v.unread_count("r2"), v.total_unread()), (1, 1, 2));
        assert!(!format!("{n:?}").contains("SECRET"));
    }
    struct Queue(Vec<Event>);
    impl Backend for Queue {
        fn list_rooms(&mut self) -> Vec<Room> { vec![] }
        fn list_bots(&mut self) -> Vec<Bot> { vec![] }
        fn list_jobs(&mut self) -> Vec<Job> { vec![] }
        fn load_messages(&mut self, _: &str) -> Vec<Message> { vec![] }
        fn send_prompt(&mut self, _: &str, _: &str) -> Result<(), String> { Ok(()) }
        fn poll_events(&mut self) -> Vec<Event> { std::mem::take(&mut self.0) }
    }

    struct TwoRooms;
    impl Backend for TwoRooms {
        fn list_rooms(&mut self) -> Vec<Room> { vec![Room { id: "busy".into(), title: "a".into(), bot_id: "b".into() }, Room { id: "idle".into(), title: "b".into(), bot_id: "b".into() }] }
        fn list_bots(&mut self) -> Vec<Bot> { vec![Bot { id: "b".into(), role: "General Assistant".into(), state: BotState::Working }] }
        fn list_jobs(&mut self) -> Vec<Job> { vec![] }
        fn load_messages(&mut self, _: &str) -> Vec<Message> { vec![] }
        fn send_prompt(&mut self, _: &str, _: &str) -> Result<(), String> { Ok(()) }
        fn poll_events(&mut self) -> Vec<Event> { vec![] }
        fn room_state(&self, id: &str) -> Option<BotState> { Some(if id == "busy" { BotState::Working } else { BotState::Done }) }
    }
    #[test]
    fn a_busy_room_does_not_make_its_sibling_rooms_spin() {
        let mut v = ViewModel::new(Box::new(TwoRooms));
        v.refresh();
        v.selected = Some("idle".into());
        assert!(!v.running(), "bot role is Working but THIS room is done");
        v.selected = Some("busy".into());
        assert!(v.running());
    }
}
