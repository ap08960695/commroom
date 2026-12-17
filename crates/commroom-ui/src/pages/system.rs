//! System page (admin): one rail entry, tabs per area. Rows G2-G5, H8, H9, H11-H18, I1-I8, J4, J5, K2-K6 of
//! docs/PARITY.md. Read-only views render straight from gateway JSON; every write goes through [`State::ask`]
//! (confirm dialog) and is a POST, an RPC or nothing. Never a PUT: the core transport cannot send one (see
//! LANE-REPORT-p-admin.md). Secrets: values shown from config, logs or URLs go through [`redact`] first.
use super::{w, Cx, Page, Req};
use crate::{icons::{self, Icon}, theme::Palette};
use eframe::egui::{self, RichText};
use serde_json::Value;

mod accounts;
mod config;
mod health;
mod ops;
mod stats;
mod tools;

const TABS: [&str; 6] = ["Health", "Config", "Tools", "Accounts", "Ops", "Usage"];

/// A write waiting for the user's yes (in `confirm`), then running (in `watch`, `key` = unique run key).
pub struct Pending { pub title: String, pub what: String, pub key: String, pub req: Req, pub refresh: String, pub log: Option<&'static str> }

/// Page state shared by the tabs.
#[derive(Default)]
pub struct State {
    pub confirm: Option<Pending>,
    /// Running actions. Their result keys start with "act" (see [`State::start`]), outside "sys:", so no
    /// `forget("sys:*")` (refresh button, health actions) can erase a result before [`State::poll`] reads it.
    pub watch: Vec<Pending>,
    /// Run counter: every confirmed action gets its own result key.
    pub seq: u64,
    /// Last action outcome: (ok, plain text).
    pub note: Option<(bool, String)>,
    pub set_key: usize,
    pub set_val: String,
    pub import_path: String,
    pub mem_target: usize,
    pub log: Option<&'static str>,
    pub log_at: f64,
    pub room: Option<String>,
    pub raw: bool,
    pub filter: String,
    pub days: u32,
    /// Gateway profile (bot) the profile-scoped calls target; empty = none picked.
    pub profile: String,
}

impl State {
    /// Ask before a write. `refresh` = cache prefix to refetch afterwards (e.g. "sys:tools*").
    pub fn ask(&mut self, title: &str, what: impl Into<String>, key: &str, req: Req, refresh: &str) {
        self.confirm = Some(Pending { title: title.into(), what: what.into(), key: key.into(), req, refresh: refresh.into(), log: None });
    }

    /// Like [`State::ask`] for a gateway job whose output is read from `/api/actions/{log}/status`.
    pub fn ask_log(&mut self, title: &str, what: impl Into<String>, log: &'static str, req: Req) {
        self.ask(title, what, &format!("sys:act:{log}"), req, "sys:log*");
        if let Some(pd) = &mut self.confirm { pd.log = Some(log); }
    }

    /// `?profile=…` for profile-scoped REST paths; empty when no bot is picked (gateway uses its launch profile).
    pub fn pq(&self) -> String {
        if self.profile.is_empty() { String::new() } else { format!("?profile={}", w::enc(&self.profile)) }
    }

    /// Readable name of the picked bot, for confirm texts (never the raw id).
    pub fn bot(&self) -> String { crate::roles::role_label(&self.profile) }

    /// The user said yes: run the pending write under a fresh key and watch it.
    fn start(&mut self, gw: &super::Gw) {
        let Some(mut pd) = self.confirm.take() else { return };
        self.seq += 1;
        pd.key = format!("act{}:{}", self.seq, pd.key);
        if pd.log.is_some() { self.log = None; } // an earlier run's output must not stand in for this one
        gw.run(&pd.key, pd.req.clone());
        self.watch.push(pd);
        self.note = None;
    }

