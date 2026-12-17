//! `Backend` over `commroom_core::Manager`. Thin adapter: the async Manager runs on a UI-owned tokio
//! runtime; the sync trait methods only read a cache that tasks fill (and then wake the UI).
use crate::backend::{self, *};
use crate::roles::role_label;
use cc::Manager;
use commroom_core as cc;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

/// Plain-English text for the status line. Never includes core's raw strings (they may name hosts).
pub fn plain_error(e: &cc::Error) -> String {
    use cc::Error::*;
    match e {
        Insecure => "The gateway address must use https (http is only allowed for this computer).".into(),
        Url(_) => "The gateway address is not valid.".into(),
        Net(_) => "Could not reach the gateway. Check your network and the gateway address.".into(),
        TooLarge => "The gateway sent a reply that was too large.".into(),
        Status { status: 401 | 403, .. } => "The gateway refused your sign-in.".into(),
        Status { status: 404 | 409, .. } => e.plain(),
        Status { status: s @ 500..=599, .. } => format!("The gateway had a problem (error {s}). Try again later."),
        Status { status, .. } => format!("The gateway answered with an unexpected status ({status})."),
        Json(_) => "The gateway sent a reply this app could not read.".into(),
        SessionExpired => "Your sign-in expired. Please sign in again.".into(),
        IdentityMismatch => "The signed-in account did not match. Please sign in again.".into(),
        SignIn(_) => "Sign-in did not complete. Please try again.".into(),
        Closed => "Not connected to the gateway yet. Your message was not sent.".into(),
        UnknownOutcome => "Not sure your message was delivered. Check the room before sending it again.".into(),
        Rpc { .. } => e.plain(),
        Timeout => "The gateway took too long to answer.".into(),
        Ws(_) => "The live connection failed.".into(),
        Unsupported => "This gateway does not support that feature.".into(),
        Tls(m) => m.clone(),
        Storage(t) if t.starts_with("file ") => e.plain(), // a local file problem (attachment, saved result), never a path
        Storage(_) => "Could not read or write the saved sign-in on this computer.".into(),
    }
}

/// Open `url` in the system browser without waiting for it.
pub fn open_browser(url: &str) -> Result<(), String> {
    let prog = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let null = std::process::Stdio::null;
    std::process::Command::new(prog).arg(url).stdin(null()).stdout(null()).stderr(null()).spawn()
        .map(|mut c| { std::thread::spawn(move || { let _ = c.wait(); }); }) // reap
        .map_err(|_| format!("Could not open your browser ({prog} was not found). Install it and try again."))
}

/// Core messages -> feed messages. Tool rows become folded `Tool` rows (A23); an assistant row with only tool calls
/// (no text) shows as a tool line; empty rows and other roles are hidden.
fn convert(ms: Vec<cc::Message>) -> Vec<backend::Message> {
    ms.into_iter().filter_map(|m| {
        let empty = m.text.trim().is_empty();
        let author = match m.role.as_str() {
            "user" if !empty => Author::User,
            "assistant" if !empty || m.reasoning.is_some() => Author::Bot,
            "assistant" if !m.tool_calls.is_empty() => return Some(backend::Message { author: Author::Tool, text: String::new(), at: m.at, tool: Some(m.tool_calls.join(", ")), ..Default::default() }),
            "tool" => Author::Tool,
            _ => return None,
        };
        Some(backend::Message { author, text: m.text, at: m.at, reasoning: m.reasoning, tool: m.tool_name, calls: m.tool_calls })
    }).collect()
}

/// Where the sign-in is kept. Keychain hook: core3 adds `commroom_secrets::KeychainStore::new(service)`
/// (with its own file fallback); switch here, nowhere else. No directory -> memory only.
fn make_store(dir: Option<&std::path::Path>) -> Arc<dyn cc::CredentialStore> {
    match dir {
        // OS keychain / secret service; falls back to a 0600 file in `d` when none exists.
        Some(d) => commroom_secrets::KeychainStore::open_or_file(d),
        None => Arc::new(cc::MemoryStore::new()),
    }
}

/// The part of a core room the UI needs (`role` = readable label).
#[derive(Clone)]
struct Row { id: String, title: String, role: String, pinned: bool, archived: bool, unread: bool, at: Option<f64>, project: Option<String>, q: String }

fn row(r: cc::SessionSummary) -> Row {
    Row { q: r.route_query(), role: role_label(&r.role), id: r.id, title: r.title, pinned: r.pinned, archived: r.archived, unread: r.unread, at: r.updated_at, project: r.project_id.as_deref().map(project_label) }
}

/// C1: a project id as a short readable label ("proj-release-1" -> "Release 1"); never a long opaque id.
fn project_label(id: &str) -> String {
    let t = id.trim_start_matches("proj").trim_start_matches(['-', '_', ':']);
    let opaque = t.len() >= 12 && t.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    if t.is_empty() || opaque { return "Project".into(); }
    let mut s: String = t.replace(['-', '_'], " ").chars().take(24).collect();
    if let Some(f) = s.get(..1) { s = f.to_uppercase() + &s[1..]; }
    s
}

/// Older messages already loaded for a room (not part of the newest page) and where the next page starts.
#[derive(Default)]
struct Older { items: Vec<backend::Message>, next: u32, more: bool }

/// A question card in progress (clarify): one card per question, answers collected until the last one.
struct Clar { rpc_id: String, qs: Vec<cc::ClarifyQuestion>, idx: usize, answers: BTreeMap<String, String> }

/// An open approval or question as the UI card sees it, plus what the gateway call needs.
struct Pend { card: Approval, request_id: String, rpc_id: Option<String>, clar: Option<Clar> }

