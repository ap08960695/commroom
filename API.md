# commroom-core public API

All async, tokio. Crate root exports: `Manager, Client, SessionSummary, Message, Submitted, Event, Grant, Error, role_label,
CredentialStore, FileStore, MemoryStore`. Modules: `store`, `pocket`, `live`, `signin`, `rpc`, `http`.

Wire shapes in this file are VERIFIED against the real sources (see "Verification" at the end). Paths are repo-relative to
the Pocket client (`hermes-pocket/src/...`) and the gateway (`hermes-dev/...`).

## Facade for the UI: `session::Manager`
```rust
let store: Arc<dyn CredentialStore> = Arc::new(FileStore::new(config_dir));   // 0600 files, atomic writes
let m = Manager::new(store, |url| open_browser(url));
let mut events = m.events().unwrap();            // ONE stream, survives refresh, reconnect and live restart (take once)
if !m.restore().await? { m.sign_in("https://gateway.example").await?; }
// restore(): Ok(false) nothing stored; Err(SessionExpired) = stored grant is dead (removed) -> sign_in
let rooms = m.rooms().await?;                    // Vec<SessionSummary>, newest activity first
let msgs  = m.messages(&rooms[0].id).await?;     // latest page; also follows the room live
let sent  = m.send(&rooms[0].id, "text").await?; // Submitted { queued, user_row_id }
m.sign_out()?; m.is_signed_in(); m.client()      // Client for pocket.* / active_list
let bots = m.bots();                             // sync, from the last rooms(): one Bot { role, room_ids, updated_at } per role label
let board = m.jobs("room").await?;               // Jobs { supported, jobs: Vec<Job>, files: Vec<ResultFile> }
match m.send_draft("room", text).await { Ok(s) => .., Err(e) => if e.can_restore() { draft = e.text } }
```
- Ownership: every method takes `&self`; share one `Arc<Manager>` between tasks. The Manager is the single owner of the gateway
  `Client` and its live connection (`Client::start_live*` takes `&self` and REPLACES the running connection, so never start another
  one next to the Manager). It restarts live itself after a refused ticket; the UI never restarts it.
- `jobs(room)` (needs a live connection; wait for `Event::Connected`): `pocket.work.list` (newest 20) + one `pocket.work.get` each, and
  `pocket.results.list`. `Job { id, title, status, assignee (readable role label), room_id }`, `ResultFile { name, mime, size, room_id }`.
  A gateway without the Pocket features gives `supported: false` and empty lists (not an error); a room unknown to the cache is
  looked up with `Client::session`. A room without a profile yields `Json` (Pocket needs one).
- `bots()`: rooms grouped by readable role label (rooms without a role are "General"), newest activity first. Never exposes a profile id.
- `send_draft(room, text: String)`: like `send`, but `Err(SendError { error, text })` returns the original text. `can_restore()` is false
  only for `UnknownOutcome` (the prompt may be queued: read `messages(room)` before offering a resend); every other error means
  nothing was queued, so put `text` back in the composer.
- Grants are saved after sign-in and after every refresh. Reads refresh ahead of expiry (60 s margin) and once on 401.
- `Event::AuthExpired` on the stream = signed out, sign in again (the stored grant is removed only when the gateway said the
  session is dead; on a network failure it is kept and `restore()` can be retried).
- Replay watermarks (`(epoch, seq)` per room) are persisted through the same store.

## Credential stores
`CredentialStore` (load/save/clear grant, load/save watermarks): `FileStore` (0600 files), `MemoryStore`, and in crate
`commroom-secrets` (the only crate that depends on `keyring`):
```rust
let store = commroom_secrets::KeychainStore::open_or_file(config_dir);   // Arc<dyn CredentialStore>
```
`KeychainStore` keeps the grant JSON in the OS keychain (service `io.github.ap08960695.commroom`, user `grant`) and the
secret-free watermarks in `seqs.json` under `config_dir`. `open_or_file` probes the keychain once; with no usable backend
(headless, no secret service, locked) it logs one `tracing::warn!` line and returns a `FileStore` on the same dir. `KeychainStore::new`
returns `Err(Storage)` instead of falling back. Errors name the kind only. Note: an existing `grant.json` is not migrated into the keychain.