    /// Collect finished actions into `note`; refetch what they changed. A job's output panel opens only when
    /// the gateway accepted the job (a refused start would otherwise show the previous run's log).
    fn poll(&mut self, gw: &super::Gw) {
        let mut done = vec![];
        let mut left = vec![];
        for pd in self.watch.drain(..) {
            match gw.take(&pd.key) { Some(r) => done.push((pd, r)), None => left.push(pd) }
        }
        self.watch = left;
        for (pd, r) in done {
            let (ok, text) = outcome(&r);
            if let Ok(v) = &r {
                let a = w::s(v, &["archive"]); if !a.is_empty() { self.import_path = a.into(); }
                if let (true, Some(l), true) = (ok, pd.log, v.get("pid").is_some() || v.get("name").is_some()) {
                    self.log = Some(l); self.log_at = 0.0; gw.forget("sys:log*");
                }
            }
            self.note = Some((ok, text));
            gw.forget(&pd.refresh);
        }
    }
}

/// Plain outcome text of an action result.
pub fn outcome(r: &super::Res) -> (bool, String) {
    match r {
        Err(e) => (false, redact::text(e)),
        Ok(v) if b(v, "confirm_required") == Some(true) => (false, redact::text(w::s(v, &["confirm_message"]))),
        Ok(v) if v.get("ok").and_then(Value::as_bool) == Some(false) || v.get("error").is_some_and(|e| e.is_string()) => {
            let e = w::s(v, &["error", "message", "detail"]);
            (false, if e.is_empty() { "Refused.".into() } else { redact::text(e) })
        }
        Ok(v) => {
            let t = w::s(v, &["info", "warning", "message"]);
            let t = if t.is_empty() { "Done.".to_string() } else { redact::text(t) };
            let a = w::s(v, &["archive"]);
            (true, if a.is_empty() { t } else { format!("{t} Archive: {}", redact::text(a)) })
        }
    }
}

#[derive(Default)]
pub struct System { tab: usize, st: State }

impl Page for System {
    fn title(&self) -> &'static str { "System" }
    fn icon(&self) -> Icon { Icon::Gear }
    fn demo(&self) -> Vec<(String, Value)> {
        [health::demo(), config::demo(), tools::demo(), accounts::demo(), ops::demo(), stats::demo()].concat()
    }
    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let st = &mut self.st;
        st.poll(cx.gw);
        if w::header(ui, "System", cx.p, cx.t) { cx.gw.forget("sys:*"); st.note = None; }
        ui.horizontal(|ui| {
            for (i, t) in TABS.iter().enumerate() {
                if ui.selectable_label(self.tab == i, *t).clicked() { self.tab = i; }
            }
            ui.separator();
            // Settings, memory, backups and keys belong to one gateway profile; destructive calls need it named.
            super::cron::bot_pick(ui, "sys_profile", cx.gw, &mut st.profile);
        });
        if let Some((ok, t)) = &st.note {
            ui.horizontal(|ui| {
                icon(ui, if *ok { Icon::Check } else { Icon::Blocked }, if *ok { cx.p.done } else { cx.p.blocked });
                ui.label(RichText::new(t).color(if *ok { cx.p.text } else { cx.p.blocked }));
            });
        }
        if !st.watch.is_empty() { ui.horizontal(|ui| { icon_t(ui, Icon::Spinner, cx.p.dim, cx.t); ui.label(RichText::new("Working…").color(cx.p.dim)); }); }
        ops::log_view(ui, cx, st);
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match self.tab {
            0 => health::ui(ui, cx, st),
            1 => config::ui(ui, cx, st),
            2 => tools::ui(ui, cx, st),
            3 => accounts::ui(ui, cx, st),
            4 => ops::ui(ui, cx, st),
            _ => stats::ui(ui, cx, st),
        });
        confirm_dialog(ui.ctx(), cx.gw, st);
        st.poll(cx.gw); // a fixed/demo gateway answers at once
    }
}

fn confirm_dialog(ctx: &egui::Context, gw: &super::Gw, st: &mut State) {
    let Some(pd) = &st.confirm else { return };
    let (mut yes, mut no) = (false, false);
    egui::Window::new(pd.title.as_str()).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
        ui.set_max_width(360.0);
        ui.label(&pd.what);
        ui.add_space(crate::theme::S2);
        ui.horizontal(|ui| {
            yes = ui.button(RichText::new("Confirm").strong()).clicked();
            no = ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
    });
    if yes { st.start(gw); } else if no { st.confirm = None; }
}

// ---- small shared widgets -------------------------------------------------------------------------------

pub fn icon(ui: &mut egui::Ui, i: Icon, c: egui::Color32) { icon_t(ui, i, c, 0.0) }
pub fn icon_t(ui: &mut egui::Ui, i: Icon, c: egui::Color32, t: f64) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
    icons::paint(ui.painter(), rect, i, c, t);
}

/// Status dot: green ok, red bad, grey unknown.
pub fn dot(ui: &mut egui::Ui, p: &Palette, ok: Option<bool>) {
    icon(ui, Icon::Dot, match ok { Some(true) => p.done, Some(false) => p.blocked, None => p.idle });
}

pub fn b(v: &Value, k: &str) -> Option<bool> { v.get(k).and_then(Value::as_bool) }