#[derive(Clone, Copy, PartialEq, Default)]
enum Live { #[default] Waiting, Up, Down }

#[derive(Default)]
struct Shared {
    auth: Option<AuthState>,
    origin: String,
    live: Live,
    sessions: Vec<Row>,
    next_offset: u32,
    more_rooms: bool,
    paging: bool,
    msgs: HashMap<String, Vec<backend::Message>>,
    older: HashMap<String, Older>,
    loading: HashSet<String>,
    watched: HashSet<String>,
    bot_state: HashMap<String, BotState>,
    jobs: HashMap<String, Vec<Job>>,
    files: HashMap<String, Vec<cc::ResultFile>>,
    work_busy: HashSet<String>,
    goals: HashMap<String, Option<Goal>>,
    goal_busy: HashSet<String>,
    pend: Vec<Pend>,
    attach: HashMap<String, Vec<(String, cc::Attachment)>>,
    next_id: u32,
    search: SearchResults,
    hits: HashMap<String, Row>,
    inbox: Vec<(InboxEntry, cc::InboxItem)>,
    down: bool,
    events: Vec<Event>,
    waker: Option<Waker>,
}
type Sh = Arc<Mutex<Shared>>;

fn wake(s: &Shared) { if let Some(w) = &s.waker { w() } }
fn post(sh: &Sh, ev: Event) { let mut s = sh.lock().unwrap(); s.events.push(ev); wake(&s); }
fn set_auth(sh: &Sh, a: AuthState) { let mut s = sh.lock().unwrap(); s.auth = Some(a); wake(&s); }
fn role_of(s: &Shared, session: &str) -> Option<String> {
    s.sessions.iter().find(|x| x.id == session).map(|x| x.role.clone())
}
fn set_bot(sh: &Sh, session: &str, st: BotState) {
    let mut s = sh.lock().unwrap();
    if let Some(bot) = role_of(&s, session) {
        s.bot_state.insert(bot.clone(), st);
        s.events.push(Event::BotState { bot_id: bot, state: st });
        wake(&s);
    }
}
fn ui_state(s: cc::BotState) -> BotState {
    match s { cc::BotState::Idle => BotState::Idle, cc::BotState::Done => BotState::Done, cc::BotState::Working => BotState::Working, cc::BotState::Blocked => BotState::Blocked }
}
/// Copy core's per-bot states (D2) into the UI map; one `Event::BotState` per change. Several core labels may share one UI label: the most urgent wins.
fn sync_states(sh: &Sh, m: &Manager) {
    let mut by_ui: BTreeMap<String, cc::BotState> = BTreeMap::new();
    for (core, st) in m.bot_states() { let e = by_ui.entry(role_label(&core)).or_default(); *e = (*e).max(st); }
    let mut s = sh.lock().unwrap();
    for (bot, st) in by_ui {
        let st = ui_state(st);
        if s.bot_state.get(&bot) != Some(&st) { s.bot_state.insert(bot.clone(), st); s.events.push(Event::BotState { bot_id: bot, state: st }); }
    }
    wake(&s);
}

/// Report a failed call. An expired session returns the app to signed-out.
fn failed(sh: &Sh, e: &cc::Error) {
    if *e == cc::Error::SessionExpired { set_auth(sh, AuthState::SignedOut); }
    post(sh, Event::Notice(plain_error(e)));
}

/// Page 1 replaces the head of the list. Rows it does not hold stay only when it could not have held them:
/// older than the last row of a full page, or not listed by the gateway yet (a new chat, an opened search hit).
fn merge_first_page(s: &mut Shared, fresh: Vec<Row>, next: u32, more: bool) {
    let ids: HashSet<String> = fresh.iter().map(|r| r.id.clone()).collect();
    let floor = fresh.iter().filter_map(|r| r.at).fold(f64::INFINITY, f64::min);
    let kept: Vec<Row> = std::mem::take(&mut s.sessions).into_iter().filter(|r| !ids.contains(&r.id) && match r.at { None => true, Some(a) => more && a < floor }).collect();
    let paged = s.next_offset > next && kept.iter().any(|r| r.at.is_some()); // the user already loaded older pages: keep their cursor
    s.sessions = fresh.into_iter().chain(kept).collect();
    if !paged { s.next_offset = next; s.more_rooms = more; }
}

async fn fetch_rooms(sh: &Sh, m: &Manager) {
    match m.rooms_page(0, cc::Archived::Include).await {
        Ok(p) => { merge_first_page(&mut sh.lock().unwrap(), p.rooms.into_iter().filter(|r| !r.hidden).map(row).collect(), p.next_offset, p.has_more); post(sh, Event::Refresh); }
        Err(e) => failed(sh, &e),
    }
}
async fn fetch_older_rooms(sh: Sh, m: Arc<Manager>) {
    let off = sh.lock().unwrap().next_offset;
    match m.rooms_page(off, cc::Archived::Include).await {
        Ok(p) => {
            let mut s = sh.lock().unwrap();
            for r in p.rooms.into_iter().filter(|r| !r.hidden) { if !s.sessions.iter().any(|x| x.id == r.id) { s.sessions.push(row(r)); } }
            s.next_offset = p.next_offset; s.more_rooms = p.has_more; s.paging = false;
            s.events.push(Event::Refresh); wake(&s);
        }
        Err(e) => { sh.lock().unwrap().paging = false; failed(&sh, &e); }
    }
}

/// Newest page of a room (`quiet`: no notice on failure) (first time: also starts following it live). Resets the older pages: offsets count from the newest row.
async fn fetch_messages(sh: &Sh, m: &Manager, id: &str, quiet: bool) {
    let first = sh.lock().unwrap().watched.insert(id.to_string());
    let res = async { if first { m.messages(id).await?; } m.messages_page(id, 0).await }.await;
    match res {
        Ok(p) => {
            let mut s = sh.lock().unwrap();
            s.msgs.insert(id.into(), convert(p.messages));
            s.older.insert(id.into(), Older { items: vec![], next: p.next_offset, more: p.has_more });
            s.events.push(Event::Refresh); wake(&s);
        }
        Err(e) => { if first { sh.lock().unwrap().watched.remove(id); } if !quiet { failed(sh, &e); } }
    }
    sh.lock().unwrap().loading.remove(id);
}
fn job_state(status: &str) -> BotState {
    match status {
        "running" | "in_progress" | "active" => BotState::Working,
        "blocked" | "failed" | "waiting" => BotState::Blocked,
        "done" | "complete" | "completed" | "finished" => BotState::Done,
        _ => BotState::Idle,
    }
}
/// Jobs and result files of one room (needs the Pocket work/results features; without them both stay empty).
async fn fetch_work(sh: &Sh, m: &Manager, id: &str) {
    match m.jobs(id).await {
        Ok(j) => {
            let mut s = sh.lock().unwrap();
            s.jobs.insert(id.into(), j.jobs.into_iter().map(|j| Job { id: j.id, room_id: j.room_id, title: j.title, state: job_state(&j.status), result: None }).collect());
            s.files.insert(id.into(), j.files);
            s.events.push(Event::Refresh); wake(&s);
        }
        Err(cc::Error::Unsupported) => { let mut s = sh.lock().unwrap(); s.jobs.insert(id.into(), vec![]); s.files.insert(id.into(), vec![]); }
        Err(_) => {} // not followed yet or a passing error: the next refresh asks again
    }
    sh.lock().unwrap().work_busy.remove(id);
}
fn goal_of(c: cc::Control) -> Option<Goal> {
    c.goal.map(|g| Goal {
        state: match g.status.as_str() { "paused" => GoalState::Paused, "done" | "complete" | "completed" | "achieved" => GoalState::Done, _ => GoalState::Active },
        text: g.title, turns: g.turns_used.min(u32::MAX as u64) as u32, waiting: g.waiting.is_some(),
    })
}
async fn fetch_goal(sh: &Sh, m: &Manager, id: &str) {
    match m.goal(id).await {
        Ok(c) => { let mut s = sh.lock().unwrap(); s.goals.insert(id.into(), goal_of(c)); s.events.push(Event::Refresh); wake(&s); }
        Err(cc::Error::Unsupported) => { sh.lock().unwrap().goals.insert(id.into(), None); }
        Err(_) => {} // room not followed yet: asked again on the next refresh
    }
    sh.lock().unwrap().goal_busy.remove(id);
}
async fn fetch_inbox(sh: &Sh, m: &Manager) {
    match m.inbox().await {
        Ok(items) => {
            let mut s = sh.lock().unwrap();
            s.inbox = items.into_iter().enumerate().map(|(i, it)| (InboxEntry {
                id: format!("i{i}"), role: role_label(&it.bot), kind: it.kind.clone(), summary: it.summary.clone(),
                choices: it.choices.iter().map(|c| (c.id.clone(), c.label.clone())).collect(), free_text: it.free_text, decidable: it.decidable,
            }, it)).collect();
            s.events.push(Event::Refresh); wake(&s);
        }
        Err(cc::Error::Unsupported) => { sh.lock().unwrap().inbox.clear(); }
        Err(e) => failed(sh, &e),
    }
}

fn approval_card(role: String, a: &cc::ApprovalRequest) -> Approval {
    let what = if a.description.trim().is_empty() { "Run a command".to_string() } else { a.description.clone() };
    Approval { id: a.request_id.clone(), room_id: a.room_id.clone(), role, what, detail: a.command.clone(), question: false, options: vec![] }
}
fn question_card(role: String, room: &str, c: &Clar) -> Approval {
    let q = &c.qs[c.idx];
    let what = if c.qs.len() > 1 { format!("Question {} of {}", c.idx + 1, c.qs.len()) } else { "Question".to_string() };
    Approval { id: format!("{}#{}", c.rpc_id, c.idx), room_id: room.into(), role, what, detail: q.question.clone(), question: true, options: q.choices.clone() }
}

/// What a live event asks the event task to do next (pure mapping, unit-tested).
#[derive(Debug, Default, PartialEq)]
struct Next { messages: Option<String>, rooms: bool, signed_out: bool, connected: bool }

fn on_event(sh: &Sh, ev: cc::Event) -> Next {
    use cc::Event as E;
    let typed = ev.typed();
    let mut n = Next::default();
    if let Some(t) = typed {
        typed_event(sh, t);
        return n;
    }
    match ev {
        E::Connected => {
            let mut s = sh.lock().unwrap();
            s.live = Live::Up;
            let was_down = std::mem::take(&mut s.down);
            drop(s);
            if was_down { post(sh, Event::Notice("Reconnected.".into())) } else { post(sh, Event::Refresh) }
            n.connected = true;
        }
        E::Disconnected | E::Reconnecting { .. } => {
            let mut s = sh.lock().unwrap();
            s.live = Live::Down;
            let first = !std::mem::replace(&mut s.down, true);
            drop(s);
            if first { post(sh, Event::Notice("Connection lost. Reconnecting…".into())) } else { post(sh, Event::Refresh) }
        }
        E::AuthExpired => n.signed_out = true,
        E::Resync { session_id } => n.messages = Some(session_id),
        E::Gateway { session_id, kind, .. } => match kind.as_str() {
            "message.start" => set_bot(sh, &session_id, BotState::Working),
            "message.complete" => {
                set_bot(sh, &session_id, BotState::Done);
                let known = {
                    let mut s = sh.lock().unwrap();
                    s.goals.remove(&session_id); // turns changed
                    s.jobs.remove(&session_id); s.files.remove(&session_id); // new work or results may exist
                    role_of(&s, &session_id).is_some()
                };
                // Reply first, then the refresh that carries the new text: the UI counts one reply per `Reply`.
                post(sh, Event::Reply { room_id: session_id.clone() });
                n.rooms = !known;
                n.messages = Some(session_id);
            }
            _ => {}
        },
    }
    n
}

/// Approval / question cards from live events (also replayed after a reconnect: duplicates are ignored).
fn typed_event(sh: &Sh, t: cc::Typed) {
    use cc::Typed as T;
    let mut s = sh.lock().unwrap();
    match t {
        T::Approval(a) => {
            if s.pend.iter().any(|p| p.card.id == a.request_id) { return; }
            let role = role_of(&s, &a.room_id).unwrap_or_else(|| "Assistant".into());
            let card = approval_card(role, &a);
            s.pend.push(Pend { card: card.clone(), request_id: a.request_id, rpc_id: a.rpc_id, clar: None });
            s.events.push(Event::Approval(card));
        }
        T::Clarify(c) => {
            if s.pend.iter().any(|p| p.clar.as_ref().is_some_and(|x| x.rpc_id == c.rpc_id)) { return; }
            let role = role_of(&s, &c.room_id).unwrap_or_else(|| "Assistant".into());
            let clar = Clar { rpc_id: c.rpc_id.clone(), qs: c.questions, idx: 0, answers: BTreeMap::new() };
            let card = question_card(role, &c.room_id, &clar);
            s.pend.push(Pend { card: card.clone(), request_id: String::new(), rpc_id: Some(c.rpc_id), clar: Some(clar) });
            s.events.push(Event::Approval(card));
        }
        T::Cancelled { rpc_id, .. } => {
            let (gone, keep): (Vec<Pend>, Vec<Pend>) = std::mem::take(&mut s.pend).into_iter().partition(|p| p.rpc_id.as_deref() == Some(rpc_id.as_str()));
            s.pend = keep;
            for p in gone { s.events.push(Event::ApprovalGone { id: p.card.id }); }
        }
        T::ApprovalsCancelled { request_ids, .. } => {
            let (gone, keep): (Vec<Pend>, Vec<Pend>) = std::mem::take(&mut s.pend).into_iter().partition(|p| p.clar.is_none() && request_ids.contains(&p.request_id));
            s.pend = keep;
            for p in gone { s.events.push(Event::ApprovalGone { id: p.card.id }); }
        }
    }
    wake(&s);
}

/// Runs for the life of the backend: the Manager's one event stream.
async fn event_task(sh: Sh, m: Arc<Manager>, mut rx: tokio::sync::mpsc::UnboundedReceiver<cc::Event>) {
    while let Some(ev) = rx.recv().await {
        let n = on_event(&sh, ev);
        if n.signed_out { let _ = m.sign_out(); set_auth(&sh, AuthState::SignedOut); post(&sh, Event::Notice(plain_error(&cc::Error::SessionExpired))); continue; }
        if n.rooms { fetch_rooms(&sh, &m).await; }
        if let Some(id) = n.messages { fetch_messages(&sh, &m, &id, true).await; } // background re-read: the owner did not ask, no notice
        if n.connected { let _ = m.refresh_states().await; fetch_inbox(&sh, &m).await; }
        sync_states(&sh, &m);
    }
}

/// Signed in: show the lists, follow the newest rooms (their replies and approvals then arrive as events), read bot states.
async fn entered(sh: &Sh, m: &Manager) {
    set_auth(sh, AuthState::SignedIn);
    fetch_rooms(sh, m).await;
    let ids: Vec<String> = sh.lock().unwrap().sessions.iter().filter(|r| !r.archived).take(FOLLOW).map(|r| r.id.clone()).collect();
    for id in &ids { fetch_messages(sh, m, id, true).await; } // quiet: a room that cannot be read now is retried when opened
    for id in ids.iter().take(3) { fetch_work(sh, m, id).await; }
    let _ = m.refresh_states().await;
    sync_states(sh, m);
    fetch_inbox(sh, m).await;
}

/// Rooms followed live right after sign-in. Rooms not opened (or in this list) send no alerts.
// ponytail: newest 8 only (each costs a resume per reconnect); poll unread flags or follow all if owners need more.
const FOLLOW: usize = 8;
/// Longest a UI-thread wait on the gateway may take (new chat, older messages, result file).
const BLOCK_SECS: u64 = 15;
const FILE_SECS: u64 = 120;

/// "gw.example.test:8443" -> ("This computer" for loopback, else the host name, else "Remote gateway" for an IP).
fn device_label(origin: &str) -> (String, String) {
    let host = origin.split_once("://").map_or(origin, |x| x.1).split('/').next().unwrap_or("").to_string();
    let name = if host.starts_with('[') { host.split(']').next().unwrap_or("").trim_start_matches('[').to_string() } else { host.split(':').next().unwrap_or("").to_string() };
    let label = if name.is_empty() { String::new() }
        else if matches!(name.as_str(), "localhost" | "127.0.0.1" | "::1") { "This computer".into() }
        else if name.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ':') { "Remote gateway".into() }
        else { name };
    (host, label)
}