## Fake gateway for downstream tests (feature `test-util`)
```toml
[dev-dependencies]
commroom-core = { path = "../commroom-core", features = ["test-util"] }
```
`commroom_core::testutil::{Fake, St, all_features}`: `Fake::start().await` binds 127.0.0.1:0; `f.origin()` is the `http://` origin (loopback http
is allowed); rooms `s1` (role Release Captain, runtime `rt-s1`) and `s2` (no role); good token `at1`, refresh `rt1` -> `at2`/`rt2`.
Helpers: `push_event(room, kind)`, `drop_connections()`, `restart()` (new epoch), `revoke(token)`, `server_request()`, `rpc_methods()`,
`rpc_params(m)`, and the shared state `f.st` (`features = Some(all_features())` turns on `pocket.*`, `prompt_error`, `hang_prompt`,
`refresh_dead`, `prompts`, ...). Test code only: it panics on I/O errors. Sign-in needs a "browser" closure that GETs the redirect URL
(see `tests/manager.rs::browser`). The live socket connects asynchronously: wait for `Event::Connected` before `jobs`/`send`.

## Events (`Event`)
- `Connected`, `Disconnected`, `Reconnecting { attempt, delay }`: drive a status chip.
- `Gateway { session_id, seq, kind, data }`: `session_id` is the STORED room id (the id from `rooms()`); `kind` e.g.
  `message.start`, `message.delta`, `message.complete`; `data` is the raw event params (`payload` inside). De-duplicated
  by `seq`; replay after a reconnect is transparent.
- `Resync { session_id }`: events may have been missed (first attach, replay window exceeded, seq gap, gateway restart):
  call `messages(room)` again.
- `AuthExpired`: see above.

## Private gateway CA (`TlsConfig`)
The gateway may be served with a private CA. Trust = built-in public roots (webpki) PLUS the optional extra CA; the
extra CA only adds trust anchors. Certificate and host name are always verified, nothing can switch that off, and plain
http stays loopback-only (`Error::Insecure` otherwise).
```rust
let tls = TlsConfig::from_pem_file(Path::new(ca_pem))?;   // or from_pem(&bytes); >=1 certificate, <=256 KiB
let m = Manager::with_tls(store, open, tls);               // sign_in + restore use it; m.set_tls(..) swaps it for the next one
let c = Client::with_tls(origin, grant, &tls)?;            // also Client::sign_in_with_tls, Http::with_tls
```
It reaches REST (reqwest `add_root_certificate`) and the live socket (`Rpc::connect_url_with_tls`, tokio-tungstenite
`Connector::Rustls` built from webpki roots + the extra CA). `new`/`sign_in`/`connect_url` without TLS keep working (no extra CA).
Errors: `Error::Tls(text)` is plain English and never holds a path: file problems ("could not be read", "no certificate",
"damaged", "too large") and "The gateway's certificate is not trusted" (handshake failure, REST or wss).
UI: Settings field "Extra CA certificate (PEM file)" -> `Settings.extra_ca_path` -> `Backend::set_extra_ca` before `sign_in`.
Tests: `testutil::TestCa::generate` (openssl CLI, throw-away keys in a temp dir) + `Fake::start_tls(&ca)`.

## Client (lower level)
```rust
let c = Client::new(origin, grant)?;             // or Client::sign_in(origin, open, wait).await?; Clone is cheap
c.on_grant(hook);                                 // called with each refreshed Grant: persist it
c.sessions(profile, limit).await?                 // limit clamped to 1..=100
c.session(id, profile).await?  c.messages(id, profile).await?
let ev = c.start_live();  // or start_live_with(marks, sink); ONE connection per Client; restart replaces the old one
c.watch(id, profile);  c.attach(id, profile).await? -> runtime id;  c.active_list(profile).await?
c.prompt_submit(id, profile, text).await? -> Submitted
c.refresh().await?; c.ensure_fresh().await?       // explicit / proactive refresh
```
`profile` is the raw routing key kept inside `SessionSummary` (crate-private, never shown); `Manager` supplies it.

## Types
- `SessionSummary { id, title ("Untitled" if empty), role (readable label), updated_at: Option<f64>, project_id: Option<String>, context_known: bool }`
- `Message { id, role: "user"|"assistant"|"tool", text, at }` (other roles and `display_kind == "hidden"` rows are dropped).
- `Grant { access_token, refresh_token, expires_at: u64 (secs; 0 = unknown), provider, user_id }`; `Debug` prints `Grant(<redacted>)`.
- `Submitted { queued, user_row_id }`.

