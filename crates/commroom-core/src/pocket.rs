//! `pocket.*` reads and the file-bundle prompt, exactly as the Pocket client uses them
//! (client sources: `src/work/*`, `src/results/*`, `src/services/filePromptDelivery.ts`).
//! Every call needs the capability advertised in `gateway.ready.features`; otherwise `Error::Unsupported`.
//! Uploading and sealing a bundle (`pocket.files.*`) lives in `files.rs`.
//! ponytail: replies are checked for the room envelope and the fields we read, not for exact key sets.
use crate::api::{Client, SessionSummary};
use crate::error::{Error, Result};
use crate::live::Conn;
use crate::rpc::{MAX_FRAME, PROMPT_SLACK};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use std::time::Duration;

/// Pocket `TRANSFER_LIMITS`: prompt bytes and the submit timeout.
pub const PROMPT_BYTES: usize = 921_600;
pub const SUBMIT_TIMEOUT: Duration = Duration::from_millis(300_000);
/// Pocket `RESULT_LIMITS.chunk_bytes`.
pub const CHUNK_BYTES: u64 = 262_144;

pub(crate) fn bad<T>() -> Result<T> {
    Err(Error::Json("unexpected pocket reply".into()))
}
fn string(v: &Value, k: &str) -> Result<String> {
    match v.get(k).and_then(Value::as_str) {
        Some(s) if !s.is_empty() => Ok(s.to_owned()),
        _ => bad(),
    }
}
fn opt_string(v: &Value, k: &str) -> Result<Option<String>> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.clone())),
        _ => bad(),
    }
}
fn uint(v: &Value, k: &str) -> Result<u64> {
    v.get(k).and_then(Value::as_u64).map_or_else(bad, Ok)
}
fn flag(v: &Value, k: &str) -> Result<bool> {
    v.get(k).and_then(Value::as_bool).map_or_else(bad, Ok)
}
fn array<'a>(v: &'a Value, k: &str, max: usize) -> Result<&'a Vec<Value>> {
    v.get(k).and_then(Value::as_array).filter(|a| a.len() <= max).map_or_else(bad, Ok)
}
fn time(v: &Value, k: &str) -> Result<Option<f64>> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(x) => x.as_f64().filter(|t| *t >= 0.0).map(Some).map_or_else(bad, Ok),
    }
}

/// Which room a call is about, as the gateway wants it named.
pub(crate) struct Scope {
    pub runtime: String,
    pub stored: String,
    pub profile: String,
    pub project: Option<String>,
}

impl Scope {
    pub(crate) fn params(&self, extra: Value) -> Value {
        let mut p = json!({"session_id": self.runtime, "stored_session_id": self.stored, "profile": self.profile, "project_id": self.project});
        if let (Some(m), Some(e)) = (p.as_object_mut(), extra.as_object()) {
            m.extend(e.clone());
        }
        p
    }