/// Section title.
pub fn sec(ui: &mut egui::Ui, p: &Palette, t: &str) {
    ui.add_space(crate::theme::S2);
    ui.label(RichText::new(t).strong().color(p.text));
}

/// One dim label + value row inside a Grid.
pub fn kv(ui: &mut egui::Ui, p: &Palette, k: &str, v: impl Into<String>) {
    ui.label(RichText::new(k).color(p.dim));
    ui.label(v.into());
    ui.end_row();
}

/// Short empty line (sections are small; [`icons::empty`] is for whole pages).
pub fn none(ui: &mut egui::Ui, p: &Palette, t: &str) { ui.label(RichText::new(t).color(p.dim).italics()); }

/// Loaded value or spinner/error (inline).
pub fn load<'a>(ui: &mut egui::Ui, cx: &Cx, r: &'a Option<super::Res>) -> Option<&'a Value> { w::loaded(ui, r, cx.p, cx.t) }

/// Readable "yes"/"no"/"-".
pub fn yn(x: Option<bool>) -> &'static str { match x { Some(true) => "yes", Some(false) => "no", None => "-" } }

/// ISO time, short: "2026-12-17 03:00". Empty: "-".
pub fn when(s: &str) -> String {
    if s.is_empty() { return "-".into(); }
    s.chars().take(16).collect::<String>().replace('T', " ")
}

/// Byte size, short.
pub fn bytes(x: f64) -> String {
    if x >= 1e9 { format!("{:.1} GB", x / 1e9) } else if x >= 1e6 { format!("{:.1} MB", x / 1e6) } else if x >= 1e3 { format!("{:.1} kB", x / 1e3) } else { format!("{x:.0} B") }
}

/// Secret redaction for anything shown from config, logs, URLs or commands. Over-masking is fine; leaking is not.
pub mod redact {
    use serde_json::Value;

    pub const MASK: &str = "••••";

    /// Key names whose values are secrets (`api_key`, `OPENAI_API_KEY`, `password`, `auth.token`, ...).
    pub fn secret_key(k: &str) -> bool {
        let k = k.trim().trim_matches(|c: char| c == '"' || c == '\'' || c == '-' || c.is_whitespace()).to_ascii_lowercase();
        let k = k.strip_prefix("export ").unwrap_or(&k);
        const IN: [&str; 12] = ["secret", "password", "passwd", "credential", "cookie", "bearer", "private", "nonce", "authorization", "apikey", "api_key", "token"];
        const END: [&str; 4] = ["key", "pass", "pwd", "auth"];
        if k.ends_with("tokens") && !["access", "refresh", "api", "auth"].iter().any(|x| k.contains(x)) { return false; } // max_tokens: counts
        IN.iter().any(|h| k.contains(h)) || END.iter().any(|e| k == *e || [".", "_", "-"].iter().any(|s| k.ends_with(&format!("{s}{e}"))))
    }

    fn harmless(v: &str) -> bool {
        let v = v.trim().trim_matches(|c| c == '"' || c == '\'' || c == ',');
        v.is_empty() || ["null", "~", "true", "false", "set", "not set", "none", "[]", "{}", "|", ">"].contains(&v.to_ascii_lowercase().as_str())
            || (v.starts_with("${") && v.ends_with('}')) || v == MASK
    }

    fn tokenish(run: &str) -> bool {
        const PRE: [&str; 10] = ["s\x6b-", "sk_", "gh\x70_", "gho_", "github_pat_", "xoxb-", "xoxp-", "AKIA", "eyJ", "glpat-"];
        if PRE.iter().any(|p| run.starts_with(p)) && run.len() >= 12 { return true; }
        let mixed = |s: &str| s.chars().any(|c| c.is_ascii_digit()) && s.chars().any(|c| c.is_ascii_alphabetic());
        // one long random piece; file names, model ids and UUIDs are short pieces joined by '-' / '.'
        if run.split(['-', '.']).any(|p| p.len() >= 20 && mixed(p)) { return true; }
        let cased = run.chars().any(|c| c.is_ascii_uppercase()) && run.chars().any(|c| c.is_ascii_lowercase()) && run.chars().any(|c| c.is_ascii_digit());
        run.len() >= 32 && (cased || run.chars().all(|c| c.is_ascii_hexdigit()))
    }

