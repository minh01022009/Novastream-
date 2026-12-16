#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod encoder;
mod engine;
mod input;
mod protocol;
mod ui;
mod usb_net;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Novastream")
            .with_inner_size([326.0, 466.0])
            .with_min_inner_size([326.0, 466.0])
            .with_max_inner_size([326.0, 466.0])
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_always_on_top(),
        ..Default::default()
    };

    eframe::run_native(
        "Novastream",
        options,
        Box::new(|cc| Ok(Box::new(ui::NovastreamApp::new(cc)))),
    )
}
