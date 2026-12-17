#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod capture;
mod encoder;
mod engine;
mod input;
mod protocol;
mod tray;
mod ui;
mod usb_net;

use eframe::egui;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

fn main() -> eframe::Result<()> {
    // Ensure exact physical pixel coordinates across mixed-DPI displays (e.g. 125% laptop + 100% virtual)
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Novastream")
        .with_inner_size([326.0, 554.0])
        .with_min_inner_size([326.0, 554.0])
        .with_max_inner_size([326.0, 554.0])
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_always_on_top();

    if let Some(icon) = tray::load_egui_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Novastream",
        options,
        Box::new(|cc| Ok(Box::new(ui::NovastreamApp::new(cc)))),
    )
}
