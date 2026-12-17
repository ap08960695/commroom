//! High-level facade for the UI: sign in once, then rooms / messages / send / events.
//!
//! The Manager owns the credential store, the one gateway `Client` and its live connection:
//! grants are persisted after sign-in and every refresh, reads refresh on 401 (and ahead of expiry),
//! live reconnects keep their watermarks across restarts, and ONE event receiver survives all of it.
use crate::api::{Client, Message, SessionSummary, Submitted};
use crate::error::{Error, Result};
use crate::live::Event;
use crate::files::Attachment;
use crate::ops::{Control, GoalAction, MessagePage, SearchHit};
use crate::pocket::{ResultPage, ResultRef, WorkPage};
use crate::requests::{ApprovalRequest, Choice, Decision, InboxAnswer, InboxItem, Typed};
use crate::signin::Grant;
use crate::store::{CredentialStore, Saved};
use crate::tls::TlsConfig;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;
use url::Url;

/// Rooms fetched by `rooms()`.
const ROOM_LIMIT: u32 = 50;

type Opener = Arc<dyn Fn(Url) + Send + Sync>;

#[derive(Default)]
struct State {
    client: Option<Client>,
    origin: String,
    rooms: BTreeMap<String, SessionSummary>,
    /// Rooms opened with `messages()`: followed live, and again after a live restart.
    watched: BTreeSet<String>,
    pump: Option<JoinHandle<()>>,
    /// Last known state per room, from live events and `refresh_states`.
    states: BTreeMap<String, BotState>,
    /// Counts every change of `states` that came from an event or a call; `stamps[room]` = the count at its last change.
    tick: u64,
    stamps: BTreeMap<String, u64>,
}

impl State {
    /// Record a state seen live. A `refresh_states` that started earlier must not overwrite it with an older snapshot.
    fn set_state(&mut self, id: &str, s: BotState) {
        self.tick += 1;
        self.stamps.insert(id.to_owned(), self.tick);
        self.states.insert(id.to_owned(), s);
    }
}

/// Apply a `session.active_list` snapshot taken at tick `t0`: rooms changed since keep their newer state.
fn merge_live(st: &mut State, t0: u64, live: &BTreeMap<String, BotState>) {
    let ids: Vec<String> = st.rooms.keys().cloned().collect();
    for id in ids {
        if st.stamps.get(&id).is_some_and(|t| *t > t0) { continue; }
        let cur = st.states.get(&id).copied().unwrap_or_default();
        let next = match live.get(&id) {
            Some(s) if *s != BotState::Idle => *s,
            _ if matches!(cur, BotState::Working | BotState::Blocked) => BotState::Idle,
            _ => cur,
        };
        st.states.insert(id, next);
    }
}

struct Inner {
    store: Arc<dyn CredentialStore>,
    open: Opener,
    wait: Duration,
    tx: UnboundedSender<Event>,
    st: Mutex<State>,
    tls: Mutex<TlsConfig>,
}

/// A supervised sub-agent task of a room (`pocket.work.*`), plain data for the UI.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub id: String,
    pub title: String,
    /// Gateway status word, e.g. `running`, `blocked`, `done`.
    pub status: String,
    /// Readable role label of the worker (never a raw profile id).
    pub assignee: Option<String>,
    pub room_id: String,
}

/// A result file of a room (`pocket.results.*`).
#[derive(Debug, Clone, PartialEq)]
pub struct ResultFile {
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub room_id: String,
    /// The gateway's descriptor, needed to read the bytes (`save_result`, `open_result`).
    pub(crate) r: ResultRef,
}

/// Jobs and result files of one room. `supported == false`: the gateway has no Pocket work/results
/// features (both lists are empty then; that is not an error).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Jobs {
    pub supported: bool,
    pub jobs: Vec<Job>,
    pub files: Vec<ResultFile>,
}

/// One bot per role label, derived from the rooms of the last `rooms()` call.
#[derive(Debug, Clone, PartialEq)]
pub struct Bot {
    pub role: String,
    pub room_ids: Vec<String>,
    /// Latest activity over its rooms (secs).
    pub updated_at: Option<f64>,
}

