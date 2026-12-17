use std::process::Command;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Color32, FontData, FontDefinitions, FontFamily, FontId, Pos2, Rect, Response,
    Rounding, Sense, Stroke, Ui, Vec2,
};

use crate::capture::WindowsDisplayMode;
use crate::engine::{ConnectionState, QualityPreset, StreamEngine};
use crate::tray::TrayController;

const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    let pr = ((r as u16 * a as u16 + 127) / 255) as u8;
    let pg = ((g as u16 * a as u16 + 127) / 255) as u8;
    let pb = ((b as u16 * a as u16 + 127) / 255) as u8;
    Color32::from_rgba_premultiplied(pr, pg, pb, a)
}

// Modern Frosted White Glassmorphism Palette
const GLASS_SHELL_BG: Color32 = rgba(246, 247, 251, 218);
const GLASS_SHELL_BORDER: Color32 = rgba(255, 255, 255, 235);
const GLASS_HERO_BG: Color32 = rgba(255, 255, 255, 198);
const GLASS_HERO_BORDER: Color32 = rgba(255, 255, 255, 240);
const GLASS_ROW_ELEVATED: Color32 = rgba(255, 255, 255, 185);
const GLASS_ROW_HOVER: Color32 = rgba(255, 255, 255, 145);
const GLASS_TRAY_BG: Color32 = rgba(20, 22, 28, 18);
const GLASS_SEG_ACTIVE: Color32 = rgba(255, 255, 255, 245);
const GLASS_DIVIDER: Color32 = rgba(20, 22, 28, 22);
const SUBTLE_RIM: Color32 = rgba(20, 22, 28, 18);

const INK_PRIMARY: Color32 = Color32::from_rgb(22, 23, 28);
const INK_SECONDARY: Color32 = Color32::from_rgb(104, 108, 120);
const INK_MUTED: Color32 = Color32::from_rgb(138, 142, 154);

const TOGGLE_ON_TRACK: Color32 = Color32::from_rgb(24, 25, 30);
const TOGGLE_OFF_TRACK: Color32 = rgba(24, 25, 30, 38);
const TOGGLE_KNOB: Color32 = Color32::from_rgb(255, 255, 255);

const STATUS_GREEN: Color32 = Color32::from_rgb(16, 185, 129);
const STATUS_AMBER: Color32 = Color32::from_rgb(161, 161, 170);

pub struct NovastreamApp {
    engine: StreamEngine,
    tray: Option<TrayController>,
    toast_text: Option<(String, Instant)>,
    start_time: Instant,
}

impl NovastreamApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        load_system_fonts(&cc.egui_ctx);

        let mut visuals = egui::Visuals::light();
        visuals.window_fill = Color32::TRANSPARENT;
        visuals.panel_fill = Color32::TRANSPARENT;
        visuals.window_stroke = Stroke::NONE;
        cc.egui_ctx.set_visuals(visuals);

        let tray = TrayController::new(cc.egui_ctx.clone());

        Self {
            engine: StreamEngine::new(),
            tray,
            toast_text: None,
            start_time: Instant::now(),
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast_text = Some((msg.into(), Instant::now()));
    }
}

fn load_system_fonts(ctx: &egui::Context) {
    let candidates = [
        r"C:\Windows\Fonts\SegUIVar.ttf",
        r"C:\Windows\Fonts\segoeui.ttf",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            let mut fonts = FontDefinitions::default();
            fonts
                .font_data
                .insert("segoe_ui".to_owned(), FontData::from_owned(bytes));
            if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
                prop.insert(0, "segoe_ui".to_owned());
            }
            ctx.set_fonts(fonts);
            break;
        }
    }
}