## Errors
`UnknownOutcome` (a `prompt_submit` lost its connection after being queued, or returned an unreadable answer, or any RPC
error except 4090/4124): do NOT resend; read `messages(id)` and look for the prompt. `Rpc{4090|4124}` = refused before anything
was queued. `Closed` = nothing sent, safe to retry. `SessionExpired` = sign in again. `Unsupported` = the gateway did not
advertise the capability. `Storage`, `Insecure`, `TooLarge`, `Status{..}`, `Rpc{..}`, `Json`, `Timeout`, `Ws`.
Messages never contain URLs or tokens.

## Behaviour guarantees
- http: single origin, no cookies, redirects never followed, bodies capped 64 KiB under `/auth/` and `/api/auth/`, 2 MiB
  elsewhere, 64 KiB request bodies.
- rpc: subprotocols `hermes-gateway-v1` + `hermes-gateway-ticket.<ticket>`; ids unique per process; outgoing frames
  <= 1 MiB (prompts <= 1 MiB - 1 KiB), incoming <= 8 MiB; every frame must be `jsonrpc: "2.0"` (else the socket is closed);
  a server->client request is answered `-32601`, except `approval` and `clarify` (see "Lane core5"). 30 s per call, 300 s for `pocket.prompt.submit`.
- live: one owner task = one socket. Backoff 0.5 s * 2^n capped 30 s, half-jittered; counter resets only after a connection
  lived >= 10 s. Handshake: wait for `gateway.ready` (10 s), then per followed room, sequentially:
  `session.active_list` -> `session.activate` (runtime live) or `session.resume` (stored id -> runtime id) ->
  `session.events.since {session_id: runtime, last_seen}`. A refused ticket: refresh, retry once, then `AuthExpired`.
- Pocket-only request keys (`observe_only`, `preserve_work_on_disconnect`) and every `pocket.*` method are used only when
  `gateway.ready.payload.features` advertises them; otherwise no key is sent / `Error::Unsupported`.

## Wire shapes (verified)
- Sign-in: `GET /auth/native/authorize?redirect_uri=http://127.0.0.1:<port>/callback&state&code_challenge&code_challenge_method=S256`;
  callback `?code&state` only. `POST /auth/native/token {code, code_verifier}` -> `{access_token, refresh_token, token_type:"Bearer",
  expires_at (number, secs), provider, user_id}`; 400 = bad code. `POST /auth/native/refresh {refresh_token, provider, strict_provider}`
  -> same body; 401 `{error:"session_expired"}` = sign in again; 503 = provider unreachable.
- `GET /api/auth/me` -> `{user_id, provider, email, display_name, org_id, expires_at}`: user id AND provider must equal the grant's.
- `POST /api/auth/ws-ticket` -> `{ticket, ttl_seconds}` (ticket `[A-Za-z0-9_-]+`, single use, 30 s).
- `GET /api/sessions?profile&limit(<=100)&order=recent|created&pocket_context=true` -> `{sessions:[{id,title,profile,last_active,
  started_at,preview,project_id?,pocket_context_known?,...}], total, limit, offset, storage:{<profile>:"corrupt"}}`.
- `GET /api/sessions/{id}?profile&pocket_context=true` -> the session object (not wrapped).
- `GET /api/sessions/{id}/messages?profile&limit<=500&order=oldest|latest&inline_images=false` -> `{session_id, profile,
  messages:[{id, role, content, display_content?, display_kind?, timestamp (secs), message_uid?}], pagination}`.
- WS frames: JSON-RPC 2.0 text. First frame `event` `{type:"gateway.ready", payload:{replay_epoch, heartbeat, features?}}`.
  Notifications: `{method:"event", params:{type, session_id: RUNTIME id, seq (per runtime session), payload}}`.
- `gateway.ping` -> `{ok:true}`. `session.active_list {profile}` -> `{sessions:[{id (runtime), session_key (stored), current,
  last_active, message_count, model, preview}]}`. `session.resume {session_id: stored, profile, omit_messages, inline_images}` and
  `session.activate {session_id: runtime, profile, omit_messages}` -> `{session_id (runtime), session_key (stored), ...}`.
  `session.events.since {session_id: runtime, profile, last_seen}` -> `{events, latest_seq, truncated, count, epoch, open_requests}`.
  `prompt.submit {session_id: runtime, profile, text, queued:true}` -> `{status: streaming|queued, user_row_id?}`.