/// Pages' gateway handle: requests run on the backend runtime against the signed-in client.
fn make_gw(rt: &tokio::runtime::Runtime, m: &Arc<Manager>) -> crate::pages::Gw {
    use crate::pages::{Exec, Gw, Req, Spawn};
    let m = m.clone();
    let exec: Exec = Arc::new(move |r: Req| {
        let c = m.client();
        let m = m.clone();
        Box::pin(async move {
            let c = c.ok_or_else(|| "Not signed in.".to_string())?;
            let r = match r {
                Req::Get(p) => c.get_json(&p).await,
                Req::Send { method, path, body } => c.send_json(&method, &path, body.as_ref()).await,
                // Chat commands name their room as `room` (or `parent_room`): the manager maps it to the runtime id.
                Req::Rpc { method, mut params, effectful } => match room_key(&mut params) {
                    Some((room, stored)) => m.room_call(&room, &method, params, effectful, stored).await,
                    None => c.call(&method, params, effectful).await,
                },
            };
            r.map_err(|e| page_error(&e))
        })
    });
    let h = rt.handle().clone();
    let spawn: Spawn = Arc::new(move |f| { h.spawn(f); });
    Gw::new(Some(exec), spawn)
}

/// Take the chat-command room key out of RPC params: `room` (runtime-bound) or `parent_room` (stored id).
fn room_key(p: &mut serde_json::Value) -> Option<(String, bool)> {
    let o = p.as_object_mut()?;
    for (k, stored) in [("room", false), ("parent_room", true)] {
        if let Some(serde_json::Value::String(r)) = o.remove(k) { return Some((r, stored)); }
    }
    None
}