impl eframe::App for NovastreamApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Near-0% UI CPU when hidden in System Tray; smooth 30fps animations when visible
        let is_vis = self
            .tray
            .as_ref()
            .map(|t| t.is_window_visible())
            .unwrap_or(true);
        ctx.request_repaint_after(if is_vis {
            Duration::from_millis(33)
        } else {
            Duration::from_millis(500)
        });

        if let Some((_, t)) = &self.toast_text {
            if t.elapsed() > Duration::from_secs(2) {
                self.toast_text = None;
            }
        }

        let tel = self.engine.telemetry.read().clone();
        let cfg = self.engine.config.read().clone();
        let active = self.engine.is_active();
        let elapsed_s = self.start_time.elapsed().as_secs_f32();

        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show(ctx, |ui| {
                let outer_rect = ui.max_rect().shrink(4.0);
                let painter = ui.painter();

                // Soft outer ambient edge + frosted white glass body
                painter.rect_filled(outer_rect, Rounding::same(20.0), GLASS_SHELL_BG);
                // Specular white top-glass rim
                painter.rect_stroke(
                    outer_rect.shrink(0.5),
                    Rounding::same(20.0),
                    Stroke::new(1.2_f32, GLASS_SHELL_BORDER),
                );
                // Hairline outer definition so it pops on light & dark wallpapers alike
                painter.rect_stroke(
                    outer_rect,
                    Rounding::same(20.0),
                    Stroke::new(0.8_f32, SUBTLE_RIM),
                );

                let inner_rect = outer_rect.shrink2(Vec2::new(14.0, 14.0));
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(inner_rect), |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(0.0, 6.0);

                    // 1. Frosted White Hero Status Card (drag to move window)
                    self.draw_hero_card(ui, ctx, &tel, &cfg, active, elapsed_s);

                    ui.add_space(4.0);

                    // 2. Primary Action Pill Row
                    let action_label = if active { "Pause" } else { "Start" };
                    if draw_action_row(ui, IconKind::Usb, "USB Display Host", action_label)
                        .clicked()
                    {
                        self.engine.set_active(!active);
                    }

                    ui.add_space(2.0);

                    // 3. Minimalist Toggle Rows (animated smooth pills)
                    let mut touch_on = cfg.touch_input_enabled;
                    if draw_toggle_row(ui, "touch", IconKind::Touch, "Touch Input", &mut touch_on) {
                        self.engine.config.write().touch_input_enabled = touch_on;
                    }

                    let mut audio_on = cfg.audio_enabled;
                    if draw_toggle_row(ui, "audio", IconKind::Audio, "USB Audio", &mut audio_on) {
                        self.engine.config.write().audio_enabled = audio_on;
                    }

                    let mut hw_on = cfg.low_latency_hw;
                    if draw_toggle_row(ui, "nvenc", IconKind::Bolt, "Low-Latency NVENC", &mut hw_on)
                    {
                        self.engine.config.write().low_latency_hw = hw_on;
                        self.engine.trigger_reconfigure();
                    }

                    let mut dyn_fps = cfg.dynamic_fps;
                    if draw_toggle_row(ui, "dynfps", IconKind::Wind, "Dynamic FPS", &mut dyn_fps) {
                        self.engine.config.write().dynamic_fps = dyn_fps;
                    }

                    // 4. Target Display selector row
                    let disp_label = tel
                        .displays
                        .get(cfg.selected_display_idx)
                        .map(|d| d.short_label())
                        .unwrap_or_else(|| "No Display".into());
                    if draw_chevron_row(ui, IconKind::Display, &disp_label).clicked() {
                        self.engine.cycle_display();
                    }

                    // 4b. 1-Click Windows Display Mode Switcher: PC | Dup | Ext | 2nd
                    ui.add_space(2.0);
                    if let Some(new_mode) = draw_display_mode_bar(ui, tel.active_mode_guess) {
                        match self.engine.set_display_mode(new_mode) {
                            Ok(()) => self.show_toast(format!("Mode: {}", new_mode.label())),
                            Err(e) => self.show_toast(format!("Mode err: {e}")),
                        }
                    }

                    // 5. Segmented Control: Eco | Balanced | Ultra
                    ui.add_space(4.0);
                    let mut preset = cfg.preset;
                    if draw_segmented_presets(ui, &mut preset) {
                        self.engine.config.write().preset = preset;
                        self.engine.trigger_reconfigure();
                    }

                    // 6. Subtle Divider + Footer Icon Bar
                    ui.add_space(5.0);
                    let (div_rect, _) =
                        ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
                    ui.painter().line_segment(
                        [div_rect.left_center(), div_rect.right_center()],
                        Stroke::new(1.0_f32, GLASS_DIVIDER),
                    );
                    ui.add_space(2.0);

                    self.draw_footer_bar(ui, ctx, &tel, &cfg);
                });
            });
    }
}

