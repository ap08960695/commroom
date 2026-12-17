//! In-process fake gateway (feature `test-util`): tiny HTTP + WebSocket JSON-RPC on one loopback port.
//! Shapes follow the real gateway (sources named in API.md): per-runtime seqs, `gateway.ready` first,
//! stored vs runtime ids, strict query/param validation where the real one is strict.
//! Test code only: it panics on I/O errors and speaks plain http on 127.0.0.1.
#![allow(dead_code)]
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::{handshake::server::{ErrorResponse, Request, Response}, http, Message};

/// Throw-away CA + a 127.0.0.1 server certificate, made at test time with the `openssl` CLI (no keys are
/// committed). `generate` returns `None` when openssl is not installed: the caller skips its test.
pub struct TestCa {
    pub dir: std::path::PathBuf,
    pub ca_pem_path: std::path::PathBuf,
    pub leaf_pem: String,
    pub leaf_key: String,
}

impl TestCa {
    pub fn generate(name: &str) -> Option<TestCa> {
        use std::process::{Command, Stdio};
        let dir = std::env::temp_dir().join(format!("commroom-tlsca-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).ok()?;
        let run = |args: &[&str]| Command::new("openssl").args(args).current_dir(&dir).stdout(Stdio::null()).stderr(Stdio::null()).status().ok().is_some_and(|s| s.success());
        std::fs::write(dir.join("ext.cnf"), "subjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n").ok()?;
        let ec = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"];
        let ok = run(&[&["req", "-x509"][..], &ec, &["-keyout", "ca.key", "-out", "ca.pem", "-days", "2", "-subj", "/CN=commroom-test-ca", "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign"]].concat())
            && run(&[&["req"][..], &ec, &["-keyout", "leaf.key", "-out", "leaf.csr", "-subj", "/CN=127.0.0.1"]].concat())
            && run(&["x509", "-req", "-in", "leaf.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial", "-out", "leaf.pem", "-days", "2", "-extfile", "ext.cnf"]);
        if !ok {
            let _ = std::fs::remove_dir_all(&dir);
            return None;
        }
        let rd = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        Some(TestCa { ca_pem_path: dir.join("ca.pem"), leaf_pem: rd("leaf.pem"), leaf_key: rd("leaf.key"), dir })
    }
}

impl Drop for TestCa {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub struct St {
    pub valid_tokens: HashSet<String>,
    pub tickets: HashSet<String>,
    pub n_tickets: u32,
    pub ws_total: u32,
    pub ws_live: u32,
    pub ws_max: u32,
    pub epoch: String,
    /// runtime id -> events (seq = index + 1, per runtime like the real gateway)
    pub events: BTreeMap<String, Vec<Value>>,
    /// stored id -> runtime id (live sessions)
    pub runtimes: BTreeMap<String, String>,
    /// `gateway.ready.payload.features`; `None` = an older gateway without any
    pub features: Option<Value>,
    pub prompts: Vec<Value>,
    pub rpc_log: Vec<(String, Value)>,
    pub queries: Vec<String>,
    pub client_replies: Vec<Value>,
    pub refresh_bodies: Vec<Value>,
    pub token_bodies: Vec<Value>,
    pub pair_bodies: Vec<Value>,
    pub pair_used: bool,
    pub hang_prompt: bool,
    pub prompt_error: Option<i64>,
    pub refresh_dead: bool,
    /// Rooms `x1..xN` after `s1`, `s2` (for paging tests).
    pub extra_rooms: u32,
    /// stored id -> `{pinned, archived, last_read_at}` as the gateway keeps them
    pub flags: BTreeMap<String, Value>,
    pub titles: BTreeMap<String, String>,
    pub deleted: HashSet<String>,
    /// Revision fence of every room (`mutation-snapshot`); a successful PATCH/DELETE adds one.
    pub rev: u64,
    pub mutations: Vec<Value>,
    /// The next PATCH/DELETE answers 409 `stale_revision` (someone else changed the room).
    pub stale_once: bool,
    /// `s1` has this many messages (ids 1..=N, oldest first); 0 = the 4 fixed rows.
    pub history: u32,
    /// Exact message rows of `s1` (as the gateway sends them) for demos; overrides `history`.
    pub rows: Option<Vec<Value>>,
    pub goal: Option<Value>,
    pub approvals: Vec<Value>,
    /// Open server requests returned by `session.events.since` (replay after a reconnect).
    pub open_requests: Vec<Value>,
    pub answers: Vec<Value>,
    /// `owner_inbox.list` result; `None` = the gateway has no such method.
    pub inbox: Option<Value>,
    pub bundles: BTreeMap<String, Value>,
    /// stored id -> `session.active_list` status word
    pub active_status: BTreeMap<String, String>,
    pub created: u32,
    /// `pocket.results.read` serves altered bytes (integrity check test).
    pub corrupt_result: bool,
    /// Socket served by the session authority (top-level `session_authority: true`): canonical session verbs only.
    pub canonical: bool,
    /// Current `execution_generation` of every room (canonical).
    pub generation: u64,
    /// Open canonical prompts returned by `session.resume` (`CanonicalPendingPrompt`).
    pub open_prompts: Vec<Value>,
    /// `pocket.chat.create` intents already applied: intent_id -> receipt.
    pub chat_intents: BTreeMap<String, Value>,
}

impl Default for St {
    fn default() -> Self {
        St {
            valid_tokens: ["at1".to_string()].into(),
            tickets: HashSet::new(),
            n_tickets: 0,
            ws_total: 0,
            ws_live: 0,
            ws_max: 0,
            epoch: "epoch-1".into(),
            events: BTreeMap::new(),
            runtimes: BTreeMap::new(),
            features: None,
            prompts: vec![],
            rpc_log: vec![],
            queries: vec![],
            client_replies: vec![],
            refresh_bodies: vec![],
            token_bodies: vec![],
            pair_bodies: vec![],
            pair_used: false,
            hang_prompt: false,
            prompt_error: None,
            refresh_dead: false,
            extra_rooms: 0,
            flags: BTreeMap::new(),
            titles: BTreeMap::new(),
            deleted: HashSet::new(),
            canonical: false,
            generation: 7,
            open_prompts: vec![],
            chat_intents: BTreeMap::new(),
            rev: 7,
            mutations: vec![],
            stale_once: false,
            history: 0,
            rows: None,
            goal: None,
            approvals: vec![],
            open_requests: vec![],
            answers: vec![],
            inbox: None,
            bundles: BTreeMap::new(),
            active_status: BTreeMap::new(),
            created: 0,
            corrupt_result: false,
        }
    }
}

/// Every feature Pocket looks for, with the descriptors it expects.
pub fn all_features() -> Value {
    json!({"session_disconnect_preserves_work": true, "session_observe_only": true,
        "request_bound_files": {"version": 2},
        "scoped_work": {"version": 1, "read_only": true},
        "scoped_results": {"version": 1, "read_only": true}})
}

#[derive(Clone)]
enum Bus {
    Ev(Value),
    Req(Value),
    Drop,
}

#[derive(Clone)]
pub struct Fake {
    pub addr: SocketAddr,
    tls: bool,
    pub st: Arc<Mutex<St>>,
    bus: broadcast::Sender<Bus>,
}

const FUTURE: u64 = 4_102_444_800;

impl Fake {
    pub async fn start() -> Fake {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let f = Fake { addr: l.local_addr().unwrap(), tls: false, st: Arc::default(), bus: broadcast::channel(64).0 };
        let g = f.clone();
        tokio::spawn(async move {
            loop {
                let (s, _) = l.accept().await.unwrap();
                tokio::spawn(g.clone().conn(s));
            }
        });
        f
    }

    pub fn origin(&self) -> String {
        format!("{}://{}", if self.tls { "https" } else { "http" }, self.addr)
    }

    /// Same fake, served as https on 127.0.0.1 with a certificate issued by `ca` (TLS ends in a front
    /// listener that pipes to the plain fake, so all routes are unchanged).
    pub async fn start_tls(ca: &TestCa) -> Fake {
        use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
        let inner = Fake::start().await;
        let chain: Vec<_> = CertificateDer::pem_slice_iter(ca.leaf_pem.as_bytes()).map(|c| c.unwrap()).collect();
        let key = PrivateKeyDer::from_pem_slice(ca.leaf_key.as_bytes()).unwrap();
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(provider)).with_safe_default_protocol_versions().unwrap()
            .with_no_client_auth().with_single_cert(chain, key).unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (addr, plain) = (l.local_addr().unwrap(), inner.addr);
        tokio::spawn(async move {
            loop {
                let (s, _) = l.accept().await.unwrap();
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(mut t) = acceptor.accept(s).await else { return }; // a client that distrusts us aborts here
                    let mut p = TcpStream::connect(plain).await.unwrap();
                    let _ = tokio::io::copy_bidirectional(&mut t, &mut p).await;
                });
            }
        });
        Fake { addr, tls: true, ..inner }
    }

