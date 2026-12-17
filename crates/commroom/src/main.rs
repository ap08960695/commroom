#![cfg_attr(windows, windows_subsystem = "windows")] // no console window next to the app on Windows
const ICON: &[u8] = include_bytes!("../../../assets/icon/desktop/commroom-256.png");

fn main() -> eframe::Result<()> {
    let demo = std::env::args().any(|a| a == "--demo");
    // One window per user: a second launch asks the first to come forward, then exits.
    let guard = match commroom_ui::single::acquire(commroom_ui::settings::config_dir().as_deref()) {
        commroom_ui::single::Acquired::First(g) => g,
        commroom_ui::single::Acquired::Other => return Ok(()),
    };
    let mut viewport = eframe::egui::ViewportBuilder::default().with_app_id("io.github.ap08960695.commroom")
        .with_inner_size([1040.0, 680.0])
        .with_min_inner_size([commroom_ui::layout::MIN_WINDOW.0, commroom_ui::layout::MIN_WINDOW.1]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON) { viewport = viewport.with_icon(icon); }
    eframe::run_native(
        "Commroom",
        eframe::NativeOptions { viewport, ..Default::default() },
        Box::new(move |_| {
            let mut app = commroom_ui::build_app(demo);
            app.set_single(guard);
            Ok(Box::new(app))
        }),
    )
}
