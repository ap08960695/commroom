//! Developer tool, not shipped: the real window, the real `CoreBackend` and `Manager`, against the in-process fake gateway.
//! Used for screenshots under `xvfb-run` and for looking at the screens with live data.
//!
//! ```text
//! HOME=$(mktemp -d) XDG_CONFIG_HOME=$HOME cargo run --offline -p commroom-ui --example dev_gateway -- --scenario approval
//! ```
//! Scenarios: `plain` (default), `approval`, `question`, `goal` (the default room has one), `inbox`, `attach` (needs `--attach <file>`).
//! Everything here is made-up demo data. No network except 127.0.0.1.
use commroom_core as cc;
use commroom_core::testutil::{all_features, Fake};
use commroom_ui::backend::Backend;
use commroom_ui::core_backend::CoreBackend;
use commroom_ui::{vm::ViewModel, CommroomApp};
use serde_json::json;
use std::sync::Arc;

struct Dev {
    app: CommroomApp,
    fake: Fake,
    scenario: String,
    attach: Option<std::path::PathBuf>,
    step: u32,
    since: Option<std::time::Instant>,
}

impl eframe::App for Dev {
    fn update(&mut self, ctx: &eframe::egui::Context, frame: &mut eframe::Frame) {
        eframe::App::update(&mut self.app, ctx, frame);
        // Wait until the first room is open and attached, then act once.
        let ready = self.app.vm().chip_state() == commroom_ui::backend::ConnState::Connected
            && self.fake.rpc_methods().iter().any(|m| m == "session.events.since")
            && !self.app.vm().messages.is_empty();
        if ready && self.since.is_none() { self.since = Some(std::time::Instant::now()); }
        if self.since.is_some_and(|t| t.elapsed().as_millis() > 800) && self.step == 0 {
            self.step = 1;
            match self.scenario.as_str() {
                "approval" => {
                    self.fake.ask_approval("s1", "req1");
                    self.fake.st.lock().unwrap().active_status.insert("s1".into(), "waiting".into());
                }
                "question" => self.fake.ask_clarify("s1", "srq-q1"),
                "attach" => if let Some(p) = self.attach.clone() { self.app.vm_mut().attach_path(&p); },
                _ => {}
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let arg = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let scenario = arg("--scenario").unwrap_or_else(|| "plain".into());
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let fake = rt.block_on(Fake::start());
    {
        let mut st = fake.st.lock().unwrap();
        st.features = Some(match scenario.as_str() {
            "inbox" => { let mut f = all_features(); f["pocket_owner_inbox"] = json!("v1"); f["pocket_owner_decisions"] = json!("v1"); f }
            _ => all_features(),
        });
        st.extra_rooms = 3;
        for (id, t) in [("s1", "Nightly build triage"), ("s2", "Release 1.0 checklist"), ("x1", "Dependency audit"), ("x2", "Onboarding notes"), ("x3", "Old: flaky tests")] { st.titles.insert(id.into(), t.into()); }
        st.flags.insert("x1".into(), json!({"pinned": true}));
        st.flags.insert("x3".into(), json!({"archived": true}));
        st.rows = Some(vec![
            json!({"id": 1, "role": "user", "content": "Summarise yesterday's build failures.", "timestamp": 1_765_980_000.0}),
            json!({"id": 2, "role": "assistant", "timestamp": 1_765_980_060.0, "content": "## Result\nTwo failures, both traced:\n\n- **Flaky network test**: a race in *teardown*\n- Missing fixture `fixtures/seed.json`\n\n```sh\ncargo test --offline --lib\n```\n\n| Test | Cause |\n|---|---|\n| net_retry | teardown race |\n| load_seed | missing fixture |"}),
            json!({"id": 3, "role": "user", "content": "Fix the fixture first, then retry the network test.", "timestamp": 1_765_980_120.0}),
            json!({"id": 4, "role": "assistant", "content": "On it. I will add the fixture and re-run the suite.", "timestamp": 1_765_980_180.0}),
        ]);
        st.goal = Some(json!({"title": "Keep the nightly build green", "status": "active", "turns_used": 3, "max_turns": 10, "contract": {}, "subgoals": [], "gates": [],
            "wait_barrier": if scenario == "goal" { json!({"type": "until", "reason": "waiting for the next run", "until_at": 4_102_444_800.0}) } else { json!(null) }}));
        if scenario == "inbox" {
            st.inbox = Some(json!({"protocol": "pocket-owner-inbox-account-v1", "truncated": false, "rooms": [{"protocol": "pocket-owner-inbox-v1", "profile_name": "release-captain",
                "session_id": "s2", "project_id": "proj1", "instance_id": "i1", "authority_epoch": 4, "truncated": false, "items": [
                {"execution_generation": 2, "prompt_id": "p9", "kind": "approval", "question_id": null, "summary": "Publish the release notes: git push origin release/1.0", "choices": [{"id": "once", "label": "Approve once"}, {"id": "deny", "label": "Deny"}], "decidable": true},
                {"execution_generation": 2, "prompt_id": "p10", "kind": "clarification", "question_id": "p10", "summary": "Which version number should the tag carry?", "choices": [], "decidable": true}]}]}));
        }
    }
    let store = Arc::new(cc::MemoryStore::new());
    let grant: cc::Grant = serde_json::from_value(json!({"access_token": "at1", "refresh_token": "rt1", "expires_at": 0, "provider": "p", "user_id": "u1"})).unwrap();
    cc::CredentialStore::save(&*store, &cc::store::Saved { origin: fake.origin(), grant }).unwrap();
    let backend = CoreBackend::with_opener(&fake.origin(), "", store, Arc::new(|_| Err("no browser in the dev tool".into())));
    let mut vm = ViewModel::new(Box::new(backend) as Box<dyn Backend>);
    vm.dark = !args.iter().any(|a| a == "--light");
    let app = CommroomApp::from_vm(vm);
    let dev = Dev { app, fake, scenario, attach: arg("--attach").map(Into::into), step: 0, since: None };
    let size = arg("--size").and_then(|s| s.split_once('x').map(|(w, h)| [w.parse().unwrap_or(1040.0), h.parse().unwrap_or(680.0)])).unwrap_or([1040.0, 680.0]);
    let _keep_runtime_alive = rt;
    eframe::run_native("Commroom dev", eframe::NativeOptions { viewport: eframe::egui::ViewportBuilder::default().with_inner_size(size), ..Default::default() }, Box::new(move |_| Ok(Box::new(dev))))
}