impl NovastreamApp {
    fn draw_hero_card(
        &self,
        ui: &mut Ui,
        ctx: &egui::Context,
        tel: &crate::engine::HostTelemetry,
        cfg: &crate::engine::HostConfig,
        active: bool,
        elapsed_s: f32,
    ) {
        let width = ui.available_width();
        let height = 104.0;
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::drag());

        if resp.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }

        // Clip painter strictly to card bounds so nothing ever bleeds outside!
        let p = ui.painter().with_clip_rect(rect);

        // Translucent crystal white hero surface
        p.rect_filled(rect, Rounding::same(14.0), GLASS_HERO_BG);
        p.rect_stroke(
            rect.shrink(0.5),
            Rounding::same(14.0),
            Stroke::new(1.0_f32, GLASS_HERO_BORDER),
        );
        p.rect_stroke(rect, Rounding::same(14.0), Stroke::new(0.8_f32, SUBTLE_RIM));

        // Top-left micro brand tag
        p.text(
            Pos2::new(rect.left() + 14.0, rect.top() + 13.0),
            Align2::LEFT_TOP,
            "NOVASTREAM",
            FontId::proportional(10.5),
            INK_MUTED,
        );

        // Top-right live status pill with breathing indicator dot
        let (badge_text, is_live_color) = if !active {
            ("Paused", false)
        } else {
            match tel.state {
                ConnectionState::Streaming => ("Live", true),
                ConnectionState::Listening => ("USB Ready", true),
                ConnectionState::NoUsbAdapter => ("Standby", false),
            }
        };
        draw_status_pill(
            &p,
            Pos2::new(rect.right() - 12.0, rect.top() + 11.0),
            badge_text,
            is_live_color,
            elapsed_s,
        );

        // Center-left primary large readout (clean Apple-like hierarchy)
        let primary_metric = if let Some((ref msg, _)) = self.toast_text {
            msg.clone()
        } else if tel.state == ConnectionState::Streaming {
            format!("{:.0} FPS  ·  {:.1} ms", tel.current_fps, tel.rtt_ms)
        } else if let Some(ref usb) = tel.usb_adapter {
            usb.ip.to_string()
        } else {
            "Connect iPhone".into()
        };
        p.text(
            Pos2::new(rect.left() + 14.0, rect.top() + 34.0),
            Align2::LEFT_TOP,
            primary_metric,
            FontId::proportional(20.0),
            INK_PRIMARY,
        );

        // Secondary caption below metric
        let secondary_caption = match tel.state {
            ConnectionState::Streaming => {
                format!("{:.1} Mbps · {}", tel.bitrate_mbps, tel.encoder_label)
            }
            ConnectionState::Listening => format!("USB Tethering · Port {}", cfg.port),
            ConnectionState::NoUsbAdapter => "Plug USB cable with Hotspot ON".into(),
        };
        p.text(
            Pos2::new(rect.left() + 14.0, rect.top() + 62.0),
            Align2::LEFT_TOP,
            secondary_caption,
            FontId::proportional(11.5),
            INK_SECONDARY,
        );

        // Sleek bottom progress bar inside hero card
        let bar_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 14.0, rect.bottom() - 13.0),
            Pos2::new(rect.right() - 14.0, rect.bottom() - 9.5),
        );
        p.rect_filled(bar_rect, Rounding::same(2.0), GLASS_TRAY_BG);

        let fill_ratio = match tel.state {
            ConnectionState::Streaming => {
                (tel.current_fps / cfg.preset.target_fps().max(1) as f32).clamp(0.12, 1.0)
            }
            ConnectionState::Listening => 0.42,
            ConnectionState::NoUsbAdapter => 0.08,
        };
        let fill_rect = Rect::from_min_max(
            bar_rect.min,
            Pos2::new(
                bar_rect.left() + bar_rect.width() * fill_ratio,
                bar_rect.max.y,
            ),
        );
        p.rect_filled(fill_rect, Rounding::same(2.0), INK_PRIMARY);
    }

    fn draw_footer_bar(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        tel: &crate::engine::HostTelemetry,
        cfg: &crate::engine::HostConfig,
    ) {
        let total_w = ui.available_width();
        let btn_w = total_w / 5.0;
        let btn_h = 34.0;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;

            if draw_footer_icon_btn(
                ui,
                Vec2::new(btn_w, btn_h),
                IconKind::MonitorPlus,
                "Windows Display Settings",
            )
            .clicked()
            {
                let _ = Command::new("cmd")
                    .args(["/C", "start", "ms-settings:display"])
                    .spawn();
                self.show_toast("Opened Display Settings");
            }

            if draw_footer_icon_btn(
                ui,
                Vec2::new(btn_w, btn_h),
                IconKind::Copy,
                "Copy USB IP:Port",
            )
            .clicked()
            {
                if let Some(ref usb) = tel.usb_adapter {
                    let addr = format!("{}:{}", usb.ip, cfg.port);
                    ctx.copy_text(addr.clone());
                    self.show_toast(format!("Copied {}", addr));
                } else {
                    self.show_toast("No iPhone USB detected");
                }
            }

            if draw_footer_icon_btn(
                ui,
                Vec2::new(btn_w, btn_h),
                IconKind::Refresh,
                "Refresh USB & Displays",
            )
            .clicked()
            {
                self.engine.refresh_devices();
                self.show_toast("Refreshed Devices");
            }

            if draw_footer_icon_btn(
                ui,
                Vec2::new(btn_w, btn_h),
                IconKind::TrayMinimize,
                "Minimize to System Tray",
            )
            .clicked()
            {
                if let Some(ref tray) = self.tray {
                    tray.hide_to_tray();
                } else {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }
            }

            if draw_footer_icon_btn(
                ui,
                Vec2::new(btn_w, btn_h),
                IconKind::Close,
                "Quit Novastream",
            )
            .clicked()
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
    }
}

