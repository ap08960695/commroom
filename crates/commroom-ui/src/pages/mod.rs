//! Feature pages: one module per area (bots, work board, usage, ...). Each page owns its own state, reads the
//! gateway through [`Gw`] (cached JSON per key, fetched on a background runtime) and renders from that JSON.
//! Adding a page = one module + one line in [`all`]. Pages never block the UI thread.
use crate::{icons::{self, Icon}, theme::Palette, vm::ViewModel};
use eframe::egui;
use serde_json::Value;
use std::{collections::HashMap, future::Future, pin::Pin, sync::{Arc, Mutex}};

pub mod usage;
pub mod bots;
pub mod bots_edit;
pub mod board;
pub mod missions;
pub mod cron;
pub mod automation;
pub mod files;
pub mod spaces;
pub mod viewer;
pub mod system;
pub mod groups;
pub mod monitor;
pub mod screen;
pub mod pets;
pub mod git;
pub mod projects;

pub type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// One gateway request.
#[derive(Clone, Debug, PartialEq)]
pub enum Req {
    /// REST GET (path with query), JSON result.
    Get(String),
    /// REST write: method "POST" | "PATCH" | "DELETE".
    Send { method: String, path: String, body: Option<Value> },
    /// JSON-RPC over the live socket.
    Rpc { method: String, params: Value, effectful: bool },
}

impl Req {
    pub fn get(path: impl Into<String>) -> Self { Req::Get(path.into()) }
    pub fn rpc(method: &str, params: Value) -> Self { Req::Rpc { method: method.into(), params, effectful: false } }
    pub fn act(method: &str, params: Value) -> Self { Req::Rpc { method: method.into(), params, effectful: true } }
    pub fn post(path: impl Into<String>, body: Value) -> Self { Req::Send { method: "POST".into(), path: path.into(), body: Some(body) } }
    pub fn patch(path: impl Into<String>, body: Value) -> Self { Req::Send { method: "PATCH".into(), path: path.into(), body: Some(body) } }
    pub fn delete(path: impl Into<String>) -> Self { Req::Send { method: "DELETE".into(), path: path.into(), body: None } }
}

/// Result of a request: JSON or a plain, user-facing error text.
pub type Res = Result<Arc<Value>, String>;
pub type Exec = Arc<dyn Fn(Req) -> BoxFut<Result<Value, String>> + Send + Sync>;
pub type Spawn = Arc<dyn Fn(BoxFut<()>) + Send + Sync>;

#[derive(Clone)]
enum Slot { Loading, Done(Res) }

/// Gateway handle for pages. Cheap to clone. `None` exec = signed out / demo: every load reports "Not signed in".
#[derive(Clone)]
pub struct Gw {
    exec: Option<Exec>,
    spawn: Spawn,
    cache: Arc<Mutex<HashMap<String, Slot>>>,
    wake: Arc<Mutex<Option<crate::backend::Waker>>>,
}

impl Default for Gw {
    fn default() -> Self { Gw::new(None, Arc::new(|_| {})) }
}

impl Gw {
    pub fn new(exec: Option<Exec>, spawn: Spawn) -> Self {
        Gw { exec, spawn, cache: Default::default(), wake: Default::default() }
    }

    /// Test helper: answers from a fixed map (`Get` path / `Rpc` method name / "METHOD path"), synchronously.
    pub fn fixed(answers: HashMap<String, Value>) -> Self {
        let answers = Arc::new(answers);
        let exec: Exec = Arc::new(move |r: Req| {
            let k = match &r { Req::Get(p) => p.clone(), Req::Rpc { method, .. } => method.clone(), Req::Send { method, path, .. } => format!("{method} {path}") };
            let v = answers.get(&k).cloned().ok_or_else(|| format!("no answer for {k}"));
            Box::pin(async move { v })
        });
        Gw::new(Some(exec), Arc::new(|f| { let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap(); rt.block_on(f); }))
    }

    pub fn signed_in(&self) -> bool { self.exec.is_some() }
    pub fn set_waker(&self, w: crate::backend::Waker) { *self.wake.lock().unwrap() = Some(w); }

    fn start(&self, key: &str, req: Req) {
        let Some(exec) = self.exec.clone() else {
            self.cache.lock().unwrap().insert(key.into(), Slot::Done(Err("Not signed in.".into())));
            return;
        };
        self.cache.lock().unwrap().insert(key.into(), Slot::Loading);
        let (cache, wake, key) = (self.cache.clone(), self.wake.clone(), key.to_string());
        (self.spawn)(Box::pin(async move {
            let r = exec(req).await.map(Arc::new);
            cache.lock().unwrap().insert(key, Slot::Done(r));
            if let Some(w) = wake.lock().unwrap().clone() { w(); }
        }));
    }

    /// Cached read: starts `req` the first time `key` is asked for. `None` while loading.
    pub fn load(&self, key: &str, req: impl FnOnce() -> Req) -> Option<Res> {
        let slot = self.cache.lock().unwrap().get(key).cloned();
        match slot {
            Some(Slot::Done(r)) => Some(r),
            Some(Slot::Loading) => None,
            None => { self.start(key, req()); match self.cache.lock().unwrap().get(key) { Some(Slot::Done(r)) => Some(r.clone()), _ => None } }
        }
    }