/// A failed `send_draft`: the original text comes back so the UI can restore the draft.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{error}")]
pub struct SendError {
    pub error: Error,
    pub text: String,
}

impl SendError {
    /// False for `UnknownOutcome`: the prompt may be queued already, so restoring the draft invites a
    /// double send. Read `messages(room)` first. True for every refusal where nothing was queued.
    pub fn can_restore(&self) -> bool {
        self.error != Error::UnknownOutcome
    }
}

/// Which chats `rooms_page` lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Archived {
    Exclude,
    Only,
    Include,
}

/// One page of rooms (50 rows).
#[derive(Debug, Clone, PartialEq)]
pub struct RoomPage {
    pub rooms: Vec<SessionSummary>,
    /// Pass as `offset` for the next page.
    pub next_offset: u32,
    pub has_more: bool,
}

/// What a bot (or room) is doing. Order = urgency: `Blocked` needs the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum BotState {
    #[default]
    Idle,
    /// A turn just finished.
    Done,
    Working,
    /// Waiting for an approval or an answer, or the last turn failed.
    Blocked,
}

/// Newest jobs fetched per room (each needs one `pocket.work.get`).
const JOB_LIMIT: usize = 20;

/// All methods take `&self`: share one `Arc<Manager>` between tasks. It is the single owner of the
/// gateway client and its live connection (`Client::start_live` replaces the old connection, so never
/// start a second one next to the Manager); the Manager restarts live itself after a refused ticket.
pub struct Manager {
    inner: Arc<Inner>,
    events: Mutex<Option<UnboundedReceiver<Event>>>,
}

impl Drop for Manager {
    fn drop(&mut self) {
        self.inner.stop();
    }
}

impl Manager {
    /// `open` shows the sign-in URL in the system browser.
    pub fn new(store: Arc<dyn CredentialStore>, open: impl Fn(Url) + Send + Sync + 'static) -> Manager {
        Self::with_tls(store, open, TlsConfig::default())
    }

    /// `tls`: extra CA for a private gateway (used by `sign_in` and `restore`).
    pub fn with_tls(store: Arc<dyn CredentialStore>, open: impl Fn(Url) + Send + Sync + 'static, tls: TlsConfig) -> Manager {
        let (tx, rx) = mpsc::unbounded_channel();
        let inner = Inner { store, open: Arc::new(open), wait: Duration::from_secs(300), tx, st: Mutex::default(), tls: Mutex::new(tls) };
        Manager { inner: Arc::new(inner), events: Mutex::new(Some(rx)) }
    }

    /// Replace the extra CA for the next `sign_in`/`restore` (a running session keeps its connection).
    pub fn set_tls(&self, tls: TlsConfig) {
        *self.inner.tls.lock().unwrap() = tls;
    }

    /// The single event stream (taken once). It outlives refreshes, reconnects and live restarts.
    /// `AuthExpired` on it means: sign in again.
    pub fn events(&self) -> Option<UnboundedReceiver<Event>> {
        self.events.lock().unwrap().take()
    }

    /// Interactive sign-in to `origin` (the gateway's https origin).
    pub async fn sign_in(&self, origin: &str) -> Result<()> {
        let open = self.inner.open.clone();
        let tls = self.inner.tls.lock().unwrap().clone();
        let client = Client::sign_in_with_tls(origin, move |u| open(u), self.inner.wait, &tls).await?;
        self.inner.store.save(&Saved { origin: origin.to_owned(), grant: client.grant() })?;
        self.inner.install(client, origin);
        Ok(())
    }

    /// Sign in with a one-time pairing code (no browser). `client_name` labels this device on the host.
    pub async fn pair(&self, origin: &str, code: &str, client_name: &str) -> Result<()> {
        let tls = self.inner.tls.lock().unwrap().clone();
        let client = Client::redeem_with_tls(origin, code, client_name, &tls).await?;
        self.inner.store.save(&Saved { origin: origin.to_owned(), grant: client.grant() })?;
        self.inner.install(client, origin);
        Ok(())
    }

