# Commroom vs. old Hermes Desktop: feature parity

Date 2026-12-17. Read-only research lane. Sources: old desktop docs (`features`, `desktop-feature-parity`, `desktop-usability`,
`focus-workspace`, `desktop-bot-settings`, `desktop-ssh-resources`, `bot-activity`, `design-bot-monitor`, `tracked-delivery`,
`deliverables-shelf`, `pocket-*`, `settings-*`, `shared-spaces`, release notes), gateway source `hermes-dev`, and this repo
(`API.md`, `README.md`, `crates/commroom-ui`). No old desktop (Electron) app source was available; behaviour comes from its docs.
No secrets, IPs or home paths are included.

## How to read the table
- **Gateway** column: `V` = method found in the checked-out gateway tree (branch `codex/goal-judge-accounting`).
  `V*` = found only on branch `lane/codex-gateway-hardening` (Pocket features; they must be advertised in
  `gateway.ready.payload.features`). `DOC` = described in old docs, not found in code. `UNKNOWN` = not found.
  `client` = old desktop did it locally, no gateway call needed.
- **Status**: done / partial / missing (Commroom today). **Size**: S (<1 day), M (1-3 days), L (>3 days or needs gateway work).
- **Prio**: `must` = v1.0.0-must, `v1.x` = later, `drop` = drop candidate (reason in the row or in section 3).
- REST paths below are gateway paths; RPC names are JSON-RPC methods over the `/api/ws` socket.
- Where the old doc says a feature is a "mock" or "not live", the gateway column says so.

## 1. Feature table

### A. Chat and sessions
| # | Feature | Old behaviour | Gateway | Commroom | Size | Prio |
|---|---|---|---|---|---|---|
| A1 | Sign-in | Native login to a gateway, token reused | `/auth/native/*`, `/api/auth/me` V | done (PKCE + keychain via `commroom-secrets`, file fallback; fake gateway; keychain tested with the mock backend only; not run on real gateway) | - | must |
| A2 | Private CA / http loopback rule | Connect to a gateway behind own CA | client | done (extra CA PEM; TLS tests with a generated CA; not run on real gateway) | - | must |
| A3 | Rooms list (saved chats) | Recent chats, newest first | `GET /api/sessions` V | done (50 per page, archived included; e2e vs fake; not run on real gateway) | - | must |
| A4 | Load older chats | History dialog pages 50 at a time, "Load older" | `GET /api/sessions` offset/limit V | done ("Load older chats" pages of 50; e2e vs fake; not run on real gateway) | S | must |
| A5 | Open chat, read messages | Message feed with roles | `GET /api/sessions/{id}/messages` V, `session.resume` V | done (newest 100 rows; e2e vs fake) | - | must |
| A6 | Older messages in a chat | Scroll back through the whole transcript | `/messages` order/limit, `/messages/around` V | done ("Load older messages" by row offset; loaded pages are dropped when a new reply re-reads the room; e2e vs fake) | S | must |
| A7 | Live reply streaming | Deltas shown while the bot types | event `message.start/delta/complete` V | done (events; e2e vs fake; not run on real gateway) | - | must |
| A8 | Reconnect and replay | Resume after drop without loss | `session.events.since` V | done (capped backoff, replay, resync; e2e vs fake) | - | must |
| A9 | Connection status chip | Device, profile, Connected/Connecting/Not connected row | client | done (live chip: connecting / connected / reconnecting / offline; device = host name or "This computer"; profile = role of the open room; e2e vs fake) | S | must |
| A10 | Send message | Composer, Enter to send | `prompt.submit` V | done (e2e vs fake) | - | must |
| A11 | Draft restore on failed send | Refused send puts text back; unknown outcome warns | `prompt.submit` errors 4090/4124 V | done (`send_draft`; e2e vs fake) | - | must |
| A12 | Unknown-outcome reconcile | Failed message review, "send as new" confirm | `/messages` V | partial (unchanged by lane chat: API only, no UI flow; not done, see LANE-REPORT-chat.md) | S | v1.x |
| A13 | Idempotent resend with submission id | Resend uses original id when gateway supports | UNKNOWN (client doc mentions "idempotent admission") | missing (unchanged: no submission id in the gateway contract found) | M | v1.x |
| A14 | New chat | Rail button, Ctrl/Cmd+T, blank tab | `session.create` V | done (vs fake/fixed; real gateway read-checked: yes, features + `pocket.chat.receipt` shape; create never sent). Pocket account sockets (`pocket_new_chat:"v2"`, `session_authority`) use `pocket.chat.create` (profile_name, project_id, UUIDv4 intent_id, unique title, retry on `title_conflict`, receipt after a lost reply); others `session.create`. Bot picker: right click / Shift+F10 on +; Ctrl+N / Ctrl+T | M | must |
| A15 | Stop / interrupt a running turn | Stop button | `session.interrupt` V | partial (vs fake; real gateway read-checked: yes, features only). Authority-served sockets: `session.interrupt` with `execution_generation`. Pocket account sockets: legacy interrupt cannot stop owner-forwarded turns (gateway gap) | S | must |
| A16 | Queue while busy | Messages queued per chat, queue visible | `prompt.submit queued:true` V | done (vs fake/fixed; real gateway read-checked: no): send while busy goes out `queued:true`; "Queued (n)" chip until the turn ends | S | v1.x |
| A17 | Background / side prompts | `/background`, `/btw` | `prompt.background`, `prompt.btw` V | done (vs fake/fixed; real gateway read-checked: no): `/background` `/bg` `/btw` via `prompt.background` / `prompt.btw` | S | v1.x |
| A18 | Multi-tab / split chats | Tabs and zones, draft per tab | client | done (vs fake/fixed; real gateway read-checked: n/a, client): tabs bar (8 max) when 2+ chats open, close button, Ctrl+W; drafts already per chat. No split view | L | v1.x |
| A19 | Per-chat drafts kept | Unsent draft kept per chat | client | done (per-room drafts, `drafts.json` 0600) | S | must |
| A20 | Message history recall in composer | Up/Down shows sent messages | client | done (vs fake/fixed; real gateway read-checked: n/a, client): Up/Down in an empty composer recalls sent messages | S | v1.x |
| A21 | Markdown rendering | Markdown, tables, code, copy per block | client | done (own Markdown parser + painter; unit + screens) | M | must |
| A22 | Mermaid / rich answer cards | Mermaid diagrams, opt-in cards with images/sources | client | done (vs fake/fixed; real gateway read-checked: n/a, client): Mermaid flowchart/graph and sequenceDiagram drawn as "box -label-> box" rows; other kinds = code block labelled "diagram". No rich cards | L | drop (v2; rare) |
| A23 | Tool-call rows / activity | Tool output rows in the feed | `tool` messages, events V | done (vs fake/fixed; real gateway read-checked: yes, message keys `tool_calls`/`tool_name`): tool rows folded (click to open, first 60 lines), setting "Show tool rows" | M | v1.x |
| A24 | Thinking / reasoning display | Reasoning block toggle | events (`reasoning.*`) UNKNOWN name | done (vs fake/fixed; real gateway read-checked: yes, keys `reasoning`/`reasoning_content`): "Thinking" fold on bot bubbles, setting "Show thinking" | S | v1.x |
| A25 | Copy message / action menu | Copy and message actions, keyboard reachable | client | done (more button + right click: copy, quote) | S | must |
| A26 | Branch chat | Branch from a message | `session.branch_stored` V | done (vs fake/fixed; real gateway read-checked: no): Chat actions > Branch chat, `/branch` via `session.branch_stored`; opens the new chat | M | v1.x |
| A27 | Compress context | Manual compress, auto-compress id change follow | `session.compress` V, `/latest-descendant` V | done (vs fake/fixed; real gateway read-checked: no): Chat actions > Compress context, `/compress [focus]` via `session.compress`; result in status | M | v1.x |
| A28 | Slash commands and palette | `/` commands, completion | `slash.exec`, `command.dispatch`, `complete.slash` V | done (vs fake/fixed; real gateway read-checked: yes, `complete.slash` read): `/` completion popup (Tab / click), other `/cmd` via `slash.exec`, output card; `//` sends a literal slash | L | v1.x |
| A29 | Approval prompts (tool permission) | Approve / deny cards, mission permission card | `approval.pending/respond` V, `request.answer` V, `clarify.lock` V | partial (vs fake; real gateway read-checked: yes, features only). Authority-served sockets: canonical `approval.respond` / `clarify.respond` with prompt_id + execution_generation, snapshot prompts, `*.settled` withdraws. Account sockets: legacy `approval.respond` (owner inbox A30 is the other path) | M | must |
| A30 | Owner inbox | Bell, "Waiting for you", pending badge | `pocket.owner_inbox.list` DOC | done ("Waiting for you" dialog + badge; both gateway surfaces implemented from source and tested vs fake; refreshed on connect and on open, no live push; not run on real gateway) | M | must |
| A31 | Attachments (image/file/pdf) | Attach, paste, drag-drop | `image.attach(_bytes)`, `file.attach`, `pdf.attach`, `input.detect_drop`, `POST /api/chat/image-upload` V; `pocket.files.*` V* | done (image/file attach by path box or drop; needs `request_bound_files`; sealed bundle tested vs fake; no paste-image; not run on real gateway) | L | must (image+file) |
| A32 | Inline images in chat | Images shown in messages | `inline_images`, `/api/media` V | partial (vs fake/fixed; real gateway read-checked: yes, gateway source): `![alt](url)` shows a link chip "Image: alt". Real image parts arrive as content parts (`[attachment]` placeholder) or `[Image attached at: …]` hints, so live chats mostly show the placeholder. No inline picture: no image decoder crate in the app | M | v1.x |
| A33 | Voice input / TTS | Record, speak replies | `voice.record/toggle/tts`, `/api/audio/*` V | partial: Screen > Voice — voice.toggle status/on/off/tts, voice.tts speak on bot host (vs fake/fixed; real gateway read-checked: yes, status only). No record (transcript is an event), no client-side audio | L | drop (v1.x if asked; OS audio deps) |
| A34 | Edit failed message / park draft | Park draft and edit failed message | client | partial (vs fake/fixed; real gateway read-checked: n/a, client): park draft button + "Draft:" chips to bring it back; failed send keeps the draft (A11). No edit of a sent message | M | v1.x |
| A35 | Delegated children (subagents) in chat | List, tail, steer, interrupt a child | `subagent.list/tail/steer/interrupt`, `spawn_tree.*` V | done (vs fake/fixed; real gateway read-checked: no): Chat actions > Subagents, `/agents`: list with state, output (`subagent.tail`), steer, stop | M | v1.x |
| A36 | Welcome / empty chat | Heading, onboarding hints | client | done (vs fake/fixed; real gateway read-checked: n/a, client): empty chat shows bot avatar, hints and three starter buttons | S | v1.x |