/// Plain error for pages; RPC errors keep the gateway's short message (no secrets in them).
fn page_error(e: &cc::Error) -> String {
    match e {
        cc::Error::Status { status: 404, .. } => "Not available on this gateway.".into(),
        cc::Error::Status { status: 403, .. } => "Not allowed for this account.".into(),
        e => { let s = e.to_string(); if s.starts_with("rpc error") { s.chars().take(160).collect() } else { plain_error(e) } }
    }
}

pub struct CoreBackend {
    rt: tokio::runtime::Runtime,
    sh: Sh,
    m: Arc<Manager>,
    store: Arc<dyn cc::CredentialStore>,
    stop: Arc<Notify>,
    why: Arc<Mutex<Option<String>>>,
    task: Option<tokio::task::JoinHandle<()>>,
    /// Room edits go one after the other: each reads the gateway's revision first, so two at once would collide (409).
    writes: Arc<tokio::sync::Mutex<()>>,
    gw: crate::pages::Gw,
}

/// Opens the sign-in page. Tests replace it.
pub type Opener = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

impl CoreBackend {
    fn start_auth(&mut self, gateway: &str, code: Option<String>) {
        if let Some(t) = self.task.take() { t.abort(); }
        set_auth(&self.sh, AuthState::SigningIn);
        let (sh, m, origin) = (self.sh.clone(), self.m.clone(), gateway.trim().to_string());
        sh.lock().unwrap().origin = origin.trim_end_matches('/').to_string();
        let (stop, why) = (self.stop.clone(), self.why.clone());
        self.task = Some(self.rt.spawn(async move {
            let res = tokio::select! {
                r = async { match &code {
                    None => m.sign_in(&origin).await,
                    Some(c) => m.pair(&origin, c, &format!("Commroom desktop ({})", std::env::consts::OS)).await,
                } } => r.map_err(|e| match e {
                    cc::Error::SignIn(m) if code.is_some() => format!("Pairing failed: {m}."),
                    // Sign-in only: show the cause (e.g. "No route to host") so a blocked network can be told from a bad address.
                    cc::Error::Net(m) => format!("{} ({})", plain_error(&cc::Error::Net(String::new())), m.chars().take(220).collect::<String>()),
                    cc::Error::Timeout => "Sign-in timed out waiting for the browser. Please try again.".to_string(),
                    e => plain_error(&e),
                }),
                _ = stop.notified() => Err(why.lock().unwrap().take().unwrap_or_default()),
            };
            match res {
                Ok(()) => entered(&sh, &m).await,
                Err(msg) => set_auth(&sh, AuthState::Failed(msg)),
            }
        }));
    }

    /// `gateway` may be empty (not configured yet). Resumes silently when a sign-in for it is stored.
    /// `dir` None (no home directory): the sign-in lives in memory only.
    /// `extra_ca`: path of the private-CA PEM file (blank = none); an unusable file is ignored here and
    /// shows up as a plain "certificate not trusted" error when connecting.
    pub fn new(gateway: &str, extra_ca: &str, dir: Option<PathBuf>) -> Self {
        Self::with_store(gateway, extra_ca, make_store(dir.as_deref()))
    }

    pub fn with_store(gateway: &str, extra_ca: &str, store: Arc<dyn cc::CredentialStore>) -> Self {
        Self::with_opener(gateway, extra_ca, store, Arc::new(open_browser))
    }

    pub fn with_opener(gateway: &str, extra_ca: &str, store: Arc<dyn cc::CredentialStore>, opener: Opener) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio runtime");
        let origin = gateway.trim().trim_end_matches('/').to_string();
        let sh: Sh = Arc::new(Mutex::new(Shared { auth: Some(AuthState::SignedOut), origin: origin.clone(), ..Default::default() }));
        let (stop, why) = (Arc::new(Notify::new()), Arc::new(Mutex::new(None::<String>)));
        let tls = crate::settings::load_tls(extra_ca).unwrap_or_default();
        let m = Arc::new(Manager::with_tls(store.clone(), { let (stop, why) = (stop.clone(), why.clone()); move |u| {
            // No browser: end the wait at once with a plain message.
            if let Err(msg) = opener(u.as_str()) { *why.lock().unwrap() = Some(msg); stop.notify_one(); }
        } }, tls));
        if let Some(rx) = m.events() { rt.spawn(event_task(sh.clone(), m.clone(), rx)); }
        // A missed "turn ended" event would leave a room spinning forever: while any room looks busy, re-read the
        // gateway's live list every 30 s (session.active_list; cheap, read-only).
        { let (sh, m) = (sh.clone(), m.clone()); rt.spawn(async move { loop {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            let busy = m.is_signed_in() && m.bot_states().values().any(|s| matches!(s, cc::BotState::Working | cc::BotState::Blocked));
            if busy && m.refresh_states().await.is_ok() { sync_states(&sh, &m); post(&sh, Event::Refresh); }
        } }); }
        let gw = make_gw(&rt, &m);
        let mut me = Self { rt, sh, m, store, stop, why, task: None, writes: Default::default(), gw };
        // Resume only a sign-in issued for this gateway address.
        if matches!(me.store.load(), Ok(Some(s)) if s.origin.trim_end_matches('/') == origin) {
            set_auth(&me.sh, AuthState::SigningIn);
            let (sh, m) = (me.sh.clone(), me.m.clone());
            me.task = Some(me.rt.spawn(async move {
                match m.restore().await {
                    Ok(true) => entered(&sh, &m).await,
                    Ok(false) => set_auth(&sh, AuthState::SignedOut),
                    Err(e) => { set_auth(&sh, AuthState::SignedOut); failed(&sh, &e); }
                }
            }));
        }
        me
    }

    /// Run `f` to the end on the runtime, but give up after `secs`. Blocks the calling (UI) thread.
    // ponytail: the few calls whose answer the view needs at once (new chat, older messages, result file) block the UI thread up to `secs`; make them events if that hurts.
    fn block<T>(&self, secs: u64, f: impl std::future::Future<Output = cc::Result<T>>) -> Result<T, String> {
        let r = self.rt.block_on(async { tokio::time::timeout(std::time::Duration::from_secs(secs), f).await });
        match r { Ok(Ok(v)) => Ok(v), Ok(Err(e)) => { if e == cc::Error::SessionExpired { set_auth(&self.sh, AuthState::SignedOut); } Err(plain_error(&e)) } Err(_) => Err(plain_error(&cc::Error::Timeout)) }
    }

    fn signed_in(&self) -> Result<(), String> {
        if self.m.is_signed_in() { Ok(()) } else { Err("Not connected to the gateway. Sign in first.".into()) }
    }

    /// Run a gateway write in the background; on failure tell the owner and re-read the list (the optimistic change is undone).
    fn background<F>(&self, f: F) where F: std::future::Future<Output = cc::Result<()>> + Send + 'static {
        let (sh, m, writes) = (self.sh.clone(), self.m.clone(), self.writes.clone());
        self.rt.spawn(async move {
            let _one_at_a_time = writes.lock().await;
            match f.await {
                Ok(()) => post(&sh, Event::Refresh),
                Err(e) => { failed(&sh, &e); fetch_rooms(&sh, &m).await; }
            }
        });
    }
}

impl Backend for CoreBackend {
    fn room_state(&self, room_id: &str) -> Option<BotState> { Some(ui_state(self.m.room_state(room_id))) }

