//! One live connection per gateway: single owner task, capped backoff, replay after reconnect.
//!
//! Connection protocol (as the Pocket client and the gateway speak it):
//! 1. ws-ticket, WSS `/api/ws`; the first frame is the `gateway.ready` event (`replay_epoch`, `features`).
//! 2. Per followed room: `session.active_list` -> `session.activate` (runtime already live) or
//!    `session.resume` (stored id -> runtime id), then `session.events.since {last_seen}`.
//! 3. Events and prompts use the RUNTIME id; this module maps it back to the stored room id for callers.
use crate::error::{Error, Result};
use crate::http::Http;
use crate::rpc::Rpc;
use crate::store::{Mark, Seqs};
use rand::Rng;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{interval, sleep, timeout, Instant};

pub type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send>>;
/// Access token provider. `None`: token for a new connection (refreshed first when near expiry).
/// `Some(t)`: the gateway refused `t`; refresh (unless already replaced) and return the new token.
/// `Err(SessionExpired)` means sign in again.
pub type TokenFn = Arc<dyn Fn(Option<String>) -> BoxFut<Result<String>> + Send + Sync>;
/// Called (from the owner task) with the watermarks when they changed. Keep it quick.
pub type SeqSink = Arc<dyn Fn(&Seqs) + Send + Sync>;

const BASE: Duration = Duration::from_millis(500);
const CAP: Duration = Duration::from_secs(30);
/// A connection must live this long before the backoff counter resets (no reconnect storms).
const STABLE: Duration = Duration::from_secs(10);
const PING: Duration = Duration::from_secs(25);
const READY_WAIT: Duration = Duration::from_secs(10);
const ATTACH_WAIT: Duration = Duration::from_secs(40);

/// What the UI sees.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Connected,
    Disconnected,
    Reconnecting { attempt: u32, delay: Duration },
    /// Refresh failed or the ticket was refused again after a refresh: sign in again.
    AuthExpired,
    /// Gateway notification `event`. `session_id` is the STORED room id; `kind` is e.g. `message.start`.
    Gateway { session_id: String, seq: Option<u64>, kind: String, data: Value },
    /// History may have changed without events reaching us (first attach, replay window exceeded,
    /// gap, gateway restart): re-read `messages(room)`.
    Resync { session_id: String },
}

/// Capabilities from `gateway.ready.payload.features`. Pocket-only request keys and `pocket.*`
/// methods are used only when advertised.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Features {
    pub preserves_work: bool,
    pub observe_only: bool,
    pub files: bool,
    pub work: bool,
    pub results: bool,
    /// `features.pocket_owner_inbox == "v1"`: `pocket.owner_inbox.list`.
    pub owner_inbox: bool,
    /// `features.pocket_owner_decisions == "v1"`: `pocket.owner_inbox.decide` / `receipt`.
    pub owner_decisions: bool,
    /// Rooms are owned by the gateway's session authority (`session_authority: true`, in `features` or top level).
    pub session_authority: bool,
    /// Top-level `session_authority: true`: this socket is served BY the authority, so session verbs use the canonical
    /// contract (`execution_generation`, `prompt_id`; `tui_gateway/contracts/canonical_sessions.py`). False on a Pocket
    /// account socket, where session verbs go to the legacy dispatcher and only `pocket.*` reach the owner.
    pub canonical: bool,
    /// `features.pocket_new_chat == "v2"`: new chats via `pocket.chat.create` (titled, idempotent by `intent_id`).
    pub new_chat_v2: bool,
    /// `features.pocket_mission_workflows_profile`: the profile this gateway serves (default bot for a new chat).
    pub served_profile: Option<String>,
}

