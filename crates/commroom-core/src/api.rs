//! Public facade: reads over HTTP, prompts and room attach over the live channel.
use crate::error::{Error, Result};
use crate::http::Http;
use crate::live::{self, Active, Event, Live, SeqSink, TokenFn};
use crate::rpc::{MAX_FRAME, PROMPT_SLACK};
use crate::signin::{self, Grant};
use crate::store::Seqs;
use crate::tls::TlsConfig;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;
use url::Url;

#[derive(Debug, Clone, PartialEq)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    /// Readable role label (never the raw profile id).
    pub role: String,
    /// Seconds since epoch when the gateway sent a number.
    pub updated_at: Option<f64>,
    /// Pocket project of the room (`pocket_context=true`); `None` = no project or unknown.
    pub project_id: Option<String>,
    /// False when the gateway did not (or could not) say which project the room belongs to.
    pub context_known: bool,
    pub pinned: bool,
    pub archived: bool,
    /// Hidden by the user (B10); the gateway list still returns these rows.
    pub hidden: bool,
    /// Activity newer than the gateway's read marker (`unread` flag, else `last_read_at` < `last_active`).
    pub unread: bool,
    /// Raw routing key for gateway calls. Crate-private on purpose: never shown, never logged.
    pub(crate) profile: Option<String>,
}

impl SessionSummary {
    /// Query (`profile=…`, already encoded) that routes a REST call to this room's bot; empty for the default bot.
    /// For request paths only: never show or log it.
    pub fn route_query(&self) -> String {
        self.profile.as_deref().map(|p| format!("profile={}", url::form_urlencoded::byte_serialize(p.as_bytes()).collect::<String>())).unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub id: Option<String>,
    /// `user`, `assistant` or `tool` (other roles are not shown).
    pub role: String,
    pub text: String,
    pub at: Option<f64>,
    /// The model's thinking for this reply (`reasoning` / `reasoning_content`), when the gateway kept it.
    pub reasoning: Option<String>,
    /// Tool rows: the tool that produced the text (`tool_name`).
    pub tool_name: Option<String>,
    /// Assistant rows: names of the tools it called (`tool_calls[].function.name`).
    pub tool_calls: Vec<String>,
}

/// Answer of `prompt.submit`.
#[derive(Debug, Clone, PartialEq)]
pub struct Submitted {
    /// Held behind a running turn (`status: queued`) instead of started (`streaming`).
    pub queued: bool,
    pub user_row_id: Option<u64>,
}

/// "hermes-dev_ops" -> "Hermes Dev Ops". Unknown/empty -> "General". UI may override with its own table.
pub fn role_label(profile: &str) -> String {
    let words: Vec<String> = profile
        .split(|c: char| c == '-' || c == '_' || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .map(|w| w[..1].to_uppercase() + &w[1..])
        .collect();
    if words.is_empty() { "General".into() } else { words.join(" ") }
}

pub(crate) fn s<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| v.get(*k).and_then(Value::as_str))
}
pub(crate) fn n(v: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|k| v.get(*k).and_then(Value::as_f64))
}

/// SQLite flags arrive as `true` or `1`.
fn truthy(v: &Value) -> bool {
    v.as_bool().unwrap_or_else(|| v.as_i64().is_some_and(|i| i != 0))
}

pub(crate) fn summary(v: &Value) -> Option<SessionSummary> {
    let title = s(v, &["title", "name"]).filter(|t| !t.trim().is_empty()).unwrap_or("Untitled");
    let profile = s(v, &["profile", "profile_id"]).filter(|p| !p.is_empty());
    // Pocket's rule: known unless the gateway says otherwise, and a `project_id` key must be present.
    let project = v.get("project_id");
    let known = v.get("pocket_context_known").and_then(Value::as_bool) != Some(false) && project.is_some();
    Some(SessionSummary {
        id: s(v, &["id", "session_id"])?.to_owned(),
        title: title.to_owned(),
        role: role_label(profile.unwrap_or("")),
        updated_at: n(v, &["last_active", "updated_at", "started_at"]),
        project_id: project.and_then(Value::as_str).filter(|p| !p.trim().is_empty()).map(str::to_owned),
        context_known: known,
        pinned: v.get("pinned").is_some_and(truthy),
        archived: v.get("archived").is_some_and(truthy),
        hidden: v.get("hidden").is_some_and(truthy),
        unread: match (v.get("unread").and_then(Value::as_bool), n(v, &["last_read_at"]), n(v, &["last_active"])) {
            (Some(u), _, _) => u,
            (None, Some(read), Some(active)) => active > read,
            _ => false,
        },
        profile: profile.map(str::to_owned),
    })
}