- `pocket.work.list/get`, `pocket.results.list/get/read`, `pocket.prompt.submit/status`: shapes in `src/pocket.rs`.

## Pocket extensions (`pocket` module; `Client::work_list/work_get/results_list/results_read/pocket_prompt_submit/pocket_prompt_status`)
- Need `features.scoped_work`, `scoped_results`, `request_bound_files` respectively.
- Params always carry `session_id` (runtime), `stored_session_id`, `profile`, `project_id` (may be null); replies must echo
  profile, stored id and project id or the call fails (`Json`).
- `pocket_prompt_submit` needs a sealed bundle id (made by `send_with_files`, see "Lane core5"). `pocket.results.get`
  is not exposed (the list rows already carry the descriptor).

## Verification
Client: `hermes-pocket/src/gateway/{authHttp,authTypes,config,nativeSignIn,reader,rpcChannel,liveConnection,liveTypes}.ts`,
`services/{promptDelivery,filePromptDelivery,promptInput}.ts`, `work/{protocol,liveReader}.ts`, `results/{protocol,liveReader}.ts`.
Server (`hermes-dev`): `hermes_cli/dashboard_auth/routes.py`, `hermes_cli/web_routers/sessions.py`, `hermes_cli/web_server_boundary.py`,
`gateway/run_api.py`, `tui_gateway/{ws,event_replay,methods_session}.py`, `tui_gateway/contracts/*`. The checked-out tree has no
`pocket.*` handlers, no `features` and no `pocket_context`; those exist on branch `lane/codex-gateway-hardening` (read with
`git grep`/`git show`, not checked out): `tui_gateway/contracts/events.py` (features), `hermes_cli/web_routers/sessions.py`
(`pocket_context`), and tests `tests/tui_gateway/test_pocket_{file,work,result}_rpc.py` (method names only). The exact
server-side reply shapes of `pocket.work/results/prompt` were verified against the Pocket client only.

### Corrections made (core, fake gateway and this file)
1. List query `order=desc` -> `order=recent` (server answers 400 for anything but `created|recent`); `limit` clamped to 100 (server 422 above).
2. `session.events.since` param `seq` -> `last_seen`; result `{events, latest_seq, truncated, count, epoch}` (was `{events}`).
3. Events/`events.since`/`prompt.submit` use the RUNTIME id from `resume`/`activate`; core had used the stored id. Core now maps both ways.
4. `gateway.ready` first frame (with `replay_epoch`, `features`) is awaited; seq watermarks are per epoch and reset on a gateway restart.
5. Seqs are per runtime session, not global (fake gateway too).
6. Server->client requests (frame with `method` and `id`) were treated as replies/dropped; now answered `-32601`.
7. Incoming frame cap 1 MiB -> 8 MiB (outgoing stays 1 MiB; prompts 1 MiB - 1 KiB).
8. `Grant.expires_at` opaque Value -> `u64` secs; `token_type` must be `Bearer`; token/refresh bodies validated; `/api/auth/me` provider
   match is now strict (was optional); refresh with an empty refresh token is `SessionExpired`; 400 on the token endpoint is `SignIn`.
9. `/api/auth/ws-ticket` reply: `ttl_seconds` required, ticket charset checked.
10. Sessions list: wrapped only as `{sessions}` (the bare array and `data`/`object:list` shapes were guesses); detail is unwrapped; rows carry `profile`.
11. Messages: query `limit=100&order=latest&inline_images=false&profile`; text from `display_content` before `content`; block lists show only `type:"text"`;
    only user/assistant/tool rows; hidden rows dropped; envelope key is `messages`.
12. `prompt.submit` params `{session_id: runtime, profile, text, queued:true}`; reply `{status, user_row_id}`; 4090/4124 refused, other errors unknown outcome.
13. `gateway.ping` result must be `{ok:true}`.
14. `strict_provider` in the refresh body is ignored by this gateway's body model (`_NativeRefreshBody`): identity is guarded by the post-refresh
    `/api/auth/me` check. The provider discovery gate (`native_strict_refresh`, redirect-uri list) is Pocket-only and not used.
