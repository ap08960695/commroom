//! Things the gateway asks the owner: tool approvals, clarify questions, and the owner inbox.
//!
//! Live: the gateway sends `approval` / `clarify` as server->client requests; the core shows them as
//! `Event::Gateway { kind: "approval.request" | "clarify.request" }` and `Event::typed()` parses them.
//! Answers go back as normal RPC calls (`approval.respond`, `request.answer`), so they still work after a reconnect.
use crate::api::{role_label, Client, SessionSummary};
use crate::error::{Error, Result};
use crate::live::Event;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The decision on a tool approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Allow this one command.
    Once,
    /// Allow it for the rest of this chat.
    Session,
    /// Allow it from now on.
    Always,
    Deny,
}

impl Choice {
    pub fn wire(self) -> &'static str {
        match self {
            Choice::Once => "once",
            Choice::Session => "session",
            Choice::Always => "always",
            Choice::Deny => "deny",
        }
    }
}

/// A command waiting for the owner's permission.
#[derive(Debug, Clone, PartialEq)]
pub struct ApprovalRequest {
    /// Stored room id (as in `rooms()`).
    pub room_id: String,
    /// Pass to `Manager::approve`.
    pub request_id: String,
    /// Open server request id (to match a later cancel); `None` for a row from `approvals_pending`.
    pub rpc_id: Option<String>,
    pub command: String,
    pub description: String,
    /// Offered decisions, in the gateway's words (`once`, `session`, `always`, `deny`).
    pub choices: Vec<String>,
    pub allow_session: bool,
    pub allow_permanent: bool,
    pub tool_name: Option<String>,
    /// Canonical (authority) prompt: its `execution_generation`; `request_id` is then the `prompt_id`.
    pub generation: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClarifyQuestion {
    pub qid: String,
    pub question: String,
    pub choices: Vec<String>,
    pub multi_select: bool,
}

/// Questions the bot asks the owner (1 to 5).
#[derive(Debug, Clone, PartialEq)]
pub struct ClarifyRequest {
    pub room_id: String,
    /// Pass to `Manager::answer`.
    pub rpc_id: String,
    pub questions: Vec<ClarifyQuestion>,
    /// Canonical (authority) prompt: its `execution_generation`; `rpc_id` is then the `prompt_id` (one question).
    pub generation: Option<u64>,
}

/// A live event that needs a decision, or withdraws one.
#[derive(Debug, Clone, PartialEq)]
pub enum Typed {
    Approval(ApprovalRequest),
    Clarify(ClarifyRequest),
    /// An open request ended (answered elsewhere, timed out, interrupted): drop its card.
    Cancelled { room_id: String, rpc_id: String, reason: String },
    /// Pending approvals were dropped by an interrupt or a teardown.
    ApprovalsCancelled { room_id: String, request_ids: Vec<String>, reason: String },
}

fn text(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_owned()
}
fn strings(v: &Value, k: &str) -> Vec<String> {
    v.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default()
}

fn approval(room_id: &str, rpc_id: Option<&str>, v: &Value) -> Option<ApprovalRequest> {
    let choices = strings(v, "choices");
    Some(ApprovalRequest {
        room_id: room_id.to_owned(),
        request_id: v.get("request_id").and_then(Value::as_str).filter(|r| !r.is_empty())?.to_owned(),
        rpc_id: rpc_id.map(str::to_owned),
        command: text(v, "command"),
        description: text(v, "description"),
        allow_session: v.get("allow_session").and_then(Value::as_bool).unwrap_or_else(|| choices.iter().any(|c| c == "session")),
        allow_permanent: v.get("allow_permanent").and_then(Value::as_bool).unwrap_or_else(|| choices.iter().any(|c| c == "always")),
        choices,
        tool_name: v.get("tool_name").and_then(Value::as_str).map(str::to_owned),
        generation: None,
    })
}

/// A canonical authority prompt (`CanonicalPendingPrompt`, the `payload` of an authority `*.request` event).
fn canonical(room: &str, p: &Value) -> Option<Typed> {
    let id = p.get("prompt_id").and_then(Value::as_str).filter(|r| !r.is_empty())?.to_owned();
    let generation = p.get("execution_generation").and_then(Value::as_u64);
    let choices = strings(p, "choices");
    match p.get("kind").and_then(Value::as_str)? {
        "approval" => Some(Typed::Approval(ApprovalRequest {
            room_id: room.to_owned(), rpc_id: Some(id.clone()), command: text(p, "command"), description: text(p, "description"),
            allow_session: choices.iter().any(|c| c == "session"), allow_permanent: choices.iter().any(|c| c == "always"),
            choices, tool_name: None, generation, request_id: id,
        })),
        "clarify" => Some(Typed::Clarify(ClarifyRequest {
            room_id: room.to_owned(), rpc_id: id.clone(), generation,
            questions: vec![ClarifyQuestion { qid: id, question: text(p, "question"), choices, multi_select: p.get("multi_select").and_then(Value::as_bool) == Some(true) }],
        })),
        _ => None,
    }
}

impl Event {
    /// The typed form of a gateway event that asks for (or withdraws) an owner decision.
    pub fn typed(&self) -> Option<Typed> {
        let Event::Gateway { session_id, kind, data, .. } = self else { return None };
        let room = session_id.clone();
        if let Some(p) = data.get("payload").filter(|p| p.get("prompt_id").is_some()) {
            return match kind.as_str() {
                "approval.request" | "clarify.request" => canonical(&room, p),
                // The authority withdraws a prompt with `*.settled` (answered anywhere, expired, interrupted).
                "approval.settled" | "clarify.settled" => Some(Typed::Cancelled { room_id: room, rpc_id: text(p, "prompt_id"), reason: "settled".into() }),
                _ => None,
            };
        }
        match kind.as_str() {
            "approval.request" => approval(&room, data.get("id").and_then(Value::as_str), data).map(Typed::Approval),
            "clarify.request" => {
                let questions = data
                    .get("questions")
                    .and_then(Value::as_array)?
                    .iter()
                    .filter_map(|q| {
                        Some(ClarifyQuestion {
                            qid: q.get("qid").and_then(Value::as_str)?.to_owned(),
                            question: text(q, "question"),
                            choices: strings(q, "choices"),
                            multi_select: q.get("multi_select").and_then(Value::as_bool) == Some(true),
                        })
                    })
                    .collect::<Vec<_>>();
                let rpc_id = data.get("id").and_then(Value::as_str)?.to_owned();
                (!questions.is_empty()).then_some(Typed::Clarify(ClarifyRequest { room_id: room, rpc_id, questions, generation: None }))
            }
            "request.cancel" => {
                let p = data.get("payload")?;
                Some(Typed::Cancelled { room_id: room, rpc_id: p.get("id").and_then(Value::as_str)?.to_owned(), reason: text(p, "reason") })
            }
            "approval.cancelled" => {
                let p = data.get("payload")?;
                Some(Typed::ApprovalsCancelled { room_id: room, request_ids: strings(p, "request_ids"), reason: text(p, "reason") })
            }
            _ => None,
        }
    }
}

// ---- owner inbox ----------------------------------------------------------------------------

/// One answer choice of an inbox item.
#[derive(Debug, Clone, PartialEq)]
pub struct InboxChoice {
    pub id: String,
    pub label: String,
}

/// One thing waiting for the owner, in any room of any served bot.
#[derive(Debug, Clone, PartialEq)]
pub struct InboxItem {
    /// Readable role label of the bot (never the raw profile id).
    pub bot: String,
    /// `approval` or `clarify`.
    pub kind: String,
    /// What is asked: the question, or `description: command` for an approval.
    pub summary: String,
    pub choices: Vec<InboxChoice>,
    /// A question without choices: answer with `InboxAnswer::Text`.
    pub free_text: bool,
    /// False when the gateway says this prompt cannot be answered from here.
    pub decidable: bool,
    pub created_at: Option<f64>,
    /// Routing keys and the idempotency id of this item: asking twice with the same item is at most one decision.
    pub(crate) route: InboxRoute,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum InboxRoute {
    /// `pocket.owner_inbox.*`
    Pocket { profile: String, session_id: String, project_id: Option<String>, instance_id: String, authority_epoch: u64, execution_generation: u64, prompt_id: String, question_id: Option<String>, intent: String },
    /// `owner_inbox.*` (the desktop surface)
    Desktop { profile: String, session_id: String, prompt_id: String, execution_generation: u64, authority_epoch: Option<u64>, question_id: Option<String> },
}

/// The owner's answer to an inbox item.
#[derive(Debug, Clone, PartialEq)]
pub enum InboxAnswer {
    /// One of `InboxItem::choices` (by id).
    Choice(String),
    /// Free text, for an item with `free_text`.
    Text(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Applied,
    /// The prompt had already ended (answered elsewhere, timed out) or was refused.
    Refused,
    /// The gateway cannot say yet: look at the room or call `inbox_receipt`; never answer twice blindly.
    Unknown,
}

fn opt(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).filter(|t| !t.is_empty()).map(str::to_owned)
}

fn intent() -> String {
    use rand::Rng;
    format!("{:032x}", rand::thread_rng().gen::<u128>())
}

/// `pocket.owner_inbox.list {scope:"account"}` -> rooms -> items.
fn pocket_items(v: &Value) -> Result<Vec<InboxItem>> {
    if v.get("protocol").and_then(Value::as_str) != Some("pocket-owner-inbox-account-v1") {
        return Err(Error::Json("inbox".into()));
    }
    let rooms = v.get("rooms").and_then(Value::as_array).filter(|a| a.len() <= 32).ok_or_else(|| Error::Json("inbox".into()))?;
    let mut out = vec![];
    for room in rooms {
        let (Some(profile), Some(session_id), Some(instance_id), Some(epoch)) = (opt(room, "profile_name"), opt(room, "session_id"), opt(room, "instance_id"), room.get("authority_epoch").and_then(Value::as_u64)) else { continue };
        for it in room.get("items").and_then(Value::as_array).into_iter().flatten().take(32) {
            let kind = match it.get("kind").and_then(Value::as_str) {
                Some("approval") => "approval",
                Some("clarification") => "clarify",
                _ => continue,
            };
            let choices: Vec<InboxChoice> = it.get("choices").and_then(Value::as_array).into_iter().flatten().filter_map(|c| Some(InboxChoice { id: opt(c, "id")?, label: text(c, "label") })).collect();
            let (Some(prompt_id), Some(gen)) = (opt(it, "prompt_id"), it.get("execution_generation").and_then(Value::as_u64)) else { continue };
            out.push(InboxItem {
                bot: role_label(&profile),
                kind: kind.into(),
                summary: text(it, "summary"),
                free_text: kind == "clarify" && choices.is_empty(),
                choices,
                decidable: it.get("decidable").and_then(Value::as_bool) == Some(true),
                created_at: None,
                route: InboxRoute::Pocket { profile: profile.clone(), session_id: session_id.clone(), project_id: opt(room, "project_id"), instance_id: instance_id.clone(), authority_epoch: epoch, execution_generation: gen, prompt_id, question_id: opt(it, "question_id"), intent: intent() },
            });
        }
    }
    Ok(out)
}

/// `owner_inbox.list` item (desktop surface).
fn desktop_item(v: &Value) -> Option<InboxItem> {
    let kind = opt(v, "kind").filter(|k| k == "approval" || k == "clarify")?;
    let profile = opt(v, "profile")?;
    let summary = if kind == "approval" { [opt(v, "description"), opt(v, "command")].into_iter().flatten().collect::<Vec<_>>().join(": ") } else { opt(v, "question").unwrap_or_default() };
    let choices: Vec<InboxChoice> = strings(v, "choices").into_iter().map(|c| InboxChoice { id: c.clone(), label: c }).collect();
    Some(InboxItem {
        bot: role_label(&profile),
        free_text: kind == "clarify" && choices.is_empty(),
        kind,
        summary,
        choices,
        decidable: true,
        created_at: v.get("created_at").and_then(Value::as_f64),
        route: InboxRoute::Desktop {
            profile,
            session_id: opt(v, "session_id")?,
            prompt_id: opt(v, "prompt_id")?,
            execution_generation: v.get("execution_generation").and_then(Value::as_u64)?,
            authority_epoch: v.get("authority_epoch").and_then(Value::as_u64),
            question_id: opt(v, "question_id"),
        },
    })
}

/// A JSON-RPC "method not found" or a refusal of the account's permissions.
fn missing(e: &Error) -> bool {
    matches!(e, Error::Rpc { code: -32601, .. }) || matches!(e, Error::Rpc { message, .. } if message == "permission_denied")
}

fn pocket_decision(item: &InboxItem, answer: &InboxAnswer) -> Result<Value> {
    let InboxRoute::Pocket { profile, session_id, project_id, instance_id, authority_epoch, execution_generation, prompt_id, question_id, intent } = &item.route else { return Err(Error::Unsupported) };
    if !item.decidable {
        return Err(Error::Unsupported);
    }
    let mut p = json!({"profile_name": profile, "session_id": session_id, "project_id": project_id, "instance_id": instance_id, "authority_epoch": authority_epoch,
        "execution_generation": execution_generation, "prompt_id": prompt_id, "kind": if item.kind == "approval" { "approval" } else { "clarification" },
        "question_id": question_id, "intent_id": intent});
    match answer {
        InboxAnswer::Choice(c) if item.choices.iter().any(|x| &x.id == c) => p["choice_id"] = json!(c),
        InboxAnswer::Text(t) if item.free_text && !t.trim().is_empty() && t.len() <= 4096 => {
            p["choice_id"] = json!("text");
            p["answer_text"] = json!(t);
        }
        _ => return Err(Error::Json("answer is not one of the choices".into())),
    }
    Ok(p)
}

fn decision(v: &Value) -> Decision {
    match v.get("state").and_then(Value::as_str) {
        Some("applied") => Decision::Applied,
        Some("refused") => Decision::Refused,
        _ => Decision::Unknown,
    }
}

impl Client {
    /// `approval.pending`: approvals still waiting in a room (use after a reconnect or to poll).
    pub async fn approvals_pending(&self, room: &SessionSummary) -> Result<Vec<ApprovalRequest>> {
        let live = self.live()?;
        let runtime = live.attach(&room.id, room.profile.as_deref()).await?;
        let r = live.conn()?.rpc.call("approval.pending", self.with_profile(json!({"session_id": runtime}), room), false).await?;
        let rows = r.get("approvals").and_then(Value::as_array).filter(|a| a.len() <= 64).ok_or_else(|| Error::Json("approvals".into()))?;
        Ok(rows.iter().filter_map(|v| approval(&room.id, None, v)).collect())
    }