impl Features {
    pub fn parse(f: &Value) -> Features {
        let flag = |k: &str| f.get(k).and_then(Value::as_bool) == Some(true);
        let cap = |k: &str| f.get(k).is_some_and(|c| c.get("version").and_then(Value::as_u64) == Some(1) && c.get("read_only").and_then(Value::as_bool) == Some(true));
        Features {
            preserves_work: flag("session_disconnect_preserves_work"),
            observe_only: flag("session_observe_only"),
            files: f.get("request_bound_files").is_some_and(Value::is_object),
            work: cap("scoped_work"),
            results: cap("scoped_results"),
            owner_inbox: f.get("pocket_owner_inbox").and_then(Value::as_str) == Some("v1"),
            owner_decisions: f.get("pocket_owner_decisions").and_then(Value::as_str) == Some("v1"),
            session_authority: flag("session_authority"),
            canonical: false,
            new_chat_v2: f.get("pocket_new_chat").and_then(Value::as_str) == Some("v2"),
            served_profile: f.get("pocket_mission_workflows_profile").and_then(Value::as_str).filter(|p| !p.is_empty() && p.len() <= 64).map(str::to_owned),
        }
    }

    /// The whole `gateway.ready` payload: `features` plus the top-level authority flag.
    pub fn from_ready(pay: &Value) -> Features {
        let mut f = Features::parse(pay.get("features").unwrap_or(&Value::Null));
        if pay.get("session_authority").and_then(Value::as_bool) == Some(true) {
            f.session_authority = true;
            f.canonical = true;
        }
        f
    }
}

struct Ready {
    epoch: String,
    features: Features,
}

/// First frame of every connection.
fn parse_ready(note: &Value) -> Option<Result<Ready>> {
    if note.get("method")? != "event" {
        return None;
    }
    let p = note.get("params")?;
    if p.get("type")? != "gateway.ready" {
        return None;
    }
    let pay = p.get("payload").unwrap_or(&Value::Null);
    Some(match pay.get("replay_epoch").and_then(Value::as_str).filter(|e| !e.trim().is_empty() && e.len() <= 256) {
        Some(e) => Ok(Ready { epoch: e.to_owned(), features: Features::from_ready(pay) }),
        None => Err(Error::Json("gateway.ready without replay_epoch".into())),
    })
}

/// A live channel plus what the gateway advertised for it.
#[derive(Clone)]
pub struct Conn {
    pub rpc: Rpc,
    pub features: Features,
}

/// Exponential, capped, "equal jitter" (half fixed, half random). `r` in [0,1).
pub fn backoff(attempt: u32, r: f64) -> Duration {
    let d = BASE.saturating_mul(1u32 << attempt.saturating_sub(1).min(10)).min(CAP);
    d / 2 + d.mul_f64(r.clamp(0.0, 1.0) / 2.0)
}

enum Cmd {
    Watch { sid: String, profile: Option<String> },
    Attach { sid: String, profile: Option<String>, reply: oneshot::Sender<Result<String>> },
}

type Runtimes = Arc<Mutex<BTreeMap<String, String>>>; // stored id -> runtime id
type Gens = Arc<Mutex<BTreeMap<String, u64>>>; // stored id -> latest execution_generation (canonical sockets)