15. Still true and unchanged: PKCE authorize/token shapes, loopback redirect rules, subprotocol pair, ticket single use, no `Origin` header sent.

## Lane core5: the 17 new capabilities (all on `Manager`, `&self`, async unless noted)
Errors: every `Error` has `e.plain()` (one English sentence, no URL/token/path/raw id). No `Error` variant was added (the UI matches them
exhaustively): local file problems are `Storage("file ...")`, gateway refusals of a file call are `Rpc { message: "QUOTA" | "SIZE" | ... }`;
`plain()` maps both. No `Event` variant was added either: approvals and questions arrive as `Event::Gateway` and `event.typed()` parses them.

| Row | Method | Wire | Notes |
|---|---|---|---|
| A4 | `rooms_page(offset, Archived::{Exclude,Only,Include}) -> RoomPage{rooms,next_offset,has_more}` | `GET /api/sessions?limit=50&offset&archived&order=recent` | pages merge into the routing cache; `rooms()` still replaces it with page 1. On an account-grant (Pocket) profile the gateway answers its own list (`pocket_session_context.py`: `archived=0` only, `offset` honoured), so `archived=Only` is also filtered client-side and shows nothing there |
| A6 | `messages_page(room, offset) -> MessagePage{messages,next_offset,has_more}` | `GET .../messages?order=latest&limit=100&offset` | offset 0 = newest 100 rows; pass `next_offset` for older. Offsets count gateway rows (hidden rows included) |
| A6 | `messages_around(room, row_id) -> Vec<Message>` | `GET .../messages/around?row_id&limit=120` | `row_id` = `Message::id` parsed as a number |
| A14 | `new_chat(role: Option<&str>, title) -> SessionSummary` | `session.create {profile?, title?}` | `role` is a label from `bots()`; unknown/None = default bot. The new room is followed at once and takes `send` immediately; it is listed by `rooms()` after its first prompt |
| A15 | `interrupt(room) -> bool` | `session.interrupt {session_id: runtime, profile}` | `false` = nothing was running |
| A29 | `Event::typed() -> Option<Typed>` (sync) | server request `approval` / `clarify`, events `request.cancel`, `approval.cancelled` | `Typed::{Approval(ApprovalRequest), Clarify(ClarifyRequest), Cancelled{..}, ApprovalsCancelled{..}}`; replayed after every reconnect (UI dedupes by `rpc_id`) |
| A29 | `approvals(room) -> Vec<ApprovalRequest>` | `approval.pending {session_id, profile}` | poll / resync |
| A29 | `approve(room, request_id, Choice::{Once,Session,Always,Deny}) -> u64` | `approval.respond {session_id, profile, choice, request_id}` | returns how many it released (0 = already ended). Lost reply = `UnknownOutcome` |
| A29 | `answer(room, rpc_id, &BTreeMap<qid,text>) -> bool` | `request.answer {id, result:{answers}}` | empty map skips; `false` = already ended |
| A30 | `inbox() -> Vec<InboxItem>`, `inbox_respond(&item, &InboxAnswer::{Choice(id),Text(t)}) -> Decision::{Applied,Refused,Unknown}`, `inbox_receipt(..)` | `pocket.owner_inbox.list {scope:"account"}` / `.decide` / `.receipt` when `gateway.ready.features.pocket_owner_inbox == "v1"` (`pocket_owner_decisions` for decide); else the desktop surface `owner_inbox.list` / `owner_inbox.respond` | `Err(Unsupported)` on -32601 / `permission_denied` / no feature. `InboxItem{bot (role label), kind approval\|clarify, summary, choices, free_text, decidable}`; routing keys and a per-item 32-hex `intent_id` stay crate-private, so asking twice with one item is at most one decision |
| A31/F6 | `send_files(room, text, &[Attachment]) -> Submitted` | `pocket.files.begin` -> `write` (256 KiB chunks) -> `seal` -> `pocket.prompt.submit` (`status` read-only after a lost write or submit) | needs `features.request_bound_files`; `Attachment::from_path / from_bytes` (images are files with an `image/*` mime); max 8 files, 100 MiB each, 200 MiB total, images 64 MiB; text must not be empty. `prompt_sha256` = SHA-256 of the UTF-8 prompt text |
| B2 | `search(q) -> Vec<SearchHit{id,title,snippet,updated_at,archived,bot}>` | `GET /api/sessions/search?q&limit=50[&profile]` | archived always included; with rooms of several bots cached it searches each bot's store (`bot` = role label) and makes each hit routable for `messages(id)`; hits of one store carry no bot |
| B5 | `rename(room, title)` | `PATCH /api/sessions/{id}` `{title}` | all of B5-B9 first read `GET .../mutation-snapshot` for the revision fence, then send `request_id` + `expected_revision` (+ `expected_generation`); one fresh retry on 409 (not `session_busy`); a lost connection is `UnknownOutcome` |
| B6 | `set_pinned(room, bool)` | PATCH `{pinned}` | `SessionSummary.pinned` |
| B7 | `set_archived(room, bool)` | PATCH `{archived}` | `SessionSummary.archived`; list with `rooms_page(.., Only \| Include)` |
| B8 | `delete(room)` | `DELETE /api/sessions/{id}?request_id&expected_revision` | caller confirms first; an already missing chat is success |
| B9 | `set_unread(room, bool)` | PATCH `{unread}` | `SessionSummary.unread` = row `unread` flag, else `last_active > last_read_at` |
| D2 | `room_state(room) -> BotState`, `bot_states() -> BTreeMap<role,BotState>` (sync), `refresh_states()` | `session.active_list` per bot (`status`: working/streaming/starting/resuming = Working, waiting = Blocked) + live events | `BotState::{Idle, Done, Working, Blocked}` (Blocked > Working > Done > Idle per bot). Events: `message.start/delta`, `tool.*` = Working; `message.complete` = Done (`status:error` = Blocked, `interrupted` = Idle); approval/clarify = Blocked; cancel / `approve` / `answer` = Working |
| E10 | `goal(room) -> Control{goal: Option<GoalView>, loop_status, heartbeat_status, revision}` | `session.control.read {session_id: runtime, profile}` | wait target ids are not exposed (`WaitBarrier{kind, reason, until_at}`) |
| E11 | `goal_action(room, GoalAction::{Pause,Resume,Clear,Unwait}) -> Control` | `session.control {action: goal.pause|resume|clear|unwait}` | UI confirms `Clear` |
| F2 | `save_result(&ResultFile, dest, overwrite) -> PathBuf`, `open_result(&ResultFile) -> PathBuf` | `pocket.results.read` chunks (not `/api/files/download`: it takes the token in the URL and hits the 2 MiB body cap) | `dest` = folder (name re-checked: no path parts, no control/bidi chars, no edge spaces) or a full path chosen by the caller; max 100 MiB; temp file `0600` next to the target, size + SHA-256 checked, then `hard_link` (no overwrite; `create_new` + copy where hard links are unavailable, e.g. exFAT) / `rename` (overwrite); `open_result` uses a fresh `0700` temp folder |