    /// `approval.respond`. Single attempt; `Err(UnknownOutcome)` = look at `approvals_pending` before asking again.
    /// Returns how many waiting approvals the decision released (0: it had already ended).
    pub async fn approval_respond(&self, room: &SessionSummary, request_id: &str, choice: Choice) -> Result<u64> {
        let live = self.live()?;
        let runtime = live.attach(&room.id, room.profile.as_deref()).await?;
        if live.conn()?.features.canonical {
            // CanonicalApprovalParams: exactly these four keys (`session_controls.respond`).
            let g = live.generation(&room.id).ok_or(Error::Unsupported)?;
            let p = json!({"session_id": runtime, "execution_generation": g, "prompt_id": request_id, "choice": choice.wire()});
            let r = live.conn()?.rpc.call("approval.respond", p, true).await?;
            return match r.get("status").and_then(Value::as_str) { Some("resolved") => Ok(1), Some("already_resolved") => Ok(0), _ => Err(Error::UnknownOutcome) };
        }
        let p = self.with_profile(json!({"session_id": runtime, "choice": choice.wire(), "request_id": request_id}), room);
        let r = live.conn()?.rpc.call("approval.respond", p, true).await?;
        r.get("resolved").and_then(Value::as_u64).ok_or(Error::UnknownOutcome)
    }