    /// Resume from the stored grant. `Ok(false)`: nothing stored. `Err(SessionExpired)`: the grant is
    /// dead (and removed): call `sign_in`. Other errors keep the stored grant.
    pub async fn restore(&self) -> Result<bool> {
        let Some(saved) = self.inner.store.load()? else { return Ok(false) };
        let tls = self.inner.tls.lock().unwrap().clone();
        let client = Client::with_tls(&saved.origin, saved.grant, &tls)?;
        client.on_grant(self.inner.grant_hook(&saved.origin));
        match client.ensure_fresh().await {
            Err(Error::SessionExpired) => {
                self.inner.store.clear()?;
                return Err(Error::SessionExpired);
            }
            r => r?,
        }
        self.inner.install(client, &saved.origin);
        Ok(true)
    }

    /// Forget the grant and stop the live connection.
    pub fn sign_out(&self) -> Result<()> {
        self.inner.stop();
        self.inner.store.clear()
    }

    pub fn is_signed_in(&self) -> bool {
        self.inner.st.lock().unwrap().client.is_some()
    }

    /// Rooms, most recently active first. Remembers each room's routing for `messages`/`send`.
    pub async fn rooms(&self) -> Result<Vec<SessionSummary>> {
        let rooms = self.inner.client()?.sessions_page(None, ROOM_LIMIT, 0, "exclude").await?;
        let mut st = self.inner.st.lock().unwrap();
        st.rooms = rooms.iter().map(|r| (r.id.clone(), r.clone())).collect();
        Ok(rooms)
    }

    /// Latest messages of a room; also follows the room live from now on.
    pub async fn messages(&self, id: &str) -> Result<Vec<Message>> {
        let (c, profile) = self.inner.route(id)?;
        self.inner.st.lock().unwrap().watched.insert(id.to_owned());
        c.watch(id, profile.as_deref());
        c.messages(id, profile.as_deref()).await
    }

    /// Send a prompt (single attempt; see `Client::prompt_submit` for `UnknownOutcome`).
    pub async fn send(&self, id: &str, text: &str) -> Result<Submitted> {
        let (c, profile) = self.inner.route(id)?;
        c.prompt_submit(id, profile.as_deref(), text).await
    }

    /// `send` that hands the text back on failure (see `SendError::can_restore`).
    pub async fn send_draft(&self, id: &str, text: String) -> std::result::Result<Submitted, SendError> {
        match self.send(id, &text).await {
            Ok(s) => Ok(s),
            Err(error) => Err(SendError { error, text }),
        }
    }

    /// Jobs and result files of a room (`pocket.work.list` + `get`, `pocket.results.list`), newest first.
    /// Needs a live connection; a gateway without the features gives `supported: false`.
    pub async fn jobs(&self, id: &str) -> Result<Jobs> {
        let c = self.inner.client()?;
        let known = self.inner.st.lock().unwrap().rooms.get(id).cloned();
        let room = match known {
            Some(r) => r,
            None => c.session(id, None).await?,
        };
        let mut out = Jobs::default();
        match c.work_list(&room, None).await {
            Ok(WorkPage { refs, .. }) => {
                out.supported = true;
                for r in refs.iter().take(JOB_LIMIT) {
                    let d = c.work_get(&room, &r.source_message_uid).await?;
                    out.jobs.push(Job {
                        id: d.work.task_id,
                        title: d.title.text,
                        status: d.status,
                        assignee: d.assignee.as_deref().map(crate::api::role_label),
                        room_id: id.to_owned(),
                    });
                }
            }
            Err(Error::Unsupported) => {}
            Err(e) => return Err(e),
        }
        match c.results_list(&room, None, None).await {
            Ok(ResultPage { refs, .. }) => {
                out.supported = true;
                out.files = refs.into_iter().map(|f| ResultFile { name: f.name.clone(), mime: f.mime.clone(), size: f.size, room_id: id.to_owned(), r: f }).collect();
            }
            Err(Error::Unsupported) => {}
            Err(e) => return Err(e),
        }
        Ok(out)
    }

