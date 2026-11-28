// No console window, ever.
#![windows_subsystem = "windows"]

mod app;
mod brand;
mod brand_draw;
mod engine;
mod filedialog;
mod settings;
mod ui;

use eframe::egui;

pub const APP_NAME: &str = "MotionEQ";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> eframe::Result {
    // One MotionEQ at a time; a second launch brings the first to the front.
    if !motion_ui::win::claim_single_instance("MotionEQ.SingleInstance", APP_NAME) {
        return Ok(());
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_inner_size([1060.0, 700.0])
        .with_min_inner_size([820.0, 580.0])
        // Transparent so Windows 11's Mica backdrop can show through.
        .with_transparent(true)
        .with_icon(brand::icon_data(64));
    // Automated UI checks open the window off-screen so they never get in
    // the way of whoever is using the PC.
    let offscreen = std::env::var_os("MOTIONEQ_TEST_OFFSCREEN").is_some();
    if offscreen {
        viewport = viewport.with_position([-4000.0, 100.0]);
    }
    let options = eframe::NativeOptions { viewport, centered: !offscreen, ..Default::default() };
    eframe::run_native(APP_NAME, options, Box::new(|cc| Ok(Box::new(app::EqApp::new(cc)))))
}