    /// `request.answer`: answer a `clarify` request. `answers` maps question id -> answer text; an empty map
    /// skips every question. `Ok(false)`: the request had already ended.
    pub async fn clarify_answer(&self, room: Option<&SessionSummary>, rpc_id: &str, answers: &BTreeMap<String, String>) -> Result<bool> {
        let conn = self.live()?.conn()?;
        if let (true, Some(room)) = (conn.features.canonical, room) {
            // `clarify.respond` {session_id, execution_generation, prompt_id, answer}; one question per prompt, empty = skipped.
            let live = self.live()?;
            let runtime = live.attach(&room.id, room.profile.as_deref()).await?;
            let g = live.generation(&room.id).ok_or(Error::Unsupported)?;
            let answer = answers.get(rpc_id).cloned().unwrap_or_default();
            let r = conn.rpc.call("clarify.respond", json!({"session_id": runtime, "execution_generation": g, "prompt_id": rpc_id, "answer": answer}), true).await?;
            return match r.get("status").and_then(Value::as_str) { Some("resolved") => Ok(true), Some("already_resolved") => Ok(false), _ => Err(Error::UnknownOutcome) };
        }
        let result = if answers.is_empty() { json!({}) } else { json!({"answers": answers}) };
        let mut p = json!({"id": rpc_id, "result": result});
        if let Some(pr) = room.and_then(|r| r.profile.as_deref()) {
            p["profile"] = json!(pr);
        }
        let r = conn.rpc.call("request.answer", p, true).await?;
        match r.get("status").and_then(Value::as_str) {
            Some("ok") => Ok(true),
            Some("expired") => Ok(false),
            _ => Err(Error::UnknownOutcome),
        }
    }

