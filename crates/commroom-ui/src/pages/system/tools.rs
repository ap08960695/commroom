//! Tools tab: H11 toolsets (on/off via `tools.configure`, confirm), skills and MCP servers (read-only: their
//! switches are PUT-only on the gateway), I2 agent plugins (on/off via `plugins.manage toggle`, confirm),
//! I1 dashboard plugin pages and I3 plugin catalog (status only), I5 curator (status, run now),
//! H14 local models (status only).
use super::{b, dot, load, none, redact, sec, yn, Cx, State};
use crate::pages::{w, Req};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

pub fn demo() -> Vec<(String, Value)> {
    vec![
        ("toolsets.list".into(), json!({"toolsets": [
            {"name": "web", "description": "Search and read web pages", "tool_count": 3, "enabled": true},
            {"name": "files", "description": "Read and write files", "tool_count": 6, "enabled": true},
            {"name": "browser", "description": "Drive a headless browser", "tool_count": 9, "enabled": false}]})),
        ("tools.configure".into(), json!({"changed": ["browser"], "enabled_toolsets": ["web", "files", "browser"], "info": "Toolset updated.", "unknown": []})),
        ("/api/skills".into(), json!([
            {"name": "release-notes", "description": "Draft release notes", "category": "writing", "enabled": true, "usage": 14, "provenance": "bundled"},
            {"name": "triage", "description": "Sort incoming issues", "category": "work", "enabled": false, "usage": 0, "provenance": "hub"}])),
        ("/api/mcp/servers".into(), json!({"servers": [
            {"name": "notes", "transport": "stdio", "command": "notes-mcp", "args": ["--token", "demo0token0value0abcdef12"], "env": {"NOTES_KEY": "«redacted»"}, "enabled": true, "tools": ["search", "read"], "source": "config"},
            {"name": "tickets", "transport": "http", "url": "https://tickets.example.test/mcp", "enabled": false, "tools": null, "source": "plugin"}]})),
        ("plugins.list".into(), json!({"plugins": [{"name": "kanban", "version": "1.4.0", "enabled": true}, {"name": "voice", "version": "0.2.1", "enabled": false}]})),
        ("plugins.manage".into(), json!({"ok": true, "unchanged": false, "restart_required": false, "name": "voice"})),
        ("/api/dashboard/plugins".into(), json!([{"name": "kanban", "label": "Board", "description": "Work board", "version": "1.4.0", "source": "bundled"}])),
        ("/api/dashboard/plugins/catalog".into(), json!({"entries": [
            {"name": "kanban", "title": "Board", "description": "Work board for bots", "installed": true, "update_available": false, "tier": "official"},
            {"name": "calendar", "title": "Calendar", "description": "Read a shared calendar", "installed": false, "update_available": false, "tier": "community"}], "removed": [], "generated_at": "2026-12-01"})),
        ("/api/curator".into(), json!({"enabled": true, "paused": false, "interval_hours": 24, "last_run_at": "2026-12-17T03:00:00Z", "min_idle_hours": 2})),
        ("POST /api/curator/run".into(), json!({"ok": true})),
        ("/api/local-models/status".into(), json!({"enabled": true, "runtime_installed": true, "server_running": false, "active_model_id": "demo-small-q4",
            "models": [{"id": "demo-small-q4", "size_bytes": 2400000000u64, "size_label": "2.4 GB"}], "loading": {}})),
    ]
}

/// Rows whose name/description match `f` (case-insensitive); all rows when `f` is empty.
pub fn matches(row: &Value, f: &str) -> bool {
    let f = f.trim().to_lowercase();
    f.is_empty() || ["name", "label", "title", "description", "category"].iter().any(|k| w::s(row, &[k]).to_lowercase().contains(&f))
}

