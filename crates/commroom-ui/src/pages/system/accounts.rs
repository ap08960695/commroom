//! Accounts tab: H18 provider accounts and quota windows (`account.usage`), H8 credential pool and provider
//! sign-ins (read-only, never a token or preview), G4 billing state, I6 connectors, I7 vault (sources, item
//! labels, lock; never a secret or identifier).
use super::{b, dot, kv, load, none, redact, sec, Cx, State};
use crate::pages::{w, Req};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

pub fn demo() -> Vec<(String, Value)> {
    vec![
        ("account.usage".into(), json!({"accounts": [
            {"provider": "demo-cloud", "id": "a1", "label": "Team plan", "state": "ready", "windows": [{"label": "5 hours", "used_percent": 34.0, "scope": "account"}, {"label": "Week", "used_percent": 71.5, "scope": "account"}], "stale": false},
            {"provider": "other-cloud", "id": "a2", "label": "Backup key", "state": "limited", "windows": [{"label": "Day", "used_percent": 100.0, "scope": "model"}], "stale": true, "reason": "rate limited"}],
            "configured_route": {"provider": "demo-cloud", "label": "Team plan", "model": "demo-large", "local_endpoint": false}})),
        ("/api/credentials/pool".into(), json!({"providers": [{"provider": "demo-cloud", "entries": [
            {"index": 1, "id": "c1", "label": "Main key", "auth_type": "api_key", "source": "env", "priority": 1, "last_status": "ok", "request_count": 812, "token_preview": "…9f2c", "has_refresh": false},
            {"index": 2, "id": "c2", "label": "Spare key", "auth_type": "api_key", "source": "pool", "priority": 2, "last_status": "rate_limited", "request_count": 40, "token_preview": "…01ab", "has_refresh": false}]}]})),
        ("/api/providers/oauth".into(), json!({"providers": [
            {"id": "demo-oauth", "name": "Demo Cloud", "flow": "pkce", "status": {"logged_in": true, "source_label": "Browser sign-in", "token_preview": "…aa11", "expires_at": "2026-12-30T00:00:00Z", "has_refresh_token": true}},
            {"id": "code-host", "name": "Code Host", "flow": "device", "status": {"logged_in": false, "error": "Not signed in"}}]})),
        ("billing.state".into(), json!({"ok": true, "logged_in": true, "org_name": "Demo Team", "role": "member", "is_admin": false, "balance_display": "$42.10",
            "usage": {"available": true, "plan_name": "Team", "renews_display": "Jan 1", "total_spendable_display": "$57.00", "plan_bar": {"kind": "plan", "pct_used": 62.0, "remaining_display": "$15.00", "total_display": "$40.00"}}})),
        ("connectors.list".into(), json!({"available": true, "connectors": [
            {"connector": "calendar", "enabled": true, "connected": true, "connection_status": "active"},
            {"connector": "tickets", "enabled": true, "connected": false, "connection_status": "expired", "status_reason": "Sign in again"}]})),
        ("connectors.accounts".into(), json!({"accounts": [{"connection_id": "k1", "connector": "calendar", "status": "active", "label": "Team calendar", "active": true, "disabled": false}]})),
        ("vault.sources".into(), json!({"sources": [{"name": "local", "display_name": "Local vault", "enabled": true, "needs_unlock": true, "unlocked": true, "installed": true},
            {"name": "pm", "display_name": "Password manager", "enabled": false, "needs_unlock": true, "unlocked": false, "installed": false}]})),
        ("vault.list".into(), json!({"items": [{"id": "v1", "kind": "login", "label": "Ticket site", "origin": "https://tickets.example.test", "identifier": "bot@example.test", "has_otp": true, "backend": "local"}]})),
        ("vault.lock".into(), json!({"locked": true})),
    ]
}

/// Quota window text: "5 hours 34%" etc. Missing percent shows as "?" (never a fake zero).
pub fn window(wd: &Value) -> String {
    format!("{} {}", w::s(wd, &["label"]), w::n(wd, &["used_percent"]).map(|x| format!("{x:.0}%")).unwrap_or_else(|| "?".into()))
}