    /// Everything waiting for the owner across the account's bots. Uses `pocket.owner_inbox.list {scope:"account"}` when
    /// `gateway.ready.features.pocket_owner_inbox` is `v1`, else the desktop surface `owner_inbox.list`.
    /// `Err(Unsupported)` when neither exists or the account may not use it.
    pub async fn inbox(&self) -> Result<Vec<InboxItem>> {
        let conn = self.live()?.conn()?;
        if conn.features.owner_inbox {
            return pocket_items(&conn.rpc.call("pocket.owner_inbox.list", json!({"scope": "account"}), false).await.map_err(|e| if missing(&e) { Error::Unsupported } else { e })?);
        }
        let r = conn.rpc.call("owner_inbox.list", json!({}), false).await.map_err(|e| if missing(&e) { Error::Unsupported } else { e })?;
        let rows = r.get("items").and_then(Value::as_array).filter(|a| a.len() <= 512).ok_or_else(|| Error::Json("inbox".into()))?;
        Ok(rows.iter().filter_map(desktop_item).collect())
    }

    /// Answer one inbox item. Single attempt. On the Pocket surface the item carries its own intent id, so the gateway applies
    /// it at most once even if you call again (`Decision::Unknown` / `UnknownOutcome`: call `inbox_receipt`, or just call again).
    pub async fn inbox_respond(&self, item: &InboxItem, answer: &InboxAnswer) -> Result<Decision> {
        let conn = self.live()?.conn()?;
        match &item.route {
            InboxRoute::Pocket { .. } => {
                if !conn.features.owner_decisions {
                    return Err(Error::Unsupported);
                }
                let r = conn.rpc.call("pocket.owner_inbox.decide", pocket_decision(item, answer)?, true).await.map_err(|e| if missing(&e) { Error::Unsupported } else { e })?;
                Ok(decision(&r))
            }
            InboxRoute::Desktop { profile, session_id, prompt_id, execution_generation, authority_epoch, question_id } => {
                let value = match answer {
                    InboxAnswer::Choice(c) if item.choices.iter().any(|x| &x.id == c) => c.clone(),
                    InboxAnswer::Text(t) if item.free_text && !t.trim().is_empty() => t.clone(),
                    _ => return Err(Error::Json("answer is not one of the choices".into())),
                };
                let mut p = json!({"profile": profile, "session_id": session_id, "prompt_id": prompt_id, "execution_generation": execution_generation,
                    "kind": if item.kind == "approval" { "approval" } else { "clarify" }, "value": value});
                if let Some(e) = authority_epoch {
                    p["authority_epoch"] = json!(e);
                }
                if let Some(q) = question_id {
                    p["question_id"] = json!(q);
                }
                let r = conn.rpc.call("owner_inbox.respond", p, true).await.map_err(|e| if missing(&e) { Error::Unsupported } else { e })?;
                match r.get("status").and_then(Value::as_str) {
                    Some("resolved") => Ok(Decision::Applied),
                    Some("expired") => Ok(Decision::Refused),
                    _ => Ok(Decision::Unknown),
                }
            }
        }
    }