pub struct Live {
    cmds: mpsc::UnboundedSender<Cmd>,
    conn: watch::Receiver<Option<Conn>>,
    runtimes: Runtimes,
    gens: Gens,
    task: JoinHandle<()>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Live {
    /// `marks`: persisted watermarks; `sink` gets them back when they change.
    pub fn start(http: Http, token: TokenFn, marks: Seqs, sink: SeqSink) -> (Live, mpsc::UnboundedReceiver<Event>) {
        let (cmds_tx, cmds) = mpsc::unbounded_channel();
        let (conn_tx, conn) = watch::channel(None);
        let (ev, events) = mpsc::unbounded_channel();
        let runtimes = Runtimes::default();
        let gens = Gens::default();
        let owner = Owner { watched: BTreeMap::new(), runtimes: runtimes.clone(), gens: gens.clone(), marks, sink, dirty: false, ev, seen_requests: Default::default() };
        let task = tokio::spawn(run(http, token, cmds, conn_tx, owner));
        (Live { cmds: cmds_tx, conn, runtimes, gens, task }, events)
    }

    /// Latest `execution_generation` seen for a room (resume snapshot or a stamped event); canonical sockets only.
    pub fn generation(&self, sid: &str) -> Option<u64> {
        self.gens.lock().unwrap().get(sid).copied()
    }

    /// Follow a room: attached on connect, re-attached and replayed after every reconnect.
    pub fn watch(&self, sid: &str, profile: Option<&str>) {
        let _ = self.cmds.send(Cmd::Watch { sid: sid.to_owned(), profile: profile.map(str::to_owned) });
    }

    /// A session this client just created: known by runtime id from the start (a brand-new chat has no stored row
    /// yet, so a `session.resume` could not find it), then followed like any room.
    pub fn adopt(&self, sid: &str, runtime: &str, profile: Option<&str>) {
        self.runtimes.lock().unwrap().insert(sid.to_owned(), runtime.to_owned());
        self.watch(sid, profile);
    }

    /// Current channel, if connected.
    pub fn conn(&self) -> Result<Conn> {
        self.conn.borrow().clone().filter(|c| !c.rpc.is_closed()).ok_or(Error::Closed)
    }

    /// Runtime id of a room, attaching it (and following it from now on) when needed.
    pub async fn attach(&self, sid: &str, profile: Option<&str>) -> Result<String> {
        self.conn()?;
        if let Some(r) = self.runtimes.lock().unwrap().get(sid) {
            return Ok(r.clone());
        }
        let (reply, rx) = oneshot::channel();
        self.cmds.send(Cmd::Attach { sid: sid.to_owned(), profile: profile.map(str::to_owned), reply }).map_err(|_| Error::Closed)?;
        timeout(ATTACH_WAIT, rx).await.map_err(|_| Error::Timeout)?.map_err(|_| Error::Closed)?
    }
}

struct Owner {
    watched: BTreeMap<String, Option<String>>, // stored id -> profile
    runtimes: Runtimes,
    gens: Gens,
    marks: Seqs,
    sink: SeqSink,
    dirty: bool,
    ev: mpsc::UnboundedSender<Event>,
    /// Open server->client request ids already shown (a replay after a reconnect must not show them twice).
    seen_requests: std::collections::BTreeSet<String>,
}

/// Errors that end the connection; anything else is about one room only.
fn fatal(e: &Error) -> bool {
    !matches!(e, Error::Rpc { .. } | Error::Json(_))
}

async fn run(http: Http, token: TokenFn, mut cmds: mpsc::UnboundedReceiver<Cmd>, conn_tx: watch::Sender<Option<Conn>>, mut o: Owner) {
    let (mut attempt, mut auth_fails, mut rejected) = (0u32, 0u32, None::<String>);
    loop {
        while let Ok(c) = cmds.try_recv() {
            o.offline(c);
        }
        let started = Instant::now();
        match token(rejected.take()).await {
            Err(Error::SessionExpired) => {
                let _ = o.ev.send(Event::AuthExpired);
                return;
            }
            Err(_) => {}
            Ok(tok) => match connect_ready(&http, &tok).await {
                Ok((rpc, mut notes, ready)) => {
                    auth_fails = 0;
                    let _ = conn_tx.send(Some(Conn { rpc: rpc.clone(), features: ready.features.clone() }));
                    let _ = o.ev.send(Event::Connected);
                    let _ = o.connected(&rpc, &mut notes, &mut cmds, &ready).await;
                    o.seen_requests.clear(); // a new socket gets the open requests replayed; the UI dedupes by request id
                    o.runtimes.lock().unwrap().clear();
                    let _ = conn_tx.send(None);
                    o.flush();
                    let _ = o.ev.send(Event::Disconnected);
                    if started.elapsed() >= STABLE {
                        attempt = 0;
                    }
                }
                Err(Error::Status { status: 401 | 403, .. }) => {
                    // Ticket refused: refresh once and retry at once; a second refusal means sign in again.
                    auth_fails += 1;
                    if auth_fails >= 2 {
                        let _ = o.ev.send(Event::AuthExpired);
                        return;
                    }
                    rejected = Some(tok);
                    continue;
                }
                Err(_) => {}
            },
        }
        attempt += 1;
        let delay = backoff(attempt, rand::thread_rng().gen());
        let _ = o.ev.send(Event::Reconnecting { attempt, delay });
        sleep(delay).await;
    }
}

/// Ticket, socket, and the mandatory first `gateway.ready` frame.
async fn connect_ready(http: &Http, token: &str) -> Result<(Rpc, mpsc::UnboundedReceiver<Value>, Ready)> {
    let (rpc, mut notes) = Rpc::connect(http, token).await?;
    let ready = timeout(READY_WAIT, async {
        loop {
            let n = notes.recv().await.ok_or(Error::Closed)?;
            if let Some(r) = parse_ready(&n) {
                return r;
            }
        }
    })
    .await
    .map_err(|_| Error::Timeout)??;
    Ok((rpc, notes, ready))
}

impl Owner {
    /// Command received while no socket is up.
    fn offline(&mut self, c: Cmd) {
        match c {
            Cmd::Watch { sid, profile } => self.follow(sid, profile),
            Cmd::Attach { sid, profile, reply } => {
                self.follow(sid, profile);
                let _ = reply.send(Err(Error::Closed));
            }
        }
    }