    /// Bots = distinct role labels over the rooms of the last `rooms()` call, most recently active first.
    pub fn bots(&self) -> Vec<Bot> {
        let st = self.inner.st.lock().unwrap();
        let mut by_role: BTreeMap<&str, Bot> = BTreeMap::new();
        for r in st.rooms.values() {
            let b = by_role.entry(&r.role).or_insert_with(|| Bot { role: r.role.clone(), room_ids: vec![], updated_at: None });
            b.room_ids.push(r.id.clone());
            b.updated_at = b.updated_at.into_iter().chain(r.updated_at).reduce(f64::max);
        }
        let mut bots: Vec<Bot> = by_role.into_values().collect();
        bots.sort_by(|a, b| b.updated_at.partial_cmp(&a.updated_at).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.role.cmp(&b.role)));
        bots
    }

    // ---- older pages, search ----------------------------------------------------------------

    /// One page (50) of rooms; pages are merged into the cache used by `messages`/`send`. Start with `offset` 0.
    pub async fn rooms_page(&self, offset: u32, archived: Archived) -> Result<RoomPage> {
        let word = match archived {
            Archived::Exclude => "exclude",
            Archived::Only => "only",
            Archived::Include => "include",
        };
        let mut rooms = self.inner.client()?.sessions_page(None, ROOM_LIMIT, offset, word).await?;
        let raw = rooms.len() as u32;
        if archived == Archived::Only {
            // A gateway that serves an account's grants answers its own list and ignores `archived`: never show live chats as archived.
            rooms.retain(|r| r.archived);
        }
        let mut st = self.inner.st.lock().unwrap();
        for r in &rooms {
            st.rooms.insert(r.id.clone(), r.clone());
        }
        Ok(RoomPage { next_offset: offset.saturating_add(raw), has_more: raw >= ROOM_LIMIT, rooms })
    }

    /// Older messages: `offset` 0 = the newest 100 rows, then pass `next_offset` of the previous page.
    pub async fn messages_page(&self, id: &str, offset: u32) -> Result<MessagePage> {
        let (c, profile) = self.inner.route(id)?;
        c.messages_page(id, profile.as_deref(), offset, 100).await
    }

    /// Up to 120 messages starting at row `row_id` (a `Message::id`).
    pub async fn messages_around(&self, id: &str, row_id: u64) -> Result<Vec<Message>> {
        let (c, profile) = self.inner.route(id)?;
        c.messages_around(id, profile.as_deref(), row_id).await
    }

    /// Server-side search over chat ids and message text, archived chats included. With rooms of several bots in the cache it
    /// searches each bot's store (hits are tagged with the bot's role label); every hit can be opened with `messages(id)`.
    pub async fn search(&self, query: &str) -> Result<Vec<SearchHit>> {
        let c = self.inner.client()?;
        let profiles: BTreeSet<String> = self.inner.st.lock().unwrap().rooms.values().filter_map(|r| r.profile.clone()).collect();
        let scopes: Vec<Option<String>> = if profiles.len() > 1 { profiles.into_iter().map(Some).collect() } else { vec![None] };
        let (mut out, mut seen): (Vec<SearchHit>, BTreeSet<String>) = (vec![], BTreeSet::new());
        for p in &scopes {
            for h in c.search(query, 50, p.as_deref()).await? {
                if seen.insert(h.id.clone()) {
                    if let Some(p) = p {
                        // remember where it lives so `messages(id)` routes to that bot
                        let mut st = self.inner.st.lock().unwrap();
                        st.rooms.entry(h.id.clone()).or_insert_with(|| SessionSummary {
                            id: h.id.clone(), title: h.title.clone(), role: crate::api::role_label(p), updated_at: h.updated_at, project_id: None, context_known: false,
                            pinned: false, archived: h.archived, hidden: false, unread: false, profile: Some(p.clone()),
                        });
                    }
                    out.push(h);
                }
            }
        }
        Ok(out)
    }

    // ---- sidebar changes --------------------------------------------------------------------

    async fn mutate(&self, id: &str, patch: Option<serde_json::Value>) -> Result<()> {
        let (c, profile) = self.inner.route(id)?;
        c.mutate(id, profile.as_deref(), patch).await
    }

    fn edit_cached(&self, id: &str, f: impl FnOnce(&mut SessionSummary)) {
        if let Some(r) = self.inner.st.lock().unwrap().rooms.get_mut(id) {
            f(r);
        }
    }

    pub async fn rename(&self, id: &str, title: &str) -> Result<()> {
        let t = title.trim();
        if t.is_empty() {
            return Err(Error::Json("empty title".into()));
        }
        self.mutate(id, Some(serde_json::json!({"title": t}))).await?;
        self.edit_cached(id, |r| r.title = t.to_owned());
        Ok(())
    }

    pub async fn set_pinned(&self, id: &str, pinned: bool) -> Result<()> {
        self.mutate(id, Some(serde_json::json!({"pinned": pinned}))).await?;
        self.edit_cached(id, |r| r.pinned = pinned);
        Ok(())
    }

    /// Hide or show a chat (`hidden`; hidden chats leave the default list).
    pub async fn set_hidden(&self, id: &str, hidden: bool) -> Result<()> {
        self.mutate(id, Some(serde_json::json!({"hidden": hidden}))).await
    }

    /// A room-bound JSON-RPC call for features without their own facade (slash commands, side prompts, compress,
    /// subagents): `params.session_id` = the room's RUNTIME id (attached when needed), its profile added. With
    /// `stored: true` the stored id goes in `parent_session_id` instead (`session.branch_stored`).
    pub async fn room_call(&self, id: &str, method: &str, mut params: serde_json::Value, effectful: bool, stored: bool) -> Result<serde_json::Value> {
        let r = self.room(id).await?;
        let live = self.inner.client()?.live()?;
        if stored {
            params["parent_session_id"] = serde_json::json!(r.id);
        } else {
            params["session_id"] = serde_json::json!(live.attach(&r.id, r.profile.as_deref()).await?);
        }
        if let Some(p) = &r.profile {
            params["profile"] = serde_json::json!(p);
        }
        live.conn()?.rpc.call(method, params, effectful).await
    }

    /// Archive or restore a chat (archived chats show in `rooms_page(.., Archived::Only | Include)`).
    pub async fn set_archived(&self, id: &str, archived: bool) -> Result<()> {
        self.mutate(id, Some(serde_json::json!({"archived": archived}))).await?;
        self.edit_cached(id, |r| r.archived = archived);
        Ok(())
    }

    pub async fn set_unread(&self, id: &str, unread: bool) -> Result<()> {
        self.mutate(id, Some(serde_json::json!({"unread": unread}))).await?;
        self.edit_cached(id, |r| r.unread = unread);
        Ok(())
    }

    /// Delete a chat for good (the UI must confirm first). A chat that is already gone counts as deleted.
    pub async fn delete(&self, id: &str) -> Result<()> {
        match self.mutate(id, None).await {
            Ok(()) | Err(Error::Status { status: 404, .. }) => {}
            Err(e) => return Err(e),
        }
        let mut st = self.inner.st.lock().unwrap();
        st.rooms.remove(id);
        st.watched.remove(id);
        st.states.remove(id);
        Ok(())
    }

    // ---- chat control -----------------------------------------------------------------------

    /// A cached room, or one looked up on the gateway.
    async fn room(&self, id: &str) -> Result<SessionSummary> {
        let known = self.inner.st.lock().unwrap().rooms.get(id).cloned();
        match known {
            Some(r) => Ok(r),
            None => self.inner.client()?.session(id, None).await,
        }
    }

    /// Start an empty chat with the bot of `role` (a readable role label from `bots()`; `None` or an unknown
    /// label = the default bot). The chat is followed live at once and listed by `rooms()` after its first prompt.
    pub async fn new_chat(&self, role: Option<&str>, title: Option<&str>) -> Result<SessionSummary> {
        let c = self.inner.client()?;
        let profile = role.and_then(|r| crate::ops::profile_for_role(self.inner.st.lock().unwrap().rooms.values(), r));
        let f = c.features().unwrap_or_default();
        // A Pocket account socket of an authority gateway: the legacy `session.create` would make a room the owner
        // does not serve; the gateway asks for `pocket.chat.create` instead (stored at once, titled).
        let (id, made_title) = if f.new_chat_v2 && f.session_authority && !f.canonical {
            let name = profile.clone().or(f.served_profile.clone()).unwrap_or_else(|| "default".into());
            let (id, t) = c.pocket_new_chat(&name, title).await?;
            c.watch(&id, profile.as_deref());
            (id, Some(t))
        } else {
            (c.create_session(profile.as_deref(), title).await?.stored_id, None)
        };
        let room = SessionSummary {
            id,
            title: made_title.as_deref().or(title).map(str::trim).filter(|t| !t.is_empty()).unwrap_or("Untitled").to_owned(),
            role: crate::api::role_label(profile.as_deref().unwrap_or("")),
            updated_at: None,
            project_id: None,
            context_known: false,
            pinned: false,
            archived: false,
            hidden: false,
            unread: false,
            profile,
        };
        let mut st = self.inner.st.lock().unwrap();
        st.watched.insert(room.id.clone());
        st.rooms.insert(room.id.clone(), room.clone());
        Ok(room)
    }

    /// Stop the running turn. `Ok(false)`: nothing was running.
    pub async fn interrupt(&self, id: &str) -> Result<bool> {
        let r = self.room(id).await?;
        let stopped = self.inner.client()?.interrupt(&r).await?;
        if stopped {
            self.inner.st.lock().unwrap().set_state(id, BotState::Idle);
        }
        Ok(stopped)
    }

    /// Goal, loop and heartbeat of a room (needs a live connection).
    pub async fn goal(&self, id: &str) -> Result<Control> {
        let r = self.room(id).await?;
        self.inner.client()?.control_read(&r).await
    }

    /// Pause, resume, clear or un-wait the goal; returns the state after it. The UI must confirm `Clear` first.
    pub async fn goal_action(&self, id: &str, a: GoalAction) -> Result<Control> {
        let r = self.room(id).await?;
        self.inner.client()?.goal_action(&r, a).await
    }

    // ---- approvals, questions, inbox ---------------------------------------------------------

    /// Approvals still waiting in a room (after a reconnect, or to poll).
    pub async fn approvals(&self, id: &str) -> Result<Vec<ApprovalRequest>> {
        let r = self.room(id).await?;
        self.inner.client()?.approvals_pending(&r).await
    }

    /// Decide an approval (`ApprovalRequest::request_id`). Returns how many waiting approvals it released.
    pub async fn approve(&self, id: &str, request_id: &str, choice: Choice) -> Result<u64> {
        let r = self.room(id).await?;
        let n = self.inner.client()?.approval_respond(&r, request_id, choice).await?;
        let mut st = self.inner.st.lock().unwrap();
        if n > 0 && st.states.get(id) == Some(&BotState::Blocked) {
            st.set_state(id, BotState::Working);
        }
        Ok(n)
    }

    /// Answer a bot's questions (`ClarifyRequest::rpc_id`; question id -> text). An empty map skips them all.
    /// `Ok(false)`: the question had already ended.
    pub async fn answer(&self, id: &str, rpc_id: &str, answers: &BTreeMap<String, String>) -> Result<bool> {
        let r = self.room(id).await?;
        let ok = self.inner.client()?.clarify_answer(Some(&r), rpc_id, answers).await?;
        let mut st = self.inner.st.lock().unwrap();
        if st.states.get(id) == Some(&BotState::Blocked) {
            st.set_state(id, BotState::Working);
        }
        Ok(ok)
    }

    /// What waits for the owner across all bots. `Err(Unsupported)` when the gateway or the account has no inbox.
    pub async fn inbox(&self) -> Result<Vec<InboxItem>> {
        self.inner.client()?.inbox().await
    }

    /// Answer an inbox item. At most one decision per item, even if you call again after `Decision::Unknown`.
    pub async fn inbox_respond(&self, item: &InboxItem, answer: &InboxAnswer) -> Result<Decision> {
        self.inner.client()?.inbox_respond(item, answer).await
    }

    /// Read-only: what the gateway holds for that decision (Pocket surface only).
    pub async fn inbox_receipt(&self, item: &InboxItem, answer: &InboxAnswer) -> Result<Decision> {
        self.inner.client()?.inbox_receipt(item, answer).await
    }

    // ---- files ------------------------------------------------------------------------------

    /// Send a prompt with images/files (`Attachment::from_path` / `from_bytes`); `text` must not be empty.
    /// Single attempt (see `Client::send_with_files` for `UnknownOutcome`).
    pub async fn send_files(&self, id: &str, text: &str, files: &[Attachment]) -> Result<Submitted> {
        let r = self.room(id).await?;
        let p = self.inner.client()?.send_with_files(&r, text, files).await?;
        Ok(Submitted { queued: p.state == crate::pocket::PromptState::Queued, user_row_id: p.user_row_id })
    }

    /// Save a result file (from `jobs()`) to `dest`: a folder, or a full path. `overwrite = false` keeps an existing file.
    pub async fn save_result(&self, file: &ResultFile, dest: &std::path::Path, overwrite: bool) -> Result<std::path::PathBuf> {
        let r = self.room(&file.room_id).await?;
        self.inner.client()?.save_result(&r, &file.r, dest, overwrite).await
    }

    /// Save a result file into a private temp folder and return its path, to open it with the system viewer.
    pub async fn open_result(&self, file: &ResultFile) -> Result<std::path::PathBuf> {
        let r = self.room(&file.room_id).await?;
        self.inner.client()?.open_result(&r, &file.r).await
    }

    // ---- bot state --------------------------------------------------------------------------

    /// State of one room from live events and the last `refresh_states` (`Idle` when unknown).
    pub fn room_state(&self, id: &str) -> BotState {
        self.inner.st.lock().unwrap().states.get(id).copied().unwrap_or_default()
    }

    /// State per bot (role label): the most urgent state of its rooms.
    pub fn bot_states(&self) -> BTreeMap<String, BotState> {
        let st = self.inner.st.lock().unwrap();
        let mut out: BTreeMap<String, BotState> = BTreeMap::new();
        for r in st.rooms.values() {
            let s = st.states.get(&r.id).copied().unwrap_or_default();
            let e = out.entry(r.role.clone()).or_default();
            *e = (*e).max(s);
        }
        out
    }

    /// Ask the gateway which rooms are running right now (`session.active_list`, once per bot) and update the states.
    /// Rooms it does not list are not running; a finished turn (`Done`) stays until the next one starts.
    pub async fn refresh_states(&self) -> Result<()> {
        let c = self.inner.client()?;
        let (t0, profiles): (u64, BTreeSet<Option<String>>) = { let st = self.inner.st.lock().unwrap(); (st.tick, st.rooms.values().map(|r| r.profile.clone()).collect()) };
        let mut live: BTreeMap<String, BotState> = BTreeMap::new();
        for p in profiles {
            for a in c.active_list(p.as_deref()).await? {
                let s = match a.status.as_str() {
                    "working" | "streaming" | "starting" | "resuming" => BotState::Working,
                    "waiting" => BotState::Blocked,
                    _ => BotState::Idle,
                };
                live.insert(a.stored_id, s);
            }
        }
        merge_live(&mut self.inner.st.lock().unwrap(), t0, &live);
        Ok(())
    }

    /// The signed-in client, for capabilities beyond the facade (`pocket.*`, `active_list`).
    pub fn client(&self) -> Option<Client> {
        self.inner.st.lock().unwrap().client.clone()
    }
}

