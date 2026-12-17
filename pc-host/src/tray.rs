use std::thread;
use std::time::Duration;

use eframe::egui;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::core::w;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsWindowVisible, PostMessageW, SetForegroundWindow, ShowWindow, SW_HIDE,
    SW_RESTORE, SW_SHOW, WM_CLOSE,
};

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

fn find_novastream_hwnd() -> Option<HWND> {
    unsafe {
        let hwnd = FindWindowW(None, w!("Novastream")).ok()?;
        if hwnd.0.is_null() {
            None
        } else {
            Some(hwnd)
        }
    }
}

/// Directly use Win32 ShowWindow so restoring from hidden tray ALWAYS works even while eframe is idle.
fn show_window_win32(ctx: &egui::Context) {
    if let Some(hwnd) = find_novastream_hwnd() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
    }
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    ctx.request_repaint();
}

fn hide_window_win32() {
    if let Some(hwnd) = find_novastream_hwnd() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

fn toggle_window_win32(ctx: &egui::Context) {
    if let Some(hwnd) = find_novastream_hwnd() {
        let is_vis = unsafe { IsWindowVisible(hwnd).as_bool() };
        if is_vis {
            hide_window_win32();
        } else {
            show_window_win32(ctx);
        }
    } else {
        show_window_win32(ctx);
    }
}

pub struct TrayController {
    _tray: TrayIcon,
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
                        toggle_window_win32(&ctx);
                    }
                }

                while let Ok(ev) = menu_rx.try_recv() {
                    handled = true;
                    if ev.id == show_id {
                        toggle_window_win32(&ctx);
                    } else if ev.id == quit_id {
                        if let Some(hwnd) = find_novastream_hwnd() {
                            unsafe {
                                let _ = ShowWindow(hwnd, SW_SHOW);
                                let _ = PostMessageW(hwnd, WM_CLOSE, None, None);
                            }
                        }
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        ctx.request_repaint();
                        return;
                    }
                }

                if !handled {
                    thread::sleep(Duration::from_millis(35));
                }
            }
        });

        Some(Self { _tray: tray })
    }

    pub fn hide_to_tray(&self) {
        hide_window_win32();
    }

    pub fn is_window_visible(&self) -> bool {
        if let Some(hwnd) = find_novastream_hwnd() {
            unsafe { IsWindowVisible(hwnd).as_bool() }
        } else {
            true
        }
    }
}
