use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use eframe::egui;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub const APP_ICON_PNG: &[u8] = include_bytes!("../assets/novastream.png");

pub fn load_icon_rgba() -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(APP_ICON_PNG).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    Some((img.into_raw(), w, h))
}

pub fn load_egui_icon() -> Option<egui::IconData> {
    let (rgba, width, height) = load_icon_rgba()?;
    Some(egui::IconData {
        rgba,
        width,
        height,
    })
}

pub struct TrayController {
    _tray: TrayIcon,
    pub visible: Arc<AtomicBool>,
}

impl TrayController {
    pub fn new(ctx: egui::Context) -> Option<Self> {
        let (rgba, w, h) = load_icon_rgba()?;
        let icon = tray_icon::Icon::from_rgba(rgba, w, h).ok()?;

        let menu = Menu::new();
        let show_item = MenuItem::new("Show / Hide Novastream", true, None);
        let quit_item = MenuItem::new("Quit Novastream", true, None);
        let show_id: MenuId = show_item.id().clone();
        let quit_id: MenuId = quit_item.id().clone();
        let _ = menu.append(&show_item);
        let _ = menu.append(&quit_item);

        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Novastream — USB Second Display")
            .with_icon(icon)
            .build()
            .ok()?;

        let visible = Arc::new(AtomicBool::new(true));
        let vis_clone = Arc::clone(&visible);

        thread::spawn(move || {
            let tray_rx = TrayIconEvent::receiver();
            let menu_rx = MenuEvent::receiver();
            loop {
                let mut handled = false;

                while let Ok(ev) = tray_rx.try_recv() {
                    handled = true;
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = ev
                    {
                        toggle_window(&ctx, &vis_clone);
                    }
                }

                while let Ok(ev) = menu_rx.try_recv() {
                    handled = true;
                    if ev.id == show_id {
                        toggle_window(&ctx, &vis_clone);
                    } else if ev.id == quit_id {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        ctx.request_repaint();
                        return;
                    }
                }

                if !handled {
                    thread::sleep(Duration::from_millis(40));
                }
            }
        });

        Some(Self {
            _tray: tray,
            visible,
        })
    }

    pub fn hide_to_tray(&self, ctx: &egui::Context) {
        self.visible.store(false, Ordering::Relaxed);
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }
}

fn toggle_window(ctx: &egui::Context, visible: &Arc<AtomicBool>) {
    let currently_visible = visible.load(Ordering::Relaxed);
    if currently_visible {
        visible.store(false, Ordering::Relaxed);
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    } else {
        visible.store(true, Ordering::Relaxed);
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }
}