    fn follow(&mut self, sid: String, profile: Option<String>) {
        let e = self.watched.entry(sid).or_default();
        if profile.is_some() {
            *e = profile;
        }
    }

    /// Runs while the socket lives; any Err ends the connection and triggers a backoff reconnect.
    async fn connected(&mut self, rpc: &Rpc, notes: &mut mpsc::UnboundedReceiver<Value>, cmds: &mut mpsc::UnboundedReceiver<Cmd>, ready: &Ready) -> Result<()> {
        // Say that this client answers server requests (approvals, questions); without it the gateway withdraws
        // them at once. An older gateway refuses the call: that is fine.
        let _ = rpc.call("client.capabilities", json!({"server_requests": true}), false).await;
        // Sequential on purpose: one request at a time, no parallel catch-up storm.
        for sid in self.watched.keys().cloned().collect::<Vec<_>>() {
            if let Err(e) = self.attach(rpc, ready, &sid).await {
                if fatal(&e) {
                    return Err(e);
                }
            }
        }
        let mut ping = interval(PING);
        ping.tick().await;
        loop {
            tokio::select! {
                n = notes.recv() => match n {
                    Some(v) => self.on_note(&v, ready)?,
                    None => return Err(Error::Closed),
                },
                c = cmds.recv() => match c {
                    Some(Cmd::Watch { sid, profile }) => {
                        let new = !self.watched.contains_key(&sid);
                        self.follow(sid.clone(), profile);
                        if new {
                            if let Err(e) = self.attach(rpc, ready, &sid).await {
                                if fatal(&e) { return Err(e) }
                            }
                        }
                    }
                    Some(Cmd::Attach { sid, profile, reply }) => {
                        self.follow(sid.clone(), profile);
                        let r = self.attach(rpc, ready, &sid).await;
                        let _ = reply.send(r.clone());
                        if let Err(e) = r {
                            if fatal(&e) { return Err(e) }
                        }
                    }
                    None => return Err(Error::Closed),
                },
                _ = ping.tick() => {
                    let r = rpc.call("gateway.ping", json!({}), false).await?;
                    if r.get("ok").and_then(Value::as_bool) != Some(true) { return Err(Error::Json("ping".into())) }
                    self.flush();
                }
            }
        }
    }

