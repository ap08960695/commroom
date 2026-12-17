//! Backend seam. `core_backend::CoreBackend` is the real impl; `FakeBackend` runs the UI offline (--demo).
use std::sync::Arc;

/// Called from backend threads when something changed, so the UI can repaint.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthState { Demo, SignedOut, SigningIn, SignedIn, Failed(String) }

impl AuthState {
    pub fn text(&self) -> String {
        match self {
            Self::Demo => "Demo mode: no gateway connected".into(),
            Self::SignedOut => "Not signed in".into(),
            Self::SigningIn => "Waiting for you to finish signing in, in your browser…".into(),
            Self::SignedIn => "Signed in".into(),
            Self::Failed(e) => format!("Sign-in failed: {e}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BotState { Idle, Working, Blocked, Done }

impl BotState {
    pub fn label(self) -> &'static str {
        match self { Self::Idle => "Idle", Self::Working => "Working", Self::Blocked => "Blocked", Self::Done => "Done" }
    }
}

/// `role` is the human label shown in the UI; never a raw profile id.
#[derive(Clone, Debug)]
pub struct Bot { pub id: String, pub role: String, pub state: BotState }

#[derive(Clone, Debug)]
pub struct Room { pub id: String, pub title: String, pub bot_id: String }

/// Per-room flags kept by the gateway. Missing = all false.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoomMeta { pub pinned: bool, pub archived: bool, pub unread: bool }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnState { Connected, Connecting, Reconnecting, NotConnected }

/// What the status chip shows. Only readable labels: never a raw device or profile id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection { pub state: ConnState, pub host: String, pub device: String, pub profile: String }

/// A bot asks permission. `what` = short kind label, `detail` = what it wants to do (shown in the dialog only, never in notifications).
#[derive(Clone, Debug, PartialEq, Eq)]
/// `question`: a bot question (clarify), not a yes/no permission; `options` are the offered answers (may be empty: type an answer).
pub struct Approval { pub id: String, pub room_id: String, pub role: String, pub what: String, pub detail: String, pub question: bool, pub options: Vec<String> }

impl Approval {
    /// A yes/no permission request.
    pub fn permission(id: &str, room_id: &str, role: &str, what: &str, detail: &str) -> Self {
        Self { id: id.into(), room_id: room_id.into(), role: role.into(), what: what.into(), detail: detail.into(), question: false, options: vec![] }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoalState { Active, Paused, Done }
#[derive(Clone, Debug, PartialEq, Eq)]
/// `waiting`: the goal waits on a time or another task (Unwait ends it).
pub struct Goal { pub text: String, pub state: GoalState, pub turns: u32, pub waiting: bool }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoalAction { Pause, Resume, Clear, Unwait }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultFile { pub id: String, pub name: String, pub size: u64 }

/// One server-side search hit (B2). `bot` = readable role label when known.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchHit { pub id: String, pub title: String, pub snippet: String, pub archived: bool, pub bot: Option<String> }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchResults { pub query: String, pub hits: Vec<SearchHit>, pub busy: bool, pub error: Option<String> }

/// One thing waiting for the owner anywhere (A30). `choices` = (id, label).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxEntry { pub id: String, pub role: String, pub kind: String, pub summary: String, pub choices: Vec<(String, String)>, pub free_text: bool, pub decidable: bool }
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InboxReply { Choice(String), Text(String) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachKind { Image, File }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment { pub id: String, pub name: String, pub kind: AttachKind }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
/// `Tool`: a tool's output row (A23), drawn as a compact, folded line.
pub enum Author { User, #[default] Bot, Tool }

#[derive(Clone, Debug, Default)]
/// `at` = unix seconds when the gateway gave one (shown on hover only). `reasoning`: the bot's thinking (A24, folded);
/// `tool`: tool name of a `Tool` row; `calls`: tools a bot reply called.
pub struct Message { pub author: Author, pub text: String, pub at: Option<f64>, pub reasoning: Option<String>, pub tool: Option<String>, pub calls: Vec<String> }

#[derive(Clone, Debug)]
pub struct Job { pub id: String, pub room_id: String, pub title: String, pub state: BotState, pub result: Option<String> }

#[derive(Clone, Debug)]
pub enum Event {
    Message { room_id: String, message: Message },
    BotState { bot_id: String, state: BotState },
    Job(Job),
    /// Rooms, bots, jobs or the open feed changed in the backend: re-read them.
    Refresh,
    /// A send failed for sure: give the typed text back to the draft.
    RestoreDraft { room_id: String, text: String },
    /// Plain-English message for the status line.
    Notice(String),
    /// A bot waits for a yes/no.
    Approval(Approval),
    /// A bot finished a reply in a room. Carries no text (privacy): the text comes with the next read.
    Reply { room_id: String },
    /// An approval was answered (here or elsewhere) or expired.
    ApprovalGone { id: String },
}

const NA: &str = "Not available on this gateway yet";

pub trait Backend {
    fn list_rooms(&mut self) -> Vec<Room>;
    fn list_bots(&mut self) -> Vec<Bot>;
    fn list_jobs(&mut self) -> Vec<Job>;
    fn load_messages(&mut self, room_id: &str) -> Vec<Message>;
    fn send_prompt(&mut self, room_id: &str, text: &str) -> Result<(), String>;
    /// Non-blocking; called once per frame.
    fn poll_events(&mut self) -> Vec<Event>;
    fn auth(&self) -> AuthState { AuthState::Demo }
    /// State of ONE room, when the backend tracks rooms apart (several rooms share a bot role). `None`: use the bot's state.
    fn room_state(&self, _room_id: &str) -> Option<BotState> { None }
    /// Start the browser sign-in against `gateway` (validated https/loopback URL). Non-blocking.
    fn sign_in(&mut self, _gateway: &str) {}
    /// Sign in with a one-time pairing code minted on the gateway host (no browser). Non-blocking.
    fn pair(&mut self, _gateway: &str, _code: &str) {}
    /// Extra CA file (PEM path, already validated; blank = none) for the next sign-in.
    fn set_extra_ca(&mut self, _path: &str) {}
    /// Cancel a running sign-in, or forget the stored grant.
    fn sign_out(&mut self) {}
    fn set_waker(&mut self, _w: Waker) {}
    /// Gateway handle for feature pages (signed out / demo: answers "Not signed in").
    fn gw(&self) -> crate::pages::Gw { crate::pages::Gw::default() }
    /// Encoded query that routes REST calls for room `id` to its bot (empty = default bot). Never shown.
    fn room_query(&self, _id: &str) -> String { String::new() }
    /// True while time-driven work is queued (the UI keeps repainting).
    fn busy(&self) -> bool { false }

    // --- client-side features; real gateway calls are wired later (defaults = "not available") ---
    /// Pinned / archived / unread per room id.
    fn meta(&mut self) -> std::collections::HashMap<String, RoomMeta> { Default::default() }
    fn connection(&self) -> Connection {
        let state = match self.auth() { AuthState::SignedIn | AuthState::Demo => ConnState::Connected, AuthState::SigningIn => ConnState::Connecting, _ => ConnState::NotConnected };
        Connection { state, host: String::new(), device: String::new(), profile: String::new() }
    }
    /// Make a blank chat with the bot whose `Bot::id` is `bot` (`None` = the default bot); returns its room id.
    fn new_chat(&mut self, _bot: Option<&str>) -> Result<String, String> { Err(NA.into()) }
    /// Interrupt the running turn of a room.
    fn stop(&mut self, _room_id: &str) -> Result<(), String> { Err(NA.into()) }
    fn approvals(&mut self) -> Vec<Approval> { vec![] }
    fn respond_approval(&mut self, _id: &str, _allow: bool) -> Result<(), String> { Err(NA.into()) }
    fn rename_room(&mut self, _room_id: &str, _title: &str) -> Result<(), String> { Err(NA.into()) }
    fn set_pinned(&mut self, _room_id: &str, _on: bool) -> Result<(), String> { Err(NA.into()) }
    fn set_archived(&mut self, _room_id: &str, _on: bool) -> Result<(), String> { Err(NA.into()) }
    fn set_unread(&mut self, _room_id: &str, _on: bool) -> Result<(), String> { Err(NA.into()) }
    fn delete_room(&mut self, _room_id: &str) -> Result<(), String> { Err(NA.into()) }
    /// B10: hide (or show) a chat in every client's list.
    fn set_hidden(&mut self, _room_id: &str, _on: bool) -> Result<(), String> { Err(NA.into()) }
    /// A room the gateway just made outside `new_chat` (a branch): list it until the gateway does.
    fn add_room(&mut self, _room: Room) {}
    /// C1: readable project label of a room, when the gateway gave one.
    fn project(&self, _room_id: &str) -> Option<String> { None }
    fn has_older_rooms(&self) -> bool { false }
    /// Fetch the next page of rooms; `list_rooms` then returns more.
    fn load_older_rooms(&mut self) -> Result<(), String> { Err(NA.into()) }
    fn has_older_messages(&self, _room_id: &str) -> bool { false }
    /// Older messages, oldest first, to put in front of the loaded ones.
    fn load_older_messages(&mut self, _room_id: &str) -> Result<Vec<Message>, String> { Err(NA.into()) }
    fn goal(&mut self, _room_id: &str) -> Option<Goal> { None }
    fn goal_action(&mut self, _room_id: &str, _a: GoalAction) -> Result<(), String> { Err(NA.into()) }
    fn result_files(&mut self, _room_id: &str) -> Vec<ResultFile> { vec![] }
    /// Write a result file to `dest` (a full path the caller chose; never overwrites). Returns the final path.
    fn save_result(&mut self, _room_id: &str, _file_id: &str, _dest: &std::path::Path) -> Result<std::path::PathBuf, String> { Err(NA.into()) }
    /// Answer a bot question (`Approval::question`) with text.
    fn answer_question(&mut self, _id: &str, _answer: &str) -> Result<(), String> { Err(NA.into()) }
    /// Start a server-side search (non-blocking); read the outcome with `search_results`.
    fn search(&mut self, _query: &str) -> Result<(), String> { Err(NA.into()) }
    fn search_results(&mut self) -> SearchResults { SearchResults::default() }
    /// Make a search hit openable as a room (it may not be in the loaded list).
    fn open_hit(&mut self, _id: &str) {}
    /// Owner inbox: last known items; `inbox_refresh` asks the gateway again (non-blocking, then `Event::Refresh`).
    fn inbox(&mut self) -> Vec<InboxEntry> { vec![] }
    fn inbox_refresh(&mut self) {}
    fn inbox_respond(&mut self, _id: &str, _reply: InboxReply) -> Result<(), String> { Err(NA.into()) }
    /// Queue a local file for the next prompt of the room.
    fn attach(&mut self, _room_id: &str, _path: &std::path::Path) -> Result<Attachment, String> { Err(NA.into()) }
    fn detach(&mut self, _room_id: &str, _attachment_id: &str) {}
}

pub struct FakeBackend {
    rooms: Vec<Room>,
    older_rooms: Vec<Room>,
    meta: std::collections::HashMap<String, RoomMeta>,
    msgs: Vec<(String, Message)>,
    older_msgs: Vec<(String, Message)>,
    pending: Vec<(u32, Event)>, // (polls remaining, event)
    jobs: Vec<Job>,
    approvals: Vec<Approval>,
    goals: std::collections::HashMap<String, Goal>,
    attached: std::collections::HashMap<String, Vec<Attachment>>,
    next_id: u32,
}

impl Default for FakeBackend {
    fn default() -> Self {
        let m = |a, t: &str| Message { author: a, text: t.into(), at: Some(1_765_980_000.0 + t.len() as f64 * 7.0), ..Default::default() };
        let r = |id: &str, t: &str| (id.to_string(), m(Author::Bot, t));
        let room = |id: &str, t: &str, b: &str| Room { id: id.into(), title: t.into(), bot_id: b.into() };
        Self {
            rooms: vec![room("r1", "Build triage", "b1"), room("r2", "Release prep", "b2"), room("r3", "Scratch", "b3")],
            older_rooms: vec![room("r4", "Old: dependency audit", "b1"), room("r5", "Old: onboarding notes", "b3")],
            meta: Default::default(),
            msgs: vec![
                ("r1".into(), m(Author::User, "Summarise yesterday's build failures.")),
                r("r1", "## Result\nTwo failures, both traced:\n\n- **Flaky network test**: a race in *teardown*\n- Missing fixture `fixtures/seed.json`\n\n```sh\ncargo test --offline --lib\n```\n\n| Test | Cause |\n|---|---|\n| net_retry | teardown race |\n| load_seed | missing fixture |\n\nDetails: [build log](https://example.test/log)"),
                r("r2", "Waiting for approval to touch the release branch."),
                ("r3".into(), m(Author::User, "สวัสดีครับ ช่วยสรุปงานวันนี้เป็นภาษาไทยหน่อย")),
                r("r3", "ได้เลยครับ วันนี้ทีมแก้บั๊กการเชื่อมต่อเครือข่ายเสร็จแล้ว และกำลังเตรียมเอกสารสำหรับรุ่นถัดไป ที่นี่น้ำปั้นสะอาดมาก"),
            ],
            older_msgs: vec![
                ("r1".into(), m(Author::User, "Start the nightly triage.")),
                r("r1", "Nightly triage started; collecting logs."),
            ],
            pending: vec![],
            jobs: vec![
                Job { id: "j1".into(), room_id: "r1".into(), title: "Trace flaky test".into(), state: BotState::Done, result: Some("Race in teardown; fix proposed.".into()) },
                Job { id: "j2".into(), room_id: "r2".into(), title: "Prepare release notes".into(), state: BotState::Blocked, result: None },
            ],
            approvals: vec![Approval::permission("a1", "r2", "Release Manager", "Change the release branch", "git push origin release/1.0")],
            goals: [("r1".to_string(), Goal { text: "Triage every failing build until the suite is green".into(), state: GoalState::Active, turns: 3, waiting: false })].into(),
            attached: Default::default(),
            next_id: 1,
        }
    }
}

impl FakeBackend {
    fn bot_of(&self, room_id: &str) -> Option<String> { self.rooms.iter().chain(&self.older_rooms).find(|r| r.id == room_id).map(|r| r.bot_id.clone()) }
}

impl Backend for FakeBackend {
    /// Pages' demo answers plus the chat commands' (invented).
    fn gw(&self) -> crate::pages::Gw {
        use serde_json::json;
        let mut a: std::collections::HashMap<String, serde_json::Value> = crate::pages::all().iter().flat_map(|p| p.demo()).collect();
        a.insert("complete.slash".into(), json!({"replace_from": 1, "items": [
            {"text": "help", "display": "/help", "meta": "List commands"}, {"text": "model", "display": "/model", "meta": "Switch model"},
            {"text": "compress", "display": "/compress", "meta": "Shrink the context"}, {"text": "background", "display": "/background", "meta": "Run a side task"},
            {"text": "btw", "display": "/btw", "meta": "Ask on the side"}, {"text": "branch", "display": "/branch", "meta": "Copy this chat"}]}));
        a.insert("slash.exec".into(), json!({"output": "Commands: /help, /model, /compress, /background, /btw, /branch, /agents"}));
        a.insert("prompt.background".into(), json!({"task_id": "bg-1"}));
        a.insert("prompt.btw".into(), json!({"task_id": "btw-1"}));
        a.insert("session.compress".into(), json!({"status": "compressed", "before_messages": 42, "after_messages": 9}));
        a.insert("session.branch_stored".into(), json!({"session_id": "rt-b1", "stored_session_id": "b1", "message_count": 2, "messages_omitted": true, "info": {}}));
        a.insert("subagent.list".into(), json!({"subagents": [
            {"subagent_id": "sa-1", "goal": "Collect failing test logs", "status": "running", "tool_count": 4, "last_tool": "terminal", "accepting_steer": true},
            {"subagent_id": "sa-2", "goal": "Draft the fix summary", "status": "completed", "tool_count": 2}], "delegations": []}));
        a.insert("subagent.tail".into(), json!({"subagent_id": "sa-1", "available": true, "text": "Reading build log…\nFound 2 failures in net_retry.", "truncated": false}));
        a.insert("subagent.steer".into(), json!({"status": "queued"}));
        a.insert("subagent.interrupt".into(), json!({"found": true, "subagent_id": "sa-1"}));
        a.insert("/api/health".into(), json!({"ok": true, "displayVersion": "0.9.2", "auth_required": true}));
        crate::pages::Gw::fixed(a)
    }
    fn list_rooms(&mut self) -> Vec<Room> { self.rooms.clone() }
    fn list_bots(&mut self) -> Vec<Bot> {
        let bot = |id: &str, r: &str, s| Bot { id: id.into(), role: r.into(), state: s };
        vec![bot("b1", "Build Engineer", BotState::Done), bot("b2", "Release Manager", BotState::Blocked), bot("b3", "General Assistant", BotState::Idle)]
    }
    fn list_jobs(&mut self) -> Vec<Job> { self.jobs.clone() }
    fn load_messages(&mut self, room_id: &str) -> Vec<Message> {
        self.msgs.iter().filter(|(r, _)| r == room_id).map(|(_, m)| m.clone()).collect()
    }
    fn send_prompt(&mut self, room_id: &str, text: &str) -> Result<(), String> {
        if text.trim().is_empty() { return Err("empty prompt".into()); }
        let bot_id = self.bot_of(room_id).ok_or("unknown room")?;
        let n = self.attached.remove(room_id).map_or(0, |a| a.len());
        self.msgs.push((room_id.into(), Message { author: Author::User, text: text.into(), at: None, ..Default::default() }));
        let extra = if n > 0 { format!(" (+{n} attached)") } else { String::new() };
        let mut ev = |n, e| self.pending.push((n, e));
        ev(1, Event::BotState { bot_id: bot_id.clone(), state: BotState::Working });
        ev(120, Event::Message { room_id: room_id.into(), message: Message { author: Author::Bot, text: format!("Demo reply to: {text}{extra}"), at: None, ..Default::default() } });
        ev(120, Event::BotState { bot_id, state: BotState::Done });
        Ok(())
    }
    fn busy(&self) -> bool { !self.pending.is_empty() }
    fn poll_events(&mut self) -> Vec<Event> {
        let mut out = vec![];
        self.pending.retain_mut(|(n, e)| {
            *n = n.saturating_sub(1);
            if *n == 0 { out.push(e.clone()); false } else { true }
        });
        for e in &out {
            if let Event::Message { room_id, message } = e { self.msgs.push((room_id.clone(), message.clone())); }
        }
        out
    }

    fn meta(&mut self) -> std::collections::HashMap<String, RoomMeta> { self.meta.clone() }
    fn connection(&self) -> Connection {
        Connection { state: ConnState::Connected, host: "demo".into(), device: "This computer".into(), profile: "Demo workspace".into() }
    }
    fn new_chat(&mut self, bot: Option<&str>) -> Result<String, String> {
        self.next_id += 1;
        let id = format!("n{}", self.next_id);
        let bot_id = bot.filter(|b| self.list_bots().iter().any(|x| x.id == *b)).unwrap_or("b3").to_string();
        self.rooms.insert(0, Room { id: id.clone(), title: "New chat".into(), bot_id });
        Ok(id)
    }
    fn stop(&mut self, room_id: &str) -> Result<(), String> {
        let bot_id = self.bot_of(room_id).ok_or("unknown room")?;
        self.pending.clear();
        self.pending.push((1, Event::BotState { bot_id, state: BotState::Idle }));
        Ok(())
    }
    fn approvals(&mut self) -> Vec<Approval> { self.approvals.clone() }
    fn respond_approval(&mut self, id: &str, allow: bool) -> Result<(), String> {
        let a = self.approvals.iter().position(|a| a.id == id).ok_or("That request is no longer waiting")?;
        let a = self.approvals.remove(a);
        let bot_id = self.bot_of(&a.room_id).unwrap_or_default();
        self.pending.push((1, Event::BotState { bot_id, state: if allow { BotState::Working } else { BotState::Idle } }));
        self.pending.push((1, Event::Notice(if allow { "Approved".into() } else { "Denied".into() })));
        Ok(())
    }
    fn rename_room(&mut self, room_id: &str, title: &str) -> Result<(), String> {
        let r = self.rooms.iter_mut().find(|r| r.id == room_id).ok_or("unknown room")?;
        r.title = title.trim().into();
        Ok(())
    }
    fn set_pinned(&mut self, room_id: &str, on: bool) -> Result<(), String> { self.meta.entry(room_id.into()).or_default().pinned = on; Ok(()) }
    fn set_archived(&mut self, room_id: &str, on: bool) -> Result<(), String> { self.meta.entry(room_id.into()).or_default().archived = on; Ok(()) }
    fn set_unread(&mut self, room_id: &str, on: bool) -> Result<(), String> { self.meta.entry(room_id.into()).or_default().unread = on; Ok(()) }
    fn set_hidden(&mut self, room_id: &str, on: bool) -> Result<(), String> {
        if on { self.rooms.retain(|r| r.id != room_id); }
        Ok(())
    }
    fn add_room(&mut self, room: Room) { if !self.rooms.iter().any(|r| r.id == room.id) { self.rooms.insert(0, room); } }
    fn project(&self, room_id: &str) -> Option<String> { (room_id == "r1" || room_id == "r2").then(|| "Release 1.0".into()) }
    fn delete_room(&mut self, room_id: &str) -> Result<(), String> {
        self.rooms.retain(|r| r.id != room_id);
        self.msgs.retain(|(r, _)| r != room_id);
        Ok(())
    }
    fn has_older_rooms(&self) -> bool { !self.older_rooms.is_empty() }
    fn load_older_rooms(&mut self) -> Result<(), String> { let o = std::mem::take(&mut self.older_rooms); self.rooms.extend(o); Ok(()) }
    fn has_older_messages(&self, room_id: &str) -> bool { self.older_msgs.iter().any(|(r, _)| r == room_id) }
    fn load_older_messages(&mut self, room_id: &str) -> Result<Vec<Message>, String> {
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.older_msgs).into_iter().partition(|(r, _)| r == room_id);
        self.older_msgs = rest;
        let older: Vec<Message> = mine.into_iter().map(|(_, m)| m).collect();
        let mut all: Vec<(String, Message)> = older.iter().cloned().map(|m| (room_id.to_string(), m)).collect();
        all.extend(std::mem::take(&mut self.msgs));
        self.msgs = all; // keep the store in feed order
        Ok(older)
    }
    fn goal(&mut self, room_id: &str) -> Option<Goal> { self.goals.get(room_id).cloned() }
    fn goal_action(&mut self, room_id: &str, a: GoalAction) -> Result<(), String> {
        match a {
            GoalAction::Clear => { self.goals.remove(room_id); }
            GoalAction::Unwait => if let Some(g) = self.goals.get_mut(room_id) { g.waiting = false; },
            GoalAction::Pause | GoalAction::Resume => if let Some(g) = self.goals.get_mut(room_id) {
                g.state = if a == GoalAction::Pause { GoalState::Paused } else { GoalState::Active };
            },
        }
        Ok(())
    }
    fn result_files(&mut self, room_id: &str) -> Vec<ResultFile> {
        if room_id == "r1" { vec![ResultFile { id: "f1".into(), name: "trace-notes.md".into(), size: 118 }] } else { vec![] }
    }
    fn save_result(&mut self, _room_id: &str, file_id: &str, dest: &std::path::Path) -> Result<std::path::PathBuf, String> {
        use std::io::Write;
        if file_id != "f1" { return Err("That file is gone".into()); }
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(dest).map_err(|_| "Could not write the file".to_string())?;
        f.write_all(b"# Trace notes\n\nRace in teardown; fix proposed.\n").map_err(|_| "Could not write the file".to_string())?;
        Ok(dest.to_path_buf())
    }
    fn attach(&mut self, room_id: &str, path: &std::path::Path) -> Result<Attachment, String> {
        let name = path.file_name().and_then(|n| n.to_str()).ok_or("That is not a file")?.to_string();
        self.next_id += 1;
        let kind = crate::attach::kind_of(&name);
        let a = Attachment { id: format!("t{}", self.next_id), name, kind };
        self.attached.entry(room_id.into()).or_default().push(a.clone());
        Ok(a)
    }
    fn detach(&mut self, room_id: &str, id: &str) { if let Some(v) = self.attached.get_mut(room_id) { v.retain(|a| a.id != id); } }
}