    /// `pocket.owner_inbox.receipt`: what the gateway holds for this item's decision (read-only).
    pub async fn inbox_receipt(&self, item: &InboxItem, answer: &InboxAnswer) -> Result<Decision> {
        let conn = self.live()?.conn()?;
        if !conn.features.owner_decisions {
            return Err(Error::Unsupported);
        }
        let r = conn.rpc.call("pocket.owner_inbox.receipt", pocket_decision(item, answer)?, false).await?;
        Ok(decision(&r))
    }

    pub(crate) fn with_profile(&self, mut p: Value, room: &SessionSummary) -> Value {
        if let Some(pr) = &room.profile {
            p["profile"] = json!(pr);
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_events() {
        let ev = |kind: &str, data: Value| Event::Gateway { session_id: "s1".into(), seq: None, kind: kind.into(), data };
        let a = ev("approval.request", json!({"id": "srq-1", "request_id": "r1", "command": "rm x", "choices": ["once", "deny"]})).typed();
        match a {
            Some(Typed::Approval(a)) => assert_eq!((a.request_id.as_str(), a.rpc_id.as_deref(), a.allow_session, a.choices.len()), ("r1", Some("srq-1"), false, 2)),
            o => panic!("{o:?}"),
        }
        assert!(ev("approval.request", json!({"id": "srq-1"})).typed().is_none(), "no request id");
        let c = ev("clarify.request", json!({"id": "srq-2", "questions": [{"qid": "q1", "question": "Which?", "choices": ["a", "b"]}]})).typed();
        assert!(matches!(c, Some(Typed::Clarify(c)) if c.questions[0].choices == ["a", "b"]));
        let x = ev("request.cancel", json!({"payload": {"id": "srq-1", "method": "approval", "reason": "timeout"}})).typed();
        assert_eq!(x, Some(Typed::Cancelled { room_id: "s1".into(), rpc_id: "srq-1".into(), reason: "timeout".into() }));
        assert!(ev("message.start", json!({})).typed().is_none());
    }
    #[test]
    fn inbox_rows_hide_profile_and_build_decisions() {
        let v = json!({"protocol": "pocket-owner-inbox-account-v1", "truncated": false, "rooms": [{"protocol": "pocket-owner-inbox-v1", "profile_name": "release-captain", "session_id": "s1", "project_id": null,
            "instance_id": "i1", "authority_epoch": 4, "truncated": false, "items": [
              {"execution_generation": 2, "prompt_id": "p1", "kind": "approval", "question_id": null, "summary": "delete: rm x", "choices": [{"id": "once", "label": "Approve once"}, {"id": "deny", "label": "Deny"}], "decidable": true},
              {"execution_generation": 2, "prompt_id": "p2", "kind": "clarification", "question_id": "p2", "summary": "Which?", "choices": [], "decidable": true}]}]});
        let items = pocket_items(&v).unwrap();
        assert_eq!((items.len(), items[0].bot.as_str(), items[0].kind.as_str(), items[1].kind.as_str(), items[1].free_text), (2, "Release Captain", "approval", "clarify", true));
        let p = pocket_decision(&items[0], &InboxAnswer::Choice("once".into())).unwrap();
        assert_eq!((p["choice_id"].as_str(), p["kind"].as_str(), p["authority_epoch"].as_u64(), p["intent_id"].as_str().unwrap().len()), (Some("once"), Some("approval"), Some(4), 32));
        assert!(pocket_decision(&items[0], &InboxAnswer::Choice("always".into())).is_err(), "only offered choices");
        assert!(pocket_decision(&items[0], &InboxAnswer::Text("x".into())).is_err(), "no free text on an approval");
        let t = pocket_decision(&items[1], &InboxAnswer::Text("main".into())).unwrap();
        assert_eq!((t["choice_id"].as_str(), t["answer_text"].as_str(), t["kind"].as_str()), (Some("text"), Some("main"), Some("clarification")));
        assert!(pocket_items(&json!({"protocol": "other", "rooms": []})).is_err());
        let d = desktop_item(&json!({"kind": "approval", "profile": "x", "session_id": "s", "prompt_id": "p", "execution_generation": 1, "choices": ["once", "deny"], "command": "ls", "description": "list"})).unwrap();
        assert_eq!((d.summary.as_str(), d.choices.len()), ("list: ls", 2));
        assert!(desktop_item(&json!({"kind": "weird", "profile": "p", "session_id": "s", "prompt_id": "p", "execution_generation": 1})).is_none());
    }
}