    fn auth(&self) -> AuthState { self.sh.lock().unwrap().auth.clone().unwrap_or(AuthState::SignedOut) }

    fn set_extra_ca(&mut self, path: &str) {
        self.m.set_tls(crate::settings::load_tls(path).unwrap_or_default());
    }

    fn sign_in(&mut self, gateway: &str) { self.start_auth(gateway, None); }

    fn pair(&mut self, gateway: &str, code: &str) { self.start_auth(gateway, Some(code.to_string())); }

    fn sign_out(&mut self) {
        if let Some(t) = self.task.take() { t.abort(); }
        let _ = self.m.sign_out();
        let mut s = self.sh.lock().unwrap();
        let (waker, origin) = (s.waker.take(), std::mem::take(&mut s.origin));
        *s = Shared { auth: Some(AuthState::SignedOut), waker, origin, events: vec![Event::Refresh], ..Default::default() };
        wake(&s);
    }

    fn set_waker(&mut self, w: Waker) { self.gw.set_waker(w.clone()); self.sh.lock().unwrap().waker = Some(w); }
    fn gw(&self) -> crate::pages::Gw { self.gw.clone() }
    fn room_query(&self, id: &str) -> String { self.sh.lock().unwrap().sessions.iter().find(|s| s.id == id).map(|s| s.q.clone()).unwrap_or_default() }

    fn list_rooms(&mut self) -> Vec<Room> {
        self.sh.lock().unwrap().sessions.iter().map(|s| Room { id: s.id.clone(), title: s.title.clone(), bot_id: s.role.clone() }).collect()
    }
    fn list_bots(&mut self) -> Vec<Bot> {
        let s = self.sh.lock().unwrap();
        let mut seen = HashSet::new();
        s.sessions.iter().map(|x| x.role.clone()).filter(|r| seen.insert(r.clone()))
            .map(|r| Bot { state: s.bot_state.get(&r).copied().unwrap_or(BotState::Idle), id: r.clone(), role: r }).collect()
    }
    fn list_jobs(&mut self) -> Vec<Job> {
        let s = self.sh.lock().unwrap();
        s.sessions.iter().filter_map(|r| s.jobs.get(&r.id)).flatten().cloned().collect()
    }

    fn load_messages(&mut self, room_id: &str) -> Vec<backend::Message> {
        let mut s = self.sh.lock().unwrap();
        if let Some(v) = s.msgs.get(room_id) {
            return s.older.get(room_id).map_or_else(Vec::new, |o| o.items.clone()).into_iter().chain(v.iter().cloned()).collect();
        }
        if self.m.is_signed_in() && s.loading.insert(room_id.into()) {
            let (sh, m, id) = (self.sh.clone(), self.m.clone(), room_id.to_string());
            self.rt.spawn(async move { fetch_messages(&sh, &m, &id, false).await });
        }
        vec![]
    }

    fn send_prompt(&mut self, room_id: &str, text: &str) -> Result<(), String> {
        if text.trim().is_empty() { return Err("empty prompt".into()); }
        self.signed_in()?;
        let files: Vec<cc::Attachment> = self.sh.lock().unwrap().attach.remove(room_id).unwrap_or_default().into_iter().map(|(_, a)| a).collect();
        let row = backend::Message { author: Author::User, text: text.into(), at: None, ..Default::default() };
        self.sh.lock().unwrap().msgs.entry(room_id.into()).or_default().push(row);
        set_bot(&self.sh, room_id, BotState::Working);
        let (sh, m, id, text) = (self.sh.clone(), self.m.clone(), room_id.to_string(), text.to_string());
        self.rt.spawn(async move {
            let sent = if files.is_empty() { m.send(&id, &text).await } else { m.send_files(&id, &text, &files).await };
            if let Err(e) = sent {
                // Unknown outcome: it may have arrived, keep the row. Otherwise undo it and give the text back.
                if e != cc::Error::UnknownOutcome {
                    if let Some(v) = sh.lock().unwrap().msgs.get_mut(&id) { v.pop(); }
                    set_bot(&sh, &id, BotState::Idle);
                    post(&sh, Event::RestoreDraft { room_id: id.clone(), text });
                }
                if files.is_empty() { failed(&sh, &e); } else {
                    if e == cc::Error::SessionExpired { set_auth(&sh, AuthState::SignedOut); }
                    post(&sh, Event::Notice(format!("{} The files were not sent: attach them again.", plain_error(&e))));
                }
                post(&sh, Event::Refresh);
            }
        });
        Ok(())
    }

    fn poll_events(&mut self) -> Vec<Event> { std::mem::take(&mut self.sh.lock().unwrap().events) }

    fn meta(&mut self) -> HashMap<String, RoomMeta> {
        self.sh.lock().unwrap().sessions.iter().map(|r| (r.id.clone(), RoomMeta { pinned: r.pinned, archived: r.archived, unread: r.unread })).collect()
    }

    fn connection(&self) -> Connection {
        let s = self.sh.lock().unwrap();
        let state = match s.auth.as_ref() {
            Some(AuthState::SignedIn) => match s.live { Live::Up => ConnState::Connected, Live::Down => ConnState::Reconnecting, Live::Waiting => ConnState::Connecting },
            Some(AuthState::SigningIn) => ConnState::Connecting,
            _ => ConnState::NotConnected,
        };
        let (host, device) = device_label(&s.origin);
        Connection { state, host, device, profile: String::new() } // profile: the chip falls back to the open room's role
    }

    fn new_chat(&mut self, bot: Option<&str>) -> Result<String, String> {
        self.signed_in()?;
        // The picker lists UI labels; the manager routes by its own (core) label. Never fall back to the default bot.
        let core = match bot {
            Some(b) => Some(core_role(self.m.bot_states().into_keys(), b).ok_or("That bot is not on this gateway any more. Pick another one.")?),
            None => None,
        };
        let r = self.block(BLOCK_SECS, self.m.new_chat(core.as_deref(), None))?;
        let mut s = self.sh.lock().unwrap();
        let id = r.id.clone();
        s.watched.insert(id.clone()); // the manager follows a new chat at once
        s.msgs.insert(id.clone(), vec![]); // not stored on the gateway until its first prompt: nothing to read yet
        s.sessions.retain(|x| x.id != id);
        s.sessions.insert(0, row(r));
        Ok(id)
    }

    fn stop(&mut self, room_id: &str) -> Result<(), String> {
        self.signed_in()?;
        let (sh, m, id) = (self.sh.clone(), self.m.clone(), room_id.to_string());
        self.rt.spawn(async move {
            match m.interrupt(&id).await {
                Ok(true) => {}
                Ok(false) => post(&sh, Event::Notice("Nothing was running in this chat.".into())),
                Err(e) => failed(&sh, &e),
            }
        });
        Ok(())
    }

    fn approvals(&mut self) -> Vec<Approval> { self.sh.lock().unwrap().pend.iter().map(|p| p.card.clone()).collect() }

    fn respond_approval(&mut self, id: &str, allow: bool) -> Result<(), String> {
        self.signed_in()?;
        let p = {
            let mut s = self.sh.lock().unwrap();
            let i = s.pend.iter().position(|p| p.card.id == id && p.clar.is_none()).ok_or("That request is no longer waiting.")?;
            s.pend.remove(i)
        };
        let (sh, m) = (self.sh.clone(), self.m.clone());
        let (room, rid, card) = (p.card.room_id.clone(), p.request_id.clone(), p.card.clone());
        self.rt.spawn(async move {
            match m.approve(&room, &rid, if allow { cc::Choice::Once } else { cc::Choice::Deny }).await {
                Ok(0) => post(&sh, Event::Notice("That request had already ended.".into())),
                Ok(_) => {}
                Err(e) => { // not answered (UnknownOutcome: unclear, show it again rather than lose a request)
                    failed(&sh, &e);
                    let mut s = sh.lock().unwrap();
                    s.pend.push(Pend { card: card.clone(), request_id: rid, rpc_id: p.rpc_id, clar: None });
                    s.events.push(Event::Approval(card)); wake(&s);
                }
            }
        });
        Ok(())
    }

