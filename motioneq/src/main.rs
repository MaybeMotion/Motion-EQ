// No console window, ever.
#![windows_subsystem = "windows"]

mod app;
mod audio_switch;
mod brand;
mod brand_draw;
mod commands;
mod elevate;
mod engine;
mod filedialog;
mod hotkeys;
mod presets;
mod settings;
mod startup;
mod tray;
mod ui;
mod window;

use commands::Command;
use eframe::egui;

pub const APP_NAME: &str = "MotionEQ";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let launch = commands::parse_args(&args);
    let testing = app::testing();

    // One MotionEQ at a time. A second launch hands its commands to the
    // running copy (or asks it to show itself) and exits. (Automated UI
    // checks run separately and never touch a real copy.)
    if !testing && !window::claim_single_instance() {
        let mut cmds = launch.commands.clone();
        if cmds.is_empty() && !launch.background {
            cmds.push(Command::Show);
        }
        if !cmds.is_empty() {
            window::send_to_running(&cmds);
        }
        return Ok(());
    }

    // Start in the tray at sign-in, or for a quick action from MotionLaunch.
    let start_hidden = launch.background || (!launch.commands.is_empty() && launch.commands.iter().all(commands::is_quiet));
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_inner_size([1060.0, 720.0])
        .with_min_inner_size([860.0, 600.0])
        // Transparent so Windows 11's Mica backdrop can show through.
        .with_transparent(true)
        .with_icon(brand::icon_data(64));
    if start_hidden && !testing {
        // eframe always shows the window after its first frame; off-screen it
        // never flashes. It's hidden on the next frame and centred when opened.
        viewport = viewport.with_position([-32000.0, -32000.0]);
    } else if testing {
        // Automated UI checks: off-screen, out of the way of whoever is using
        // the PC, but still drawn so they can be captured. MOTIONEQ_TEST_HEIGHT
        // makes it tall enough to capture a whole page without scrolling.
        viewport = viewport.with_position([-4000.0, 100.0]);
        if let Some(h) = std::env::var("MOTIONEQ_TEST_HEIGHT").ok().and_then(|h| h.parse::<f32>().ok()) {
            viewport = viewport.with_inner_size([1060.0, h]);
        }
    }
    let options = eframe::NativeOptions { viewport, centered: !(start_hidden || testing), ..Default::default() };
    eframe::run_native(APP_NAME, options, Box::new(move |cc| Ok(Box::new(app::EqApp::new(cc, launch)))))
}