Client-level versions of all of these exist (`Client::sessions_page`, `messages_page`, `messages_around`, `search`, `mutate`, `create_session`, `interrupt`,
`control_read`, `goal_action`, `approvals_pending`, `approval_respond`, `clarify_answer`, `inbox`, `inbox_respond`, `send_with_files`, `save_result`, `open_result`).
Other additions: `Error::plain()`, `Active.status/current_tool`, `Features`-gated calls unchanged, `Event::typed()`, `testutil` helpers (`ask_approval`, `ask_clarify`,
`server_request_as`, `push_event_with`, and `St` fields `extra_rooms`, `history`, `flags`, `mutations`, `stale_once`, `goal`, `approvals`, `open_requests`, `inbox`,
`bundles`, `active_status`, `corrupt_result`).

### Corrections found while verifying lane core5 (sources: gateway branch `lane/codex-gateway-hardening`, Pocket client)
16. **Approvals never reached the owner.** The gateway withdraws an approval at once unless the socket sent `client.capabilities {server_requests:true}`
    (`methods_voice.py`, `server_requests.py::_unanswerable`), and core never sent it. Core now sends it after `gateway.ready`. It also used to answer every
    server->client request `-32601`, which also withdraws an approval: `approval`/`clarify` frames now go to the event stream; all other methods
    (`sudo`, `secret`, `vault.*`, `setup_beat`, ...) are still answered `-32601`. Methods are `approval` / `clarify` (not `approval.request`); ids `srq-<hex>`;
    `params.session_id` is the RUNTIME id. Answer with `approval.respond` / `request.answer`, not a reply frame. `open_requests` of `session.events.since`
    (ignored before) is replayed as events. Effect: until the UI renders cards, an approval now waits for its gateway timeout instead of being withdrawn.