fn on_off(ui: &mut egui::Ui, p: &crate::theme::Palette, on: Option<bool>) { dot(ui, p, on); }

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx, st: &mut State) {
    let p = cx.p;
    ui.horizontal(|ui| {
        super::icon(ui, crate::icons::Icon::Search, p.dim);
        ui.add(egui::TextEdit::singleline(&mut st.filter).desired_width(200.0).hint_text("filter"));
    });
    let f = st.filter.clone();

    let ts = cx.gw.load("sys:tool:sets", || Req::rpc("toolsets.list", json!({})));
    if let Some(Ok(v)) = &ts {
        let rows: Vec<&Value> = w::arr(v, "toolsets").iter().filter(|r| matches(r, &f)).collect();
        let n_on = rows.iter().filter(|r| b(r, "enabled") == Some(true)).count();
        egui::CollapsingHeader::new(format!("Toolsets ({n_on} of {} on)", rows.len())).id_salt("sys_ts_h").default_open(!f.is_empty() || rows.len() <= 8).show(ui, |ui| {
        if rows.is_empty() { none(ui, p, "No toolsets."); }
        egui::Grid::new("sys_ts").num_columns(3).spacing([12.0, 2.0]).striped(true).show(ui, |ui| for r in rows {
            let (name, on) = (w::s(r, &["name"]), b(r, "enabled") == Some(true));
            let mut x = on;
            if ui.checkbox(&mut x, name).changed() {
                let act = if on { "disable" } else { "enable" };
                st.ask(if on { "Turn off toolset" } else { "Turn on toolset" }, format!("{} the \"{name}\" toolset for all bots of this gateway?", if on { "Turn off" } else { "Turn on" }),
                    "sys:act:toolset", Req::act("tools.configure", json!({"action": act, "names": [name]})), "sys:tool*");
            }
            ui.label(RichText::new(format!("{} tools", w::n(r, &["tool_count"]).unwrap_or(0.0))).color(p.dim));
            ui.label(RichText::new(w::s(r, &["description"])).color(p.dim));
            ui.end_row();
        });
        });
    } else { load(ui, cx, &ts); }

    let sk = cx.gw.load("sys:tool:skills", || Req::get("/api/skills"));
    if let Some(Ok(v)) = &sk {
        let rows: Vec<&Value> = w::arr(v, "skills").iter().filter(|r| matches(r, &f)).collect();
        let on = rows.iter().filter(|r| b(r, "enabled") == Some(true)).count();
        egui::CollapsingHeader::new(format!("Skills ({on} of {} on)", rows.len())).id_salt("sys_sk").default_open(!f.is_empty()).show(ui, |ui| {
            if rows.is_empty() { none(ui, p, "No skills."); }
            egui::Grid::new("sys_sk_g").num_columns(4).spacing([12.0, 2.0]).striped(true).show(ui, |ui| for r in rows {
                ui.horizontal(|ui| { on_off(ui, p, b(r, "enabled")); ui.label(w::s(r, &["name"])); });
                ui.label(RichText::new(w::s(r, &["category"])).color(p.dim));
                ui.label(RichText::new(format!("used {}", w::n(r, &["usage"]).unwrap_or(0.0))).color(p.dim));
                ui.label(RichText::new(w::s(r, &["description"])).color(p.dim));
                ui.end_row();
            });
        });
    } else { load(ui, cx, &sk); }

    let mcp = cx.gw.load("sys:tool:mcp", || Req::get("/api/mcp/servers"));
    if let Some(Ok(v)) = &mcp {
        let rows: Vec<&Value> = w::arr(v, "servers").iter().filter(|r| matches(r, &f)).collect();
        egui::CollapsingHeader::new(format!("MCP servers ({})", rows.len())).id_salt("sys_mcp").default_open(true).show(ui, |ui| {
            if rows.is_empty() { none(ui, p, "No MCP servers."); }
            egui::Grid::new("sys_mcp_g").num_columns(3).spacing([12.0, 2.0]).show(ui, |ui| for r in rows {
                ui.horizontal(|ui| { on_off(ui, p, b(r, "enabled")); ui.label(w::s(r, &["name"])); });
                let tools = r.get("tools").and_then(Value::as_array).map(|a| format!("{} tools", a.len())).unwrap_or_else(|| "tools unknown".into());
                ui.label(RichText::new(format!("{} · {tools}", w::s(r, &["transport"]))).color(p.dim));
                let target = if w::s(r, &["url"]).is_empty() {
                    let args: Vec<String> = w::arr(r, "args").iter().filter_map(Value::as_str).map(str::to_string).collect();
                    format!("{} {}", w::s(r, &["command"]), args.join(" "))
                } else { w::s(r, &["url"]).to_string() };
                ui.label(RichText::new(redact::text(&redact_args(&target))).color(p.dim).monospace());
                ui.end_row();
            });
        });
    } else { load(ui, cx, &mcp); }

    let pl = cx.gw.load("sys:tool:plugins", || Req::rpc("plugins.list", json!({})));
    if let Some(Ok(v)) = &pl {
        let rows: Vec<&Value> = w::arr(v, "plugins").iter().filter(|r| matches(r, &f)).collect();
        let n_on = rows.iter().filter(|r| b(r, "enabled") == Some(true)).count();
        egui::CollapsingHeader::new(format!("Plugins ({n_on} of {} on)", rows.len())).id_salt("sys_pl_h").default_open(!f.is_empty() || rows.len() <= 8).show(ui, |ui| {
        if rows.is_empty() { none(ui, p, "No plugins."); }
        egui::Grid::new("sys_pl").num_columns(2).spacing([12.0, 2.0]).striped(true).show(ui, |ui| for r in rows {
            let (name, on) = (w::s(r, &["key", "name"]), b(r, "enabled") == Some(true));
            let mut x = on;
            if ui.checkbox(&mut x, w::s(r, &["name"])).changed() {
                st.ask(if on { "Turn off plugin" } else { "Turn on plugin" }, format!("{} the \"{name}\" plugin on the gateway?", if on { "Turn off" } else { "Turn on" }),
                    "sys:act:plugin", Req::act("plugins.manage", json!({"action": "toggle", "name": name, "enable": !on})), "sys:tool*");
            }
            ui.label(RichText::new(w::s(r, &["version"])).color(p.dim));
            ui.end_row();
        });
        });
    } else { load(ui, cx, &pl); }
    let dp = cx.gw.load("sys:tool:pages", || Req::get("/api/dashboard/plugins"));
    let cat = cx.gw.load("sys:tool:catalog", || Req::get("/api/dashboard/plugins/catalog"));
    egui::CollapsingHeader::new("Plugin pages and catalog").id_salt("sys_cat").show(ui, |ui| {
        ui.label(RichText::new("Plugin pages are web pages; open them in the web dashboard.").color(p.dim).small());
        if let Some(v) = load(ui, cx, &dp) {
            let rows = w::arr(v, "plugins");
            if rows.is_empty() { none(ui, p, "No plugin pages."); }
            for r in rows { ui.label(format!("{} {}  {}", w::s(r, &["label", "name"]), w::s(r, &["version"]), w::s(r, &["description"]))); }
        }
        ui.add_space(crate::theme::S1);
        if let Some(v) = load(ui, cx, &cat) {
            let rows: Vec<&Value> = w::arr(v, "entries").iter().filter(|r| matches(r, &f)).collect();
            if rows.is_empty() { none(ui, p, "Catalog is empty."); }
            egui::Grid::new("sys_cat_g").num_columns(3).spacing([12.0, 2.0]).show(ui, |ui| for r in rows {
                ui.horizontal(|ui| { on_off(ui, p, Some(b(r, "installed") == Some(true))); ui.label(w::s(r, &["title", "name"])); });
                ui.label(RichText::new(if b(r, "update_available") == Some(true) { "update" } else if b(r, "installed") == Some(true) { "installed" } else { w::s(r, &["tier"]) }).color(p.dim));
                ui.label(RichText::new(w::s(r, &["description"])).color(p.dim));
                ui.end_row();
            });
        }
    });

    sec(ui, p, "Curator");
    let cu = cx.gw.load(&format!("sys:tool:curator:{}", st.profile), || Req::get(format!("/api/curator{}", st.pq())));
    if let Some(v) = load(ui, cx, &cu) {
        ui.horizontal(|ui| {
            dot(ui, p, Some(b(v, "enabled") == Some(true) && b(v, "paused") != Some(true)));
            ui.label(if b(v, "enabled") != Some(true) { "off" } else if b(v, "paused") == Some(true) { "paused" } else { "on" });
            ui.label(RichText::new(format!("every {}h · last run {}", w::n(v, &["interval_hours"]).unwrap_or(0.0), super::when(w::s(v, &["last_run_at"])))).color(p.dim));
            if ui.add_enabled(!st.profile.is_empty(), egui::Button::new("Run now")).on_disabled_hover_text("Pick a bot first").clicked() {
                st.ask("Run curator", format!("Run the skill curator for {} now? It may change or archive skills.", st.bot()), "sys:act:curator",
                    Req::post(format!("/api/curator/run{}", st.pq()), json!({})), "sys:tool:curator*");
            }
        });
    }

    sec(ui, p, "Local models");
    let lm = cx.gw.load("sys:tool:local", || Req::get("/api/local-models/status"));
    if let Some(v) = load(ui, cx, &lm) {
        if b(v, "enabled") != Some(true) { none(ui, p, "Local models are off on this gateway."); } else {
            ui.horizontal(|ui| {
                dot(ui, p, b(v, "server_running"));
                ui.label(format!("server {}", if b(v, "server_running") == Some(true) { "running" } else { "stopped" }));
                ui.label(RichText::new(format!("runtime installed: {} · active: {}", yn(b(v, "runtime_installed")), or_dash(w::s(v, &["active_model_id"])))).color(p.dim));
            });
            let ms = w::arr(v, "models");
            if ms.is_empty() { none(ui, p, "No models downloaded."); }
            for m in ms { ui.label(format!("{}  {}", w::s(m, &["id"]), w::s(m, &["size_label"]))); }
        }
    }
}