fn draw_status_pill(
    p: &egui::Painter,
    top_right: Pos2,
    text: &str,
    active: bool,
    elapsed_s: f32,
) {
    let font = FontId::proportional(11.0);
    let galley = p.layout_no_wrap(text.to_string(), font, INK_PRIMARY);
    let dot_space = 13.0;
    let pad = Vec2::new(9.0, 4.0);
    let size = Vec2::new(galley.size().x + pad.x * 2.0 + dot_space, galley.size().y + pad.y * 2.0);
    let rect = Rect::from_min_size(Pos2::new(top_right.x - size.x, top_right.y), size);

    p.rect_filled(
        rect,
        Rounding::same(size.y * 0.5),
        Color32::from_rgba_unmultiplied(255, 255, 255, 230),
    );
    p.rect_stroke(
        rect,
        Rounding::same(size.y * 0.5),
        Stroke::new(0.8_f32, SUBTLE_RIM),
    );

    let dot_center = Pos2::new(rect.left() + 10.5, rect.center().y);
    let dot_color = if active { STATUS_GREEN } else { STATUS_AMBER };
    if active {
        let pulse = (elapsed_s * 2.4).sin() * 0.5 + 0.5;
        let halo_alpha = (35.0 + pulse * 55.0) as u8;
        p.circle_filled(
            dot_center,
            4.8 + pulse * 1.4,
            Color32::from_rgba_unmultiplied(16, 185, 129, halo_alpha),
        );
    }
    p.circle_filled(dot_center, 3.0, dot_color);

    p.galley(
        Pos2::new(rect.left() + pad.x + dot_space - 2.0, rect.top() + pad.y),
        galley,
        INK_PRIMARY,
    );
}