### B. History and search
| # | Feature | Old behaviour | Gateway | Commroom | Size | Prio |
|---|---|---|---|---|---|---|
| B1 | Search rooms in loaded list | Filter by title | client | done | - | must |
| B2 | Server search (title / session id) | History search across profiles, include archived | `GET /api/sessions/search` V | done (Enter in the search box asks the gateway; hits open even when not in the list; e2e vs fake) | S | must |
| B3 | Search in messages | Command palette "Search in messages", highlighted previews | `/api/sessions/search` V (content scope unverified), Pocket `pocket.search.read` V* | done (vs fake; real gateway read-checked: yes, `/api/sessions/search` 200, gateway source matches titles + FTS5 message text): Enter in room search searches all chats; opening a hit jumps to the first matching message | M | v1.x |
| B4 | Search retry / partial-read label | Retry on failure, "incomplete" for partial profile read | `storage:{profile:"corrupt"}` in list V | missing | S | v1.x |
| B5 | Rename chat | Row menu rename | `PATCH /api/sessions/{id}` (title) V, `session.title` V | done (e2e vs fake) | S | must |
| B6 | Pin / unpin | Pinned on top | `PATCH` pinned V | done (e2e vs fake) | S | must |
| B7 | Archive / unarchive, archived view | Hide, "Include archived" | `PATCH` archived V, list `archived=` V | partial (archive + "Show archived" work vs fake; on account-grant profiles the gateway's own list gives no archived rooms) | S | must |
| B8 | Delete chat | Confirm then delete | `DELETE /api/sessions/{id}` V, bulk-delete V | done (confirm, then delete; e2e vs fake) | S | must |
| B9 | Unread / mark unread | Unread dot, mark unread | `PATCH` unread V | done (e2e vs fake) | S | must |
| B10 | Hide chat | Hidden flag | `PATCH` hidden V, `session.set_hidden` V | done (vs fake/fixed; real gateway read-checked: yes, gateway source: list returns hidden rows): row menu / Chat actions / `/hide` PATCH `hidden`; the app drops `hidden` rows from the list, so they stay hidden after restart | S | v1.x |
| B11 | Export chat | Export transcript | `GET /api/sessions/{id}/export` V | partial (Files page: "Export current chat" saves the JSON to Downloads; works for chats in the default bot store only: other bots need `?profile=`, which the UI `Room` does not carry; vs fake/fixed; real gateway read-checked: yes, route exists only (404 for an unknown id); size capped by the 2 MB read limit) | S | v1.x |
| B12 | Import / foreign sessions | Import, preview foreign sessions | `POST /api/sessions/import`, `session.foreign.*` V | missing | M | drop (admin/migration use) |
| B13 | Filters / grouping / ordering | Group by status/profile/project, order recent/created | `GET /api/sessions` `order`, `source` V | partial (vs fake/fixed; real gateway read-checked: n/a, client): group by bot or status with headings; no extra filters | M | v1.x |
| B14 | Empty / prune cleanup | Count and delete empty chats, prune old | `/api/sessions/empty*`, `/prune` V | missing | S | drop (housekeeping) |
| B15 | Session stats | Counts | `GET /api/sessions/stats` V | missing | S | drop |
| B16 | Reopen last chat on launch | Setting | client | done (vs fake/fixed; real gateway read-checked: n/a, client): setting "Reopen the last chat at start" (on by default) | S | v1.x |
| B17 | Timeline / jump to message | Timeline and "messages around" | `/timeline`, `/messages/around` V | partial (vs fake/fixed; real gateway read-checked: n/a, client): opening a search hit scrolls to the first loaded message with the query (only the loaded page is searched); no timeline strip | M | v1.x |

### C. Projects, workspaces, worktrees
| # | Feature | Old behaviour | Gateway | Commroom | Size | Prio |
|---|---|---|---|---|---|---|
| C1 | Project label on a room | Project of a chat by folder match | `project_id` in list (`pocket_context`) V* | partial (Projects page lists a project's chats via `projects.project_sessions`, click opens; no label in the room list: needs view.rs/backend.rs; vs fake/fixed; real gateway read-checked: yes) | S | v1.x |
| C2 | Projects manager | Create/rename projects, folders, project menus | `projects.*` RPC V (list/create/update/add_folder/remove_folder/set_primary/archive/delete/set_active) | done (Projects page; writes vs fixed only; real gateway read-checked: yes, `projects.list` only) | L | v1.x |
| C3 | Move chat to a workspace/folder | Workspace move | `session.workspace.move` V | done ("Move open chat here" behind confirm; vs fixed only; real gateway read-checked: no, write) | S | v1.x |
| C4 | Choose working folder for a new chat | Default cwd, folder picker | `/api/fs/default-cwd`, `/api/fs/list` V | done (folder picker + "New chat here" = new chat then `session.workspace.move`; vs fake/fixed; real gateway read-checked: yes for the picker, no for the move) | M | v1.x |
| C5 | Git status / branches | Repo panel | `/api/git/status`, `/branches` V | done (Git page; switch branch behind confirm; vs fixed; real gateway read-checked: yes, top-level keys on a real repo; row fields from source) | M | v1.x |
| C6 | Worktrees add/remove | Worktree controls | `/api/git/worktrees`, `/worktree/add`, `/worktree/remove` V | done (list; add; remove behind confirm; vs fixed; real gateway read-checked: yes, list top-level keys only) | M | v1.x |
| C7 | Diff / review / commit / PR | Review panel, stage, commit, push, create PR | `/api/git/review/*` V | done (changed files, coloured diff, stage/unstage, discard, commit/push/PR behind confirm; vs fixed; real gateway read-checked: yes for list/diff/ship-info top-level keys, no for writes) | L | drop (v2; coding-IDE feature, not a foreman room) |
| C8 | File browser of the workspace | Separate workspace file pane | `/api/fs/list`, `/api/fs/read-text`, `/api/fs/write-text` V | done (Files page, Workspace tab: default folder, folders, Up, open in viewer; read-only, no write-text editor; vs fake/fixed; real gateway read-checked: yes) | L | drop (see F-section; results shelf covers daily need) |

### D. Bots, groups, roles
| # | Feature | Old behaviour | Gateway | Commroom | Size | Prio |
|---|---|---|---|---|---|---|
| D1 | Bots by readable role | Cards with role/source/status | `/api/profiles` V, session role | done; Bots page cards (avatar, readable title, description, provider group) (vs fake/fixed; real gateway read-checked: yes) | - | must |
| D2 | Bot status (idle/working/blocked/done) | Status per bot | `session.active_list` V, `delegation.status` V, kanban `workers/active` V | done (`session.active_list` on connect and reconnect, then live events; e2e vs fake; not run on real gateway); Bots page shows room state by role label, else gateway on/off (vs fixed; real read-checked: yes) | M | must |
| D3 | Bot card to open its chat | Open chat from card | client | done; also "Open chat" on each Bots card (opens its latest room; no room = message) | - | must |
| D4 | Bots search / group filters | Search, group filter | client | done (vs fake/fixed; real gateway read-checked: yes, 111 profiles) | S | v1.x |
| D5 | Create bot (profile) | New bot form, create-only default | `POST /api/profiles`, `profiles.create` V | done: id/title/role/copy-from/instructions; title saved via `profiles.configure` ui_meta (vs fake/fixed; real gateway read-checked: no, writes never sent) | M | v1.x |
| D6 | Edit bot (identity, model, effort, appearance) | Edit profile; model/provider/effort; avatar, colour | `PATCH /api/profiles/{name}`, `/soul`, `/api/model/*`, `describe-auto`, `/desktop-overlay` V | done: title, role description, instructions (`profiles.describe`/`profiles.configure`), model+effort (`profiles.workflow.configure`), look, confirmed rename (PATCH) (vs fake/fixed; real gateway read-checked: yes for reads, writes never sent) | L | v1.x |
| D7 | Delete bot | Remove profile | `DELETE /api/profiles/{name}` V | done, confirm step, default bot cannot be deleted (vs fake/fixed; real gateway read-checked: no) | S | drop (destructive admin) |
| D8 | Group chats / teams / sections | New group chat, sections, membership | `groups.*` V (list/create/state/log/send/rename/stop/disband/retry/discard/approve; roster frozen at create, no section/member-edit methods) | done: Groups page — list/create/state/log/send/rename/stop/disband/retry/discard/approve (vs fake/fixed; real gateway read-checked: yes — capabilities, list; no rooms exist so state/log not read-checked) | L | v1.x (needs gateway spec) |
| D9 | Bot roles / families / counterparts | Role, family, provider twins config | profile config V (`bot-roles.md`) | done: pair role, mode, family, counterpart, pair status via `profiles.workflow.get/.configure` (vs fake/fixed; real gateway read-checked: yes for get) | M | v1.x |
| D10 | Bot avatars / characters | Avatar image, character pack, generated image | `image.generate` V, `/desktop-overlay` V | partial: origami shape+colour per bot saved in `ui_meta.commroom`; "Generate portrait" (`image.generate` -> `profiles.set_asset`, fixed-tested only); portrait image is NOT displayed (no PNG decoder); desktop overlay only flagged (vs fake/fixed; real gateway read-checked: overlay yes, image.generate no) | M | v1.x |
| D11 | Bot Monitor | Per-bot live workers, usage, reports, issues | `delegation.status`, `subagent.list`, kanban `/workers/active`, `/runs/{id}` V; monitor-specific routes UNKNOWN | done: Monitor page — subagents (delegation.status + pause), kanban workers/active, run detail (vs fake/fixed; real gateway read-checked: yes — delegation.status, workers/active). subagent.list not used (needs a session owned by this socket) | L | v1.x |
| D12 | Bot talk history / team feed | Bot-to-bot talk | `GET /api/plugins/kanban/talk` V (200 on real gateway) | done: Monitor > Talk — /api/plugins/kanban/talk with cursor paging (vs fake/fixed; real gateway read-checked: yes) | M | v1.x (needs gateway) |
| D13 | Bot Screen (computer use) | Remote screen of a bot | `display.*` V, `/api/tools/computer-use/status` V | partial: Screen page — display.status, thumbnail metadata, start/stop, computer-use status (vs fake/fixed; real gateway read-checked: yes). No picture: JPEG decoder needed; no live view (display.observe = RFB stream) | L | drop (needs screen transport; old doc: not certified) |
| D14 | Desktop pets (Linux) | Pet window per bot | `pet.cancel` V; `linux-desktop-pets.md` | partial: Pets page — pet.info, pet.gallery, pet.select, pet drawn in-page (vs fake/fixed; real gateway read-checked: yes). Real WEBP sprite not drawn (no decoder); pet.cancel/pocket.pet.* not wired | M | drop (cosmetic) |
| D15 | Bot relay (bot-to-bot messaging) | Relay roster/outbox | `bot_relay.*` V | not done: gateway gap — every bot_relay.* method is a write (outbox.drain claims envelopes); no read view | - | drop (gateway-internal) |

### E. Work board, goals, loops, heartbeats
| # | Feature | Old behaviour | Gateway | Commroom | Size | Prio |
|---|---|---|---|---|---|---|
| E1 | Jobs/results panel | Work list and results of supervised bots | `pocket.work.list/get`, `pocket.results.list` V* | done (when the gateway advertises scoped work/results; else empty; e2e vs fake). Live gateway.ready has no `pocket_work`/`pocket_results`, so the room panel is empty there: the Board page (E2) replaces it | - | must |
| E2 | Kanban board (Work page) | Columns, cards, drag/drop, detail dialog | `/api/plugins/kanban/board`, `/workflow`, `/workers/active`, `PATCH /tasks/{id}` V | done (Board page: columns, cards, running-worker chip, "Move" menu from `/workflow` manual moves instead of drag/drop; vs fixed; real gateway read-checked: yes) | L | v1.x |
| E3 | Current vs. History split | Hide done/archived, "Show more" | `/board?history_done_limit=N` V | done (Current = open columns, History = done+archived newest first, Show more +20; vs fixed; real gateway read-checked: yes) | S | v1.x |
| E4 | Card detail, comments, assign, reclaim | Card actions | `/tasks/{id}`, `/comments`, `/reassign`, `/reclaim` V; `pocket.card.action*` V* | done (detail side panel: brief, summary, comments + add, assign, move, reclaim (confirm), runs, history events, steps; REST only, `pocket.card.action*` not used (needs scoped ticket); writes vs fixed only; real gateway read-checked: yes) | M | v1.x |
| E5 | Workflow graph | Dependency graph, recorded runs, highlight path | `/board?include_links=true` links V (`/workflow` is the column config, not a graph) | done (Graph tab: layered graph painted with egui, status colours, click = open card + highlight ancestors/descendants; runs shown in card detail; vs fixed; real gateway read-checked: yes, live board has 0 links so the empty state shows) | L | drop (v2; graph UI cost high) |
| E6 | Blocked map | Why work is blocked | `/api/plugins/kanban/blocked?signals=true` V | done (Blocked tab: waits-on reasons, root blocker, holds-up count; vs fixed; real gateway read-checked: yes, 0 cards live) | M | v1.x (needs gateway) |
| E7 | Mission view, cost, usage | Mission timeline, usage ledger | `/missions`, `/missions?card=`, `/usage` V; `pocket.mission.view/usage/cost` V* (scoped ticket) | partial (Missions page: list, stages, steps, activity, per-bot runs (7 days); per-mission cost/usage NOT shown: `pocket.mission.usage/cost` need a scoped Pocket ticket socket that commroom-core cannot open; vs fixed; real gateway read-checked: yes, 0 missions live) | L | v1.x |
| E8 | Mission post-mortem | Timeline of a mission | `/tasks/{id}/post-mortem` V | done (timeline part A: run counts, signals, runs, events; in mission detail and card detail; brief (B) and relaunch (C) not built; vs fixed; real gateway read-checked: yes, 404 for cards without a room) | M | v1.x |
| E9 | Dispatch / estimate | Dispatch worker, estimate | `/dispatch`, `/tasks/{id}/estimate` V | done (Dispatch button and per-card Estimate, both behind a confirm, plain result line; vs fixed; real gateway read-checked: no (writes never sent)) | S | drop (owner-side control, risky) |
| E10 | Goal view (state, turns, pause/wait) | Catch up panel with goal state | `session.control` read V (`session.control.read`) | done: Automation page lists live rooms (goal state, turns, wait) + chat strip (vs fake/fixed; real gateway read-checked: no; only `session.active_list` ran and it had no live rooms) | M | must |
| E11 | Goal pause / resume / clear / unwait | Control buttons with confirm | `session.control` actions `goal.pause/resume/clear/unwait` V | done (Automation page + chat strip: pause, resume, skip wait, clear after confirm; vs fake/fixed; real gateway read-checked: no, writes never sent) | S | must |
| E12 | Configure goal | Revision-bound editor: objective, criterion, authority, skills | `session.control` `goal.configure` V | done (goal form: title + 5 contract fields, bound to revision; 4090/4009 shown plainly; vs fixed; real gateway read-checked: no) | M | v1.x |
| E13 | Goal gates | Gate actions | `goal.gate` blocked from `session.control` V; handled via slash | done (gate list, add after confirm, remove; via `command.dispatch` `/goal gate`; vs fixed; real gateway read-checked: no) | S | drop (blocked by gateway by design) |
| E14 | Loops | Pause/resume/stop loops | `session.control` `loop.pause/resume/stop` V | done (loop pause/resume, stop after confirm; vs fixed; real gateway read-checked: no) | S | v1.x |
| E15 | Heartbeats | Pause/resume/clear | `session.control` `heartbeat.*` V | done (heartbeat pause/resume, clear after confirm; vs fixed; real gateway read-checked: no) | S | v1.x |
| E16 | Create goal/loop/heartbeat | Via native commands | `/goal`, `/loop` slash via `command.dispatch` V | done (goal: `command.dispatch` + kickoff `prompt.submit`; loop: `command.dispatch`; heartbeat: `slash.exec /heartbeat`; live rooms only; vs fixed; real gateway read-checked: no) | S | v1.x |
| E17 | Scheduled jobs (cron) | List, create, pause, trigger, runs | `/api/cron/jobs*` V | done except edit (Schedules > Jobs: list, create, pause/resume, run now, delete after confirm, runs; edit needs PUT, see LANE-REPORT-sched.md; vs fixed; real gateway read-checked: yes, list only) | M | v1.x |
| E18 | Mission schedules / proposals / tries | Ideas, 2-3 ways, schedules | `/api/plugins/kanban/{schedules,proposals,tries}` V (live, GET 200) | done (Schedules > Missions/Ideas/Tries: list, create schedule, pause/resume/delete; accept/dismiss ideas; start 2-3 ways, keep one, discard; create needs one of the account's rooms (bearer rule); lists show only the account's rooms; vs fixed; real gateway read-checked: yes, the 3 lists) | M | drop (not live in gateway) |
| E19 | Attention rules | Pocket attention | `pocket.attention.read/write` V* | done (Automation > Attention rules: classes, quiet hours, lock screen; compare-and-set revision, request_id kept for retry; vs fixed; real gateway read-checked: yes, read only) | M | v1.x |
| E20 | Room status / send fate | Per-room status, delivery fate | `pocket_room_status`, `pocket_send_fate` features V* (method names UNKNOWN) | room status done (`pocket.authority.read` op `room.status`, 20 newest rooms; vs fixed; real gateway read-checked: no, feature advertised); send fate not done (field of the Pocket text-send reply, core send path) | S | v1.x |
| E21 | Tracked delivery / revision compare | Reviewed delivery, compare a revision, usage for accepted result | `/tasks/{id}` `delivery`, `/revision-diff`, `/reviewed-usage` V | done (card detail Delivery: criteria, outputs, verification, last change request files + criteria before/after, Compare (diff), Show usage when accepted; vs fixed; real gateway read-checked: partial, `delivery` read live, diff/usage routes not reached (no reviewed cards live)) | M | v1.x |

### F. Files, deliverables, collections
| # | Feature | Old behaviour | Gateway | Commroom | Size | Prio |
|---|---|---|---|---|---|---|
| F1 | Results list | Output files of work, name/size/mime | `pocket.results.list` V* | done (e2e vs fake) | - | must |
| F2 | Open / save a result file | Preview, save, copy path | `pocket.results.read` V*; `GET /api/files/download` V | done (Save = new file in Downloads, never overwrites; Open = private temp folder, document types only; size + SHA-256 checked; no folder chooser; e2e vs fake) | M | must |
| F3 | Deliverables shelf | Latest outputs with thumbnails, bot/mission filters, review state | `GET /api/plugins/kanban/deliverables` DOC mock only | missing (gateway: `/api/plugins/kanban/deliverables` answers 404 on the real gateway; needs gateway work) | M | v1.x (needs gateway) |
| F4 | Internal file viewer | Text, sanitised HTML, image, PDF, audio, video | `/api/files/read`, `/api/fs/read-*`, `/api/media`, `file_preview.py` V | partial (internal viewer: markdown, text, PNG; JPEG/GIF/WebP/PDF/audio/video show type + size with Save / Open with system viewer; vs fake/fixed; real gateway read-checked: yes, routes only) | L | v1.x (images + text first) |
| F5 | Browse containing folder | Folder listing in the viewer | `/api/files`, `/api/fs/list` V | done (Files page: folders, Up via `parent`; Workspace walks up by path; vs fake/fixed; real gateway read-checked: yes) | M | v1.x |
| F6 | File upload (to a bot) | Upload then sealed bundle | `pocket.files.begin/write/seal/status` V*, `/api/files/upload` V | done (with A31; chunked upload, e2e vs fake) | L | must (with A31) |
| F7 | Shared collections (Spaces) | Pages, imported files, bot membership | `/api/spaces*` V (`spaces.py`) | partial (Spaces page: list, bot members as role labels, items, open in viewer, add space, add page, import small file, move to trash; no member editing, no page editing, no trash view; vs fake/fixed; real gateway read-checked: yes, list only) | L | v1.x |
| F8 | Output library | All outputs with source chat link | `/api/files`, kanban | partial (Files page, Outputs tab: managed output files with size, open, save, upload; no source-chat link (the gateway listing has none); vs fake/fixed; real gateway read-checked: yes) | M | v1.x |

### G. Usage and analytics
| # | Feature | Old behaviour | Gateway | Commroom | Size | Prio |
|---|---|---|---|---|---|---|
| G1 | Usage page | Tokens, cost per day/model | `/api/analytics/usage`, `/api/analytics/models`, `account.usage` V | missing | M | v1.x |
| G2 | Cache analytics | Cached input tokens and share, no fake zero | `/api/analytics/usage` V | done: System > Usage, cache read, share of input, per day; "not reported" instead of a fake zero; no cache-write figure (gateway REST has none) (vs fake/fixed; real gateway read-checked: yes) | S | v1.x |
| G3 | Bot usage signals | Per-bot usage | `/api/plugins/kanban/usage` DOC (not found) | partial: background-task usage (`by_task`) only; per-bot usage needs a gateway endpoint (vs fake/fixed; real gateway read-checked: yes) | M | v1.x (needs gateway) |
| G4 | Billing / quota state | Quota, subscription, step-up | `billing.state`, `billing.step_up`, `subscription.preview` V | done (read-only): System > Accounts, `billing.state` org, plan, balance, plan bar; no charge/step-up (vs fake/fixed; real gateway read-checked: yes) | M | drop (account mgmt stays on web) |
| G5 | Goal usage accounting | Goal cost view | goal state V | partial: goal turns used/max, status, last check of a picked chat (`session.control.read`); the gateway has no goal cost field (vs fake/fixed; real gateway read-checked: no) | S | v1.x |

### H. Settings
| # | Feature | Old behaviour | Gateway | Commroom | Size | Prio |
|---|---|---|---|---|---|---|
| H1 | Gateway address | Connection | client | done | - | must |
| H2 | Theme light/dark | Appearance | client | done | - | must |
| H3 | Extra CA | (new) | client | done | - | must |
| H4 | Language | Locale packs (English, Thai) | client | partial (vs fake/fixed; real gateway read-checked: n/a, client): Settings > Language English / ไทย; rail, rooms, composer, menus, settings toggles translated; pages and dialogs stay English | M | v1.x |
| H5 | Font size / density / layout (Focus vs Wide) | Presentation modes, narrow bottom bar | client | done (text size 80-160 %, density; no Focus/Wide modes) | M | must (font size) |
| H6 | Settings search, sections, autosave | Typing searches; edits kept when leaving | client | missing (single form) | M | drop (small settings page does not need it) |
| H7 | Model / provider / effort | Model picker, effort ceilings | `/api/model/options`, `/info`, `POST /api/model/set`, `model.options` V | done per bot: provider/model from `/api/model/options?profile=`, saved with `profiles.workflow.configure`, expensive-model confirm (vs fake/fixed; real gateway read-checked: yes for reads) | M | v1.x |
| H8 | Accounts / provider OAuth, credential pool | Link accounts, pool | `/api/providers/oauth*`, `/api/credentials/pool` V | partial: credential pool and provider sign-ins, read-only, no token previews; adding keys and OAuth flows not done (vs fake/fixed; real gateway read-checked: yes) | L | drop (admin; do in web dashboard) |
| H9 | Config get/set, raw config, env | Edit config values, secrets reveal | `config.get/set`, `/api/config/raw`, `/api/env`, `/api/env/reveal` V | partial: `config.show` view (masked), `config.set` for 11 keys with validation + confirm, raw config redacted read-only, env names + set/not set only (never values); raw save and env edit not possible: gateway routes are PUT-only and the core transport cannot send PUT (vs fake/fixed; real gateway read-checked: yes) | L | drop (admin) |
| H10 | Profiles switch (device/profile for new chats) | Profile menu, active profile | `/api/profiles/active` V | partial: Bots card "Use for new chats" = `POST /api/profiles/active` (sticky default for CLI/new gateways); Commroom new chat still uses the gateway session default (vs fake/fixed; real gateway read-checked: yes for GET) | M | v1.x |
| H11 | Skills / toolsets / MCP | Manage skills, tools, MCP servers | `/api/skills`, `/api/tools/*`, `/api/mcp/*` V | partial: toolsets on/off via `tools.configure` (confirm); skills and MCP servers listed read-only (their switches are PUT-only) (vs fake/fixed; real gateway read-checked: yes) | L | drop (admin; web dashboard) |
| H12 | Memory providers | Memory setup/reset | `/api/memory*` V | partial: providers + status, erase memory (all/notes/profile, confirm); provider switch is PUT-only (vs fake/fixed; real gateway read-checked: yes) | M | drop (admin) |
| H13 | Messaging platforms | Telegram/WhatsApp onboarding | `/api/messaging/*` V | partial: platform state, missing keys, errors (read-only); pairing/onboarding not done (vs fake/fixed; real gateway read-checked: yes) | L | drop (admin) |
| H14 | Local models | Download/activate local models | `/api/local-models/*` V | partial: runtime/server status and downloaded models (read-only); download/activate not done (vs fake/fixed; real gateway read-checked: yes) | L | drop (Hermes-internal) |
| H15 | Config export / import / backup / reset | Settings export, backup, import | `/api/ops/backup`, `/api/ops/import` V | partial: back up now, restore from a gateway-side archive path, config schema update (confirm, job output shown); archive download (zip, not JSON) and reset (no gateway endpoint) not done (vs fake/fixed; real gateway read-checked: reads yes, writes never sent) | M | drop (admin) |
| H16 | Onboarding / setup wizard | First-run setup, runtime check | `onboarding.*`, `setup.status` V | done (status only): `setup.status` + `onboarding.state` (vs fake/fixed; real gateway read-checked: yes) | M | drop (Commroom sign-in is the onboarding) |
| H17 | Telemetry / shared metrics consent | Opt-in metrics | `shared_metrics.*`, `/api/shared-metrics/consent` V | done (state only, no toggle by design): gateway collects/sends/decided; "This app sends nothing" (vs fake/fixed; real gateway read-checked: yes) | - | drop (no telemetry in Commroom; keep it that way) |
| H18 | Multi-account / quota pools | Role to profile to pool to account | gateway-side (`multi-account.md`) | done (status): `account.usage` accounts, state, quota windows, route in use; pool policy stays gateway-side (vs fake/fixed; real gateway read-checked: yes) | - | drop (gateway-side policy) |
| H19 | Reasoning effort / per-task effort | Effort limits | profile config V | done per bot: effort from `supported_efforts`, limit shown (vs fake/fixed; real gateway read-checked: yes for get) | S | v1.x |

### I. Plugins and extensions
| # | Feature | Old behaviour | Gateway | Commroom | Size | Prio |
|---|---|---|---|---|---|---|
| I1 | Plugin pages (dashboard plugins) | Load plugin UI pages (JS) | `/api/dashboard/plugins`, `/dashboard-plugins/...` V | partial: dashboard plugin pages listed (status only); JS pages are not hosted (no web view) (vs fake/fixed; real gateway read-checked: yes) | L | drop (web-JS plugin host; Electron-internal; no webview in Commroom by design) |
| I2 | Plugin store / install / enable | Install, update, enable agent plugins | `/api/dashboard/agent-plugins/*`, `/plugins/catalog` V | partial: agent plugins on/off via `plugins.manage toggle` (confirm) + catalog list; install/update not done (vs fake/fixed; real gateway read-checked: lists yes) | L | drop (admin + Hermes-internal) |
| I3 | "All features" catalog | Catalog of work, team, system capabilities, status-only plugins | client | partial: plugin catalog and plugin status in System > Tools; no app-wide features catalog (vs fake/fixed; real gateway read-checked: yes) | - | drop (Commroom has fixed screens) |
| I4 | Command palette (Ctrl+K) | Chats, commands, features | client | done (vs fake/fixed; real gateway read-checked: n/a, client): Ctrl+K palette: new chat, settings, theme, search, every page, every chat; arrows + Enter. Room search moved to Ctrl+Shift+F | M | v1.x |
| I5 | Curator / learning graph | Skill curator, learning graph | `/api/curator`, `/api/learning/*` V | partial: curator status + run now (confirm); pause (PUT-only) and learning graph not done (vs fake/fixed; real gateway read-checked: yes) | L | drop (Hermes-internal) |
| I6 | Connectors | Connect external apps | `connectors.*` V | partial: connectors and connected accounts, read-only; connect/remove not done (vs fake/fixed; real gateway read-checked: yes) | L | drop (admin) |
| I7 | Vault | Local secret vault | `vault.*` V | partial: vault sources, saved-login labels (no identifiers, no secrets), lock (confirm); unlock needs a master-password field, not done (vs fake/fixed; real gateway read-checked: yes) | M | drop (admin) |
| I8 | Webhooks / hooks | Manage webhooks | `/api/webhooks`, `/api/ops/hooks` V | partial: webhooks list, turn the webhook platform on (confirm), hooks list with redacted commands; create/delete not done (create returns the secret), per-webhook on/off is PUT-only (vs fake/fixed; real gateway read-checked: yes) | M | drop (admin) |

### J. Notifications
| # | Feature | Old behaviour | Gateway | Commroom | Size | Prio |
|---|---|---|---|---|---|---|
| J1 | Desktop notification on reply/approval | OS notification when a bot finishes or needs you | events V (client shows) | partial (OS notice via `notify-send` / `osascript` for replies and approvals of followed rooms (newest 8 + opened + new chats); text never included; no popup seen: no daemon under xvfb) | M | must |
| J2 | Unread badge / tray | Unread count, pending count badge | client | done (unread + approval badges; gateway unread flag on refresh, live count for followed rooms; tray off in 1.0) | S | must (badge; tray off in 1.0 per plan) |
| J3 | Prompt-free notification routing | Notification never contains prompt text | client policy | done (the compose function has no parameter for message text; tests) | S | must (privacy rule; apply with J1) |
| J4 | Provider notices / wait barriers | Catch-up panel shows provider notices, waits | goal state V | partial: wait barrier (until / target, reason) of a picked chat in System > Usage; not in the room catch-up panel (vs fake/fixed; real gateway read-checked: no) | M | v1.x |
| J5 | Slack status notices | Quiet status to Slack | gateway-side | done (status only): Slack and other platform states in System > Health and Ops (vs fake/fixed; real gateway read-checked: yes) | - | drop (gateway-side) |

### K. SSH / remote resources, device
| # | Feature | Old behaviour | Gateway | Commroom | Size | Prio |
|---|---|---|---|---|---|---|
| K1 | Device selector (Local vs remote gateways) | Choose device, per-conversation owner | client | partial (vs fake/fixed; real gateway read-checked: n/a, client): saved gateways list in Settings (newest 8, click to use, forget); one connection at a time | L | v1.x (multi-gateway) |
| K2 | SSH connection status | Status of SSH execution hosts | `/api/ssh/ownership` V | partial: execution backends (local/SSH/docker: ready / needs setup) from `/api/tools/terminal/backends`; `/api/ssh/ownership` is a secret nonce and is not read (vs fake/fixed; real gateway read-checked: yes) | M | drop (ops view; old doc is about resource admission on the gateway) |
| K3 | Execution-host memory admission | Limits concurrent checks per host | gateway-side (`desktop-ssh-resources.md`) | done (status only): memory/disk pressure from `/api/status` (vs fake/fixed; real gateway read-checked: yes) | - | drop (gateway-side, no UI) |
| K4 | Gateway start/stop/restart/drain | Control local gateway service | `/api/gateway/*` V | done: restart, drain, cancel drain, stop (confirm); no start (a stopped remote gateway cannot be reached) (vs fake/fixed; real gateway read-checked: no, writes never sent) | M | drop (Commroom is a remote client) |
| K5 | Gateway health / idle | Health, idle check | `/api/health`, `/api/health/idle` V | done (vs fake/fixed; real gateway read-checked: yes, `/api/health` keys ok/version/displayVersion): health ring in the chat header, re-read every minute, version in the tooltip | S | v1.x (show in status) |
| K6 | Doctor / debug share / dump | Diagnostics | `/api/ops/doctor`, `/debug-share` V | done: doctor and debug dump (confirm), polled output, redacted, copy; debug-share upload not done (vs fake/fixed; real gateway read-checked: output endpoint yes, runs never sent) | M | drop (admin) |

### L. Updates and packaging
| # | Feature | Old behaviour | Gateway | Commroom | Size | Prio |
|---|---|---|---|---|---|---|
| L1 | In-app updater | Check/apply app updates, idle-only | `/api/hermes/update(+check)` V (gateway update) | partial (lane pkg: check/download/sha256/open done and tested vs file:// manifests, flow seen in a GUI shot with a temporary hook; Settings hook in view.rs not wired; https path not tested against a server; real gateway read-checked: no (not a gateway feature)) | L | drop (Electron-updater; Commroom ships signed-less packages by hand; add a "new version" text check later) |
| L2 | Pocket update channel | Update manifest for Pocket | DOC | n/a | - | drop (Pocket-only) |
| L3 | Linux package | .deb, AppImage, source install | - | done (.deb; AppImage is not part of the release; not rebuilt in ui7) | - | must |
| L4 | macOS package | .dmg | - | partial (lane pkg: script reviewed, codesign now uses BUNDLE_ID and no longer aborts on the signature print; still never run on a Mac) | S | must |
| L5 | Windows package | Old app was Electron | - | partial (lane pkg: packaging/build-windows.ps1 portable zip + no console window; never run: no Windows target or PowerShell here; app gaps listed in LANE-REPORT-pkg.md) | L | drop (owner needs ai + Mac only) |
| L6 | Rollback / source pinning | Source kit install, rollback | - | done (lane pkg: packaging/install-linux.sh keeps current+previous, `--rollback`; checked by test-install-linux.sh in a temp PREFIX; real gateway read-checked: no (not a gateway feature)) | - | drop (kit workflow) |
| L7 | Single instance / app id / icon | Normal desktop behaviour | client | partial (single instance done and run on Linux; lane pkg reviewed macOS path, limits documented in single.rs; macOS not run; Windows not guarded) | S | must |

### M. Accessibility and input
| # | Feature | Old behaviour | Gateway | Commroom | Size | Prio |
|---|---|---|---|---|---|---|
| M1 | Keyboard navigation + focus outline | Tab order, visible outline, forced colours | client | partial (Tab order + focus ring seen live; forced colours and screen reader not checked) | M | must |
| M2 | Accessible names for controls | Named settings controls, icon tooltips | client | partial (names via `widget_info`; AccessKit crates not cached, not enabled) | M | must |
| M3 | Shortcuts | Ctrl/Cmd+K, T, comma, Enter/Shift+Enter, Esc | client | done (Ctrl/Cmd+K palette, Ctrl+Shift+F room search, Ctrl+N/T new chat, Ctrl+W close tab, comma settings, Enter, Shift+Enter, Tab takes a slash completion, Up/Down recall, Esc order) | S | must (Enter/Shift+Enter, Esc, Ctrl+K search focus) |
| M4 | Reduced motion | Motion off setting | client | done (setting + OS hint; no timer repaint when off) | S | must |
| M5 | Thai text input and wrap | Long Thai drafts wrap, IME | client | partial (Thai font + wrap checked; no shaping, so Noto fallback loses stacked tone marks; IME untested) | M | must (owner language) |
| M6 | High contrast / forced colours | Respect OS | client | partial (vs fake/fixed; real gateway read-checked: n/a, client): Settings > High contrast: no grey text, solid outlines; OS forced colours not read | M | v1.x |
| M7 | Narrow window layout | Bottom bar, minimum window | client | done | - | must |

## 2. Summary

Rows: 162. Status when this research was written: done 18, partial 15, missing 125, n/a (gateway-side, no UI) 4. The table cells of the 51 must rows were updated in lane ui7 (see 3a); other rows are unchanged.
Priority proposal: v1.0.0-must 51, v1.x 68, drop-with-reason 43.
Size (all rows, `-` = nothing to build): S 46, M 60, L 30, none 26.
Before ui7 about 18 `must` rows were done; after ui7 see 3a (the daily-use set below is the pre-ui7 proposal). Rows marked UNKNOWN or DOC in the Gateway column are
not verified in code and need lead confirmation.

### Minimal daily-use set for v1.0.0 (proposal)
Goal: a person can run the day from Commroom without opening the old app.
1. Sign in, rooms, reconnect: done (A1-A3, A5, A7-A8, A10-A11).
2. Reading: markdown (A21), older rooms and messages (A4, A6), server search (B2), copy (A25).
3. Acting: new chat (A14), stop (A15), per-room draft (A19), approvals (A29) and owner inbox (A30). Bots block without these.
4. Room hygiene: rename, pin, archive, delete, unread (B5-B9), one `PATCH` call each.
5. Work: jobs panel done (E1); goal state and pause/resume/clear (E10-E11); open and save a result file (F2).
6. Files in: image and file attach (A31 with F6). Needs `pocket.files.*` in core (listed TODO in `API.md`).
7. Alerts: desktop notification and unread badge, without prompt text (J1-J3).
8. Comfort: font size (H5), keyboard basics, reduced motion, Thai text check (M3-M5), device/profile in status (A9).
9. Packages: .deb done; .dmg built and smoke-tested on a Mac (L3-L4).
Everything else is v1.x or drop. Release notes and README were corrected in lane ui7 (keychain is wired; no real-gateway claim).

### Needs NEW gateway methods (lead review before any change)
Most daily features use methods that already exist. Gaps found:
1. Deliverables shelf: `GET /api/plugins/kanban/deliverables` exists only as a mock shape in `deliverables-shelf.md`.
2. Kanban extras described as live in old docs but absent from the plugin routes read here: `/talk`, `/usage`, `/blocked`,
   `/tasks/{id}/post-mortem`, schedules, proposals, tries (some are labelled "not live" in the old docs).
3. Group chat create / section / membership: only `groups.capabilities` found. Old desktop used native stores.
4. Project store CRUD (create/rename project): only `project.facts` and `/api/chat/workspaces` found.
5. Owner inbox: `pocket.owner_inbox.list` is documented, not found in either branch by the grep used.
6. Reasoning/thinking event type name and message-level search scope (title/id vs content): not verified.
7. Per-room status and send-fate methods: advertised as feature flags, method names not found.
8. Idempotent prompt admission (submission id): described in old docs, no gateway param found.
No change is needed for: sign-in, sessions list/get/patch/delete/export/search, prompt submit/interrupt, goal/loop/heartbeat controls,
approvals, usage analytics, cron, git, files, spaces.

### Risks
- **Branch split.** `pocket.*` handlers and `features` exist only on `lane/codex-gateway-hardening`. If that branch is not what the
  production gateway runs, jobs, results, files and Pocket search all stay empty. Verify the live gateway before claiming parity.
- **No real-gateway run yet.** Wire shapes are checked by reading source, not by a live session.
- **Docs, not source, for the old app.** No Electron source was available. Rows come from release docs; unlisted behaviour may exist.
- **Scale of "all features".** The old app includes admin surfaces (credentials, MCP, plugins, local models, messaging, git IDE).
  Matching all of them is a multi-month port and mostly duplicates the web dashboard. Section 3 proposes dropping them; the owner
  asked for ALL features, so each drop needs an explicit owner OK.
- **Privacy.** Notifications and logs must not carry prompt text, tokens or hosts (old rule J3, Commroom error rule in `API.md`).
- **Markdown and Thai in egui.** Rich text, selection, copy and Thai shaping/IME are the weakest area of egui; budget extra time.
- **Gateway authority.** Admin routes assume an owner role; a normal user gets 403. Hide, not error.
- **Rooms/bots without a profile** cannot use Pocket calls (`Json` error); jobs are blank for them.

## 3a. Status after lane ui7 (51 must rows, honest)
Rows count as **done** only when wired in `CoreBackend` and covered by an end-to-end test (`crates/commroom-ui/tests/adapter.rs`: ViewModel -> CoreBackend ->
core `Manager` -> in-process fake gateway) or, for client-only rows, by unit tests and screens. **Nothing was run on a real gateway.** The fake follows the
gateway sources, not a live server.
- done: A1-A11, A19, A21, A25, A30, A31, B1, B2, B5, B6, B8, B9, D1-D3, E1, E10, E11, F1, F2, F6, H1-H3, H5, J2, J3, L3, M3, M4, M7
- partial: A14, A15 (refused on authority-served sockets; no bot picker), A29 (same; followed rooms only; multi-question sequence), B7 (account-grant profiles list no archived rooms),
  J1 (popup never seen; followed rooms only), L4 (never run), L7 (macOS not run), M1, M2, M5 (see rows)
- missing: none of the 51
Open work for these partial rows is listed in `LANE-REPORT-ui7.md`.

## 3. Drop candidates and reasons
- **Updater UI (L1), plugin store/pages (I1-I2), "All features" catalog (I3):** Electron/Hermes-internal. The updater replaces the
  Electron bundle; Commroom is hand-installed packages. The plugin host runs web JS in a renderer, which Commroom has no engine for
  (and the plan rejects a webview). Replace with fixed native screens.
- **Admin surfaces (H8-H16, I6-I8, K2, K4, K6):** gateway ownership tasks, available in the web dashboard; a foreman-room client
  should not hold them. Needs owner confirmation because the owner asked for all features.
- **IDE-style git/file tools (C7-C8):** not part of room supervision; large.
- **Cosmetic/hardware (D13-D14, A33):** pets, Screen, voice; need transports or OS audio; revisit on request.
- **Gateway-side policies (D15, H18, K3, J5):** no desktop UI exists.
- ~~**Not live in gateway (E18)**~~: wrong; the kanban schedules/proposals/tries routes answer on the real gateway (lane sched, 2026-12-18); built on the Schedules page.
- **Telemetry (H17):** Commroom sends none; keep it so.

## LANE_REPORT
- lane: parity (read-only research). Output: `docs/PARITY.md` only. No code, no network, no push.
- Method: old desktop docs read (parity, usability, focus-workspace, bot settings, SSH, tracked delivery, deliverables, Pocket, settings);
  gateway routes and RPC names enumerated from `hermes-dev` (checked-out branch plus `git grep` on `lane/codex-gateway-hardening`).
- Not done: no Electron app source (none present); old docs not read line by line (about 190 files, 2 MB); no live gateway test.
- Confidence: gateway column `V` rows are name-level verified, not shape-verified. `DOC`/`UNKNOWN` rows need follow-up.
- Open question for owner: approve the drop list in section 3 (owner asked for ALL features).
- Open question for lead: which gateway branch runs in production (decides if Pocket features exist).