fn state_ok(s: &str) -> Option<bool> {
    match s { "ready" | "ok" | "active" => Some(true), "" | "unknown" | "pending" => None, _ => Some(false) }
}

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx, st: &mut State) {
    let p = cx.p;
    sec(ui, p, "Provider accounts");
    let au = cx.gw.load("sys:acc:usage", || Req::rpc("account.usage", json!({})));
    if let Some(v) = load(ui, cx, &au) {
        if let Some(r) = v.get("configured_route").filter(|r| r.is_object()) {
            ui.label(RichText::new(format!("In use: {} · {}", w::s(r, &["label", "provider"]), w::s(r, &["model"]))).color(p.dim));
        }
        let rows = w::arr(v, "accounts");
        if rows.is_empty() { none(ui, p, "No provider accounts."); }
        egui::Grid::new("sys_acc").num_columns(3).spacing([12.0, 2.0]).striped(true).show(ui, |ui| for a in rows {
            ui.horizontal(|ui| { dot(ui, p, state_ok(w::s(a, &["state"]))); ui.label(w::s(a, &["label", "provider"])); });
            ui.label(w::arr(a, "windows").iter().map(window).collect::<Vec<_>>().join(" · "));
            let mut note = w::s(a, &["reason"]).to_string();
            if b(a, "stale") == Some(true) { note = format!("old data {note}"); }
            ui.label(RichText::new(redact::text(note.trim())).color(p.dim));
            ui.end_row();
        });
    }

    sec(ui, p, "Keys and sign-ins");
    let pool = cx.gw.load(&format!("sys:acc:pool:{}", st.profile), || Req::get(format!("/api/credentials/pool{}", st.pq())));
    if let Some(v) = load(ui, cx, &pool) {
        let provs = w::arr(v, "providers");
        if provs.is_empty() { none(ui, p, "No pooled keys."); }
        egui::Grid::new("sys_pool").num_columns(3).spacing([12.0, 2.0]).show(ui, |ui| for pr in provs {
            for e in w::arr(pr, "entries") {
                let ls = w::s(e, &["last_status"]);
                ui.horizontal(|ui| { dot(ui, p, state_ok(ls)); ui.label(format!("{} · {}", w::s(pr, &["provider"]), redact::text(w::s(e, &["label"])))); });
                ui.label(RichText::new(format!("{} · {}", w::s(e, &["auth_type"]).replace('_', " "), ls.replace('_', " "))).color(p.dim));
                ui.label(RichText::new(format!("{} calls", w::n(e, &["request_count"]).unwrap_or(0.0))).color(p.dim));
                ui.end_row();
            }
        });
    }
    let oa = cx.gw.load("sys:acc:oauth", || Req::get("/api/providers/oauth"));
    if let Some(v) = load(ui, cx, &oa) {
        egui::Grid::new("sys_oauth").num_columns(2).spacing([12.0, 2.0]).show(ui, |ui| for pr in w::arr(v, "providers") {
            let s = &pr["status"];
            ui.horizontal(|ui| { dot(ui, p, Some(b(s, "logged_in") == Some(true))); ui.label(w::s(pr, &["name", "id"])); });
            let t = if b(s, "logged_in") == Some(true) { format!("signed in ({}) until {}", w::s(s, &["source_label"]), super::when(w::s(s, &["expires_at"]))) } else { "not signed in".into() };
            ui.label(RichText::new(t).color(p.dim));
            ui.end_row();
        });
    }

    sec(ui, p, "Billing");
    let bs = cx.gw.load("sys:acc:billing", || Req::rpc("billing.state", json!({})));
    if let Some(v) = load(ui, cx, &bs) {
        if b(v, "logged_in") != Some(true) { none(ui, p, "Not signed in to billing on this gateway."); } else {
            let u = &v["usage"];
            egui::Grid::new("sys_bill").num_columns(2).spacing([16.0, 2.0]).show(ui, |ui| {
                kv(ui, p, "Organisation", w::s(v, &["org_name"]));
                kv(ui, p, "Plan", format!("{} {}", w::s(u, &["plan_name"]), if w::s(u, &["renews_display"]).is_empty() { String::new() } else { format!("(renews {})", w::s(u, &["renews_display"])) }));
                kv(ui, p, "Balance", w::s(v, &["balance_display"]));
                if !w::s(u, &["total_spendable_display"]).is_empty() { kv(ui, p, "Can spend", w::s(u, &["total_spendable_display"])); }
                if let Some(pct) = w::n(&u["plan_bar"], &["pct_used"]) {
                    ui.label(RichText::new("Plan used").color(p.dim));
                    ui.add(egui::ProgressBar::new((pct / 100.0).clamp(0.0, 1.0) as f32).desired_width(160.0).text(format!("{pct:.0}%")));
                    ui.end_row();
                }
            });
            let e = w::s(v, &["error"]);
            if !e.is_empty() { ui.label(RichText::new(redact::text(e)).color(p.blocked)); }
        }
    }

    sec(ui, p, "Connectors");
    let cl = cx.gw.load("sys:acc:conn", || Req::rpc("connectors.list", json!({"owner": {"type": "account"}})));
    let ca = cx.gw.load("sys:acc:connacc", || Req::rpc("connectors.accounts", json!({})));
    if let Some(v) = load(ui, cx, &cl) {
        let rows = w::arr(v, "connectors");
        if b(v, "available") == Some(false) { none(ui, p, "Connectors are not available on this gateway."); } else if rows.is_empty() { none(ui, p, "No connectors."); }
        egui::Grid::new("sys_conn").num_columns(2).spacing([12.0, 2.0]).show(ui, |ui| for c in rows {
            let cs = w::s(c, &["connection_status"]);
            ui.horizontal(|ui| { dot(ui, p, if b(c, "connected") == Some(true) { Some(true) } else { state_ok(cs) }); ui.label(w::s(c, &["connector"])); });
            let mut t = if cs.is_empty() { if b(c, "enabled") == Some(true) { "not connected".to_string() } else { "off".into() } } else { cs.to_string() };
            let r = w::s(c, &["status_reason"]);
            if !r.is_empty() { t = format!("{t} · {}", redact::text(r)); }
            ui.label(RichText::new(t).color(p.dim));
            ui.end_row();
        });
    }
    if let Some(Ok(v)) = &ca {
        for a in w::arr(v, "accounts") {
            ui.label(RichText::new(format!("{} · {} · {}", w::s(a, &["connector"]), redact::text(w::s(a, &["alias", "label"])), w::s(a, &["status"]))).color(p.dim));
        }
    }

    sec(ui, p, "Vault");
    let vs = cx.gw.load("sys:acc:vsrc", || Req::rpc("vault.sources", json!({})));
    let vl = cx.gw.load("sys:acc:vlist", || Req::rpc("vault.list", json!({})));
    if let Some(v) = load(ui, cx, &vs) {
        let rows: Vec<&Value> = w::arr(v, "sources").iter().filter(|s| b(s, "installed") != Some(false)).collect();
        if rows.is_empty() { none(ui, p, "No vaults."); }
        egui::Grid::new("sys_vs").num_columns(3).spacing([12.0, 2.0]).show(ui, |ui| for s in rows {
            let open = b(s, "unlocked") == Some(true);
            ui.horizontal(|ui| { dot(ui, p, Some(b(s, "enabled") == Some(true))); ui.label(w::s(s, &["display_name", "name"])); });
            ui.label(RichText::new(if b(s, "needs_unlock") != Some(true) { "no lock" } else if open { "unlocked" } else { "locked" }).color(p.dim));
            if open && b(s, "needs_unlock") == Some(true) && ui.button("Lock").clicked() {
                let name = w::s(s, &["name"]).to_string();
                st.ask("Lock vault", format!("Lock \"{}\"? Bots cannot use its logins until it is unlocked again.", w::s(s, &["display_name", "name"])),
                    "sys:act:vlock", Req::act("vault.lock", json!({"name": name})), "sys:acc:v*");
            } else { ui.label(""); }
            ui.end_row();
        });
    }
    if let Some(v) = load(ui, cx, &vl) {
        let items = w::arr(v, "items");
        if items.is_empty() { none(ui, p, "No saved logins."); }
        egui::Grid::new("sys_vl").num_columns(3).spacing([12.0, 2.0]).show(ui, |ui| for it in items {
            ui.label(redact::text(w::s(it, &["label"])));
            ui.label(RichText::new(w::s(it, &["kind"])).color(p.dim));
            ui.label(RichText::new(if b(it, "has_otp") == Some(true) { "one-time code" } else { "" }).color(p.dim));
            ui.end_row();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::Gw;
    use std::collections::HashMap;

    #[test]
    fn quota_windows_and_no_secrets_shown() {
        let gw = Gw::fixed(demo().into_iter().collect::<HashMap<_, _>>());
        let v = gw.load("a", || Req::rpc("account.usage", json!({}))).unwrap().unwrap();
        let a = &w::arr(&v, "accounts")[0];
        assert_eq!(w::arr(a, "windows").iter().map(window).collect::<Vec<_>>(), ["5 hours 34%", "Week 72%"]);
        assert_eq!(window(&json!({"label": "Day"})), "Day ?");
        assert_eq!(state_ok("limited"), Some(false));
        // the tab never reads token_preview / identifier fields: keep it that way
        let src = include_str!("accounts.rs");
        let body = &src[src.find("pub fn ui").unwrap()..src.find("#[cfg(test)]").unwrap()];
        assert!(!body.contains("\"token_preview\"") && !body.contains("\"identifier\""));
    }
}