impl Inner {
    fn client(&self) -> Result<Client> {
        self.st.lock().unwrap().client.clone().ok_or(Error::SessionExpired)
    }

    /// Client plus the room's raw profile (unknown rooms are still tried without one).
    fn route(&self, id: &str) -> Result<(Client, Option<String>)> {
        let st = self.st.lock().unwrap();
        let c = st.client.clone().ok_or(Error::SessionExpired)?;
        Ok((c, st.rooms.get(id).and_then(|r| r.profile.clone())))
    }

    fn grant_hook(&self, origin: &str) -> crate::api::GrantHook {
        let (store, origin) = (self.store.clone(), origin.to_owned());
        Arc::new(move |g: &Grant| {
            if let Err(e) = store.save(&Saved { origin: origin.clone(), grant: g.clone() }) {
                tracing::warn!("could not persist refreshed grant: {e}");
            }
        })
    }

    /// Keep the per-room bot state in step with the live events.
    fn observe(&self, ev: &Event) {
        let Event::Gateway { session_id, kind, data, .. } = ev else { return };
        let mut st = self.st.lock().unwrap();
        let cur = st.states.get(session_id).copied().unwrap_or(BotState::Idle);
        let next = match ev.typed() {
            Some(Typed::Approval(_) | Typed::Clarify(_)) => Some(BotState::Blocked),
            Some(Typed::Cancelled { .. } | Typed::ApprovalsCancelled { .. }) => (cur == BotState::Blocked).then_some(BotState::Working),
            None => match kind.as_str() {
                "message.start" | "message.delta" | "tool.start" | "tool.complete" => Some(BotState::Working),
                "message.complete" => Some(match data.pointer("/payload/status").and_then(|s| s.as_str()) {
                    Some("error") => BotState::Blocked,
                    Some("interrupted") => BotState::Idle,
                    _ => BotState::Done,
                }),
                "error" => Some(BotState::Blocked),
                _ => None,
            },
        };
        if let Some(n) = next {
            st.set_state(session_id, n);
        }
    }