fn or_dash(s: &str) -> &str { if s.is_empty() { "-" } else { s } }

/// Mask the value after a secret-looking flag (`--token X`, `--api-key X`) in a command line.
pub fn redact_args(cmd: &str) -> String {
    let mut out = vec![];
    let mut hide = false;
    for a in cmd.split(' ') {
        if hide && !a.is_empty() { out.push(redact::MASK.to_string()); hide = false; continue; }
        hide = a.starts_with('-') && !a.contains('=') && redact::secret_key(a.trim_start_matches('-'));
        out.push(a.to_string());
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::Gw;
    use std::collections::HashMap;

    #[test]
    fn filter_and_args() {
        let gw = Gw::fixed(demo().into_iter().collect::<HashMap<_, _>>());
        let v = gw.load("s", || Req::get("/api/skills")).unwrap().unwrap();
        assert_eq!(w::arr(&v, "skills").iter().filter(|r| matches(r, "WORK")).count(), 1);
        assert_eq!(w::arr(&v, "skills").iter().filter(|r| matches(r, "")).count(), 2);
        assert_eq!(redact_args("notes-mcp --token abc --port 9 --api-key=xyz"), "notes-mcp --token •••• --port 9 --api-key=xyz");
        assert!(!redact::text(&redact_args("notes-mcp --api-key=xyz123")).contains("xyz123"));
    }
}