17. **Sidebar writes are fenced.** `PATCH`/`DELETE /api/sessions/{id}` answer 409 `mutation_identity_required` without `request_id` and `expected_revision`
    (`web_server_sessions.py::_mutate_session_request`). The revision comes from `GET .../mutation-snapshot` (`{exists, runtime_revision, runtime_generation}`).
    FastAPI refusals carry a machine word in `detail`; `Http` now returns it as `Status.code` (lowercase words/underscores, <= 64 chars).
18. **Owner inbox.** TWO surfaces exist on the gateway branch. (a) `pocket.owner_inbox.list {scope:"account"}` / `.decide` / `.receipt`
    (`gateway/session_pocket_owner.py`, contract `tui_gateway/contracts/canonical_pocket_owner.py`): rooms with items `{execution_generation, prompt_id,
    kind: approval|clarification, question_id, summary, choices:[{id,label}], decidable}`; advertised as `features.pocket_owner_inbox = "v1"` and
    `pocket_owner_decisions = "v1"` (`session_pocket_rpc.ready_features`); a decision needs `instance_id`, `authority_epoch`, a 32-hex `intent_id`
    (applied at most once, repeat returns the receipt) and `choice_id` (`once`/`deny` for approvals, `text` + `answer_text` for a clarify without choices).
    (b) the desktop surface `owner_inbox.list` / `owner_inbox.respond` (`gateway/session_owner_inbox.py`; needs `session:operator`). Core uses (a) when
    advertised, else tries (b) and maps -32601 / `permission_denied` to `Unsupported`. Neither was run live.
19. **Two session contracts.** `session.create` / `session.interrupt` / `approval.respond` exist as a legacy contract (`sessions.py`, `prompt_voice.py`)
    and a canonical authority contract (`canonical_sessions.py`: interrupt needs `execution_generation`, approval needs `prompt_id` + `execution_generation`
    and no `request_id`). `ws.py::_dispatch_request` sends session verbs to the authority first and falls back to the legacy handler only on -32601.
    Core speaks the legacy shape (as its existing `resume` / `activate` / `prompt.submit` do) and the Pocket file/work/result features it already uses are
    advertised on the legacy-route `gateway.ready` (`_ready_capabilities`: "legacy attach, file and result capabilities remain absent" on the authority route).
    On a socket served by the authority (`gateway.ready` has `session_authority: true`) interrupt / approve / new chat are NOT supported by core and the
    gateway will refuse them with a validation error (`Rpc`).
20. **Messages paging.** `order=latest&offset=N&limit=L` skips the N newest display rows (`hermes_state_messages._display_rows_from_conn`: `ORDER BY display_order DESC LIMIT ? OFFSET ?`, then ascending), so the next page offset counts raw rows,
    hidden/system rows included; `MessagePage::next_offset` does that. Row ids are numeric (`Message::id`), which `messages/around?row_id` needs.
21. **List rows.** `archived=exclude|only|include` and `offset` are accepted; rows carry `archived`, `pinned` (0/1 or bool). Unread: PATCH `{unread}` sets
    `last_read_at` (0 = unread; NULL = read); whether list rows expose `last_read_at` or an `unread` flag is not proven in the source (core reads both).
22. **`session.active_list`** rows carry `status` (`idle|starting|waiting|working|streaming|resuming`) and, while running, `current_tool`; `waiting` = blocked on
    an open server request (approval/clarify).
23. **File bundles.** `prompt_sha256` = SHA-256 of the prompt text (Pocket `promptDigest`, UTF-8); `file_id` `[A-Za-z0-9_-]{1,80}`, `request_id` same charset,
    `bundle_id` 32 hex; `begin`/`write`/`seal`/`status` all answer one snapshot `{bundle_id, request_id, prompt_sha256, state: uploading|sealed|claimed, files:[{file_id,name,mime,size,sha256,offset}]}`;
    writes are exact-offset (a lost write: read `status`, continue from its offset).