    fn stop(&self) {
        let mut st = self.st.lock().unwrap();
        if let Some(p) = st.pump.take() {
            p.abort();
        }
        if let Some(c) = st.client.take() {
            c.stop_live();
        }
    }

    fn start_live(&self, c: &Client) -> UnboundedReceiver<Event> {
        let marks = self.store.load_seqs().unwrap_or_default();
        let store = self.store.clone();
        c.start_live_with(
            marks,
            Arc::new(move |m| {
                if let Err(e) = store.save_seqs(m) {
                    tracing::warn!("could not persist watermarks: {e}");
                }
            }),
        )
    }

    fn install(self: &Arc<Self>, client: Client, origin: &str) {
        client.on_grant(self.grant_hook(origin));
        self.stop();
        let rx = self.start_live(&client);
        let pump = tokio::spawn(pump(self.clone(), client.clone(), rx));
        let mut st = self.st.lock().unwrap();
        st.client = Some(client);
        st.origin = origin.to_owned();
        st.pump = Some(pump);
    }
}

/// Forward live events to the single stream. When the live task gives up (`AuthExpired`) refresh once
/// and restart it, re-following the open rooms; only a dead session ends the stream with `AuthExpired`.
async fn pump(inner: Arc<Inner>, client: Client, mut rx: UnboundedReceiver<Event>) {
    let mut restarted = false;
    while let Some(ev) = rx.recv().await {
        match ev {
            Event::AuthExpired => {
                // One refresh + restart per outage; a second give-up without a connection in between ends it.
                let outcome = if restarted { Err(Error::Net("live refused after refresh".into())) } else { client.refresh().await };
                restarted = true;
                if let Err(e) = outcome {
                    if e == Error::SessionExpired {
                        let _ = inner.store.clear();
                    }
                    client.stop_live();
                    inner.st.lock().unwrap().client = None;
                    let _ = inner.tx.send(Event::AuthExpired);
                    return;
                }
                rx = inner.start_live(&client);
                let st = inner.st.lock().unwrap();
                for id in &st.watched {
                    client.watch(id, st.rooms.get(id).and_then(|r| r.profile.as_deref()));
                }
            }
            Event::Connected => {
                restarted = false;
                let _ = inner.tx.send(ev);
            }
            ev => {
                inner.observe(&ev);
                let _ = inner.tx.send(ev);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_active_list_never_overwrites_a_newer_live_state() {
        let mut st = State::default();
        for id in ["a", "b"] {
            st.rooms.insert(id.into(), SessionSummary { id: id.into(), title: String::new(), role: String::new(), updated_at: None, project_id: None, context_known: false, pinned: false, archived: false, hidden: false, unread: false, profile: None });
        }
        st.set_state("a", BotState::Working);
        st.set_state("b", BotState::Working);
        let t0 = st.tick; // the snapshot is asked for here ...
        st.set_state("a", BotState::Blocked); // ... an approval arrives while it is on the wire
        let live: BTreeMap<String, BotState> = BTreeMap::new(); // the gateway said "idle" for both
        merge_live(&mut st, t0, &live);
        assert_eq!((st.states["a"], st.states["b"]), (BotState::Blocked, BotState::Idle));
    }
}