    /// active_list -> activate | resume -> events.since. Returns the runtime id.
    async fn attach(&mut self, rpc: &Rpc, ready: &Ready, sid: &str) -> Result<String> {
        let profile = self.watched.get(sid).cloned().flatten();
        let with = |mut p: Value| {
            if let Some(pr) = &profile {
                p["profile"] = json!(pr);
            }
            p
        };
        let live = active_list(rpc, profile.as_deref()).await?;
        let mut hits = live.iter().filter(|a| a.stored_id == sid);
        let found = hits.next();
        if hits.next().is_some() {
            return Err(Error::Json("ambiguous runtime".into()));
        }
        let res = match found {
            // The authority's resume takes no Pocket-only keys (CanonicalResumeParams).
            _ if ready.features.canonical => rpc.call("session.resume", with(json!({"session_id": found.map_or(sid, |a| a.runtime_id.as_str()), "omit_messages": true})), true).await?,
            Some(a) => {
                let mut p = json!({"session_id": a.runtime_id, "omit_messages": true});
                if ready.features.preserves_work {
                    p["preserve_work_on_disconnect"] = json!(true);
                }
                rpc.call("session.activate", with(p), true).await?
            }
            None => {
                let mut p = json!({"session_id": sid, "omit_messages": true, "inline_images": false});
                if ready.features.preserves_work {
                    p["preserve_work_on_disconnect"] = json!(true);
                }
                if ready.features.observe_only {
                    p["observe_only"] = json!(true);
                }
                rpc.call("session.resume", with(p), true).await?
            }
        };
        let runtime = res.get("session_id").and_then(Value::as_str).filter(|r| !r.trim().is_empty()).ok_or_else(|| Error::Json("no runtime id".into()))?.to_owned();
        if let Some(g) = res.get("execution_generation").and_then(Value::as_u64) {
            self.gens.lock().unwrap().insert(sid.to_owned(), g);
        }
        // Canonical snapshot: prompts still open in this room (approval / clarify) are shown like live ones.
        for pr in res.get("prompts").and_then(Value::as_array).into_iter().flatten().take(32) {
            self.prompt(sid, pr);
        }
        if res.get("session_key").and_then(Value::as_str).is_some_and(|k| k != sid) {
            return Err(Error::Json("room mismatch".into()));
        }
        // Watermark is only valid under the same gateway process (epoch).
        let known = self.marks.get(sid).filter(|m| m.epoch == ready.epoch).map(|m| m.seq);
        let since = rpc.call("session.events.since", with(json!({"session_id": runtime, "last_seen": known.unwrap_or(0)})), false).await?;
        if since.get("epoch").and_then(Value::as_str) != Some(ready.epoch.as_str()) {
            return Err(Error::Closed); // gateway restarted under us: reconnect for a fresh ready
        }
        let latest = since.get("latest_seq").and_then(Value::as_u64).ok_or_else(|| Error::Json("latest_seq".into()))?;
        let truncated = since.get("truncated").and_then(Value::as_bool).unwrap_or(true);
        self.set_mark(sid, &ready.epoch, known.unwrap_or(0));
        if known.is_some() {
            for p in since.get("events").and_then(Value::as_array).into_iter().flatten() {
                self.deliver(sid, p, &ready.epoch);
            }
        }
        let last = self.marks.get(sid).map_or(0, |m| m.seq).max(latest);
        self.set_mark(sid, &ready.epoch, last);
        self.runtimes.lock().unwrap().insert(sid.to_owned(), runtime.clone());
        for r in since.get("open_requests").and_then(Value::as_array).into_iter().flatten().take(32) {
            self.server_request(r, Some(sid));
        }
        if known.is_none() || truncated {
            let _ = self.ev.send(Event::Resync { session_id: sid.to_owned() });
        }
        self.flush();
        Ok(runtime)
    }

    fn set_mark(&mut self, sid: &str, epoch: &str, seq: u64) {
        let m = Mark { epoch: epoch.to_owned(), seq };
        if self.marks.get(sid) != Some(&m) {
            self.marks.insert(sid.to_owned(), m);
            self.dirty = true;
        }
    }

    fn flush(&mut self) {
        if std::mem::take(&mut self.dirty) {
            (self.sink)(&self.marks); // ponytail: sync write of a tiny file from the owner task
        }
    }

    /// A canonical pending prompt (`CanonicalPendingPrompt`) from a resume snapshot, shown once per socket like a live
    /// `approval.request` / `clarify.request` event (`data.payload` = the prompt).
    fn prompt(&mut self, sid: &str, pr: &Value) {
        let (Some(kind), Some(id)) = (pr.get("kind").and_then(Value::as_str), pr.get("prompt_id").and_then(Value::as_str)) else { return };
        if !matches!(kind, "approval" | "clarify") || !self.seen_requests.insert(id.to_owned()) {
            return;
        }
        let _ = self.ev.send(Event::Gateway { session_id: sid.to_owned(), seq: None, kind: format!("{kind}.request"), data: json!({"payload": pr}) });
    }