fn draw_action_row(ui: &mut Ui, icon: IconKind, label: &str, right_action: &str) -> Response {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::click());
    let bg = if resp.hovered() {
        Color32::from_rgba_unmultiplied(255, 255, 255, 235)
    } else {
        GLASS_ROW_ELEVATED
    };

    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(12.0), bg);
    p.rect_stroke(rect, Rounding::same(12.0), Stroke::new(0.8_f32, SUBTLE_RIM));

    draw_icon(
        p,
        Pos2::new(rect.left() + 20.0, rect.center().y),
        icon,
        INK_PRIMARY,
    );
    p.text(
        Pos2::new(rect.left() + 40.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.5),
        INK_PRIMARY,
    );

    // Compact dark action pill on the right
    let pill_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 34.0, rect.center().y),
        Vec2::new(50.0, 24.0),
    );
    p.rect_filled(pill_rect, Rounding::same(12.0), INK_PRIMARY);
    p.text(
        pill_rect.center(),
        Align2::CENTER_CENTER,
        right_action,
        FontId::proportional(11.5),
        Color32::WHITE,
    );

    resp
}

fn draw_toggle_row(
    ui: &mut Ui,
    id_salt: &str,
    icon: IconKind,
    label: &str,
    value: &mut bool,
) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::click());
    let clicked = resp.clicked();
    if clicked {
        *value = !*value;
    }

    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, Rounding::same(11.0), GLASS_ROW_HOVER);
    }

    draw_icon(
        p,
        Pos2::new(rect.left() + 20.0, rect.center().y),
        icon,
        INK_PRIMARY,
    );
    p.text(
        Pos2::new(rect.left() + 40.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.5),
        INK_PRIMARY,
    );

    // Smooth animated Apple/Minimalist toggle switch
    let t = ui.ctx().animate_bool(ui.id().with(id_salt), *value);
    let toggle_size = Vec2::new(38.0, 21.0);
    let toggle_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 12.0 - toggle_size.x * 0.5, rect.center().y),
        toggle_size,
    );

    let track_color = lerp_color(TOGGLE_OFF_TRACK, TOGGLE_ON_TRACK, t);
    p.rect_filled(toggle_rect, Rounding::same(10.5), track_color);

    let knob_x = egui::lerp((toggle_rect.left() + 10.5)..=(toggle_rect.right() - 10.5), t);
    p.circle_filled(Pos2::new(knob_x, toggle_rect.center().y), 7.8, TOGGLE_KNOB);

    clicked
}

fn draw_chevron_row(ui: &mut Ui, icon: IconKind, label: &str) -> Response {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, Rounding::same(11.0), GLASS_ROW_HOVER);
    }

    draw_icon(
        p,
        Pos2::new(rect.left() + 20.0, rect.center().y),
        icon,
        INK_PRIMARY,
    );
    p.text(
        Pos2::new(rect.left() + 40.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        INK_PRIMARY,
    );

    let cx = rect.right() - 16.0;
    let cy = rect.center().y;
    let st = Stroke::new(1.4_f32, INK_MUTED);
    p.line_segment([Pos2::new(cx - 3.0, cy - 4.0), Pos2::new(cx + 1.5, cy)], st);
    p.line_segment([Pos2::new(cx + 1.5, cy), Pos2::new(cx - 3.0, cy + 4.0)], st);

    resp
}