/// Text of a message: `display_content` (what the user saw) before `content`; a string, or a list of
/// blocks of which only `type == "text"` is shown (anything else becomes a placeholder).
fn content_text(v: &Value) -> String {
    let c = v.get("display_content").filter(|c| !c.is_null()).or_else(|| v.get("content"));
    match c {
        Some(Value::String(t)) => t.clone(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|b| match (b.get("type").and_then(Value::as_str), b.get("text").and_then(Value::as_str)) {
                (Some("text"), Some(t)) => t,
                _ => "[attachment]",
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Some(Value::Null) | None => String::new(),
        _ => "[unsupported content]".into(),
    }
}

/// Only user/assistant/tool rows that are not `display_kind == "hidden"` are shown.
pub(crate) fn message(v: &Value) -> Option<Message> {
    let role = s(v, &["role"]).filter(|r| matches!(*r, "user" | "assistant" | "tool"))?;
    if s(v, &["display_kind"]) == Some("hidden") {
        return None;
    }
    let id = match v.get("id") {
        Some(Value::String(i)) => Some(i.clone()),
        Some(Value::Number(i)) => Some(i.to_string()),
        _ => None,
    };
    let reasoning = ["reasoning", "reasoning_content"].iter().find_map(|k| v.get(*k).and_then(Value::as_str)).map(str::trim).filter(|r| !r.is_empty()).map(str::to_owned);
    let tool_calls = v.get("tool_calls").and_then(Value::as_array).into_iter().flatten()
        .filter_map(|c| c.get("function").and_then(|f| f.get("name")).or_else(|| c.get("name")).and_then(Value::as_str).map(str::to_owned)).take(32).collect();
    Some(Message { id, role: role.to_owned(), text: content_text(v), at: n(v, &["timestamp", "created_at"]), reasoning, tool_name: s(v, &["tool_name"]).map(str::to_owned), tool_calls })
}

/// `/api/sessions/<id>/messages` with the id percent-encoded as one segment.
pub(crate) fn path(parts: &[&str], query: &[(&str, &str)]) -> String {
    let mut u = Url::parse("http://x").expect("static");
    u.path_segments_mut().expect("base").extend(parts);
    if !query.is_empty() {
        u.query_pairs_mut().extend_pairs(query);
    }
    u[url::Position::BeforePath..].to_owned()
}


/// Same-origin client. Cheap to clone (shared state); all methods take `&self`.
#[derive(Clone)]
pub struct Client(pub(crate) Arc<Inner>);

/// Called with the new grant after every refresh (persist it).
pub type GrantHook = Arc<dyn Fn(&Grant) + Send + Sync>;

pub(crate) struct Inner {
    pub(crate) http: Http,
    grant: Mutex<Grant>,
    refreshing: tokio::sync::Mutex<()>,
    hook: Mutex<Option<GrantHook>>,
    live: Mutex<Option<Arc<Live>>>,
}

impl Client {
    pub fn new(origin: &str, grant: Grant) -> Result<Self> {
        Self::with_tls(origin, grant, &TlsConfig::default())
    }

    /// Like `new`, trusting the extra CA of `tls` as well (REST and live socket).
    pub fn with_tls(origin: &str, grant: Grant, tls: &TlsConfig) -> Result<Self> {
        Ok(Self::build(Http::with_tls(origin, tls)?, grant))
    }

    fn build(http: Http, grant: Grant) -> Self {
        Client(Arc::new(Inner { http, grant: Mutex::new(grant), refreshing: Default::default(), hook: Default::default(), live: Default::default() }))
    }

    /// Interactive sign-in; `open` gets the URL to show in the system browser.
    pub async fn sign_in(origin: &str, open: impl FnOnce(Url), wait: Duration) -> Result<Self> {
        Self::sign_in_with_tls(origin, open, wait, &TlsConfig::default()).await
    }

    pub async fn sign_in_with_tls(origin: &str, open: impl FnOnce(Url), wait: Duration, tls: &TlsConfig) -> Result<Self> {
        let http = Http::with_tls(origin, tls)?;
        let g = signin::sign_in(&http, open, wait).await?;
        Ok(Self::build(http, g))
    }

    /// Device pairing with a one-time code minted on the gateway host.
    pub async fn redeem_with_tls(origin: &str, code: &str, client_name: &str, tls: &TlsConfig) -> Result<Self> {
        let http = Http::with_tls(origin, tls)?;
        let g = signin::redeem(&http, code, client_name).await?;
        Ok(Self::build(http, g))
    }

    /// Persist hook for refreshed grants (also persist `grant()` after `sign_in`).
    pub fn on_grant(&self, hook: GrantHook) {
        *self.0.hook.lock().unwrap() = Some(hook);
    }

    /// Current grant, for the caller to persist (after sign-in and after any refresh).
    pub fn grant(&self) -> Grant {
        self.0.grant.lock().unwrap().clone()
    }

    pub(crate) fn token(&self) -> String {
        self.0.grant.lock().unwrap().access_token.clone()
    }

    /// Refresh unless another task already did since `used` was current.
    pub(crate) async fn refresh_if_stale(&self, used: &str) -> Result<()> {
        let _gate = self.0.refreshing.lock().await;
        if self.token() != used {
            return Ok(());
        }
        let g = signin::refresh(&self.0.http, &self.grant()).await?;
        *self.0.grant.lock().unwrap() = g.clone();
        if let Some(h) = self.0.hook.lock().unwrap().clone() {
            h(&g);
        }
        Ok(())
    }

    pub async fn refresh(&self) -> Result<()> {
        let t = self.token();
        self.refresh_if_stale(&t).await
    }

    /// Proactive refresh: before a request, when the access token is expired or about to be.
    pub async fn ensure_fresh(&self) -> Result<()> {
        if self.grant().stale() {
            self.refresh().await?;
        }
        Ok(())
    }

    /// Reads are safe to retry: refresh ahead of expiry; on 401 refresh once and repeat.
    pub(crate) async fn get(&self, path: &str) -> Result<Value> {
        self.ensure_fresh().await?;
        let t = self.token();
        match self.0.http.get(path, Some(&t)).await {
            Err(Error::Status { status: 401, .. }) => {
                self.refresh_if_stale(&t).await?;
                self.0.http.get(path, Some(&self.token())).await
            }
            r => r,
        }
    }

    pub async fn sessions(&self, profile: Option<&str>, limit: u32) -> Result<Vec<SessionSummary>> {
        self.sessions_page(profile, limit, 0, "exclude").await
    }

    /// One page of the room list. `archived`: `exclude`, `only` or `include`. `offset` counts rows already
    /// loaded; the page is the last one when it holds fewer than `limit` rows.
    pub async fn sessions_page(&self, profile: Option<&str>, limit: u32, offset: u32, archived: &str) -> Result<Vec<SessionSummary>> {
        let lim = limit.clamp(1, 100).to_string(); // the gateway refuses more than 100
        let off = offset.to_string();
        let mut q = vec![("limit", lim.as_str()), ("offset", off.as_str()), ("order", "recent"), ("archived", archived), ("pocket_context", "true")];
        if let Some(p) = profile {
            q.push(("profile", p));
        }
        let v = self.get(&path(&["api", "sessions"], &q)).await?;
        if v.get("storage").and_then(Value::as_object).is_some_and(|m| m.values().any(|s| s == "corrupt")) {
            return Err(Error::Status { status: 503, code: Some("corrupt_store".into()) });
        }
        let rows = v.get("sessions").and_then(Value::as_array).ok_or_else(|| Error::Json("no sessions".into()))?;
        Ok(rows.iter().filter_map(summary).collect())
    }

    pub async fn session(&self, id: &str, profile: Option<&str>) -> Result<SessionSummary> {
        let mut q = vec![("pocket_context", "true")];
        if let Some(p) = profile {
            q.push(("profile", p));
        }
        let v = self.get(&path(&["api", "sessions", id], &q)).await?;
        summary(&v).ok_or_else(|| Error::Json("session without id".into()))
    }

    /// Latest page (up to 100 rows) in reading order.
    pub async fn messages(&self, id: &str, profile: Option<&str>) -> Result<Vec<Message>> {
        let mut q = vec![("limit", "100"), ("order", "latest"), ("inline_images", "false")];
        if let Some(p) = profile {
            q.push(("profile", p));
        }
        let v = self.get(&path(&["api", "sessions", id, "messages"], &q)).await?;
        let rows = v.get("messages").and_then(Value::as_array).ok_or_else(|| Error::Json("no messages".into()))?;
        Ok(rows.iter().filter_map(message).collect())
    }

    /// Token provider for the live task: proactive refresh, and refresh after a refused ticket.
    fn token_fn(&self) -> TokenFn {
        let c = self.clone();
        Arc::new(move |refused: Option<String>| {
            let c = c.clone();
            Box::pin(async move {
                match refused {
                    Some(bad) => c.refresh_if_stale(&bad).await?,
                    None => c.ensure_fresh().await?,
                }
                Ok(c.token())
            })
        })
    }

    /// Start (or restart) the single live connection, without persisted watermarks.
    pub fn start_live(&self) -> UnboundedReceiver<Event> {
        self.start_live_with(Seqs::new(), Arc::new(|_| {}))
    }

    /// Start (or restart) the single live connection. `marks` are the persisted watermarks, `sink`
    /// receives the updated set. Dropping the previous connection aborts its task.
    pub fn start_live_with(&self, marks: Seqs, sink: SeqSink) -> UnboundedReceiver<Event> {
        let (l, events) = Live::start(self.0.http.clone(), self.token_fn(), marks, sink);
        *self.0.live.lock().unwrap() = Some(Arc::new(l));
        events
    }

    pub fn stop_live(&self) {
        *self.0.live.lock().unwrap() = None;
    }

    pub(crate) fn live(&self) -> Result<Arc<Live>> {
        self.0.live.lock().unwrap().clone().ok_or(Error::Closed)
    }

    /// Follow a room (attached now if connected, and after every reconnect).
    pub fn watch(&self, id: &str, profile: Option<&str>) {
        if let Ok(l) = self.live() {
            l.watch(id, profile);
        }
    }

    /// `session.active_list` for a profile: the runtimes alive on the gateway.
    pub async fn active_list(&self, profile: Option<&str>) -> Result<Vec<Active>> {
        live::active_list(&self.live()?.conn()?.rpc, profile).await
    }

    /// Attach a room (`session.activate` if a runtime is live, else `session.resume`); returns the
    /// runtime id. Events for the room arrive on the live stream afterwards.
    pub async fn attach(&self, id: &str, profile: Option<&str>) -> Result<String> {
        self.live()?.attach(id, profile).await
    }

    /// Single attempt. `Err(UnknownOutcome)`: re-read `messages()` before sending again.
    /// `Err(Rpc{4090|4124})` = refused before anything was queued; any other `Rpc` error is treated as
    /// unknown (the gateway may have stored the prompt first), as Pocket does.
    pub async fn prompt_submit(&self, id: &str, profile: Option<&str>, text: &str) -> Result<Submitted> {
        let live = self.live()?;
        let runtime = live.attach(id, profile).await?;
        let mut params = json!({"session_id": runtime, "text": text, "queued": true});
        if let Some(p) = profile {
            params["profile"] = json!(p);
        }
        if json!({"method": "prompt.submit", "params": params}).to_string().len() > MAX_FRAME - PROMPT_SLACK {
            return Err(Error::TooLarge);
        }
        let r = match live.conn()?.rpc.call("prompt.submit", params, true).await {
            Err(Error::Rpc { code, .. }) if code != 4090 && code != 4124 => return Err(Error::UnknownOutcome),
            r => r?,
        };
        let queued = match r.get("status").and_then(Value::as_str) {
            Some("streaming") => false,
            Some("queued") => true,
            _ => return Err(Error::UnknownOutcome),
        };
        Ok(Submitted { queued, user_row_id: r.get("user_row_id").and_then(Value::as_u64).filter(|i| *i > 0) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn labels_and_parsing() {
        assert_eq!(role_label("hermes-dev_ops"), "Hermes Dev Ops");
        assert_eq!(role_label(""), "General");
        let v = json!({"session_id":"s1","title":" ","profile":"code-review","project_id":"p9"});
        let s = summary(&v).unwrap();
        assert_eq!((s.title.as_str(), s.role.as_str(), s.project_id.as_deref(), s.context_known), ("Untitled", "Code Review", Some("p9"), true));
        assert!(summary(&json!({"title":"x"})).is_none());
        let unknown = summary(&json!({"id":"a","pocket_context_known":false,"project_id":null})).unwrap();
        assert!(!unknown.context_known && unknown.project_id.is_none());
        assert!(!summary(&json!({"id":"a"})).unwrap().context_known, "no project_id key = unknown");
        assert!(summary(&json!({"id":"a","hidden":true})).unwrap().hidden, "B10: hidden rows are flagged");
        let m = message(&json!({"id":7,"role":"assistant","content":[{"type":"text","text":"a"},{"type":"image"},{"type":"text","text":"b"}]})).unwrap();
        assert_eq!((m.id.as_deref(), m.text.as_str()), (Some("7"), "a\n[attachment]\nb"));
        let d = message(&json!({"role":"user","display_content":"shown","content":"raw"})).unwrap();
        assert_eq!(d.text, "shown");
        let f = message(&json!({"role":"user","display_content":null,"content":"raw"})).unwrap();
        assert_eq!(f.text, "raw");
        assert!(message(&json!({"role":"system","content":"x"})).is_none());
        assert!(message(&json!({"role":"user","content":"x","display_kind":"hidden"})).is_none());
    }
    #[test]
    fn path_encodes_segments() {
        assert_eq!(path(&["api", "sessions", "a/b c"], &[("limit", "5")]), "/api/sessions/a%2Fb%20c?limit=5");
    }
}
