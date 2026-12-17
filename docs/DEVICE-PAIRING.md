# Pairing code (OTP) for Commroom (draft, needs gateway lead review)

Goal (owner, 2026-12-17): no password sign-in on the desktop app. The user approves the new device by
pressing "confirm" on the origin machine (where the gateway runs, or any already signed-in session).

Status: DESIGN ONLY. Nothing in the gateway is changed. Commroom 1.0.0 ships with the existing loopback
PKCE sign-in; pairing is an additional method the app tries first when the gateway advertises it.

## Chosen flow: OTP shown on the origin machine, typed on the new device (owner idea, 2026-12-17)
1. Origin (CLI `hermes pair new` on the host, writes a hashed code to a 0600 file store in HERMES_HOME (or UNIX socket); never trust source IP, because 9119 is a socat front to 127.0.0.1:9120 and remote peers look like loopback; NO dashboard page, owner 2026-12-17) creates a
   one-time code and shows it: `482-917-305` (9 digits), valid 5 min, single use, label optional ("Mac").
2. New device: Commroom sign-in screen has gateway URL + a code field. App sends
   `POST /auth/pair/redeem {code, client_name}` -> `200` bearer payload identical to `/auth/native/token`
   (access_token, refresh_token, expires_at, provider, user_id), or `401 invalid_or_expired` (generic, no oracle).
3. After that the existing refresh / `/api/auth/me` / ws-ticket / Commroom Go paths are unchanged.
4. Discovery: `GET /api/auth/providers` gains `code_pairing: true`; old clients ignore it.
Why this over the device-grant draft: no pending-request list, no polling, nothing for a stranger to spam;
whoever can see the origin screen/CLI authorises. Cost: user types 9 digits.

Brute-force defence (9 digits = 1e9 space): redeem rate limit GLOBAL only (30/min; peer IP is the socat one, no per-IP limit); after 10 total
failed redeems the live code is burned; code stored hashed; constant-time compare; audit PAIR_CREATE/REDEEM/FAIL/EXPIRE.
Codes are never logged. A code minted shows the approver identity: the minted session carries the creator's user_id.

## Alternative kept for reference: device grant (app shows code, origin approves)
`/auth/device/start` + origin approve + `/auth/device/token` poll, PKCE-bound. More moving parts; same token payload.

## Server rules (security)
- Approver identity = the session that approves; the minted session carries that user_id/provider.
- Codes: single use, 5 min TTL, stored hashed, global cap on live codes (reuse native_flow cap 256).
- Code creation only by the CLI as the gateway OS user via 0600 file store or UNIX socket (no dashboard route, no IP check). Mints for the single basic-provider user (`--user <id>` only if more than one); session carries user_id + provider basic.
- Approval is explicit per request; no auto-approve; an option `HERMES_DEVICE_PAIRING=off` disables it.
- Revocation: paired devices listed (name, created, last used) via `hermes pair list` / `hermes pair revoke`; revoke kills the refresh token. Lead review 2026-12-17: TTL 5 min, single use, hashed, constant-time compare, no code in logs; 10 failed redeems burn the live code (grief accepted, CLI re-mints); HERMES_DEVICE_PAIRING=off by default; advertise `code_pairing` in /api/auth/providers only when on. Gateway lane pending; pairing and pocket.* land as separate gateway changes.

## Client (Commroom) changes, small
- core: `signin::redeem_code()` next to the loopback flow; Manager offers it when `code_pairing` is true.
- UI: sign-in screen = URL + 9-digit code field (paste/auto-format) + Connect. No browser needed
  (works remote, tablets, headless).

## Compatibility
- Commroom Go and the old desktop use the PKCE/native routes: unchanged. New routes are additive.

## Open questions for the lead
1. (Decided by owner: CLI only, no dashboard UI; the Commroom app itself has no dashboard either.) Paired-device list/revoke: `hermes pair list|revoke` CLI.
2. How does a no-password CLI mint a Session for the basic provider (which user_id)?
3. Does the gateway deploy flow (lead deploys gateway builds) cover a new route set, and the Pocket acceptance tests?