    fn answer_question(&mut self, id: &str, answer: &str) -> Result<(), String> {
        self.signed_in()?;
        let mut s = self.sh.lock().unwrap();
        let i = s.pend.iter().position(|p| p.card.id == id && p.clar.is_some()).ok_or("That question is no longer waiting.")?;
        let role = s.pend[i].card.role.clone();
        let c = s.pend[i].clar.as_mut().unwrap();
        if !answer.trim().is_empty() { c.answers.insert(c.qs[c.idx].qid.clone(), answer.trim().to_string()); }
        c.idx += 1;
        s.events.push(Event::ApprovalGone { id: id.into() });
        if s.pend[i].clar.as_ref().unwrap().idx < s.pend[i].clar.as_ref().unwrap().qs.len() {
            let room = s.pend[i].card.room_id.clone();
            let card = question_card(role, &room, s.pend[i].clar.as_ref().unwrap());
            s.pend[i].card = card.clone();
            s.events.push(Event::Approval(card));
            wake(&s);
            return Ok(());
        }
        let p = s.pend.remove(i);
        wake(&s);
        drop(s);
        let c = p.clar.unwrap();
        let (sh, m, room) = (self.sh.clone(), self.m.clone(), p.card.room_id);
        self.rt.spawn(async move {
            match m.answer(&room, &c.rpc_id, &c.answers).await {
                Ok(_) => {}
                Err(e) => failed(&sh, &e),
            }
        });
        Ok(())
    }

    fn rename_room(&mut self, room_id: &str, title: &str) -> Result<(), String> {
        self.signed_in()?;
        let t = title.trim().to_string();
        if let Some(r) = self.sh.lock().unwrap().sessions.iter_mut().find(|r| r.id == room_id) { r.title = t.clone(); }
        let (m, id) = (self.m.clone(), room_id.to_string());
        self.background(async move { m.rename(&id, &t).await });
        Ok(())
    }
    fn set_pinned(&mut self, room_id: &str, on: bool) -> Result<(), String> {
        self.signed_in()?;
        if let Some(r) = self.sh.lock().unwrap().sessions.iter_mut().find(|r| r.id == room_id) { r.pinned = on; }
        let (m, id) = (self.m.clone(), room_id.to_string());
        self.background(async move { m.set_pinned(&id, on).await });
        Ok(())
    }
    fn set_archived(&mut self, room_id: &str, on: bool) -> Result<(), String> {
        self.signed_in()?;
        if let Some(r) = self.sh.lock().unwrap().sessions.iter_mut().find(|r| r.id == room_id) { r.archived = on; }
        let (m, id) = (self.m.clone(), room_id.to_string());
        self.background(async move { m.set_archived(&id, on).await });
        Ok(())
    }
    fn set_unread(&mut self, room_id: &str, on: bool) -> Result<(), String> {
        self.signed_in()?;
        if let Some(r) = self.sh.lock().unwrap().sessions.iter_mut().find(|r| r.id == room_id) { r.unread = on; }
        let (m, id) = (self.m.clone(), room_id.to_string());
        self.background(async move { m.set_unread(&id, on).await });
        Ok(())
    }
    fn delete_room(&mut self, room_id: &str) -> Result<(), String> {
        self.signed_in()?;
        {
            let mut s = self.sh.lock().unwrap();
            s.sessions.retain(|r| r.id != room_id);
            let s = &mut *s;
            for k in [&mut s.msgs as &mut dyn Forget, &mut s.older, &mut s.jobs, &mut s.files, &mut s.goals, &mut s.attach] { k.forget(room_id); }
            s.pend.retain(|p| p.card.room_id != room_id);
        }
        let (m, id) = (self.m.clone(), room_id.to_string());
        self.background(async move { m.delete(&id).await });
        Ok(())
    }

    fn set_hidden(&mut self, room_id: &str, on: bool) -> Result<(), String> {
        self.signed_in()?;
        if on { self.sh.lock().unwrap().sessions.retain(|r| r.id != room_id); }
        let (m, id) = (self.m.clone(), room_id.to_string());
        self.background(async move { m.set_hidden(&id, on).await });
        Ok(())
    }
    fn add_room(&mut self, room: Room) {
        let mut s = self.sh.lock().unwrap();
        if !s.sessions.iter().any(|r| r.id == room.id) {
            s.sessions.insert(0, Row { id: room.id, title: room.title, role: room.bot_id, pinned: false, archived: false, unread: false, at: None, project: None, q: String::new() });
        }
    }
    fn project(&self, room_id: &str) -> Option<String> { self.sh.lock().unwrap().sessions.iter().find(|r| r.id == room_id).and_then(|r| r.project.clone()) }
    fn has_older_rooms(&self) -> bool { self.sh.lock().unwrap().more_rooms }
    fn load_older_rooms(&mut self) -> Result<(), String> {
        self.signed_in()?;
        let mut s = self.sh.lock().unwrap();
        if !s.more_rooms || std::mem::replace(&mut s.paging, true) { return Ok(()); }
        drop(s);
        self.rt.spawn(fetch_older_rooms(self.sh.clone(), self.m.clone()));
        Ok(())
    }
    fn has_older_messages(&self, room_id: &str) -> bool { self.sh.lock().unwrap().older.get(room_id).is_some_and(|o| o.more) }
    fn load_older_messages(&mut self, room_id: &str) -> Result<Vec<backend::Message>, String> {
        self.signed_in()?;
        let off = match self.sh.lock().unwrap().older.get(room_id) { Some(o) if o.more => o.next, _ => return Ok(vec![]) };
        let p = self.block(BLOCK_SECS, self.m.messages_page(room_id, off))?;
        let older = convert(p.messages);
        let mut s = self.sh.lock().unwrap();
        let o = s.older.entry(room_id.into()).or_default();
        o.items.splice(0..0, older.iter().cloned());
        o.next = p.next_offset; o.more = p.has_more;
        Ok(older)
    }

    fn goal(&mut self, room_id: &str) -> Option<Goal> {
        let mut s = self.sh.lock().unwrap();
        if let Some(g) = s.goals.get(room_id) { return g.clone(); }
        if self.m.is_signed_in() && s.msgs.contains_key(room_id) && s.goal_busy.insert(room_id.into()) {
            let (sh, m, id) = (self.sh.clone(), self.m.clone(), room_id.to_string());
            self.rt.spawn(async move { fetch_goal(&sh, &m, &id).await });
        }
        None
    }
    fn goal_action(&mut self, room_id: &str, a: GoalAction) -> Result<(), String> {
        self.signed_in()?;
        let act = match a { GoalAction::Pause => cc::GoalAction::Pause, GoalAction::Resume => cc::GoalAction::Resume, GoalAction::Clear => cc::GoalAction::Clear, GoalAction::Unwait => cc::GoalAction::Unwait };
        let c = self.block(BLOCK_SECS, self.m.goal_action(room_id, act))?;
        self.sh.lock().unwrap().goals.insert(room_id.into(), goal_of(c));
        Ok(())
    }

    fn result_files(&mut self, room_id: &str) -> Vec<ResultFile> {
        let mut s = self.sh.lock().unwrap();
        if let Some(f) = s.files.get(room_id) { return f.iter().enumerate().map(|(i, f)| ResultFile { id: format!("{i}:{}", f.name), name: f.name.clone(), size: f.size }).collect(); }
        if self.m.is_signed_in() && s.msgs.contains_key(room_id) && s.work_busy.insert(room_id.into()) {
            let (sh, m, id) = (self.sh.clone(), self.m.clone(), room_id.to_string());
            self.rt.spawn(async move { fetch_work(&sh, &m, &id).await });
        }
        vec![]
    }
    fn save_result(&mut self, room_id: &str, file_id: &str, dest: &std::path::Path) -> Result<PathBuf, String> {
        self.signed_in()?;
        let f = {
            let s = self.sh.lock().unwrap();
            let (i, name) = file_id.split_once(':').ok_or("That file is gone.")?;
            s.files.get(room_id).and_then(|v| v.get(i.parse::<usize>().ok()?)).filter(|f| f.name == name).cloned().ok_or("That file is gone.")?
        };
        self.block(FILE_SECS, self.m.save_result(&f, dest, false))
    }