fn draw_segmented_presets(ui: &mut Ui, current: &mut QualityPreset) -> bool {
    let mut changed = false;
    let total_w = ui.available_width();
    let tray_h = 36.0;
    let (tray_rect, _) = ui.allocate_exact_size(Vec2::new(total_w, tray_h), Sense::hover());

    ui.painter()
        .rect_filled(tray_rect, Rounding::same(12.0), GLASS_TRAY_BG);

    let presets = [
        QualityPreset::Eco,
        QualityPreset::Balanced,
        QualityPreset::Ultra,
    ];
    let pad = 3.0;
    let seg_w = (total_w - pad * 2.0) / 3.0;

    for (idx, preset) in presets.iter().enumerate() {
        let seg_rect = Rect::from_min_size(
            Pos2::new(tray_rect.left() + pad + idx as f32 * seg_w, tray_rect.top() + pad),
            Vec2::new(seg_w, tray_h - pad * 2.0),
        );
        let resp = ui.interact(seg_rect, ui.id().with(("seg", idx)), Sense::click());
        let is_selected = *current == *preset;

        if is_selected {
            ui.painter()
                .rect_filled(seg_rect, Rounding::same(9.0), GLASS_SEG_ACTIVE);
            ui.painter()
                .rect_stroke(seg_rect, Rounding::same(9.0), Stroke::new(0.8_f32, SUBTLE_RIM));
        } else if resp.hovered() {
            ui.painter().rect_filled(
                seg_rect,
                Rounding::same(9.0),
                Color32::from_rgba_unmultiplied(255, 255, 255, 100),
            );
        }

        ui.painter().text(
            seg_rect.center(),
            Align2::CENTER_CENTER,
            preset.label(),
            FontId::proportional(12.8),
            if is_selected {
                INK_PRIMARY
            } else {
                INK_SECONDARY
            },
        );

        if resp.clicked() && !is_selected {
            *current = *preset;
            changed = true;
        }
    }

    changed
}

fn draw_display_mode_bar(ui: &mut Ui, current: WindowsDisplayMode) -> Option<WindowsDisplayMode> {
    let mut chosen = None;
    let total_w = ui.available_width();
    let tray_h = 34.0;
    let (tray_rect, _) = ui.allocate_exact_size(Vec2::new(total_w, tray_h), Sense::hover());

    ui.painter()
        .rect_filled(tray_rect, Rounding::same(11.0), GLASS_TRAY_BG);

    let modes = [
        (WindowsDisplayMode::PcOnly, "PC Only", "PC screen only"),
        (WindowsDisplayMode::Duplicate, "Duplicate", "Duplicate displays"),
        (WindowsDisplayMode::Extend, "Extend", "Extend displays (2nd monitor)"),
        (WindowsDisplayMode::SecondOnly, "2nd Only", "Second screen only (iPhone only)"),
    ];
    let pad = 3.0;
    let seg_w = (total_w - pad * 2.0) / 4.0;

    for (idx, (mode, label, tip)) in modes.iter().enumerate() {
        let seg_rect = Rect::from_min_size(
            Pos2::new(
                tray_rect.left() + pad + idx as f32 * seg_w,
                tray_rect.top() + pad,
            ),
            Vec2::new(seg_w, tray_h - pad * 2.0),
        );
        let resp = ui
            .interact(seg_rect, ui.id().with(("dmode", idx)), Sense::click())
            .on_hover_text(*tip);
        let is_selected = current == *mode;

        if is_selected {
            ui.painter()
                .rect_filled(seg_rect, Rounding::same(8.5), GLASS_SEG_ACTIVE);
            ui.painter()
                .rect_stroke(seg_rect, Rounding::same(8.5), Stroke::new(0.8_f32, SUBTLE_RIM));
        } else if resp.hovered() {
            ui.painter().rect_filled(
                seg_rect,
                Rounding::same(8.5),
                Color32::from_rgba_unmultiplied(255, 255, 255, 100),
            );
        }

        ui.painter().text(
            seg_rect.center(),
            Align2::CENTER_CENTER,
            *label,
            FontId::proportional(11.5),
            if is_selected {
                INK_PRIMARY
            } else {
                INK_SECONDARY
            },
        );

        if resp.clicked() && !is_selected {
            chosen = Some(*mode);
        }
    }

    chosen
}