    /// Mask long token-like runs (split on '/', so each path or URL segment is judged alone), `Bearer x`, URL user info and secret query values in one line.
    fn scan(line: &str) -> String {
        // URL user info: scheme://user:pass@host -> scheme://••••@host
        let mut s = line.to_string();
        let mut from = 0;
        while let Some(i) = s[from..].find("://").map(|i| i + from + 3) {
            let end = s[i..].find(|c: char| c == '/' || c.is_whitespace() || c == '"' || c == '\'').map(|e| e + i).unwrap_or(s.len());
            if let Some(at) = s[i..end].rfind('@') { s.replace_range(i..i + at, MASK); }
            from = i.min(s.len());
        }
        let mut out = String::with_capacity(s.len());
        let mut after_bearer = false;
        let mut run = String::new();
        let flush = |run: &mut String, out: &mut String, bearer: &mut bool, prev_key: &str, next: Option<char>| {
            if run.is_empty() { return; }
            let secret_q = !prev_key.is_empty() && secret_key(prev_key);
            if *bearer || secret_q || tokenish(run) { out.push_str(MASK); } else { out.push_str(run); }
            *bearer = run.eq_ignore_ascii_case("bearer") && next == Some(' ');
            run.clear();
        };
        let mut key_for_next = String::new();
        for c in s.chars() {
            if c.is_ascii_alphanumeric() || "_-+=.~".contains(c) {
                // split `name=value` inside a run (query strings, env lines)
                if c == '=' && !run.is_empty() && !run.contains('=') && run.chars().all(|x| x.is_ascii_alphanumeric() || x == '_' || x == '-' || x == '.') {
                    let name = std::mem::take(&mut run);
                    out.push_str(&name); out.push('=');
                    key_for_next = name;
                    continue;
                }
                run.push(c);
            } else {
                let k = std::mem::take(&mut key_for_next);
                flush(&mut run, &mut out, &mut after_bearer, &k, Some(c));
                out.push(c);
            }
        }
        flush(&mut run, &mut out, &mut after_bearer, &key_for_next, None);
        out
    }

    /// Redact free text (YAML, env lines, logs). Line based: `key: value` / `key=value` with a secret key
    /// loses its value; everything else is scanned for token-like runs.
    pub fn text(s: &str) -> String {
        s.lines().map(|line| {
            let sep = line.find([':', '=']);
            if let Some(i) = sep {
                let (k, v) = (&line[..i], &line[i + 1..]);
                let is_url = v.starts_with("//");
                let k_ok = !k.trim().is_empty() && !k.trim().trim_start_matches("- ").contains(' ') || k.trim().starts_with("export ");
                if !is_url && k_ok && secret_key(k) && !harmless(v) {
                    let lead = v.len() - v.trim_start().len();
                    return format!("{}{}{}{MASK}", k, &line[i..i + 1], &v[..lead]);
                }
            }
            scan(line)
        }).collect::<Vec<_>>().join("\n")
    }

    /// Redact a JSON value: strings under secret keys are masked (whole subtree), other strings are scanned.
    pub fn json(v: &Value) -> Value { walk(v, false) }

    fn walk(v: &Value, hide: bool) -> Value {
        match v {
            Value::String(s) if hide => Value::String(if harmless(s) { s.clone() } else { MASK.into() }),
            Value::String(s) => Value::String(text(s)),
            Value::Array(a) => Value::Array(a.iter().map(|x| walk(x, hide)).collect()),
            Value::Object(m) => Value::Object(m.iter().map(|(k, x)| (k.clone(), walk(x, hide || secret_key(k)))).collect()),
            o => o.clone(),
        }
    }

    /// Show only that a value exists. For identifiers (emails, user names) in lists.
    pub fn presence(s: &str) -> &'static str { if s.trim().is_empty() { "-" } else { "set" } }
}

#[cfg(test)]
mod tests {
    use super::redact::*;
    use serde_json::json;

    #[test]
    fn secret_keys() {
        for k in ["api_key", "OPENROUTER_API_KEY", "password", "auth.token", "x-auth", "client_secret", "HERMES_ANON_API_SECRET", "export GITHUB_TOKEN", "  - token", "\"apiKey\"", "key"] {
            assert!(secret_key(k), "{k}");
        }
        for k in ["model", "max_tokens", "total_tokens", "provider", "keyboard", "base_url", "NOUS_BASE_URL", "monkey_count"] {
            assert!(!secret_key(k), "{k}");
        }
    }

    #[test]
    fn yaml_and_env_lines() {
        let y = "model: fast-1\nproviders:\n  demo:\n    api_key: s\x6b-demo1234567890abcdef\n    base_url: https://api.example.test/v1\n  other:\n    api_key: ${OTHER_KEY}\nDEMO_TOKEN=abc123secretvalue\nexport X_PASSWORD='hunter2'\nmax_tokens: 4096";
        let r = text(y);
        assert!(!r.contains("s\x6b-demo") && !r.contains("abc123secret") && !r.contains("hunter2"), "{r}");
        assert!(r.contains("api_key: ••••") && r.contains("${OTHER_KEY}") && r.contains("max_tokens: 4096") && r.contains("https://api.example.test/v1"), "{r}");
    }