    /// Runtime id -> stored room id.
    fn stored_of(&self, runtime: &str) -> Option<String> {
        self.runtimes.lock().unwrap().iter().find(|(_, r)| *r == runtime).map(|(s, _)| s.clone())
    }

    /// A server->client `approval` / `clarify` request frame `{id, method, params}` (live, or replayed from `open_requests`).
    /// Shown once per id and socket as `Gateway { kind: "approval.request" | "clarify.request" }`; `data` is `{id, ...params}`.
    /// `room`: the stored room when the frame comes from that room's replay (its params may not repeat the session id).
    fn server_request(&mut self, frame: &Value, room: Option<&str>) {
        let (Some(id), Some(method), Some(params)) = (frame.get("id").and_then(Value::as_str), frame.get("method").and_then(Value::as_str), frame.get("params")) else { return };
        if !matches!(method, "approval" | "clarify") || self.seen_requests.contains(id) {
            return;
        }
        let Some(sid) = room.map(str::to_owned).or_else(|| params.get("session_id").and_then(Value::as_str).and_then(|rt| self.stored_of(rt))) else { return };
        if self.seen_requests.len() > 256 {
            self.seen_requests.clear(); // ponytail: bounded memory; a replayed old id may show once more
        }
        self.seen_requests.insert(id.to_owned());
        let mut data = params.clone();
        data["id"] = json!(id);
        let _ = self.ev.send(Event::Gateway { session_id: sid, seq: None, kind: format!("{method}.request"), data });
    }

    fn on_note(&mut self, note: &Value, ready: &Ready) -> Result<()> {
        if note.get("id").is_some() && matches!(note.get("method").and_then(Value::as_str), Some("approval" | "clarify")) {
            self.server_request(note, None);
            return Ok(());
        }
        if note.get("method").and_then(Value::as_str) != Some("event") {
            return Ok(());
        }
        let Some(p) = note.get("params") else { return Ok(()) };
        if let Some(r) = parse_ready(note) {
            // A second ready on one socket must agree with the first.
            return if r?.epoch == ready.epoch { Ok(()) } else { Err(Error::Closed) };
        }
        let Some(rt) = p.get("session_id").and_then(Value::as_str) else { return Ok(()) };
        let stored = self.runtimes.lock().unwrap().iter().find(|(_, r)| *r == rt).map(|(s, _)| s.clone());
        if let Some(sid) = stored {
            self.deliver(&sid, p, &ready.epoch);
        }
        Ok(())
    }