fn draw_footer_icon_btn(ui: &mut Ui, size: Vec2, icon: IconKind, tooltip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(
            rect.shrink2(Vec2::new(6.0, 2.0)),
            Rounding::same(9.0),
            GLASS_ROW_HOVER,
        );
    }
    let color = if resp.hovered() {
        INK_PRIMARY
    } else {
        INK_SECONDARY
    };
    draw_icon(ui.painter(), rect.center(), icon, color);
    resp.on_hover_text(tooltip)
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let r = egui::lerp(a.r() as f32..=b.r() as f32, t).round() as u8;
    let g = egui::lerp(a.g() as f32..=b.g() as f32, t).round() as u8;
    let bl = egui::lerp(a.b() as f32..=b.b() as f32, t).round() as u8;
    let al = egui::lerp(a.a() as f32..=b.a() as f32, t).round() as u8;
    Color32::from_rgba_unmultiplied(r, g, bl, al)
}

#[derive(Clone, Copy)]
enum IconKind {
    Usb,
    Touch,
    Audio,
    Bolt,
    Wind,
    Display,
    MonitorPlus,
    Copy,
    Refresh,
    TrayMinimize,
    Close,
}

fn draw_icon(p: &egui::Painter, c: Pos2, kind: IconKind, color: Color32) {
    let st = Stroke::new(1.35_f32, color);
    match kind {
        IconKind::Usb => {
            for i in 0..8 {
                let ang = (i as f32) * std::f32::consts::FRAC_PI_4;
                let p1 = Pos2::new(c.x + ang.cos() * 2.8, c.y + ang.sin() * 2.8);
                let p2 = Pos2::new(c.x + ang.cos() * 6.2, c.y + ang.sin() * 6.2);
                p.line_segment([p1, p2], st);
            }
        }
        IconKind::Touch => {
            p.circle_stroke(c, 5.5, st);
            p.circle_filled(c, 2.0, color);
        }
        IconKind::Audio => {
            // Minimalist speaker + sound wave lines
            p.line_segment([Pos2::new(c.x - 5.5, c.y - 2.2), Pos2::new(c.x - 2.5, c.y - 2.2)], st);
            p.line_segment([Pos2::new(c.x - 2.5, c.y - 2.2), Pos2::new(c.x + 1.0, c.y - 5.2)], st);
            p.line_segment([Pos2::new(c.x + 1.0, c.y - 5.2), Pos2::new(c.x + 1.0, c.y + 5.2)], st);
            p.line_segment([Pos2::new(c.x + 1.0, c.y + 5.2), Pos2::new(c.x - 2.5, c.y + 2.2)], st);
            p.line_segment([Pos2::new(c.x - 2.5, c.y + 2.2), Pos2::new(c.x - 5.5, c.y + 2.2)], st);
            p.line_segment([Pos2::new(c.x - 5.5, c.y + 2.2), Pos2::new(c.x - 5.5, c.y - 2.2)], st);
            p.line_segment([Pos2::new(c.x + 3.6, c.y - 2.4), Pos2::new(c.x + 3.6, c.y + 2.4)], st);
            p.line_segment([Pos2::new(c.x + 6.0, c.y - 4.2), Pos2::new(c.x + 6.0, c.y + 4.2)], st);
        }
        IconKind::Bolt => {
            p.line_segment(
                [Pos2::new(c.x + 1.0, c.y - 6.2), Pos2::new(c.x - 3.4, c.y + 0.5)],
                st,
            );
            p.line_segment(
                [Pos2::new(c.x - 3.4, c.y + 0.5), Pos2::new(c.x + 1.0, c.y + 0.5)],
                st,
            );
            p.line_segment(
                [Pos2::new(c.x + 1.0, c.y + 0.5), Pos2::new(c.x - 1.0, c.y + 6.2)],
                st,
            );
            p.line_segment(
                [Pos2::new(c.x - 1.0, c.y + 6.2), Pos2::new(c.x + 3.4, c.y - 0.5)],
                st,
            );
            p.line_segment(
                [Pos2::new(c.x + 3.4, c.y - 0.5), Pos2::new(c.x - 1.0, c.y - 0.5)],
                st,
            );
        }
        IconKind::Wind => {
            p.line_segment([Pos2::new(c.x - 5.5, c.y - 3.0), Pos2::new(c.x + 3.5, c.y - 3.0)], st);
            p.line_segment([Pos2::new(c.x - 5.5, c.y), Pos2::new(c.x + 5.8, c.y)], st);
            p.line_segment([Pos2::new(c.x - 5.5, c.y + 3.0), Pos2::new(c.x + 2.0, c.y + 3.0)], st);
        }
        IconKind::Display => {
            let r = Rect::from_center_size(Pos2::new(c.x, c.y - 1.0), Vec2::new(13.0, 9.0));
            p.rect_stroke(r, Rounding::same(2.5), st);
            p.line_segment([Pos2::new(c.x - 3.0, c.y + 5.8), Pos2::new(c.x + 3.0, c.y + 5.8)], st);
        }
        IconKind::MonitorPlus => {
            let r = Rect::from_center_size(c, Vec2::new(12.5, 10.0));
            p.rect_stroke(r, Rounding::same(2.5), st);
            p.line_segment([Pos2::new(c.x - 2.5, c.y), Pos2::new(c.x + 2.5, c.y)], st);
            p.line_segment([Pos2::new(c.x, c.y - 2.5), Pos2::new(c.x, c.y + 2.5)], st);
        }
        IconKind::Copy => {
            let back = Rect::from_center_size(Pos2::new(c.x - 1.5, c.y - 1.5), Vec2::new(8.0, 9.0));
            let front = Rect::from_center_size(Pos2::new(c.x + 1.8, c.y + 1.8), Vec2::new(8.0, 9.0));
            p.rect_stroke(back, Rounding::same(2.0), st);
            p.rect_filled(front, Rounding::same(2.0), GLASS_SHELL_BG);
            p.rect_stroke(front, Rounding::same(2.0), st);
        }
        IconKind::Refresh => {
            // Smooth 280-degree open arc + arrowhead
            let r = 5.4;
            let segs = 14;
            let start_ang = -0.35_f32;
            let end_ang = 4.55_f32;
            for i in 0..segs {
                let a0 = start_ang + (end_ang - start_ang) * (i as f32 / segs as f32);
                let a1 = start_ang + (end_ang - start_ang) * ((i + 1) as f32 / segs as f32);
                p.line_segment(
                    [
                        Pos2::new(c.x + a0.cos() * r, c.y + a0.sin() * r),
                        Pos2::new(c.x + a1.cos() * r, c.y + a1.sin() * r),
                    ],
                    st,
                );
            }
            let tip = Pos2::new(c.x + start_ang.cos() * r, c.y + start_ang.sin() * r);
            p.line_segment([tip, Pos2::new(tip.x - 3.2, tip.y - 0.8)], st);
            p.line_segment([tip, Pos2::new(tip.x - 0.6, tip.y - 3.4)], st);
        }
        IconKind::TrayMinimize => {
            // Downward arrow into tray bar (clean minimalist minimize-to-tray icon)
            p.line_segment([Pos2::new(c.x, c.y - 5.2), Pos2::new(c.x, c.y + 1.5)], st);
            p.line_segment([Pos2::new(c.x - 3.0, c.y - 1.4), Pos2::new(c.x, c.y + 1.8)], st);
            p.line_segment([Pos2::new(c.x + 3.0, c.y - 1.4), Pos2::new(c.x, c.y + 1.8)], st);
            p.line_segment([Pos2::new(c.x - 5.2, c.y + 4.8), Pos2::new(c.x + 5.2, c.y + 4.8)], st);
        }
        IconKind::Close => {
            p.line_segment([Pos2::new(c.x - 4.5, c.y - 4.5), Pos2::new(c.x + 4.5, c.y + 4.5)], st);
            p.line_segment([Pos2::new(c.x + 4.5, c.y - 4.5), Pos2::new(c.x - 4.5, c.y + 4.5)], st);
        }
    }
}
