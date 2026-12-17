//! egui shell: backend trait, view-model, procedural views.
pub mod attach;
pub mod avatar;
pub mod chatcmd;
pub mod dialogs;
pub mod drafts;
pub mod files;
pub mod fonts;
pub mod i18n;
pub mod notify;
pub mod pages;
pub mod backend;
pub mod core_backend;
pub mod icons;
pub mod layout;
pub mod markdown;
pub mod mdview;
pub mod roles;
pub mod settings;
pub mod single;
pub mod theme;
pub mod update;
pub mod view;
pub mod vm;
pub use view::CommroomApp;

/// Pick the backend at start-up: `--demo` -> offline fake, otherwise the real gateway client
/// (resumes a stored sign-in for the saved gateway URL, else starts on Settings).
pub fn build_app(demo: bool) -> CommroomApp {
    let dir = settings::config_dir();
    let path = dir.as_deref().map(settings::settings_path);
    let st = path.as_deref().map(settings::Settings::load).unwrap_or_default();
    let mut vm = vm::ViewModel::with_settings(make_backend(demo, &st, dir), st.clone(), path);
    if st.reduced_motion.is_none() { vm.reduced_motion = notify::os_reduced_motion().unwrap_or(false); } // no saved choice: follow the OS hint
    CommroomApp::from_vm(vm)
}

pub fn make_backend(demo: bool, st: &settings::Settings, dir: Option<std::path::PathBuf>) -> Box<dyn backend::Backend> {
    if demo { return Box::new(backend::FakeBackend::default()); }
    Box::new(core_backend::CoreBackend::new(&st.gateway_url, &st.extra_ca_path, dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn demo_flag_picks_fake_else_core() {
        let st = settings::Settings::default();
        assert_eq!(make_backend(true, &st, None).auth(), backend::AuthState::Demo);
        let d = std::env::temp_dir().join(format!("commroom-test-{}-mk", std::process::id()));
        assert_eq!(make_backend(false, &st, Some(d)).auth(), backend::AuthState::SignedOut);
    }
}