    /// Run an action now (replacing any earlier result under `key`). Read it back with [`Gw::result`].
    pub fn run(&self, key: &str, req: Req) { self.start(key, req); }

    /// Result of `key` without starting anything: `None` = never run or still running.
    pub fn result(&self, key: &str) -> Option<Res> {
        match self.cache.lock().unwrap().get(key) { Some(Slot::Done(r)) => Some(r.clone()), _ => None }
    }

    pub fn busy(&self, key: &str) -> bool { matches!(self.cache.lock().unwrap().get(key), Some(Slot::Loading)) }

    /// Forget `key` (next `load` fetches again). Prefix match when `key` ends with '*'.
    pub fn forget(&self, key: &str) {
        let mut c = self.cache.lock().unwrap();
        match key.strip_suffix('*') { Some(pre) => c.retain(|k, _| !k.starts_with(pre)), None => { c.remove(key); } }
    }

    /// Forget a result after reading it (one-shot actions).
    pub fn take(&self, key: &str) -> Option<Res> {
        let r = self.result(key);
        if r.is_some() { self.cache.lock().unwrap().remove(key); }
        r
    }
}

/// What a page gets each frame.
pub struct Cx<'a> {
    pub vm: &'a mut ViewModel,
    pub gw: &'a Gw,
    pub p: &'a Palette,
    /// Seconds, for spinners (0 when motion is reduced).
    pub t: f64,
}

pub trait Page {
    /// Short English nav label (also the tooltip).
    fn title(&self) -> &'static str;
    fn icon(&self) -> Icon;
    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx);
    /// Offline answers for `--demo` and tests, keyed like [`Gw::fixed`]. Invented data only (no real names/IPs).
    fn demo(&self) -> Vec<(String, Value)> { vec![] }
}

/// Demo gateway: every page's [`Page::demo`] answers.
pub fn demo_gw() -> Gw {
    Gw::fixed(all().iter().flat_map(|p| p.demo()).collect())
}

/// Every page, in rail order.
pub fn all() -> Vec<Box<dyn Page>> {
    vec![
        Box::<bots::Bots>::default(),
        Box::<board::Board>::default(),
        Box::<missions::Missions>::default(),
        Box::<automation::Automation>::default(),
        Box::<cron::Cron>::default(),
        Box::<groups::Groups>::default(),
        Box::<monitor::Monitor>::default(),
        Box::<files::Files>::default(),
        Box::<spaces::Spaces>::default(),
        Box::<projects::Projects>::default(),
        Box::<git::Git>::default(),
        Box::<screen::Screen>::default(),
        Box::<pets::Pets>::default(),
        Box::<usage::Usage>::default(),
        Box::<system::System>::default(),
    ]
}

/// Shared small widgets for pages.
pub mod w {
    use super::*;
    use egui::RichText;

    /// Page header: title + refresh button. Returns true when refresh was pressed.
    pub fn header(ui: &mut egui::Ui, title: &str, p: &Palette, t: f64) -> bool {
        let mut hit = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).size(crate::theme::T_TITLE).strong().color(p.text));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                hit = icons::button(ui, Icon::Refresh, "Refresh", false, p, t).clicked();
            });
        });
        ui.add_space(crate::theme::S2);
        hit
    }

    /// Standard handling of a load: spinner while loading, plain error with Retry, else the value.
    pub fn loaded<'v>(ui: &mut egui::Ui, r: &'v Option<Res>, p: &Palette, t: f64) -> Option<&'v Value> {
        match r {
            None => { ui.horizontal(|ui| { let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover()); icons::paint(ui.painter(), rect, Icon::Spinner, p.dim, t); ui.label(RichText::new("Loading…").color(p.dim)); }); None }
            Some(Err(e)) => { ui.label(RichText::new(e).color(p.blocked)); None }
            Some(Ok(v)) => Some(v),
        }
    }

    /// Plain string from the first present key.
    pub fn s<'v>(v: &'v Value, keys: &[&str]) -> &'v str {
        keys.iter().find_map(|k| v.get(*k).and_then(Value::as_str)).unwrap_or("")
    }

    /// Number from the first present key.
    pub fn n(v: &Value, keys: &[&str]) -> Option<f64> {
        keys.iter().find_map(|k| v.get(*k).and_then(Value::as_f64))
    }

    /// Array at `key` (or the value itself when it is an array).
    pub fn arr<'v>(v: &'v Value, key: &str) -> &'v [Value] {
        v.get(key).and_then(Value::as_array).or_else(|| v.as_array()).map(|a| a.as_slice()).unwrap_or(&[])
    }

    /// Percent-encode a path segment / query value.
    pub fn enc(s: &str) -> String {
        s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gw_caches_and_forgets() {
        let gw = Gw::fixed(HashMap::from([("/api/x".to_string(), serde_json::json!({"a": 1}))]));
        let r = gw.load("x", || Req::get("/api/x")).expect("fixed answers at once");
        assert_eq!(r.unwrap()["a"], 1);
        assert!(gw.load("y", || Req::get("/api/missing")).unwrap().is_err());
        gw.forget("x");
        assert!(gw.result("x").is_none());
        assert!(Gw::default().load("z", || Req::get("/")).unwrap().is_err(), "signed out answers at once");
    }
}