    /// The reply must name the same room (Pocket `envelope`).
    pub(crate) fn check(&self, v: &Value) -> Result<()> {
        let same_project = match (v.get("project_id"), &self.project) {
            (Some(Value::Null), None) => true,
            (Some(Value::String(a)), Some(b)) => a == b,
            _ => false,
        };
        if v.get("profile").and_then(Value::as_str) == Some(&self.profile) && v.get("stored_session_id").and_then(Value::as_str) == Some(&self.stored) && same_project {
            Ok(())
        } else {
            bad()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    pub text: String,
    pub truncated: bool,
}

fn text(t: &Value, k: &str, tr: &str) -> Result<Text> {
    Ok(Text { text: t.get(k).and_then(Value::as_str).map(str::to_owned).map_or_else(bad, Ok)?, truncated: flag(t, tr)? })
}

// ---- work -----------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct WorkRef {
    pub source_row_id: u64,
    /// Address for `work_get`.
    pub source_message_uid: String,
    pub origin_session_id: String,
    pub board: String,
    pub task_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkPage {
    pub refs: Vec<WorkRef>,
    /// Candidates the gateway could not prove and left out.
    pub unavailable: u64,
    /// Pass as `before` for the next (older) page.
    pub next_cursor: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkRun {
    pub id: u64,
    pub status: String,
    pub outcome: Option<String>,
    pub summary: Text,
    pub started_at: Option<f64>,
    pub ended_at: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkDetail {
    pub work: WorkRef,
    pub title: Text,
    pub status: String,
    pub assignee: Option<String>,
    pub result: Text,
    pub runs: Vec<WorkRun>,
    pub has_more_runs: bool,
}

fn work_ref(v: &Value) -> Result<WorkRef> {
    if v.get("kind").and_then(Value::as_str) != Some("kanban") {
        return bad();
    }
    Ok(WorkRef { source_row_id: uint(v, "source_row_id")?, source_message_uid: string(v, "source_message_uid")?, origin_session_id: string(v, "origin_session_id")?, board: string(v, "board")?, task_id: string(v, "task_id")? })
}

fn work_page(sc: &Scope, v: &Value) -> Result<WorkPage> {
    sc.check(v)?;
    let refs = array(v, "refs", 50)?.iter().map(work_ref).collect::<Result<Vec<_>>>()?;
    Ok(WorkPage { refs, unavailable: uint(v, "unavailable")?, next_cursor: v.get("next_cursor").filter(|c| !c.is_null()).map(|c| c.as_u64().map_or_else(bad, Ok)).transpose()? })
}

fn work_detail(sc: &Scope, uid: &str, v: &Value) -> Result<WorkDetail> {
    sc.check(v)?;
    let work = work_ref(v.get("ref").map_or_else(bad, Ok)?)?;
    let task = v.get("task").map_or_else(bad, Ok)?;
    if work.source_message_uid != uid || string(task, "id")? != work.task_id {
        return bad();
    }
    let runs = array(v, "runs", 20)?
        .iter()
        .map(|r| Ok(WorkRun { id: uint(r, "id")?, status: string(r, "status")?, outcome: opt_string(r, "outcome")?, summary: text(r, "summary", "summary_truncated")?, started_at: time(r, "started_at")?, ended_at: time(r, "ended_at")? }))
        .collect::<Result<Vec<_>>>()?;
    let title = Text { text: string(task.get("title").map_or_else(bad, Ok)?, "text")?, truncated: flag(task.get("title").map_or_else(bad, Ok)?, "truncated")? };
    let result = task.get("result").map_or_else(bad, Ok)?;
    Ok(WorkDetail {
        work,
        title,
        status: string(task, "status")?,
        assignee: opt_string(task, "assignee")?,
        result: text(result, "text", "truncated")?,
        runs,
        has_more_runs: flag(v, "has_more_runs")?,
    })
}

// ---- results --------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ResultRef {
    pub artifact_id: String,
    pub source_message_uid: String,
    pub source_row_id: u64,
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub sha256: String,
    pub created_at: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResultPage {
    pub refs: Vec<ResultRef>,
    pub unavailable: u64,
    pub next_cursor: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResultChunk {
    pub offset: u64,
    pub bytes: Vec<u8>,
    pub eof: bool,
}

pub(crate) fn hex(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// A file name that is safe to show and to use as a local name: no path parts, no control or bidi characters.
pub(crate) fn name_is_safe(name: &str) -> bool {
    !(name.is_empty() || name.len() > 240 || name == "." || name == ".." || name.trim() != name || name.chars().any(|c| c == '/' || c == '\\' || ('\u{202a}'..='\u{202e}').contains(&c) || ('\u{2066}'..='\u{2069}').contains(&c) || c.is_control()))
}

pub(crate) fn result_ref(v: &Value) -> Result<ResultRef> {
    let r = ResultRef {
        artifact_id: string(v, "artifact_id")?,
        source_message_uid: string(v, "source_message_uid")?,
        source_row_id: uint(v, "source_row_id")?,
        name: string(v, "name")?,
        mime: string(v, "mime")?,
        size: uint(v, "size")?,
        sha256: string(v, "sha256")?,
        created_at: time(v, "created_at")?.map_or_else(bad, Ok)?,
    };
    // A name is shown and may become a file name: no path parts, no bidi controls.
    let evil_name = !name_is_safe(&r.name);
    if !hex(&r.artifact_id, 32) || !hex(&r.sha256, 64) || evil_name || r.size > 104_857_600 || r.mime.split('/').count() != 2 {
        return bad();
    }
    Ok(r)
}

fn result_page(sc: &Scope, v: &Value) -> Result<ResultPage> {
    sc.check(v)?;
    let refs = array(v, "refs", 50)?.iter().map(result_ref).collect::<Result<Vec<_>>>()?;
    Ok(ResultPage { refs, unavailable: uint(v, "unavailable")?, next_cursor: v.get("next_cursor").filter(|c| !c.is_null()).map(|c| c.as_u64().map_or_else(bad, Ok)).transpose()? })
}

fn result_chunk(sc: &Scope, want: &ResultRef, offset: u64, length: u64, v: &Value) -> Result<ResultChunk> {
    sc.check(v)?;
    let got = result_ref(v.get("ref").map_or_else(bad, Ok)?)?;
    let b64 = v.get("data_base64").and_then(Value::as_str).filter(|d| d.len() <= 349_528).map_or_else(bad, Ok)?;
    let bytes = B64.decode(b64).map_err(|_| Error::Json("unexpected pocket reply".into()))?;
    let eof = flag(v, "eof")?;
    // Same artifact version (the physical row id may change), the offset we asked for, the exact length.
    let same = got.artifact_id == want.artifact_id && got.sha256 == want.sha256 && got.size == want.size && got.name == want.name;
    if !same || uint(v, "offset")? != offset || bytes.len() as u64 != length.min(want.size - offset) || eof != (offset + bytes.len() as u64 == want.size) {
        return bad();
    }
    Ok(ResultChunk { offset, bytes, eof })
}

// ---- file-bundle prompt ---------------------------------------------------------------------

/// A prompt bound to a sealed file bundle.
pub struct BundlePrompt<'a> {
    pub request_id: &'a str,
    pub bundle_id: &'a str,
    pub text: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptState {
    Preparing,
    Claimed,
    Accepted,
    Queued,
    Running,
    Completed,
    Fault,
    Refused,
    Unknown,
}

impl PromptState {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "preparing" => Self::Preparing,
            "claimed" => Self::Claimed,
            "accepted" => Self::Accepted,
            "queued" => Self::Queued,
            "running" => Self::Running,
            "completed" => Self::Completed,
            "fault" => Self::Fault,
            "refused" => Self::Refused,
            "unknown" => Self::Unknown,
            _ => return None,
        })
    }
    /// The gateway holds a receipt for the user row.
    pub fn has_receipt(self) -> bool {
        matches!(self, Self::Accepted | Self::Queued | Self::Running | Self::Completed | Self::Fault)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PromptProof {
    pub state: PromptState,
    pub error: Option<String>,
    pub user_row_id: Option<u64>,
    pub final_assistant_row_id: Option<u64>,
}

const ERRORS: [&str; 13] = ["INPUT", "NOT_FOUND", "COLLISION", "STATE", "OFFSET", "SIZE", "QUOTA", "SPACE", "INTEGRITY", "STORAGE", "AUTH", "CONTEXT", "UNSUPPORTED"];

fn proof(req: &str, bundle: &str, v: &Value) -> Result<PromptProof> {
    let state = v.get("state").and_then(Value::as_str).and_then(PromptState::parse).map_or_else(bad, Ok)?;
    if string(v, "request_id")? != req || string(v, "bundle_id")? != bundle || string(v, "operation_id")? != format!("file-bundle:{bundle}") || !hex(&string(v, "prompt_sha256")?, 64) {
        return bad();
    }
    let error = opt_string(v, "error")?;
    match (state.has_receipt() || matches!(state, PromptState::Preparing | PromptState::Claimed), &error) {
        (true, None) => {}
        (false, Some(e)) if ERRORS.contains(&e.as_str()) => {}
        _ => return bad(),
    }
    let (mut user, mut fin) = (None, None);
    if state.has_receipt() {
        let r = v.get("receipt").map_or_else(bad, Ok)?;
        let u = uint(r, "user_row_id").ok().filter(|i| *i > 0).map_or_else(bad, Ok)?;
        user = Some(u);
        if state == PromptState::Completed {
            let f = uint(r, "final_assistant_row_id").ok().filter(|i| *i > 0 && *i != u).map_or_else(bad, Ok)?;
            fin = Some(f);
        }
    }
    Ok(PromptProof { state, error, user_row_id: user, final_assistant_row_id: fin })
}

// ---- Client wrappers ------------------------------------------------------------------------

impl Client {
    /// Attach the room, then name it for `pocket.*` calls.
    pub(crate) async fn scoped(&self, room: &SessionSummary) -> Result<(Conn, Scope)> {
        let live = self.live()?;
        let runtime = live.attach(&room.id, room.profile.as_deref()).await?;
        let profile = room.profile.clone().ok_or_else(|| Error::Json("room without profile".into()))?;
        Ok((live.conn()?, Scope { runtime, stored: room.id.clone(), profile, project: room.project_id.clone() }))
    }

    /// `pocket.work.list`: supervised sub-agent work referenced from the room, newest first.
    pub async fn work_list(&self, room: &SessionSummary, before: Option<u64>) -> Result<WorkPage> {
        let (conn, sc) = self.scoped(room).await?;
        if !conn.features.work {
            return Err(Error::Unsupported);
        }
        let extra = before.map_or_else(|| json!({}), |b| json!({"before": b}));
        work_page(&sc, &conn.rpc.call("pocket.work.list", sc.params(extra), false).await?)
    }

    /// `pocket.work.get` by `WorkRef::source_message_uid`.
    pub async fn work_get(&self, room: &SessionSummary, uid: &str) -> Result<WorkDetail> {
        let (conn, sc) = self.scoped(room).await?;
        if !conn.features.work {
            return Err(Error::Unsupported);
        }
        work_detail(&sc, uid, &conn.rpc.call("pocket.work.get", sc.params(json!({"source_message_uid": uid})), false).await?)
    }

    /// `pocket.results.list` (optionally only the files of one message).
    pub async fn results_list(&self, room: &SessionSummary, before: Option<u64>, message_uid: Option<&str>) -> Result<ResultPage> {
        let (conn, sc) = self.scoped(room).await?;
        if !conn.features.results {
            return Err(Error::Unsupported);
        }
        let mut extra = json!({});
        if let Some(b) = before {
            extra["before"] = json!(b);
        }
        if let Some(u) = message_uid {
            extra["source_message_uid"] = json!(u);
        }
        let page = result_page(&sc, &conn.rpc.call("pocket.results.list", sc.params(extra), false).await?)?;
        if message_uid.is_some_and(|u| page.refs.iter().any(|r| r.source_message_uid != u)) {
            return bad();
        }
        Ok(page)
    }

    /// `pocket.results.read`: one chunk (1..=262144 bytes) of a listed file.
    pub async fn results_read(&self, room: &SessionSummary, file: &ResultRef, offset: u64, length: u64) -> Result<ResultChunk> {
        if !(1..=CHUNK_BYTES).contains(&length) || offset > file.size {
            return Err(Error::Json("bad range".into()));
        }
        let (conn, sc) = self.scoped(room).await?;
        if !conn.features.results {
            return Err(Error::Unsupported);
        }
        let p = sc.params(json!({"source_message_uid": file.source_message_uid, "artifact_id": file.artifact_id, "offset": offset, "length": length}));
        result_chunk(&sc, file, offset, length, &conn.rpc.call("pocket.results.read", p, false).await?)
    }

    /// `pocket.prompt.submit` for a sealed bundle. Single attempt. Any failure after the frame was queued,
    /// an unreadable reply, or a `preparing`/`claimed`/`unknown` answer is `UnknownOutcome`: call
    /// `pocket_prompt_status` before doing anything else.
    pub async fn pocket_prompt_submit(&self, room: &SessionSummary, p: &BundlePrompt<'_>) -> Result<PromptProof> {
        if p.text.len() > PROMPT_BYTES {
            return Err(Error::TooLarge);
        }
        let (conn, sc) = self.scoped(room).await?;
        if !conn.features.files {
            return Err(Error::Unsupported);
        }
        let params = sc.params(json!({"request_id": p.request_id, "bundle_id": p.bundle_id, "text": p.text}));
        if json!({"method": "pocket.prompt.submit", "params": params}).to_string().len() > MAX_FRAME - PROMPT_SLACK {
            return Err(Error::TooLarge);
        }
        let r = match conn.rpc.call_for("pocket.prompt.submit", params, true, SUBMIT_TIMEOUT).await {
            Err(Error::Rpc { .. }) => return Err(Error::UnknownOutcome),
            r => r?,
        };
        match proof(p.request_id, p.bundle_id, &r) {
            Ok(pr) if !matches!(pr.state, PromptState::Preparing | PromptState::Claimed | PromptState::Unknown) => Ok(pr),
            _ => Err(Error::UnknownOutcome),
        }
    }

    /// `pocket.prompt.status`: what the gateway holds for this request (read-only).
    pub async fn pocket_prompt_status(&self, room: &SessionSummary, request_id: &str, bundle_id: &str) -> Result<PromptProof> {
        let (conn, sc) = self.scoped(room).await?;
        if !conn.features.files {
            return Err(Error::Unsupported);
        }
        let r = conn.rpc.call("pocket.prompt.status", sc.params(json!({"request_id": request_id, "bundle_id": bundle_id})), false).await?;
        proof(request_id, bundle_id, &r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sc() -> Scope {
        Scope { runtime: "rt".into(), stored: "s1".into(), profile: "p".into(), project: None }
    }
    #[test]
    fn envelope_must_match_room() {
        let ok = json!({"profile": "p", "stored_session_id": "s1", "project_id": null, "refs": [], "unavailable": 0, "next_cursor": null});
        assert!(work_page(&sc(), &ok).is_ok());
        for bad_env in [json!({"profile": "q"}), json!({"stored_session_id": "s2"}), json!({"project_id": "x"})] {
            let mut v = ok.clone();
            v.as_object_mut().unwrap().extend(bad_env.as_object().unwrap().clone());
            assert!(work_page(&sc(), &v).is_err());
        }
    }
    #[test]
    fn prompt_proof_rules() {
        let base = |state: &str, error: Value, receipt: Value| json!({"request_id": "r", "bundle_id": "b", "prompt_sha256": "0".repeat(64), "operation_id": "file-bundle:b", "state": state, "error": error, "receipt": receipt});
        let done = proof("r", "b", &base("completed", Value::Null, json!({"user_row_id": 4, "final_assistant_row_id": 5}))).unwrap();
        assert_eq!((done.state, done.user_row_id, done.final_assistant_row_id), (PromptState::Completed, Some(4), Some(5)));
        assert!(proof("r", "b", &base("completed", Value::Null, json!({"user_row_id": 4, "final_assistant_row_id": 4}))).is_err());
        assert!(proof("r", "other", &base("queued", Value::Null, json!({"user_row_id": 4}))).is_err());
        assert!(proof("r", "b", &base("accepted", Value::Null, Value::Null)).is_err(), "positive state needs a receipt");
        assert_eq!(proof("r", "b", &base("refused", json!("QUOTA"), Value::Null)).unwrap().error.as_deref(), Some("QUOTA"));
        assert!(proof("r", "b", &base("refused", json!("NOPE"), Value::Null)).is_err());
    }
    #[test]
    fn result_names_are_safe() {
        let r = |name: &str| json!({"artifact_id": "a".repeat(32), "source_row_id": 1, "source_message_uid": "m", "tool_call_uid": "t", "origin_session_id": "o", "profile": "p", "project_id": null,
            "name": name, "mime": "text/plain", "size": 3, "sha256": "b".repeat(64), "created_at": 1.5});
        assert!(result_ref(&r("report.txt")).is_ok());
        for n in ["../x", "a/b", "..", "a\\b", "x\u{202e}y"] {
            assert!(result_ref(&r(n)).is_err(), "{n}");
        }
    }
}
