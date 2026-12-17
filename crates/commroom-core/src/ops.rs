//! Room management and chat control: paging, search, sidebar flags, delete, new chat, interrupt, goal control.
//! REST: `hermes_cli/web_routers/sessions.py`; RPC: `tui_gateway/contracts/{sessions,config_free_tier_control}.py`.
use crate::api::{message, n, path, role_label, s, Client, Message, SessionSummary};
use crate::error::{Error, Result};
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct MessagePage {
    pub messages: Vec<Message>,
    /// Pass as `offset` to get the next older page (counts gateway rows, hidden ones included).
    pub next_offset: u32,
    pub has_more: bool,
}

/// A server search hit. Open it with `Manager::messages(id)` (`Manager::search` makes it routable).
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub id: String,
    pub title: String,
    /// Matching text (or the chat preview when the id matched).
    pub snippet: String,
    pub updated_at: Option<f64>,
    pub archived: bool,
    /// Readable role label of the bot whose store was searched (`None` when the search was not scoped to a bot).
    pub bot: Option<String>,
}

/// A chat just created by `session.create`.
#[derive(Debug, Clone, PartialEq)]
pub struct Created {
    pub stored_id: String,
    pub(crate) runtime_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WaitBarrier {
    /// `until` (a time), `session` or `pid` (another task); the target itself is not exposed.
    pub kind: String,
    pub reason: String,
    pub until_at: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GoalView {
    pub title: String,
    /// Gateway word, e.g. `active`, `paused`, `done`.
    pub status: String,
    pub turns_used: u64,
    pub max_turns: u64,
    pub subgoals: Vec<String>,
    pub paused_reason: Option<String>,
    pub last_verdict: Option<String>,
    pub last_reason: Option<String>,
    pub waiting: Option<WaitBarrier>,
    pub updated_at: Option<f64>,
}

/// Goal, loop and heartbeat state of a live room.
#[derive(Debug, Clone, PartialEq)]
pub struct Control {
    pub goal: Option<GoalView>,
    pub loop_status: Option<String>,
    pub heartbeat_status: Option<String>,
    pub revision: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoalAction {
    Pause,
    Resume,
    Clear,
    /// End the goal's waiting state (`goal.unwait`).
    Unwait,
}

impl GoalAction {
    fn wire(self) -> &'static str {
        match self {
            GoalAction::Pause => "goal.pause",
            GoalAction::Resume => "goal.resume",
            GoalAction::Clear => "goal.clear",
            GoalAction::Unwait => "goal.unwait",
        }
    }
}

fn goal(g: &Value) -> Option<GoalView> {
    let w = g.get("wait_barrier").filter(|w| w.is_object()).map(|w| WaitBarrier { kind: s(w, &["type"]).unwrap_or("").to_owned(), reason: s(w, &["reason"]).unwrap_or("").to_owned(), until_at: n(w, &["until_at"]) });
    let opt = |k: &str| s(g, &[k]).filter(|t| !t.is_empty()).map(str::to_owned);
    Some(GoalView {
        title: s(g, &["title"])?.to_owned(),
        status: s(g, &["status"]).unwrap_or("").to_owned(),
        turns_used: g.get("turns_used").and_then(Value::as_u64).unwrap_or(0),
        max_turns: g.get("max_turns").and_then(Value::as_u64).unwrap_or(0),
        subgoals: g.get("subgoals").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default(),
        paused_reason: opt("paused_reason"),
        last_verdict: opt("last_verdict"),
        last_reason: opt("last_reason"),
        waiting: w,
        updated_at: n(g, &["updated_at"]),
    })
}

fn control(r: &Value) -> Result<Control> {
    let c = r.get("control").filter(|c| c.is_object()).ok_or_else(|| Error::Json("control".into()))?;
    let status = |k: &str| c.get(k).filter(|x| x.is_object()).and_then(|x| s(x, &["status"])).map(str::to_owned);
    Ok(Control { goal: c.get("goal").filter(|g| g.is_object()).and_then(goal), loop_status: status("loop"), heartbeat_status: status("heartbeat"), revision: s(c, &["revision"]).unwrap_or("").to_owned() })
}

/// Fresh id for one mutation request (the gateway replays the receipt of a repeated id).
fn request_id() -> String {
    use rand::Rng;
    format!("{:032x}", rand::thread_rng().gen::<u128>())
}

/// A random UUIDv4 as 32 lowercase hex (the `intent_id` shape `pocket.chat.create` wants).
pub(crate) fn intent_id() -> String {
    use rand::Rng;
    let mut x = rand::thread_rng().gen::<u128>();
    x = (x & !(0xf << 76)) | (0x4 << 76); // version nibble (hex digit 13)
    x = (x & !(0x3 << 62)) | (0x2 << 62); // variant 10xx (hex digit 17 in 8..b)
    format!("{x:032x}")
}

impl Client {
    /// New chat on a Pocket account socket (`pocket_new_chat: "v2"`): `pocket.chat.create {profile_name, project_id: null,
    /// intent_id, title}` (`gateway/session_pocket_chat.py`). Titles are unique per profile: a `title_conflict` retries
    /// with another number. A lost answer is settled by `pocket.chat.receipt` with the same intent (read-only, idempotent).
    /// Returns the STORED room id and the title used.
    pub async fn pocket_new_chat(&self, profile_name: &str, title: Option<&str>) -> Result<(String, String)> {
        use rand::Rng;
        let conn = self.live()?.conn()?;
        let base = title.map(str::trim).filter(|t| !t.is_empty()).unwrap_or("New chat");
        let base: String = base.chars().filter(|c| !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}')).take(70).collect::<String>().trim().to_owned();
        for attempt in 0..4 {
            let t = if attempt == 0 && title.is_some() { base.clone() } else { format!("{base} {}", rand::thread_rng().gen_range(100..1000)) };
            let p = json!({"profile_name": profile_name, "project_id": null, "intent_id": intent_id(), "title": t});
            let r = match conn.rpc.call("pocket.chat.create", p.clone(), true).await {
                Ok(r) => r,
                Err(Error::Rpc { message, .. }) if message.contains("title_conflict") => continue,
                Err(e @ Error::Rpc { .. }) => return Err(e),
                // No answer: did it happen? Same intent, read-only receipt.
                Err(_) => self.live()?.conn()?.rpc.call("pocket.chat.receipt", p, false).await.map_err(|_| Error::UnknownOutcome)?,
            };
            return match (s(&r, &["state"]), s(&r, &["session_id"]).filter(|x| !x.is_empty())) {
                (Some("created"), Some(id)) => Ok((id.to_owned(), t)),
                _ => Err(Error::UnknownOutcome),
            };
        }
        Err(Error::Rpc { code: 4001, message: "title_conflict".into() })
    }

    /// A page of messages, newest rows first by `offset` (rows already loaded). `limit` 1..=500.
    pub async fn messages_page(&self, id: &str, profile: Option<&str>, offset: u32, limit: u32) -> Result<MessagePage> {
        let (lim, off) = (limit.clamp(1, 500), offset.to_string());
        let lim_s = lim.to_string();
        let mut q = vec![("limit", lim_s.as_str()), ("offset", off.as_str()), ("order", "latest"), ("inline_images", "false")];
        if let Some(p) = profile {
            q.push(("profile", p));
        }
        let v = self.get(&path(&["api", "sessions", id, "messages"], &q)).await?;
        let rows = v.get("messages").and_then(Value::as_array).ok_or_else(|| Error::Json("no messages".into()))?;
        Ok(MessagePage { messages: rows.iter().filter_map(message).collect(), next_offset: offset.saturating_add(rows.len() as u32), has_more: rows.len() as u32 >= lim })
    }

    /// Up to 120 rows starting at the row `row_id` (a `Message::id`).
    pub async fn messages_around(&self, id: &str, profile: Option<&str>, row_id: u64) -> Result<Vec<Message>> {
        let rid = row_id.to_string();
        let mut q = vec![("row_id", rid.as_str()), ("limit", "120")];
        if let Some(p) = profile {
            q.push(("profile", p));
        }
        let v = self.get(&path(&["api", "sessions", id, "messages", "around"], &q)).await?;
        let rows = v.get("messages").and_then(Value::as_array).ok_or_else(|| Error::Json("no messages".into()))?;
        Ok(rows.iter().filter_map(message).collect())
    }

    /// `GET /api/sessions/search?q=` (chat id first, then message text). Archived chats are always included.
    pub async fn search(&self, q: &str, limit: u32, profile: Option<&str>) -> Result<Vec<SearchHit>> {
        if q.trim().is_empty() {
            return Ok(vec![]);
        }
        let lim = limit.clamp(1, 100).to_string();
        let mut query = vec![("q", q.trim()), ("limit", lim.as_str())];
        if let Some(p) = profile {
            query.push(("profile", p));
        }
        let v = self.get(&path(&["api", "sessions", "search"], &query)).await?;
        let rows = v.get("results").and_then(Value::as_array).ok_or_else(|| Error::Json("no results".into()))?;
        Ok(rows
            .iter()
            .filter_map(|r| {
                let title = s(r, &["title"]).filter(|t| !t.trim().is_empty()).unwrap_or("Untitled");
                Some(SearchHit {
                    id: s(r, &["id", "session_id"])?.to_owned(),
                    title: title.to_owned(),
                    snippet: s(r, &["snippet", "preview"]).unwrap_or("").to_owned(),
                    updated_at: n(r, &["last_active", "session_started", "started_at"]),
                    archived: r.get("archived").and_then(Value::as_bool) == Some(true),
                    bot: profile.map(role_label),
                })
            })
            .collect())
    }

    /// Raw read for feature pages: GET `path` (with query) as JSON; refreshes on 401.
    pub async fn get_json(&self, path: &str) -> Result<Value> {
        self.get(path).await
    }

    /// Raw write for feature pages: `method` is "POST", "PUT", "PATCH" or "DELETE"; same 401/lost-connection rules
    /// as `write`. Any other method, or a body-less POST/PUT/PATCH, is refused (never turned into another verb).
    pub async fn send_json(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let m: &'static str = match (method, body.is_some()) {
            ("POST", true) => "POST", ("PUT", true) => "PUT", ("PATCH", true) => "PATCH", ("DELETE", false) => "DELETE",
            _ => return Err(Error::Unsupported),
        };
        self.write(m, path, body).await
    }

    /// Raw JSON-RPC call over the live socket. `effectful` calls are not repeated after a lost connection.
    pub async fn call(&self, method: &str, params: Value, effectful: bool) -> Result<Value> {
        self.live()?.conn()?.rpc.call(method, params, effectful).await
    }

    /// `gateway.ready` features of the current socket, as parsed flags.
    pub fn features(&self) -> Option<crate::live::Features> {
        self.live().ok()?.conn().ok().map(|c| c.features)
    }

    /// One effectful REST call: a 401 (nothing was processed) refreshes the grant once and repeats; a lost
    /// connection is `UnknownOutcome` (the caller reads state before trying again).
    async fn write(&self, method: &'static str, path: &str, body: Option<&Value>) -> Result<Value> {
        self.ensure_fresh().await?;
        for attempt in 0..2 {
            let t = self.token();
            let r = match (method, body) {
                ("PATCH", Some(b)) => self.0.http.patch(path, b, Some(&t)).await,
                ("POST", Some(b)) => self.0.http.post(path, b, Some(&t)).await,
                ("PUT", Some(b)) => self.0.http.put(path, b, Some(&t)).await,
                ("DELETE", None) => self.0.http.delete(path, Some(&t)).await,
                _ => return Err(Error::Unsupported),
            };
            match r {
                Err(Error::Status { status: 401, .. }) if attempt == 0 => self.refresh_if_stale(&t).await?,
                Err(Error::Net(_)) => return Err(Error::UnknownOutcome),
                r => return r,
            }
        }
        Err(Error::SessionExpired)
    }

    /// Revision fence the gateway wants on every sidebar change: `(runtime_revision, runtime_generation)`.
    async fn fence(&self, id: &str, profile: Option<&str>) -> Result<(u64, Option<u64>)> {
        let q: Vec<(&str, &str)> = profile.map(|p| ("profile", p)).into_iter().collect();
        let v = self.get(&path(&["api", "sessions", id, "mutation-snapshot"], &q)).await?;
        if v.get("exists").and_then(Value::as_bool) != Some(true) {
            return Err(Error::Status { status: 404, code: Some("not_found".into()) });
        }
        Ok((v.get("runtime_revision").and_then(Value::as_u64).ok_or_else(|| Error::Json("revision".into()))?, v.get("runtime_generation").and_then(Value::as_u64)))
    }

    /// Rename / pin / archive / mark unread (`patch` keys: `title`, `pinned`, `archived`, `unread`), or delete
    /// (`patch = None`). Reads the revision fence first, sends once; one fresh retry when the chat changed in between.
    pub async fn mutate(&self, id: &str, profile: Option<&str>, patch: Option<Value>) -> Result<()> {
        for attempt in 0..2 {
            let (rev, gen) = self.fence(id, profile).await?;
            let rid = request_id();
            let res = match &patch {
                Some(p) => {
                    let mut body = p.clone();
                    body["request_id"] = json!(rid);
                    body["expected_revision"] = json!(rev);
                    if let Some(g) = gen {
                        body["expected_generation"] = json!(g);
                    }
                    if let Some(pr) = profile {
                        body["profile"] = json!(pr);
                    }
                    self.write("PATCH", &path(&["api", "sessions", id], &[]), Some(&body)).await
                }
                None => {
                    let (rev_s, gen_s) = (rev.to_string(), gen.map(|g| g.to_string()));
                    let mut q = vec![("request_id", rid.as_str()), ("expected_revision", rev_s.as_str())];
                    if let Some(g) = &gen_s {
                        q.push(("expected_generation", g));
                    }
                    if let Some(pr) = profile {
                        q.push(("profile", pr));
                    }
                    self.write("DELETE", &path(&["api", "sessions", id], &q), None).await
                }
            };
            match res {
                Ok(_) => return Ok(()),
                Err(Error::Status { status: 409, code }) if attempt == 0 && code.as_deref() != Some("session_busy") => continue,
                Err(e) => return Err(e),
            }
        }
        Err(Error::Status { status: 409, code: None })
    }

    // ---- RPC --------------------------------------------------------------------------------

    /// `session.create`: a new empty live chat. Single attempt. `title` is optional.
    pub async fn create_session(&self, profile: Option<&str>, title: Option<&str>) -> Result<Created> {
        let mut p = json!({});
        if let Some(pr) = profile {
            p["profile"] = json!(pr);
        }
        if let Some(t) = title.filter(|t| !t.trim().is_empty()) {
            p["title"] = json!(t.trim());
        }
        let live = self.live()?;
        let r = live.conn()?.rpc.call("session.create", p, true).await?;
        let (Some(runtime), Some(stored)) = (s(&r, &["session_id"]).filter(|x| !x.is_empty()), s(&r, &["stored_session_id"]).filter(|x| !x.is_empty())) else {
            return Err(Error::UnknownOutcome);
        };
        live.adopt(stored, runtime, profile);
        Ok(Created { stored_id: stored.to_owned(), runtime_id: runtime.to_owned() })
    }

    /// `session.interrupt`: stop the running turn. `Ok(true)` = a turn was stopped, `Ok(false)` = nothing was running.
    pub async fn interrupt(&self, room: &SessionSummary) -> Result<bool> {
        let live = self.live()?;
        let runtime = live.attach(&room.id, room.profile.as_deref()).await?;
        if live.conn()?.features.canonical {
            // CanonicalControlParams: the generation fences a stale Stop (it must not end a newer turn).
            let g = live.generation(&room.id).ok_or(Error::Unsupported)?;
            let r = live.conn()?.rpc.call("session.interrupt", self.with_profile(json!({"session_id": runtime, "execution_generation": g}), room), true).await?;
            return r.get("execution_state").and_then(Value::as_str).map(|_| true).ok_or(Error::UnknownOutcome);
        }
        let r = live.conn()?.rpc.call("session.interrupt", self.with_profile(json!({"session_id": runtime}), room), true).await?;
        match s(&r, &["status"]) {
            Some("interrupted") => Ok(true),
            Some("not_interrupted") => Ok(false),
            _ => Err(Error::UnknownOutcome),
        }
    }

    /// `session.control.read`: goal, loop and heartbeat of a room.
    pub async fn control_read(&self, room: &SessionSummary) -> Result<Control> {
        let live = self.live()?;
        let runtime = live.attach(&room.id, room.profile.as_deref()).await?;
        control(&live.conn()?.rpc.call("session.control.read", self.with_profile(json!({"session_id": runtime}), room), false).await?)
    }

    /// `session.control` goal action; returns the state after it.
    pub async fn goal_action(&self, room: &SessionSummary, a: GoalAction) -> Result<Control> {
        let live = self.live()?;
        let runtime = live.attach(&room.id, room.profile.as_deref()).await?;
        control(&live.conn()?.rpc.call("session.control", self.with_profile(json!({"session_id": runtime, "action": a.wire()}), room), true).await?)
    }
}

/// Bot label for a role (used by `Manager::new_chat`): the cached raw profile whose readable label matches.
pub(crate) fn profile_for_role<'a>(rooms: impl Iterator<Item = &'a SessionSummary>, role: &str) -> Option<String> {
    rooms.filter(|r| r.role == role && role != role_label("")).find_map(|r| r.profile.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn control_parsing_hides_targets() {
        let c = control(&json!({"control": {"goal": {"title": "Ship it", "status": "paused", "turns_used": 3, "max_turns": 20, "subgoals": ["a"], "wait_barrier": {"type": "pid", "target": 4242, "reason": "build"}},
            "loop": null, "heartbeat": {"status": "active"}, "revision": "abc", "updated_at": 1}}))
        .unwrap();
        let g = c.goal.unwrap();
        assert_eq!((g.title.as_str(), g.turns_used, g.waiting.unwrap().kind.as_str(), c.heartbeat_status.as_deref(), c.loop_status), ("Ship it", 3, "pid", Some("active"), None));
        assert!(control(&json!({})).is_err());
    }
    #[test]
    fn request_ids_are_unique_hex() {
        let (a, b) = (request_id(), request_id());
        assert!(a != b && a.len() == 32 && a.bytes().all(|c| c.is_ascii_hexdigit()));
    }
    #[test]
    fn intent_ids_match_the_gateway_pattern() {
        for _ in 0..200 {
            let i = intent_id().into_bytes();
            // gateway/session_pocket_chat.py _INTENT: [0-9a-f]{12}4[0-9a-f]{3}[89ab][0-9a-f]{15}
            assert!(i.len() == 32 && i.iter().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c)));
            assert!(i[12] == b'4' && b"89ab".contains(&i[16]), "{}", String::from_utf8_lossy(&i));
        }
    }
}
