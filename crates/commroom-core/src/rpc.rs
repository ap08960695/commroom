//! JSON-RPC 2.0 over one WebSocket. No retries here: one attempt per request.
use crate::error::{Error, Result};
use crate::http::{is_loopback, Http};
use crate::tls::TlsConfig;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{
    client::IntoClientRequest, http::HeaderValue, protocol::WebSocketConfig, Message,
};
use url::Url;

pub const SUBPROTOCOL: &str = "hermes-gateway-v1";
/// Outgoing frame cap (Pocket `RPC_LIMITS.frameBytes`).
pub const MAX_FRAME: usize = 1 << 20;
/// Incoming cap: Pocket's live channel allows 8 MiB (resume/replay frames can be large).
pub const MAX_IN: usize = 8 << 20;
/// Room kept below `MAX_FRAME` for prompt payloads (envelope + id), as Pocket does.
pub const PROMPT_SLACK: usize = 1024;
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// Ids are unique across all connections in this process.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

struct Cmd {
    id: u64,
    text: String,
    effectful: bool,
    reply: oneshot::Sender<Result<Value>>,
}

#[derive(Clone)]
pub struct Rpc {
    tx: mpsc::Sender<Cmd>,
}

/// POST /api/auth/ws-ticket -> `{ticket, ttl_seconds}`; the ticket goes into a header, so it is validated.
pub async fn ticket(http: &Http, token: &str) -> Result<String> {
    let v = http.post("/api/auth/ws-ticket", &json!({}), Some(token)).await?;
    let t = v.get("ticket").and_then(Value::as_str).unwrap_or("");
    let ttl = v.get("ttl_seconds").and_then(Value::as_f64).unwrap_or(0.0);
    if t.is_empty() || ttl <= 0.0 || !t.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
        return Err(Error::Json("bad ticket".into()));
    }
    Ok(t.to_owned())
}

pub fn ws_url(base: &Url) -> Result<Url> {
    let scheme = match base.scheme() {
        "https" => "wss",
        "http" if is_loopback(base) => "ws",
        _ => return Err(Error::Insecure),
    };
    let mut u = base.join("/api/ws").map_err(|e| Error::Url(e.to_string()))?;
    u.set_scheme(scheme).map_err(|_| Error::Url("scheme".into()))?;
    Ok(u)
}

impl Rpc {
    /// Ticket + connect. Returns the channel and the stream of server notifications.
    pub async fn connect(http: &Http, token: &str) -> Result<(Rpc, mpsc::UnboundedReceiver<Value>)> {
        let t = ticket(http, token).await?;
        Self::connect_url_with_tls(&ws_url(http.base())?, &t, http.tls()).await
    }

    pub async fn connect_url(url: &Url, ticket: &str) -> Result<(Rpc, mpsc::UnboundedReceiver<Value>)> {
        Self::connect_url_with_tls(url, ticket, &TlsConfig::default()).await
    }

