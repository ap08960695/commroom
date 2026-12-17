# Commroom v1.0.0

First release of the Rust rewrite of the Commroom desktop app, a "foreman room" for a Hermes gateway.
Bundle id `io.github.ap08960695.commroom`, publisher ap08960695, Apache-2.0. macOS (Apple Silicon) and Linux (x86_64).

## Read this first
- **macOS: not notarised.** The app carries a self-made signing certificate, not an Apple Developer ID. On first launch
  **right-click Commroom.app and choose Open**, then confirm. A plain double-click is blocked by Gatekeeper.
- **Linux packages are unsigned.**
- Check downloads against `SHA256SUMS`. That detects corruption, not a malicious publisher.

## What it does
- **Sign in** with a one-time pairing code made on the gateway host (`hermes pair new --label <name>`), or in the browser.
  The sign-in is kept in the OS keychain / secret service (0600 file fallback).
- **Rooms and chat:** rooms with paging, live replies, Markdown (Mermaid diagrams as text blocks), thinking and tool rows, drafts per room,
  slash commands, message queue and recall, new chat per bot, stop, approvals and bot questions, "Waiting for you" inbox,
  attachments, goal strip, result files, rename, pin, archive, hide, mark unread, delete, search across the gateway.
- **Pages** (rail on the left): Bots (edit model, effort, persona, on/off), Board (kanban: current, history, graph, blocked; dispatch),
  Missions, Automation (goals, loops, heartbeats), Schedules (cron jobs, ideas, tries), Groups, Bot Monitor (subagents, workers, talk),
  Files (outputs and workspace browser, upload, export), Spaces, Projects, Git, Bot Screen (computer use, voice), Pets, Usage, System
  (health, config, tools, accounts, ops, stats).
- **App:** Thai and English UI, text size, compact density, reduced motion, light/dark, keyboard shortcuts, single instance,
  update check from a signed-hash manifest (https or file only), `--demo` runs offline with sample data.

## What is verified
- `cargo test --offline --lib --tests`: all suites pass (core, adapter, UI view-model; about 270 tests) against an in-process fake gateway.
- **Real gateway (Linux, 2026-12-18):** pairing code typed into the app, redeemed, signed in. Rooms, live chat history and all 15 pages
  load read-only with real data (bots, board, schedules, files, projects, bot screen, pets, usage, system health).
  No write action was sent to the real gateway in tests.
- A room that missed its "turn ended" event no longer spins forever: the app re-reads the gateway's live list every 30 s while any room looks busy.
- Linux `.deb` and AppImage built and installed. macOS `.dmg` built and signed on an Apple Silicon Mac,
  `hdiutil verify` and `codesign --verify --deep --strict` pass, app installed and launched.

## What is NOT verified / known gaps
- Write actions on pages (edit bot, dispatch, cron changes, uploads, git, system control) were tested only against the fake gateway.
- JPEG and WebP images are not decoded (PNG only): Bot Screen pictures, some pet sprites, JPEG preview.
- Deliverables list (`/deliverables`) returns 404 on current gateways. Clearing a saved effort override needs gateway support.
- Hidden rooms have no "unhide" yet. The update check does not use a private CA.
- No Windows build (script prepared, toolchain not installed). Screen readers: control names exist, AccessKit not enabled.
- Stacked Thai tone marks need a tlwg font, else they can be lost (egui has no text shaping).

## Files
`commroom_1.0.0_amd64.deb`, `commroom_1.0.0_x86_64.AppImage`, `commroom_1.0.0_macos_arm64.dmg`, `SHA256SUMS`.