    pub fn runtime_of(stored: &str) -> String {
        format!("rt-{stored}")
    }

    /// Store an event of a stored room's runtime and push it to connected clients. Returns its seq.
    pub fn push_event(&self, stored: &str, kind: &str) -> u64 {
        let rt = Self::runtime_of(stored);
        let mut st = self.st.lock().unwrap();
        let ring = st.events.entry(rt.clone()).or_default();
        let seq = ring.len() as u64 + 1;
        let p = json!({"type": kind, "session_id": rt, "seq": seq, "payload": {}});
        ring.push(p.clone());
        drop(st);
        let _ = self.bus.send(Bus::Ev(p));
        seq
    }

    pub fn drop_connections(&self) {
        let _ = self.bus.send(Bus::Drop);
    }

    /// Gateway process restart: new epoch, seqs and runtimes gone, sockets dropped.
    pub fn restart(&self) {
        {
            let mut st = self.st.lock().unwrap();
            st.epoch = format!("{}-b", st.epoch);
            st.events.clear();
            st.runtimes.clear();
        }
        self.drop_connections();
    }

    /// A request from the server to the client (the client must answer -32601).
    pub fn server_request(&self) {
        let _ = self.bus.send(Bus::Req(json!({"jsonrpc": "2.0", "id": "srv-1", "method": "approval.request", "params": {}})));
    }

    /// A real `approval` server request (method `approval`, ids `srq-*`) for a room; also kept as pending approval.
    pub fn ask_approval(&self, stored: &str, request_id: &str) {
        let rt = Self::runtime_of(stored);
        let params = json!({"session_id": rt, "request_id": request_id, "command": "rm -rf build", "description": "delete the build folder", "choices": ["once", "session", "always", "deny"], "allow_session": true, "allow_permanent": true});
        let frame = json!({"jsonrpc": "2.0", "id": format!("srq-{request_id}"), "method": "approval", "params": params});
        {
            let mut st = self.st.lock().unwrap();
            st.approvals.push(json!({"request_id": request_id, "command": "rm -rf build", "description": "delete the build folder", "choices": ["once", "session", "always", "deny"]}));
            let mut replay = params.clone();
            replay.as_object_mut().unwrap().remove("session_id"); // a replayed request may not repeat the session id
            st.open_requests.push(json!({"id": format!("srq-{request_id}"), "method": "approval", "params": replay, "runtime": rt}));
        }
        let _ = self.bus.send(Bus::Req(frame));
    }

    /// A `clarify` server request with one question.
    pub fn ask_clarify(&self, stored: &str, id: &str) {
        let params = json!({"session_id": Self::runtime_of(stored), "questions": [{"qid": "q1", "question": "Which branch?", "choices": ["main", "dev"]}]});
        let _ = self.bus.send(Bus::Req(json!({"jsonrpc": "2.0", "id": id, "method": "clarify", "params": params})));
    }