    #[test]
    fn tokens_in_free_text() {
        let r = text("auth header Be\x61rer abc.def.ghi sent; key s\x6b-ant-0123456789abcdef seen; ok 12 files in /var/lib/demo/data2024/x");
        assert!(!r.contains("abc.def.ghi") && !r.contains("s\x6b-ant-0123"), "{r}");
        assert!(r.contains("/var/lib/demo/data2024/x") && r.contains("12 files"), "{r}");
        let r = text("jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJlMTIz end");
        assert!(!r.contains("eyJhbG"), "{r}");
        let r = text("hex 9f8e7d6c5b4a39281706f5e4d3c2b1a0ffeeddcc");
        assert!(r.contains(MASK), "{r}");
    }

    #[test]
    fn ordinary_long_names_stay() {
        for s in ["backups/hermes-backup-2026-12-18-030000-1a2b3c4d.zip", "demo-flash-preview-2.5-05-20-2026", "run 123e4567-e89b-12d3-a456-426614174000 ok", "release-notes-v1.0.0-final-draft.md"] {
            assert_eq!(text(s), s);
        }
        for s in ["Ab3dEf9hK2mN4pQ7rS1tU6vW8xY0zA5bC", "tok 0123456789abcdefghij0123 end", "AbCdEf-0123456789AbCdEfGhIjKlMnOp"] {
            assert!(text(s).contains(MASK), "{s}");
        }
    }

    #[test]
    fn urls_and_queries() {
        let r = text("fetch https://user:pa55word\x40git.example.test/repo.git then https://hooks.example.test/x?token=s3cr3tvalue&page=2");
        assert!(!r.contains("pa55word") && !r.contains("user:") && !r.contains("s3cr3tvalue"), "{r}");
        assert!(r.contains("git.example.test/repo.git") && r.contains("page=2"), "{r}");
    }

    #[test]
    fn json_walk() {
        let v = json!({"model": "m1", "providers": {"a": {"api_key": "s\x6b-live-abcdefghijkl", "base_url": "https://x.example.test"}},
            "env": {"API_TOKEN": "abc"}, "auth": {"user": "u", "pass": "p"}, "max_tokens": 10, "has_refresh_token": true,
            "args": ["--token", "gh\x70_abcdefghijklmnop1234"], "secret_ref": "${S}"});
        let r = json(&v);
        let s = r.to_string();
        assert!(!s.contains("s\x6b-live") && !s.contains("\"abc\"") && !s.contains("gh\x70_") && !s.contains("\"p\""), "{s}");
        assert_eq!(r["model"], "m1");
        assert_eq!(r["max_tokens"], 10);
        assert_eq!(r["has_refresh_token"], true);
        assert_eq!(r["providers"]["a"]["base_url"], "https://x.example.test");
        assert_eq!(r["secret_ref"], "${S}");
    }

    #[test]
    fn actions_get_own_keys_and_survive_refresh() {
        use super::{Req, State};
        use crate::pages::Gw;
        use std::collections::HashMap;
        let gw = Gw::fixed(HashMap::from([("POST /api/gateway/drain".to_string(), json!({"ok": true, "message": "ok"}))]));
        let mut st = State::default();
        for a in ["drain", "cancel"] {
            st.ask("t", "w", "sys:act:drain", Req::post("/api/gateway/drain", json!({"action": a})), "sys:*");
            st.start(&gw);
        }
        assert_eq!(st.watch.len(), 2);
        assert_ne!(st.watch[0].key, st.watch[1].key);
        gw.forget("sys:*"); // refresh button / a health action's refetch
        st.poll(&gw);
        assert!(st.watch.is_empty(), "both runs resolved");
        assert_eq!(st.note, Some((true, "ok".into())));
    }

    #[test]
    fn outcome_text() {
        use std::sync::Arc;
        assert_eq!(super::outcome(&Ok(Arc::new(json!({"ok": true})))), (true, "Done.".into()));
        assert_eq!(super::outcome(&Ok(Arc::new(json!({"ok": false, "error": "busy"})))), (false, "busy".into()));
        assert_eq!(super::outcome(&Err("failed with token s\x6b-abcdefghijklmnop".into())).1, "failed with token ••••");
    }
}