    pub async fn connect_url_with_tls(url: &Url, ticket: &str, tls: &TlsConfig) -> Result<(Rpc, mpsc::UnboundedReceiver<Value>)> {
        let ws_err = |e: String| Error::Ws(e);
        let mut req = url.as_str().into_client_request().map_err(|e| ws_err(e.to_string()))?;
        let proto = HeaderValue::from_str(&format!("{SUBPROTOCOL}, hermes-gateway-ticket.{ticket}")).map_err(|_| ws_err("bad ticket".into()))?;
        req.headers_mut().insert("sec-websocket-protocol", proto);
        let cfg = WebSocketConfig { max_message_size: Some(MAX_IN), max_frame_size: Some(MAX_IN), ..Default::default() };
        let connector = tokio_tungstenite::Connector::Rustls(tls.client_config()?); // used for wss only; ws (loopback) stays plain
        let (ws, _) = timeout(Duration::from_secs(10), tokio_tungstenite::connect_async_tls_with_config(req, Some(cfg), false, Some(connector)))
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|e| match e {
                e if e.to_string().to_lowercase().contains("certificate") => Error::Tls("The gateway's certificate is not trusted. If it uses a private CA, add the CA file in Settings.".into()),
                // Never echo the handshake error body/URL.
                tokio_tungstenite::tungstenite::Error::Http(r) => Error::Status { status: r.status().as_u16(), code: None },
                e => ws_err(e.to_string()),
            })?;
        let (tx, rx) = mpsc::channel(64);
        let (ntx, nrx) = mpsc::unbounded_channel(); // ponytail: unbounded notifications; bound + drop-oldest if a consumer can stall
        tokio::spawn(pump(ws, rx, ntx));
        Ok((Rpc { tx }, nrx))
    }

    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }

    /// One attempt. `effectful` requests that lose the connection after being queued
    /// return `UnknownOutcome`; reads return `Closed` (safe to retry).
    pub async fn call(&self, method: &str, params: Value, effectful: bool) -> Result<Value> {
        self.call_for(method, params, effectful, CALL_TIMEOUT).await
    }

    /// Like `call` with an explicit timeout (Pocket allows 300 s for file-bundle prompts).
    pub async fn call_for(&self, method: &str, params: Value, effectful: bool, limit: Duration) -> Result<Value> {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let text = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        if text.len() > MAX_FRAME {
            return Err(Error::TooLarge);
        }
        let (reply, rx) = oneshot::channel();
        self.tx.send(Cmd { id, text, effectful, reply }).await.map_err(|_| Error::Closed)?;
        let lost = if effectful { Error::UnknownOutcome } else { Error::Closed };
        match timeout(limit, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(lost),
            Err(_) => Err(if effectful { Error::UnknownOutcome } else { Error::Timeout }),
        }
    }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn pump(ws: Ws, mut rx: mpsc::Receiver<Cmd>, notes: mpsc::UnboundedSender<Value>) {
    let (mut sink, mut stream) = ws.split();
    // Anything in here was queued to the socket: its fate is unknown if we die.
    // ponytail: entries of timed-out calls linger until the connection ends.
    let mut pending: HashMap<u64, (bool, oneshot::Sender<Result<Value>>)> = HashMap::new();
    loop {
        tokio::select! {
            cmd = rx.recv() => {
                let Some(c) = cmd else { break };
                pending.insert(c.id, (c.effectful, c.reply));
                if sink.send(Message::Text(c.text)).await.is_err() { break }
            }
            msg = stream.next() => {
                let t = match msg {
                    Some(Ok(Message::Text(t))) => t,
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    _ => break, // close, binary, error, EOF
                };
                let Ok(v) = serde_json::from_str::<Value>(&t) else { continue };
                if v.get("jsonrpc").and_then(Value::as_str) != Some("2.0") { break } // protocol failure
                if v.get("method").is_some() {
                    // Server->client request (has an id). `approval` and `clarify` go to the notification stream
                    // (the owner turns them into events; they are answered with `approval.respond` / `request.answer`).
                    // Everything else is answered -32601 like Pocket.
                    if let Some(id) = v.get("id").filter(|i| !i.is_null()) {
                        if matches!(v.get("method").and_then(Value::as_str), Some("approval" | "clarify")) {
                            if notes.send(v).is_err() { break }
                            continue;
                        }
                        let r = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}});
                        if sink.send(Message::Text(r.to_string())).await.is_err() { break }
                    } else if notes.send(v).is_err() {
                        break;
                    }
                } else if let Some(id) = v.get("id").and_then(Value::as_u64) {
                    if let Some((_, reply)) = pending.remove(&id) {
                        let _ = reply.send(match v.get("error") {
                            Some(e) => Err(Error::Rpc {
                                code: e.get("code").and_then(Value::as_i64).unwrap_or(0),
                                message: e.get("message").and_then(Value::as_str).unwrap_or("").to_owned(),
                            }),
                            None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                        });
                    }
                }
            }
        }
    }
    rx.close();
    while let Ok(c) = rx.try_recv() {
        let _ = c.reply.send(Err(Error::Closed)); // never reached the socket
    }
    for (_, (effectful, reply)) in pending {
        let _ = reply.send(Err(if effectful { Error::UnknownOutcome } else { Error::Closed }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ws_url_schemes() {
        assert_eq!(ws_url(&Url::parse("https://gw.example").unwrap()).unwrap().as_str(), "wss://gw.example/api/ws");
        assert_eq!(ws_url(&Url::parse("http://127.0.0.1:9").unwrap()).unwrap().as_str(), "ws://127.0.0.1:9/api/ws");
        assert_eq!(ws_url(&Url::parse("http://gw.example").unwrap()), Err(Error::Insecure));
    }
}