    fn attach(&mut self, room_id: &str, path: &std::path::Path) -> Result<Attachment, String> {
        let a = cc::Attachment::from_path(path).map_err(|e| plain_error(&e))?;
        let mut s = self.sh.lock().unwrap();
        s.next_id += 1;
        let id = format!("t{}", s.next_id);
        let kind = if a.mime.starts_with("image/") { AttachKind::Image } else { AttachKind::File };
        let chip = Attachment { id: id.clone(), name: a.name.clone(), kind };
        s.attach.entry(room_id.into()).or_default().push((id, a));
        Ok(chip)
    }
    fn detach(&mut self, room_id: &str, id: &str) {
        if let Some(v) = self.sh.lock().unwrap().attach.get_mut(room_id) { v.retain(|(i, _)| i != id); }
    }

    fn search(&mut self, query: &str) -> Result<(), String> {
        self.signed_in()?;
        self.sh.lock().unwrap().search = SearchResults { query: query.into(), busy: true, ..Default::default() };
        let (sh, m, q) = (self.sh.clone(), self.m.clone(), query.to_string());
        self.rt.spawn(async move {
            let res = m.search(&q).await;
            let mut s = sh.lock().unwrap();
            if s.search.query != q { return; } // a newer search replaced this one
            match res {
                Ok(hits) => {
                    s.search.busy = false;
                    s.search.hits = hits.into_iter().map(|h| {
                        let bot = h.bot.as_deref().map(role_label);
                        s.hits.insert(h.id.clone(), Row { id: h.id.clone(), title: h.title.clone(), role: bot.clone().unwrap_or_else(|| "Assistant".into()), pinned: false, archived: h.archived, unread: false, at: h.updated_at, project: None, q: String::new() });
                        SearchHit { id: h.id, title: h.title, snippet: h.snippet, archived: h.archived, bot }
                    }).collect();
                    s.events.push(Event::Refresh); wake(&s);
                }
                Err(e) => { s.search.busy = false; s.search.error = Some(plain_error(&e)); drop(s); failed(&sh, &e); post(&sh, Event::Refresh); }
            }
        });
        Ok(())
    }
    fn search_results(&mut self) -> SearchResults { self.sh.lock().unwrap().search.clone() }
    fn open_hit(&mut self, id: &str) {
        let mut s = self.sh.lock().unwrap();
        if s.sessions.iter().any(|r| r.id == id) { return; }
        if let Some(r) = s.hits.get(id).cloned() { s.sessions.push(r); }
    }

    fn inbox(&mut self) -> Vec<InboxEntry> { self.sh.lock().unwrap().inbox.iter().map(|(e, _)| e.clone()).collect() }
    fn inbox_refresh(&mut self) {
        if !self.m.is_signed_in() { return; }
        let (sh, m) = (self.sh.clone(), self.m.clone());
        self.rt.spawn(async move { fetch_inbox(&sh, &m).await });
    }
    fn inbox_respond(&mut self, id: &str, reply: InboxReply) -> Result<(), String> {
        self.signed_in()?;
        let item = {
            let mut s = self.sh.lock().unwrap();
            let i = s.inbox.iter().position(|(e, _)| e.id == id).ok_or("That item is no longer waiting.")?;
            s.inbox.remove(i).1
        };
        let ans = match reply { InboxReply::Choice(c) => cc::InboxAnswer::Choice(c), InboxReply::Text(t) => cc::InboxAnswer::Text(t) };
        let (sh, m) = (self.sh.clone(), self.m.clone());
        self.rt.spawn(async move {
            match m.inbox_respond(&item, &ans).await {
                Ok(cc::Decision::Applied) => {}
                Ok(cc::Decision::Refused) => post(&sh, Event::Notice("That question had already ended.".into())),
                Ok(cc::Decision::Unknown) => post(&sh, Event::Notice("Not sure the answer arrived. Check the chat before answering again.".into())),
                Err(e) => failed(&sh, &e),
            }
            fetch_inbox(&sh, &m).await;
        });
        Ok(())
    }
}

/// The core role label whose UI label is `ui` (several core roles can share one UI label: any of them routes).
fn core_role(core: impl IntoIterator<Item = String>, ui: &str) -> Option<String> {
    core.into_iter().find(|c| role_label(c) == ui)
}

/// Drop a room's entry from any per-room cache.
trait Forget { fn forget(&mut self, room: &str); }
impl<V> Forget for HashMap<String, V> { fn forget(&mut self, room: &str) { self.remove(room); } }

#[cfg(test)]
mod tests {
    use super::*;
    fn sh() -> Sh { Arc::new(Mutex::new(Shared { auth: Some(AuthState::SignedIn), ..Default::default() })) }
    fn summary(id: &str, role: &str) -> Row { Row { id: id.into(), title: "T".into(), role: role_label(role), pinned: false, archived: false, unread: false, at: None, project: None, q: String::new() } }
    fn gw(id: &str, kind: &str) -> cc::Event { cc::Event::Gateway { session_id: id.into(), seq: Some(1), kind: kind.into(), data: serde_json::Value::Null } }

