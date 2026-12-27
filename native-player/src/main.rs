#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use rust_player_native::ui;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Rust Player")
            .with_inner_size([1280.0, 780.0])
            .with_min_inner_size([860.0, 540.0])
            .with_maximized(true),
        ..Default::default()
    };

    eframe::run_native(
        "Rust Player",
        options,
        Box::new(|cc| Ok(Box::new(ui::RustPlayerApp::new(cc)))),
    )
}