    /// Any server request frame with an arbitrary method (the client must answer unknown ones -32601).
    pub fn server_request_as(&self, id: &str, method: &str, params: Value) {
        let _ = self.bus.send(Bus::Req(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})));
    }

    /// Push an event with a payload (e.g. `message.complete` with `{status}`).
    pub fn push_event_with(&self, stored: &str, kind: &str, payload: Value) -> u64 {
        let rt = Self::runtime_of(stored);
        let mut st = self.st.lock().unwrap();
        let seq = st.events.entry(rt.clone()).or_default().len() as u64 + 1;
        let mut p = json!({"type": kind, "session_id": rt, "seq": seq, "payload": payload});
        if st.canonical {
            p["execution_generation"] = json!(st.generation); // the authority stamps every frame (`session_events.publish`)
        }
        st.events.get_mut(&rt).unwrap().push(p.clone());
        drop(st);
        let _ = self.bus.send(Bus::Ev(p));
        seq
    }

    pub fn revoke(&self, token: &str) {
        self.st.lock().unwrap().valid_tokens.remove(token);
    }

    pub fn rpc_methods(&self) -> Vec<String> {
        self.st.lock().unwrap().rpc_log.iter().map(|(m, _)| m.clone()).collect()
    }

    pub fn rpc_params(&self, method: &str) -> Vec<Value> {
        self.st.lock().unwrap().rpc_log.iter().filter(|(m, _)| m == method).map(|(_, p)| p.clone()).collect()
    }

    async fn conn(self, s: TcpStream) {
        let mut buf = [0u8; 4096];
        for _ in 0..200 {
            let n = s.peek(&mut buf).await.unwrap_or(0);
            if buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                return if head.contains("upgrade: websocket") { self.ws(s).await } else { self.http(s).await };
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }

    async fn http(&self, mut s: TcpStream) {
        let mut data = Vec::new();
        let (head, body) = loop {
            let mut c = [0u8; 4096];
            let n = s.read(&mut c).await.unwrap_or(0);
            if n == 0 { return }
            data.extend_from_slice(&c[..n]);
            if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&data[..i]).to_string();
                let len = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                if data.len() >= i + 4 + len { break (head, data[i + 4..i + 4 + len].to_vec()) }
            }
        };
        let mut first = head.lines().next().unwrap().split(' ');
        let (method, target) = (first.next().unwrap().to_owned(), first.next().unwrap().to_owned());
        let bearer = head.lines().find_map(|l| l.to_ascii_lowercase().starts_with(concat!("authorization:", " bearer ")).then(|| &l[22..])).map(str::to_owned);
        let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let (status, extra, out) = self.route(&method, &target, bearer.as_deref(), &body);
        let out = out.to_string();
        let resp = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{out}", out.len());
        let _ = s.write_all(resp.as_bytes()).await;
        let _ = s.shutdown().await;
    }

    fn route(&self, method: &str, target: &str, bearer: Option<&str>, body: &Value) -> (&'static str, String, Value) {
        let mut st = self.st.lock().unwrap();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let q: BTreeMap<String, String> = url::form_urlencoded::parse(query.as_bytes()).into_owned().collect();
        let authed = bearer.is_some_and(|b| st.valid_tokens.contains(b));
        let ok = |v: Value| ("200 OK", String::new(), v);
        let unauth = || ("401 Unauthorized", String::new(), json!({"error": "unauthorized"}));
        if path.starts_with("/api/sessions") {
            st.queries.push(target.to_owned());
        }
        let grant = |at: &str, rt: &str| json!({"access_token": at, "refresh_token": rt, "token_type": "Bearer", "expires_at": FUTURE, "provider": "p", "user_id": "u1"});
        match (method, path) {
            ("POST", "/auth/native/token") => {
                st.token_bodies.push(body.clone());
                if body["code"] != "goodcode" || body["code_verifier"].as_str().is_none_or(|v| v.len() < 43) {
                    return ("400 Bad Request", String::new(), json!({"detail": "Invalid or expired authorization code."}));
                }
                st.valid_tokens.insert("at1".into());
                ok(grant("at1", "rt1"))
            }
            ("POST", "/auth/pair/redeem") => {
                st.pair_bodies.push(body.clone());
                if body["code"] != "123456789" || st.pair_used {
                    return ("401 Unauthorized", String::new(), json!({"detail": "Invalid or expired code."}));
                }
                st.pair_used = true;
                st.valid_tokens.insert("at1".into());
                ok(grant("at1", "rt1"))
            }
            ("POST", "/auth/native/refresh") => {
                st.refresh_bodies.push(body.clone());
                if st.refresh_dead || body["refresh_token"] == "expired" {
                    return ("401 Unauthorized", String::new(), json!({"error": "session_expired", "detail": "Refresh token expired or invalid; start a new sign-in."}));
                }
                st.valid_tokens.insert("at2".into());
                ok(grant("at2", "rt2"))
            }
            ("GET", "/api/auth/me") if authed => ok(json!({"user_id": "u1", "provider": "p", "email": "", "display_name": "U", "org_id": "", "expires_at": FUTURE})),
            ("POST", "/api/auth/ws-ticket") if authed => {
                st.n_tickets += 1;
                let t = format!("t{}", st.n_tickets);
                st.tickets.insert(t.clone());
                ok(json!({"ticket": t, "ttl_seconds": 30}))
            }
            ("GET", "/api/sessions") if authed => {
                // web_routers/sessions.py: order in {created, recent}, limit <= 100
                if !matches!(q.get("order").map(String::as_str), None | Some("created") | Some("recent")) {
                    return ("400 Bad Request", String::new(), json!({"detail": "order must be one of: created, recent"}));
                }
                if q.get("limit").and_then(|l| l.parse::<u32>().ok()).is_some_and(|l| l > 100) {
                    return ("422 Unprocessable Entity", String::new(), json!({"detail": "limit too large"}));
                }
                if !matches!(q.get("archived").map(String::as_str), None | Some("exclude") | Some("only") | Some("include")) {
                    return ("400 Bad Request", String::new(), json!({"detail": "archived must be one of: exclude, only, include"}));
                }
                let mut all = vec![
                    json!({"id": "s1", "title": "Deploy check", "profile": "release-captain", "last_active": 100.5, "project_id": "proj1", "pocket_context_known": true}),
                    json!({"id": "s2", "title": "", "profile": "", "started_at": 50, "pocket_context_known": false})];
                for i in 1..=st.extra_rooms {
                    all.push(json!({"id": format!("x{i}"), "title": format!("Old chat {i}"), "profile": "release-captain", "last_active": 40.0 - f64::from(i) * 0.01, "project_id": null, "pocket_context_known": true}));
                }
                let mode = q.get("archived").map_or("exclude", String::as_str);
                let rows: Vec<Value> = all.into_iter().filter(|r| !st.deleted.contains(r["id"].as_str().unwrap())).map(|mut r| {
                    let id = r["id"].as_str().unwrap().to_owned();
                    let f = st.flags.get(&id).cloned().unwrap_or(json!({}));
                    r["archived"] = json!(f["archived"].as_bool().unwrap_or(false));
                    r["pinned"] = json!(f["pinned"].as_bool().unwrap_or(false));
                    if let Some(t) = st.titles.get(&id) { r["title"] = json!(t) }
                    if let Some(l) = f.get("last_read_at") { r["last_read_at"] = l.clone() }
                    r
                }).filter(|r| match mode { "only" => r["archived"] == true, "include" => true, _ => r["archived"] == false }).collect();
                let (off, lim) = (q.get("offset").and_then(|o| o.parse::<usize>().ok()).unwrap_or(0), q.get("limit").and_then(|o| o.parse::<usize>().ok()).unwrap_or(20));
                let total = rows.len();
                ok(json!({"sessions": rows.into_iter().skip(off).take(lim).collect::<Vec<_>>(), "total": total, "limit": lim, "offset": off, "storage": {}}))
            }
            ("GET", "/api/sessions/search") if authed => {
                let needle = q.get("q").cloned().unwrap_or_default().to_lowercase();
                let hits: Vec<Value> = [("s1", "Deploy check"), ("s2", "Untitled"), ("x1", "Old chat 1")].iter().filter(|(id, t)| !st.deleted.contains(*id) && (t.to_lowercase().contains(&needle) || *id == needle))
                    .map(|(id, t)| json!({"id": id, "title": t, "snippet": format!("...{needle}..."), "role": "user", "last_active": 10.0, "archived": st.flags.get(*id).is_some_and(|f| f["archived"] == true)})).collect();
                ok(json!({"results": hits}))
            }
            ("GET", p) if authed && p.starts_with("/api/sessions/") && p.ends_with("/mutation-snapshot") => {
                let id = p.trim_start_matches("/api/sessions/").trim_end_matches("/mutation-snapshot");
                let exists = ["s1", "s2"].contains(&id) && !st.deleted.contains(id) || id.starts_with('x') || id.starts_with("new");
                ok(json!({"session_id": id, "exists": exists && !st.deleted.contains(id), "runtime_revision": st.rev, "runtime_generation": null}))
            }
            ("PATCH" | "DELETE", p) if authed && p.starts_with("/api/sessions/") => {
                let id = p.trim_start_matches("/api/sessions/").to_owned();
                // the fence rides in the body (PATCH) or the query (DELETE); both are required by the real gateway
                let src: Value = if method == "PATCH" { body.clone() } else { json!({"request_id": q.get("request_id"), "expected_revision": q.get("expected_revision").and_then(|r| r.parse::<u64>().ok())}) };
                if src["request_id"].as_str().is_none() || src["expected_revision"].as_u64().is_none() {
                    return ("409 Conflict", String::new(), json!({"detail": "mutation_identity_required"}));
                }
                if st.stale_once {
                    st.stale_once = false;
                    st.rev += 1;
                    return ("409 Conflict", String::new(), json!({"detail": "stale_revision"}));
                }
                if src["expected_revision"] != st.rev {
                    return ("409 Conflict", String::new(), json!({"detail": "stale_revision"}));
                }
                if method == "DELETE" {
                    st.deleted.insert(id.clone());
                } else {
                    let f = st.flags.entry(id.clone()).or_insert(json!({}));
                    for k in ["pinned", "archived"] {
                        if let Some(b) = body.get(k) { f[k] = b.clone() }
                    }
                    if let Some(u) = body.get("unread").and_then(Value::as_bool) { f["last_read_at"] = json!(if u { 0.0 } else { 999.0 }) }
                    if let Some(t) = body.get("title").and_then(Value::as_str) { st.titles.insert(id.clone(), t.to_owned()); }
                }
                st.mutations.push(json!({"method": method, "id": id, "body": body, "query": q}));
                st.rev += 1;
                ok(json!({"ok": true, "revision": st.rev}))
            }
            ("GET", "/api/sessions/s1") if authed => ok(json!({"id": "s1", "title": "Deploy check", "profile": "release-captain", "project_id": "proj1", "pocket_context_known": true})),
            ("GET", "/api/sessions/s1/messages/around") if authed => {
                let row = q.get("row_id").and_then(|r| r.parse::<u32>().ok()).unwrap_or(1);
                let lim = q.get("limit").and_then(|r| r.parse::<u32>().ok()).unwrap_or(120);
                let rows: Vec<Value> = (row..=st.history.min(row + lim - 1)).map(|i| json!({"id": i, "role": "user", "content": format!("m{i}"), "timestamp": f64::from(i)})).collect();
                ok(json!({"session_id": "s1", "profile": "release-captain", "messages": rows}))
            }
            ("GET", "/api/sessions/s1/messages") if authed && st.rows.is_some() => {
                let rows = st.rows.clone().unwrap_or_default();
                ok(json!({"session_id": "s1", "profile": "release-captain", "messages": rows, "pagination": {"limit": 100, "offset": 0, "order": "latest", "returned": rows.len()}}))
            }
            ("GET", "/api/sessions/s1/messages") if authed && st.history > 0 => {
                // order=latest: skip `offset` newest rows, take `limit`, show in reading order (hermes_state.get_messages)
                let (off, lim) = (q.get("offset").and_then(|o| o.parse::<u32>().ok()).unwrap_or(0), q.get("limit").and_then(|o| o.parse::<u32>().ok()).unwrap_or(500));
                let newest = st.history.saturating_sub(off);
                let first = newest.saturating_sub(lim) + 1;
                let rows: Vec<Value> = (first..=newest).map(|i| json!({"id": i, "role": "user", "content": format!("m{i}"), "timestamp": f64::from(i)})).collect();
                ok(json!({"session_id": "s1", "profile": "release-captain", "messages": rows, "pagination": {"limit": lim, "offset": off, "order": "latest"}}))
            }
            ("GET", "/api/sessions/s1/messages") if authed => {
                if !matches!(q.get("order").map(String::as_str), None | Some("oldest") | Some("latest")) {
                    return ("400 Bad Request", String::new(), json!({"detail": "order must be one of: oldest, latest"}));
                }
                ok(json!({"session_id": "s1", "profile": "release-captain", "messages": [
                    {"id": 1, "role": "user", "content": "raw hi", "display_content": "hi", "timestamp": 1.0},
                    {"id": 2, "role": "assistant", "content": [{"type": "text", "text": "hello"}, {"type": "image_url"}], "display_content": null, "timestamp": 2.0},
                    {"id": 3, "role": "system", "content": "never shown", "timestamp": 3.0},
                    {"id": 4, "role": "user", "content": "hidden prompt", "display_kind": "hidden", "timestamp": 4.0}],
                    "pagination": {"limit": 100, "offset": 0, "order": "latest", "returned": 4}}))
            }
            ("GET", "/api/auth/big") => ok(json!({"pad": "x".repeat(70_000)})),
            ("GET", "/api/big") => ok(json!({"pad": "x".repeat(2_100_000)})),
            ("GET", "/api/redir") => ("302 Found", "location: /api/auth/me\r\n".into(), json!({})),
            _ if !authed && path.starts_with("/api/") => unauth(),
            _ => ("404 Not Found", String::new(), json!({"error": "not_found"})),
        }
    }

    /// One JSON-RPC request -> result or (code, message).
    fn rpc(&self, method: &str, p: &Value) -> Result<Value, (i64, &'static str)> {
        let mut st = self.st.lock().unwrap();
        st.rpc_log.push((method.to_owned(), p.clone()));
        let has_features = st.features.as_ref().is_some_and(|f| f.as_object().is_some_and(|m| !m.is_empty()));
        let scope = |stored: &str| json!({"stored_session_id": stored, "profile": p["profile"], "project_id": p["project_id"]});
        match method {
            "gateway.ping" => Ok(json!({"ok": true})),
            "client.capabilities" => Ok(json!({"server_requests": ["approval", "clarify"], "declines_not_shown": true})),
            "session.active_list" => Ok(json!({"sessions": st.runtimes.iter().map(|(s, r)| json!({"id": r, "session_key": s, "current": false, "last_active": 1.0, "message_count": 0, "model": "m", "preview": "p", "status": st.active_status.get(s).cloned().unwrap_or_else(|| "idle".into())})).collect::<Vec<_>>()})),
            "session.resume" if st.canonical => {
                // CanonicalResumeParams: no Pocket-only keys
                if !p.as_object().unwrap().keys().all(|k| ["session_id", "omit_messages", "profile"].contains(&k.as_str())) { return Err((4001, "invalid_params")) }
                let stored = p["session_id"].as_str().unwrap_or("").to_owned();
                if !["s1", "s2"].contains(&stored.as_str()) && !st.titles.contains_key(&stored) { return Err((4007, "session not found")) }
                let rt = Self::runtime_of(&stored);
                st.runtimes.insert(stored.clone(), rt.clone());
                Ok(json!({"session_id": rt, "stored_session_id": stored, "messages": [], "message_count": 0, "running": false, "execution_generation": st.generation,
                    "revision": 1, "authority_epoch": 1, "pending": [], "prompts": st.open_prompts, "info": {}}))
            }
            "session.interrupt" | "approval.respond" | "clarify.respond" if st.canonical => {
                let want: &[&str] = match method { "session.interrupt" => &["session_id", "execution_generation"], "approval.respond" => &["session_id", "execution_generation", "prompt_id", "choice"], _ => &["session_id", "execution_generation", "prompt_id", "answer"] };
                // interrupt is ProfileParams (may name the profile); respond/clarify check the exact key set (`session_controls.respond`)
                let keys: Vec<&str> = p.as_object().unwrap().keys().map(String::as_str).filter(|k| !(method == "session.interrupt" && *k == "profile")).collect();
                if keys.len() != want.len() || !want.iter().all(|k| keys.contains(k)) { return Err((4001, "invalid_params")) }
                if room_of(&st, p).is_none() { return Err((4001, "session not found")) }
                if p["execution_generation"].as_u64() != Some(st.generation) { return Err((4009, "stale_generation")) }
                if method == "session.interrupt" {
                    return Ok(json!({"ref": {}, "instance_id": "i1", "authority_epoch": 1, "revision": 2, "execution_generation": st.generation, "execution_state": "idle"}));
                }
                let id = p["prompt_id"].clone();
                let before = st.open_prompts.len();
                st.open_prompts.retain(|x| x["prompt_id"] != id);
                let done = before != st.open_prompts.len();
                st.answers.push(p.clone());
                Ok(json!({"status": if done { "resolved" } else { "already_resolved" }, "prompt_id": id}))
            }
            "pocket.chat.create" | "pocket.chat.receipt" => {
                let o = p.as_object().unwrap();
                let creating = method == "pocket.chat.create";
                let mut want = vec!["profile_name", "project_id", "intent_id"];
                if creating || o.contains_key("title") { want.push("title"); }
                let intent = p["intent_id"].as_str().unwrap_or("").as_bytes().to_vec();
                let intent_ok = intent.len() == 32 && intent.iter().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c)) && intent[12] == b'4' && b"89ab".contains(&intent[16]);
                if o.len() != want.len() || !want.iter().all(|k| o.contains_key(*k)) || !intent_ok { return Err((4001, "invalid_params")) }
                let key = p["intent_id"].as_str().unwrap().to_owned();
                if let Some(r) = st.chat_intents.get(&key) { return Ok(r.clone()) }
                if !creating { return Ok(json!({"protocol": "pocket-new-chat-v1", "profile_name": p["profile_name"], "project_id": null, "intent_id": key, "state": "unknown", "session_id": null})) }
                let title = p["title"].as_str().unwrap_or("").to_owned();
                if title.is_empty() || title.chars().count() > 80 || title != title.trim() { return Err((4001, "invalid_params")) }
                if st.titles.values().any(|t| *t == title) { return Err((4001, "title_conflict")) }
                st.created += 1;
                let stored = format!("pc{}", st.created);
                st.titles.insert(stored.clone(), title.clone());
                let r = json!({"protocol": "pocket-new-chat-v2", "profile_name": p["profile_name"], "project_id": null, "intent_id": key, "title": title, "state": "created", "session_id": stored});
                st.chat_intents.insert(key, r.clone());
                Ok(r)
            }
            "session.resume" => {
                let stored = p["session_id"].as_str().unwrap_or("").to_owned();
                if !["s1", "s2"].contains(&stored.as_str()) && !st.titles.contains_key(&stored) { return Err((4007, "session not found")) }
                let rt = Self::runtime_of(&stored);
                st.runtimes.insert(stored.clone(), rt.clone());
                Ok(json!({"session_id": rt, "resumed": stored, "session_key": stored, "message_count": 0, "messages": [], "messages_omitted": true, "info": {}, "running": false, "status": "idle"}))
            }
            "session.activate" => match room_of(&st, p) {
                Some(stored) => Ok(json!({"session_id": p["session_id"], "session_key": stored, "messages": [], "messages_omitted": true, "info": {}})),
                None => Err((4001, "session not found")),
            },
            "session.events.since" => {
                // contracts/sessions.py: `last_seen` (not `seq`); other unknown keys are refused
                let keys_ok = p.as_object().unwrap().keys().all(|k| ["session_id", "profile", "last_seen", "replay_epoch"].contains(&k.as_str()));
                let Some(last) = p["last_seen"].as_u64().filter(|_| keys_ok) else { return Err((-32602, "invalid params")) };
                let ring = st.events.get(p["session_id"].as_str().unwrap_or("")).cloned().unwrap_or_default();
                let ev: Vec<Value> = ring.into_iter().filter(|e| e["seq"].as_u64().unwrap() > last).collect();
                let latest = st.events.get(p["session_id"].as_str().unwrap_or("")).map_or(0, |r| r.len());
                Ok(json!({"events": ev, "count": ev.len(), "latest_seq": latest, "truncated": false, "epoch": st.epoch, "open_requests": st.open_requests.iter().filter(|r| r["runtime"] == p["session_id"]).map(|r| json!({"id": r["id"], "method": r["method"], "params": r["params"]})).collect::<Vec<_>>()}))
            }
            "prompt.submit" => {
                if st.hang_prompt { return Err((i64::MIN, "hang")) }
                if let Some(c) = st.prompt_error { return Err((c, "refused")) }
                if room_of(&st, p).is_none() { return Err((4001, "session not found")) }
                st.prompts.push(p.clone());
                Ok(json!({"status": "streaming", "user_row_id": st.prompts.len()}))
            }
            "pocket.work.list" if has_features => Ok(json!({"stored_session_id": p["stored_session_id"], "profile": p["profile"], "project_id": p["project_id"], "unavailable": 0, "next_cursor": null,
                "refs": [{"source_row_id": 9, "source_message_uid": "m-9", "origin_session_id": "o1", "kind": "kanban", "board": "main", "task_id": "t-1", "profile": p["profile"], "project_id": p["project_id"]}]})),
            "pocket.work.get" if has_features => {
                let mut v = scope(p["stored_session_id"].as_str().unwrap_or(""));
                v["ref"] = json!({"source_row_id": 9, "source_message_uid": p["source_message_uid"], "origin_session_id": "o1", "kind": "kanban", "board": "main", "task_id": "t-1", "profile": p["profile"], "project_id": p["project_id"]});
                v["task"] = json!({"id": "t-1", "title": {"text": "Trace flaky test", "truncated": false}, "status": "done", "assignee": "bot", "result": {"text": "fixed", "truncated": false}});
                v["runs"] = json!([{"id": 3, "profile": "bot", "status": "done", "outcome": "ok", "summary": "tidy", "summary_truncated": false, "started_at": 1.0, "ended_at": 2.0, "last_heartbeat_at": null}]);
                v["events"] = json!([]);
                v["has_more_runs"] = json!(false);
                v["has_more_events"] = json!(false);
                v["controls"] = json!({"pause_after_round": false});
                Ok(v)
            }
            "pocket.results.list" if has_features => Ok(json!({"stored_session_id": p["stored_session_id"], "profile": p["profile"], "project_id": p["project_id"], "unavailable": 0, "next_cursor": null, "refs": [fake_result(p)]})),
            "pocket.results.read" if has_features => {
                let (off, len) = (p["offset"].as_u64().unwrap() as usize, p["length"].as_u64().unwrap() as usize);
                let data: &[u8] = if st.corrupt_result { b"hellx" } else { b"hello" };
                let chunk = &data[off..data.len().min(off + len)];
                Ok(json!({"stored_session_id": p["stored_session_id"], "profile": p["profile"], "project_id": p["project_id"], "ref": fake_result(p),
                    "offset": off, "data_base64": B64.encode(chunk), "eof": off + chunk.len() == data.len()}))
            }

            "session.create" => {
                st.created += 1;
                let stored = format!("new{}", st.created);
                let rt = Self::runtime_of(&stored);
                st.runtimes.insert(stored.clone(), rt.clone());
                if let Some(t) = p["title"].as_str() {
                    st.titles.insert(stored.clone(), t.to_owned());
                }
                Ok(json!({"session_id": rt, "stored_session_id": stored, "message_count": 0, "messages": [], "info": {}}))
            }
            "session.interrupt" => match room_of(&st, p) {
                Some(stored) => {
                    let was = st.active_status.get(&stored).is_some_and(|s| s == "working");
                    st.active_status.insert(stored, "idle".into());
                    Ok(json!({"status": if was { "interrupted" } else { "not_interrupted" }, "interrupted": was}))
                }
                None => Err((4001, "session not found")),
            },
            "session.control.read" | "session.control" => {
                if room_of(&st, p).is_none() { return Err((4001, "session not found")) }
                if method == "session.control" {
                    let action = p["action"].as_str().unwrap_or("");
                    let Some(g) = st.goal.as_mut() else { return Err((4004, "no goal")) };
                    match action {
                        "goal.pause" => g["status"] = json!("paused"),
                        "goal.resume" => g["status"] = json!("active"),
                        "goal.unwait" => g["wait_barrier"] = Value::Null,
                        "goal.clear" => st.goal = None,
                        _ => return Err((4004, "unknown action")),
                    }
                }
                let control = json!({"goal": st.goal, "loop": null, "heartbeat": null, "revision": if st.goal.is_some() { "rev1" } else { "" }, "updated_at": 0});
                if method == "session.control" {
                    Ok(json!({"control": control, "dispatch": {"type": null, "output": null, "notice": null, "message": null, "display": null}}))
                } else {
                    Ok(json!({"control": control}))
                }
            }
            "approval.pending" => Ok(json!({"approvals": st.approvals})),
            "approval.respond" => {
                if room_of(&st, p).is_none() { return Err((4001, "session not found")) }
                let rid = p["request_id"].as_str().map(str::to_owned);
                let before = st.approvals.len();
                st.approvals.retain(|a| rid.as_deref().is_some_and(|r| a["request_id"] != r));
                let resolved = before - st.approvals.len();
                st.answers.push(json!({"approval": p["choice"], "request_id": rid}));
                Ok(json!({"resolved": resolved}))
            }
            "request.answer" => {
                st.answers.push(p.clone());
                Ok(json!({"status": if p["id"] == "gone" { "expired" } else { "ok" }}))
            }
            "owner_inbox.list" if !has_owner_inbox(&st) => match st.inbox.clone() {
                Some(v) => Ok(v),
                None => Err((-32601, "Method not found")),
            },
            "pocket.owner_inbox.list" if has_owner_inbox(&st) => st.inbox.clone().ok_or((-32601, "Method not found")),
            "pocket.owner_inbox.decide" | "pocket.owner_inbox.receipt" if has_owner_inbox(&st) => Ok(json!({"protocol": "pocket-owner-decision-v1", "profile_name": p["profile_name"], "session_id": p["session_id"], "project_id": p["project_id"],
                "instance_id": p["instance_id"], "authority_epoch": p["authority_epoch"], "execution_generation": p["execution_generation"], "prompt_id": p["prompt_id"], "kind": p["kind"],
                "question_id": p["question_id"], "choice_id": p["choice_id"], "intent_id": p["intent_id"], "state": "applied"})),
            "owner_inbox.respond" => {
                st.answers.push(p.clone());
                Ok(json!({"status": "resolved"}))
            }
            "pocket.files.begin" | "pocket.files.write" | "pocket.files.status" | "pocket.files.seal" if has_features => {
                let req = p["request_id"].as_str().unwrap_or("").to_owned();
                let snap = |b: &Value, state: &str| json!({"bundle_id": b["bundle_id"], "request_id": req, "prompt_sha256": b["prompt_sha256"], "state": state,
                    "files": b["files"].as_array().unwrap().iter().map(|f| json!({"file_id": f["file_id"], "name": f["name"], "mime": f["mime"], "size": f["size"], "sha256": f["sha256"], "offset": f["offset"]})).collect::<Vec<_>>()});
                match method {
                    "pocket.files.begin" => {
                        let files: Vec<Value> = p["files"].as_array().unwrap().iter().map(|f| { let mut f = f.clone(); f["offset"] = json!(0); f }).collect();
                        let bundle = json!({"bundle_id": format!("{:032x}", st.bundles.len() + 1), "prompt_sha256": p["prompt_sha256"], "files": files, "state": "uploading", "data": {}});
                        let out = snap(&bundle, "uploading");
                        st.bundles.insert(req, bundle);
                        Ok(out)
                    }
                    _ => {
                        let Some(b) = st.bundles.get_mut(&req) else { return Err((4004, "NOT_FOUND")) };
                        if p.get("bundle_id").is_some_and(|x| !x.is_null()) && p["bundle_id"] != b["bundle_id"] { return Err((4004, "NOT_FOUND")) }
                        if method == "pocket.files.write" {
                            let bytes = B64.decode(p["data_base64"].as_str().unwrap_or("")).map_err(|_| (4004, "INPUT"))?;
                            let id = p["file_id"].clone();
                            let f = b["files"].as_array_mut().unwrap().iter_mut().find(|f| f["file_id"] == id).ok_or((4004, "INPUT"))?;
                            if f["offset"] != p["offset"] { return Err((4004, "OFFSET")) }
                            let new = f["offset"].as_u64().unwrap() + bytes.len() as u64;
                            if new > f["size"].as_u64().unwrap() { return Err((4004, "SIZE")) }
                            f["offset"] = json!(new);
                            let key = id.as_str().unwrap().to_owned();
                            b["data"].as_object_mut().unwrap().entry(key).or_insert_with(|| json!([])).as_array_mut().unwrap().extend(bytes.iter().map(|x| json!(x)));
                        }
                        if method == "pocket.files.seal" {
                            if b["files"].as_array().unwrap().iter().any(|f| f["offset"] != f["size"]) { return Err((4004, "STATE")) }
                            b["state"] = json!("sealed");
                        }
                        let state = b["state"].as_str().unwrap().to_owned();
                        Ok(snap(b, &state))
                    }
                }
            }
            "pocket.prompt.submit" | "pocket.prompt.status" if has_features => {
                let bundle = p["bundle_id"].as_str().unwrap_or("");
                if method == "pocket.prompt.submit" {
                    use sha2::{Digest, Sha256};
                    let want = st.bundles.values().find(|b| b["bundle_id"] == p["bundle_id"]).map(|b| b["prompt_sha256"].clone());
                    if want.is_some_and(|w| w != json!(format!("{:x}", Sha256::digest(p["text"].as_str().unwrap_or("").as_bytes())))) { return Err((4004, "INTEGRITY")) }
                    if st.bundles.values().find(|b| b["bundle_id"] == p["bundle_id"]).is_some_and(|b| b["state"] != "sealed") { return Err((4004, "STATE")) }
                }
                let (state, receipt) = if method == "pocket.prompt.submit" { ("queued", json!({"user_row_id": 11})) } else { ("completed", json!({"user_row_id": 11, "final_assistant_row_id": 12})) };
                Ok(json!({"request_id": p["request_id"], "bundle_id": bundle, "prompt_sha256": st.bundles.values().find(|b| b["bundle_id"] == p["bundle_id"]).map_or_else(|| "0".repeat(64), |b| b["prompt_sha256"].as_str().unwrap().to_owned()), "operation_id": format!("file-bundle:{bundle}"), "state": state, "error": null, "receipt": receipt}))
            }
            _ => Err((-32601, "Method not found")),
        }
    }

    async fn ws(&self, s: TcpStream) {
        let tickets = self.st.clone();
        let cb = move |req: &Request, mut resp: Response| -> Result<Response, ErrorResponse> {
            let protos: Vec<String> = req.headers().get("sec-websocket-protocol").and_then(|v| v.to_str().ok()).unwrap_or("").split(',').map(|p| p.trim().to_owned()).collect();
            let ticket_ok = protos.iter().filter_map(|p| p.strip_prefix("hermes-gateway-ticket.")).any(|t| tickets.lock().unwrap().tickets.remove(t));
            if !protos.iter().any(|p| p == "hermes-gateway-v1") || !ticket_ok {
                return Err(http::Response::builder().status(401).body(None).unwrap());
            }
            resp.headers_mut().insert("sec-websocket-protocol", "hermes-gateway-v1".parse().unwrap());
            Ok(resp)
        };
        let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(s, cb).await else { return };
        let mut rx = self.bus.subscribe();
        let ready = {
            let mut st = self.st.lock().unwrap();
            st.ws_total += 1;
            st.ws_live += 1;
            st.ws_max = st.ws_max.max(st.ws_live);
            let mut payload = json!({"skin": {}, "change_events": true, "heartbeat": true, "replay_epoch": st.epoch});
            if let Some(f) = &st.features {
                payload["features"] = f.clone();
            }
            if st.canonical {
                payload["session_authority"] = json!(true);
            }
            json!({"jsonrpc": "2.0", "method": "event", "params": {"type": "gateway.ready", "payload": payload}})
        };
        let _ = ws.send(Message::Text(ready.to_string())).await;
        loop {
            tokio::select! {
                m = ws.next() => {
                    let Some(Ok(Message::Text(t))) = m else { break };
                    let v: Value = serde_json::from_str(&t).unwrap();
                    if v.get("method").is_none() {
                        self.st.lock().unwrap().client_replies.push(v); // answer to a server request
                        continue;
                    }
                    let id = v["id"].clone();
                    let reply = match self.rpc(v["method"].as_str().unwrap(), &v["params"]) {
                        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
                        Err((i64::MIN, _)) => break, // die without answering
                        Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
                    };
                    if ws.send(Message::Text(reply.to_string())).await.is_err() { break }
                }
                b = rx.recv() => match b {
                    Ok(Bus::Ev(p)) => { let _ = ws.send(Message::Text(json!({"jsonrpc": "2.0", "method": "event", "params": p}).to_string())).await; }
                    Ok(Bus::Req(r)) => { let _ = ws.send(Message::Text(r.to_string())).await; }
                    Ok(Bus::Drop) => break,
                    Err(_) => {}
                },
            }
        }
        self.st.lock().unwrap().ws_live -= 1;
    }
}

fn has_owner_inbox(st: &St) -> bool {
    st.features.as_ref().is_some_and(|f| f["pocket_owner_inbox"] == "v1")
}

fn room_of(st: &St, v: &Value) -> Option<String> {
    v["session_id"].as_str().and_then(|r| st.runtimes.iter().find(|(_, rt)| rt.as_str() == r).map(|(s, _)| s.clone()))
}

fn fake_result(p: &Value) -> Value {
    json!({"artifact_id": "a".repeat(32), "source_row_id": 7, "source_message_uid": "m-9", "tool_call_uid": "tc", "origin_session_id": "o1",
        "profile": p["profile"], "project_id": p["project_id"], "name": "report.txt", "mime": "text/plain", "size": 5, "sha256": hello_sha(), "created_at": 5.5})
}

fn hello_sha() -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(b"hello"))
}