    /// Drop events at or below the watermark (replay overlaps live delivery); report gaps.
    fn deliver(&mut self, sid: &str, p: &Value, epoch: &str) {
        let Some(kind) = p.get("type").and_then(Value::as_str) else { return };
        if let Some(g) = p.get("execution_generation").and_then(Value::as_u64) {
            let mut gens = self.gens.lock().unwrap();
            let e = gens.entry(sid.to_owned()).or_default();
            *e = (*e).max(g);
        }
        if matches!(kind, "approval.request" | "clarify.request") {
            if let Some(id) = p.get("payload").and_then(|x| x.get("prompt_id")).and_then(Value::as_str) {
                self.seen_requests.insert(id.to_owned()); // a later snapshot of the same prompt must not show it twice
            }
        }
        let seq = p.get("seq").and_then(Value::as_u64).filter(|s| *s >= 1);
        if let Some(s) = seq {
            let last = self.marks.get(sid).filter(|m| m.epoch == epoch).map_or(0, |m| m.seq);
            if s <= last {
                return;
            }
            if last > 0 && s != last + 1 {
                let _ = self.ev.send(Event::Resync { session_id: sid.to_owned() });
            }
            self.set_mark(sid, epoch, s);
        }
        let _ = self.ev.send(Event::Gateway { session_id: sid.to_owned(), seq, kind: kind.to_owned(), data: p.clone() });
        if kind == "message.complete" {
            self.flush();
        }
    }
}

/// One live runtime session (`session.active_list` row).
#[derive(Debug, Clone, PartialEq)]
pub struct Active {
    pub runtime_id: String,
    /// The stored room id (`session_key`).
    pub stored_id: String,
    pub last_active: Option<f64>,
    pub preview: String,
    pub current: bool,
    /// `idle`, `starting`, `waiting`, `working`, `streaming`, `resuming` (as the gateway words it).
    pub status: String,
    pub current_tool: Option<String>,
}

/// `session.active_list {profile}` -> `{sessions:[{id, session_key, ...}]}`.
pub async fn active_list(rpc: &Rpc, profile: Option<&str>) -> Result<Vec<Active>> {
    let params = profile.map_or_else(|| json!({}), |p| json!({"profile": p}));
    let r = rpc.call("session.active_list", params, false).await?;
    let rows = r.get("sessions").and_then(Value::as_array).filter(|a| a.len() <= 512).ok_or_else(|| Error::Json("active_list".into()))?;
    rows.iter()
        .map(|row| {
            let s = |k: &str| row.get(k).and_then(Value::as_str).filter(|v| !v.trim().is_empty()).map(str::to_owned);
            Ok(Active {
                runtime_id: s("id").ok_or_else(|| Error::Json("active row".into()))?,
                stored_id: s("session_key").ok_or_else(|| Error::Json("active row".into()))?,
                last_active: row.get("last_active").and_then(Value::as_f64),
                preview: row.get("preview").and_then(Value::as_str).unwrap_or("").to_owned(),
                current: row.get("current").and_then(Value::as_bool) == Some(true),
                status: s("status").unwrap_or_default(),
                current_tool: s("current_tool"),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn owner() -> (Owner, mpsc::UnboundedReceiver<Event>) {
        let (ev, rx) = mpsc::unbounded_channel();
        (Owner { watched: BTreeMap::new(), runtimes: Default::default(), gens: Default::default(), marks: Seqs::new(), sink: Arc::new(|_| {}), dirty: false, ev, seen_requests: Default::default() }, rx)
    }
    #[test]
    fn backoff_is_capped_jittered_and_grows() {
        assert_eq!(backoff(1, 0.0), Duration::from_millis(250));
        assert_eq!(backoff(1, 1.0), Duration::from_millis(500));
        assert!(backoff(3, 0.5) > backoff(2, 0.5));
        assert_eq!(backoff(99, 1.0), CAP);
        assert!(backoff(99, 0.0) >= CAP / 2);
    }
    #[test]
    fn dedupes_by_seq_and_flags_gaps() {
        let (mut o, mut rx) = owner();
        let e = |s: u64| json!({"type": "k", "seq": s});
        for s in [2, 2, 1, 3, 5] {
            o.deliver("a", &e(s), "ep");
        }
        let (mut seqs, mut resyncs) = (vec![], 0);
        while let Ok(ev) = rx.try_recv() {
            match ev {
                Event::Gateway { seq, session_id, .. } => {
                    assert_eq!(session_id, "a");
                    seqs.push(seq.unwrap())
                }
                Event::Resync { .. } => resyncs += 1,
                _ => {}
            }
        }
        assert_eq!(seqs, [2, 3, 5]);
        assert_eq!(resyncs, 1, "only the 3 -> 5 jump is a gap");
        // new epoch: the old watermark does not apply
        o.deliver("a", &e(1), "ep2");
        assert!(matches!(rx.try_recv(), Ok(Event::Gateway { seq: Some(1), .. })));
    }
    #[test]
    fn ready_and_features() {
        let n = json!({"method": "event", "params": {"type": "gateway.ready", "payload": {"replay_epoch": "e1", "features": {
            "session_observe_only": true, "scoped_work": {"version": 1, "read_only": true}, "request_bound_files": {"version": 2}}}}});
        let r = parse_ready(&n).unwrap().unwrap();
        assert_eq!(r.epoch, "e1");
        assert_eq!(r.features, Features { observe_only: true, files: true, work: true, ..Default::default() });
        assert!(parse_ready(&json!({"method": "event", "params": {"type": "gateway.ready", "payload": {}}})).unwrap().is_err());
        assert!(parse_ready(&json!({"method": "event", "params": {"type": "message.start"}})).is_none());
    }
}