    #[test]
    fn errors_are_plain_and_leak_nothing() {
        use cc::Error::*;
        let all = [Insecure, Url("https://secret.example/x".into()), Net("unreachable host".into()), TooLarge, Status { status: 401, code: None },
            Status { status: 503, code: None }, Json("tok".into()), SessionExpired, IdentityMismatch, SignIn("tok".into()), Closed,
            UnknownOutcome, Rpc { code: 1, message: "tok".into() }, Timeout, Ws("tok".into()), Unsupported, Storage("/home/x".into())];
        for e in &all {
            let t = plain_error(e);
            assert!(t.ends_with('.') && !t.contains("secret") && !t.contains("10.1") && !t.contains("tok") && !t.contains("/home"), "{t}");
        }
        assert!(plain_error(&UnknownOutcome).contains("Check the room"));
    }
    #[test]
    fn picked_bot_routes_by_core_label() {
        let core = || ["Dev".to_string(), "Release".into(), "Default".into(), "Release Captain".into()];
        assert_eq!(core_role(core(), "Software Engineer").as_deref(), Some("Dev"));
        assert_eq!(core_role(core(), "Release Manager").as_deref(), Some("Release"));
        assert_eq!(core_role(core(), "General Assistant").as_deref(), Some("Default"));
        assert_eq!(core_role(core(), "Release Captain").as_deref(), Some("Release Captain"));
        assert_eq!(core_role(core(), "QA Engineer"), None, "unknown: an error, not the default bot");
    }
    #[test]
    fn convert_hides_tool_rows() {
        let m = |r: &str, t: &str| cc::Message { id: None, role: r.into(), text: t.into(), at: None, reasoning: None, tool_name: None, tool_calls: vec![] };
        let calls = cc::Message { tool_calls: vec!["terminal".into()], ..m("assistant", "") };
        let think = cc::Message { reasoning: Some("plan".into()), ..m("assistant", "yo") };
        let out = convert(vec![m("user", "hi"), cc::Message { tool_name: Some("terminal".into()), ..m("tool", "ls") }, m("assistant", " "), calls, think, m("session_meta", "x")]);
        assert_eq!(out.iter().map(|m| (m.author, m.text.as_str())).collect::<Vec<_>>(), [(Author::User, "hi"), (Author::Tool, "ls"), (Author::Tool, ""), (Author::Bot, "yo")]);
        assert_eq!((out[1].tool.as_deref(), out[2].tool.as_deref(), out[3].reasoning.as_deref()), (Some("terminal"), Some("terminal"), Some("plan")));
    }
    #[test]
    fn live_events_map_to_bot_state_reply_and_refetch() {
        let s = sh();
        s.lock().unwrap().sessions = vec![summary("r1", "builder")];
        assert_eq!(on_event(&s, gw("r1", "message.start")), Next::default());
        assert_eq!(s.lock().unwrap().bot_state.get("Build Engineer"), Some(&BotState::Working));
        let n = on_event(&s, gw("r1", "message.complete"));
        assert_eq!(n, Next { messages: Some("r1".into()), ..Default::default() });
        assert_eq!(s.lock().unwrap().bot_state.get("Build Engineer"), Some(&BotState::Done));
        // the reply is announced before the refresh that carries its text, and carries no text itself
        let evs = std::mem::take(&mut s.lock().unwrap().events);
        let kinds: Vec<_> = evs.iter().map(|e| match e { Event::BotState { .. } => "state", Event::Reply { .. } => "reply", _ => "other" }).collect();
        assert_eq!(kinds, ["state", "state", "reply"]);
        assert_eq!(on_event(&s, gw("new", "message.complete")), Next { messages: Some("new".into()), rooms: true, ..Default::default() });
        assert_eq!(on_event(&s, gw("r1", "message.delta")), Next::default());
        assert_eq!(on_event(&s, cc::Event::Resync { session_id: "r1".into() }), Next { messages: Some("r1".into()), ..Default::default() });
        assert!(on_event(&s, cc::Event::AuthExpired).signed_out);
    }
    #[test]
    fn typed_approvals_and_questions_become_cards_once() {
        let s = sh();
        s.lock().unwrap().sessions = vec![summary("r1", "builder")];
        let ask = |kind: &str, data: serde_json::Value| cc::Event::Gateway { session_id: "r1".into(), seq: Some(1), kind: kind.into(), data };
        let a = serde_json::json!({"id": "srq-1", "request_id": "req1", "command": "rm -rf build", "description": "Clean the build", "choices": ["once", "deny"]});
        on_event(&s, ask("approval.request", a.clone()));
        on_event(&s, ask("approval.request", a)); // replay after a reconnect
        let cards = std::mem::take(&mut s.lock().unwrap().events);
        assert_eq!(cards.len(), 1);
        let Event::Approval(c) = &cards[0] else { panic!() };
        assert_eq!((c.id.as_str(), c.role.as_str(), c.what.as_str(), c.detail.as_str(), c.question), ("req1", "Build Engineer", "Clean the build", "rm -rf build", false));
        on_event(&s, ask("clarify.request", serde_json::json!({"id": "srq-2", "questions": [{"qid": "q1", "question": "Which branch?", "choices": ["main", "dev"]}]})));
        let q = std::mem::take(&mut s.lock().unwrap().events);
        let Event::Approval(c) = &q[0] else { panic!() };
        assert_eq!((c.id.as_str(), c.question, c.options.clone()), ("srq-2#0", true, vec!["main".to_string(), "dev".to_string()]));
        on_event(&s, ask("request.cancel", serde_json::json!({"payload": {"id": "srq-2", "reason": "timeout"}})));
        on_event(&s, ask("approval.cancelled", serde_json::json!({"payload": {"request_ids": ["req1"], "reason": "interrupt"}})));
        let gone: Vec<_> = std::mem::take(&mut s.lock().unwrap().events).into_iter().filter_map(|e| if let Event::ApprovalGone { id } = e { Some(id) } else { None }).collect();
        assert_eq!(gone, ["srq-2#0", "req1"]);
        assert!(s.lock().unwrap().pend.is_empty());
    }
    #[test]
    fn first_page_merge_keeps_older_pages_and_new_chats_but_drops_deleted_rows() {
        let mut s = Shared::default();
        let sum = |id: &str, at: Option<f64>| Row { id: id.into(), title: id.into(), role: "R".into(), pinned: false, archived: false, unread: false, at, project: None, q: String::new() };
        merge_first_page(&mut s, vec![sum("a", Some(90.0)), sum("b", Some(80.0))], 2, true);
        s.sessions.push(sum("old1", Some(10.0))); // from "Load older"
        s.next_offset = 4;
        s.more_rooms = false;
        s.sessions.insert(0, sum("fresh", None)); // a new chat the gateway does not list yet
        merge_first_page(&mut s, vec![sum("b", Some(80.0)), sum("a", Some(90.0))], 2, true);
        assert_eq!(s.sessions.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["b", "a", "fresh", "old1"]);
        assert_eq!((s.next_offset, s.more_rooms), (4, false)); // the user's cursor survives a refresh
        // "a" was deleted elsewhere: it is newer than the end of the page, so it is gone
        merge_first_page(&mut s, vec![sum("b", Some(80.0))], 1, true);
        assert_eq!(s.sessions.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["b", "fresh", "old1"]);
    }
    #[test]
    fn device_label_is_readable() {
        assert_eq!(device_label("http://127.0.0.1:8080").1, "This computer");
        assert_eq!(device_label("https://gw.example.test:8443").1, "gw.example.test");
        assert_eq!(device_label("https://203.0.113.5").1, "Remote gateway");
        assert_eq!(device_label("http://[::1]:3000").1, "This computer");
        assert_eq!(device_label("").1, "");
    }
    #[test]
    fn connection_notices_fire_once_per_outage() {
        let s = sh();
        let notices = |s: &Sh| s.lock().unwrap().events.drain(..).filter_map(|e| if let Event::Notice(n) = e { Some(n) } else { None }).collect::<Vec<_>>();
        on_event(&s, cc::Event::Connected);
        assert!(notices(&s).is_empty());
        on_event(&s, cc::Event::Disconnected);
        on_event(&s, cc::Event::Reconnecting { attempt: 1, delay: std::time::Duration::ZERO });
        assert_eq!(notices(&s), ["Connection lost. Reconnecting…"]);
        on_event(&s, cc::Event::Connected);
        assert_eq!(notices(&s), ["Reconnected."]);
    }
    #[test]
    fn stored_grant_for_other_gateway_is_not_resumed_and_sign_out_clears() {
        let store: Arc<dyn cc::CredentialStore> = Arc::new(cc::MemoryStore::new());
        let g: cc::Grant = serde_json::from_value(serde_json::json!({"access_token":"a","refresh_token":"r","expires_at":1,"provider":"p","user_id":"u"})).unwrap();
        store.save(&cc::store::Saved { origin: "https://one.example.test".into(), grant: g }).unwrap();
        let mut b = CoreBackend::with_store("https://two.example.test", "", store.clone());
        assert_eq!(b.auth(), AuthState::SignedOut);
        assert!(b.list_rooms().is_empty() && b.list_jobs().is_empty() && b.load_messages("x").is_empty());
        assert!(b.send_prompt("x", "hi").is_err());
        b.sign_out();
        assert_eq!(b.poll_events().len(), 1); // Refresh
        assert!(store.load().unwrap().is_none());
    }
    #[test]
    fn rooms_and_bots_use_readable_roles() {
        let mut b = CoreBackend::with_store("", "", Arc::new(cc::MemoryStore::new()));
        b.sh.lock().unwrap().sessions = vec![summary("r1", "release"), summary("r2", "release"), summary("r3", "0f3a9c1b7d2e4a55")];
        let roles: Vec<_> = b.list_bots().into_iter().map(|x| x.role).collect();
        assert_eq!(roles, ["Release Manager", "Assistant"]);
        assert!(b.list_rooms().iter().all(|r| !r.bot_id.contains("0f3a")));
    }
}
