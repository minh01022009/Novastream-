use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::RwLock;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};

use crate::audio::{spawn_wasapi_loopback, AudioChunk};
use crate::capture::{enumerate_displays, CaptureResult, DisplayInfo, DisplayRect, DxgiCapturer};
use crate::encoder::MfH264Encoder;
use crate::input::inject_touch_input;
use crate::protocol::{
    encode_audio_config, encode_stream_config, PacketType, TouchInputPacket, DEFAULT_PORT,
    FLAG_KEYFRAME,
};
use crate::usb_net::{
    bind_usb_listener, configure_low_latency_stream, detect_iphone_usb_adapter,
    read_packet_blocking, send_packet, UsbAdapterInfo,
};

struct TimerPrecisionGuard;

impl TimerPrecisionGuard {
    fn new() -> Self {
        unsafe {
            let _ = timeBeginPeriod(1);
        }
        Self
    }
}

impl Drop for TimerPrecisionGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = timeEndPeriod(1);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityPreset {
    Eco,      // 60 Hz, 10 Mbps
    Balanced, // 60 Hz, 20 Mbps
    Ultra,    // 120 Hz, 35 Mbps
}

impl QualityPreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::Eco => "Eco",
            Self::Balanced => "Balanced",
            Self::Ultra => "Ultra",
        }
    }

    pub fn target_fps(self) -> u32 {
        match self {
            Self::Eco => 60,
            Self::Balanced => 60,
            Self::Ultra => 120,
        }
    }

    pub fn bitrate_bps(self) -> u32 {
        match self {
            Self::Eco => 10_000_000,
            Self::Balanced => 20_000_000,
            Self::Ultra => 35_000_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    NoUsbAdapter,
    Listening,
    Streaming,
}

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub selected_display_idx: usize,
    pub preset: QualityPreset,
    pub touch_input_enabled: bool,
    pub audio_enabled: bool,
    pub low_latency_hw: bool,
    pub dynamic_fps: bool,
    pub port: u16,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            selected_display_idx: 0,
            preset: QualityPreset::Balanced,
            touch_input_enabled: true,
            audio_enabled: true,
            low_latency_hw: true,
            dynamic_fps: false,
            port: DEFAULT_PORT,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HostTelemetry {
    pub state: ConnectionState,
    pub usb_adapter: Option<UsbAdapterInfo>,
    pub displays: Vec<DisplayInfo>,
    pub current_fps: f32,
    pub bitrate_mbps: f32,
    pub rtt_ms: f32,
    pub encoder_label: String,
    pub status_message: String,
}

impl Default for HostTelemetry {
    fn default() -> Self {
        Self {
            state: ConnectionState::NoUsbAdapter,
            usb_adapter: None,
            displays: Vec::new(),
            current_fps: 0.0,
            bitrate_mbps: 0.0,
            rtt_ms: 0.0,
            encoder_label: "Standby".into(),
            status_message: "Plug iPhone USB Tethering".into(),
        }
    }
}

pub struct StreamEngine {
    pub config: Arc<RwLock<HostConfig>>,
    pub telemetry: Arc<RwLock<HostTelemetry>>,
    streaming_wanted: Arc<AtomicBool>,
    reconfigure_flag: Arc<AtomicBool>,
    shutdown_flag: Arc<AtomicBool>,
}

impl StreamEngine {
    pub fn new() -> Self {
        let displays = enumerate_displays();
        // Prefer secondary (Extend / Virtual) display automatically if present
        let default_display_idx = displays.iter().position(|d| !d.is_primary).unwrap_or(0);

        let mut cfg = HostConfig::default();
        cfg.selected_display_idx = default_display_idx;

        let usb = detect_iphone_usb_adapter();
        let mut tel = HostTelemetry::default();
        tel.displays = displays;
        tel.usb_adapter = usb.clone();
        if let Some(ref a) = usb {
            tel.status_message = format!("USB Ready · {}", a.ip);
        }

        let engine = Self {
            config: Arc::new(RwLock::new(cfg)),
            telemetry: Arc::new(RwLock::new(tel)),
            streaming_wanted: Arc::new(AtomicBool::new(true)),
            reconfigure_flag: Arc::new(AtomicBool::new(false)),
            shutdown_flag: Arc::new(AtomicBool::new(false)),
        };

        engine.spawn_worker();
        engine
    }

    pub fn is_active(&self) -> bool {
        self.streaming_wanted.load(Ordering::Relaxed)
    }

    pub fn set_active(&self, active: bool) {
        self.streaming_wanted.store(active, Ordering::Relaxed);
        self.reconfigure_flag.store(true, Ordering::Relaxed);
    }

    pub fn trigger_reconfigure(&self) {
        self.reconfigure_flag.store(true, Ordering::Relaxed);
    }

    pub fn refresh_devices(&self) {
        let displays = enumerate_displays();
        let usb = detect_iphone_usb_adapter();
        {
            let mut cfg = self.config.write();
            if cfg.selected_display_idx >= displays.len() {
                cfg.selected_display_idx = 0;
            }
        }
        {
            let mut tel = self.telemetry.write();
            tel.displays = displays;
            tel.usb_adapter = usb.clone();
            if tel.state != ConnectionState::Streaming {
                tel.status_message = match usb {
                    Some(ref a) => format!("USB Ready · {}", a.ip),
                    None => "Plug iPhone USB Tethering".into(),
                };
            }
        }
        self.reconfigure_flag.store(true, Ordering::Relaxed);
    }

    /// Refresh live displays first (picks up newly enabled Extend Virtual Display immediately), then cycle.
    pub fn cycle_display(&self) {
        let displays = enumerate_displays();
        let count = displays.len();
        self.telemetry.write().displays = displays;
        if count > 1 {
            let mut cfg = self.config.write();
            cfg.selected_display_idx = (cfg.selected_display_idx + 1) % count;
            self.reconfigure_flag.store(true, Ordering::Relaxed);
        } else if count == 1 {
            self.config.write().selected_display_idx = 0;
        }
    }

    fn spawn_worker(&self) {
        let config = Arc::clone(&self.config);
        let telemetry = Arc::clone(&self.telemetry);
        let streaming_wanted = Arc::clone(&self.streaming_wanted);
        let reconfigure_flag = Arc::clone(&self.reconfigure_flag);
        let shutdown_flag = Arc::clone(&self.shutdown_flag);

        thread::spawn(move || {
            while !shutdown_flag.load(Ordering::Relaxed) {
                if !streaming_wanted.load(Ordering::Relaxed) {
                    {
                        let mut tel = telemetry.write();
                        tel.state = ConnectionState::NoUsbAdapter;
                        tel.current_fps = 0.0;
                        tel.bitrate_mbps = 0.0;
                        tel.status_message = "Paused".into();
                    }
                    thread::sleep(Duration::from_millis(200));
                    continue;
                }

                // 1. Strict USB-only adapter discovery
                let usb_adapter = match detect_iphone_usb_adapter() {
                    Some(a) => a,
                    None => {
                        {
                            let mut tel = telemetry.write();
                            tel.state = ConnectionState::NoUsbAdapter;
                            tel.usb_adapter = None;
                            tel.current_fps = 0.0;
                            tel.bitrate_mbps = 0.0;
                            tel.status_message = "Waiting for iPhone USB...".into();
                        }
                        thread::sleep(Duration::from_millis(900));
                        continue;
                    }
                };

                let port = config.read().port;
                let listener = match bind_usb_listener(usb_adapter.ip, port) {
                    Ok(l) => l,
                    Err(e) => {
                        telemetry.write().status_message = format!("USB bind err: {e}");
                        thread::sleep(Duration::from_secs(1));
                        continue;
                    }
                };

                {
                    let mut tel = telemetry.write();
                    tel.state = ConnectionState::Listening;
                    tel.usb_adapter = Some(usb_adapter.clone());
                    tel.current_fps = 0.0;
                    tel.bitrate_mbps = 0.0;
                    tel.status_message = format!("{}:{}", usb_adapter.ip, port);
                }

                // 2. Accept iPhone client over USB TCP while auto-detecting Extend display changes
                reconfigure_flag.store(false, Ordering::Relaxed);
                let mut client: Option<TcpStream> = None;
                let mut last_poll = Instant::now();

                while !shutdown_flag.load(Ordering::Relaxed)
                    && streaming_wanted.load(Ordering::Relaxed)
                {
                    match listener.accept() {
                        Ok((stream, _peer)) => {
                            if configure_low_latency_stream(&stream).is_ok() {
                                client = Some(stream);
                                break;
                            }
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(35));
                            if last_poll.elapsed() > Duration::from_secs(2) {
                                last_poll = Instant::now();
                                if detect_iphone_usb_adapter().is_none() {
                                    break;
                                }
                                let fresh_displays = enumerate_displays();
                                let prev_count = telemetry.read().displays.len();
                                let new_count = fresh_displays.len();
                                if new_count != prev_count {
                                    // If user just enabled Extend Display, auto-select Display 2!
                                    if new_count > prev_count {
                                        if let Some(ext_idx) =
                                            fresh_displays.iter().position(|d| !d.is_primary)
                                        {
                                            config.write().selected_display_idx = ext_idx;
                                        }
                                    } else {
                                        let mut c = config.write();
                                        if c.selected_display_idx >= new_count {
                                            c.selected_display_idx = 0;
                                        }
                                    }
                                    telemetry.write().displays = fresh_displays;
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }

                if let Some(mut stream) = client {
                    run_streaming_session(
                        &mut stream,
                        &config,
                        &telemetry,
                        &streaming_wanted,
                        &reconfigure_flag,
                        &shutdown_flag,
                    );
                }
            }
        });
    }
}

impl Drop for StreamEngine {
    fn drop(&mut self) {
        self.shutdown_flag.store(true, Ordering::Relaxed);
    }
}

/// Runs an entire persistent TCP session with iPhone.
/// Switching between Display 1 / Display 2 (Extend) or quality presets hot-swaps capture & encoder
/// IN-PLACE without ever dropping the USB TCP connection!
fn run_streaming_session(
    stream: &mut TcpStream,
    config: &Arc<RwLock<HostConfig>>,
    telemetry: &Arc<RwLock<HostTelemetry>>,
    streaming_wanted: &Arc<AtomicBool>,
    reconfigure_flag: &Arc<AtomicBool>,
    shutdown_flag: &Arc<AtomicBool>,
) {
    // Enable 1ms Windows system timer resolution for rock-steady 60/120 FPS pacing
    let _timer_guard = TimerPrecisionGuard::new();
    let start_instant = Instant::now();

    let session_alive = Arc::new(AtomicBool::new(true));
    let keyframe_requested = Arc::new(AtomicBool::new(false));
    let pending_pong_ts = Arc::new(AtomicU64::new(u64::MAX));
    let active_display_rect = Arc::new(RwLock::new(DisplayRect {
        left: 0,
        top: 0,
        width: 1920,
        height: 1080,
    }));
    let audio_enabled_atomic = Arc::new(AtomicBool::new(config.read().audio_enabled));

    // 1. Dedicated blocking TCP reader thread (touch input, keyframe requests, ping/pong)
    let reader_handle = if let Ok(mut read_stream) = stream.try_clone() {
        let alive_c = Arc::clone(&session_alive);
        let kf_c = Arc::clone(&keyframe_requested);
        let pong_c = Arc::clone(&pending_pong_ts);
        let config_c = Arc::clone(config);
        let telemetry_c = Arc::clone(telemetry);
        let rect_c = Arc::clone(&active_display_rect);
        Some(thread::spawn(move || {
            while let Ok((hdr, payload)) = read_packet_blocking(&mut read_stream) {
                match hdr.packet_type {
                    PacketType::InputEvent => {
                        if config_c.read().touch_input_enabled {
                            if let Some(touch) = TouchInputPacket::decode(&payload) {
                                let r = *rect_c.read();
                                inject_touch_input(&touch, r);
                            }
                        }
                    }
                    PacketType::RequestKeyframe => {
                        kf_c.store(true, Ordering::Relaxed);
                    }
                    PacketType::Ping => {
                        pong_c.store(hdr.timestamp_us, Ordering::Relaxed);
                    }
                    PacketType::Pong => {
                        let now_us = start_instant.elapsed().as_micros() as u64;
                        if now_us >= hdr.timestamp_us {
                            let rtt_ms = (now_us - hdr.timestamp_us) as f32 / 1000.0;
                            telemetry_c.write().rtt_ms = rtt_ms;
                        }
                    }
                    _ => {}
                }
            }
            alive_c.store(false, Ordering::Relaxed);
        }))
    } else {
        None
    };

    // 2. WASAPI Loopback Audio capture thread (streams 16-bit Stereo PCM over same USB link)
    let (audio_tx, audio_rx) = mpsc::sync_channel::<AudioChunk>(12);
    let audio_handle = if let Some((audio_fmt, handle)) = spawn_wasapi_loopback(
        Arc::clone(&session_alive),
        Arc::clone(&audio_enabled_atomic),
        audio_tx,
    ) {
        let cfg_buf = encode_audio_config(audio_fmt.sample_rate, audio_fmt.channels, 16);
        let _ = send_packet(stream, PacketType::AudioConfig, 0, 0, &cfg_buf);
        Some(handle)
    } else {
        None
    };

    // Outer hot-swap loop: re-inits capture + encoder on display/preset change WITHOUT disconnecting iPhone!
    'hot_swap: while !shutdown_flag.load(Ordering::Relaxed)
        && streaming_wanted.load(Ordering::Relaxed)
        && session_alive.load(Ordering::Relaxed)
    {
        reconfigure_flag.store(false, Ordering::Relaxed);

        let (display, cfg_snapshot) = {
            let cfg = config.read().clone();
            let displays = enumerate_displays();
            if displays.is_empty() {
                telemetry.write().status_message = "No active display found".into();
                break 'hot_swap;
            }
            let idx = cfg.selected_display_idx.min(displays.len() - 1);
            let disp = displays[idx].clone();
            telemetry.write().displays = displays;
            (disp, cfg)
        };

        *active_display_rect.write() = display.rect;

        let mut capturer = match DxgiCapturer::new(&display) {
            Ok(c) => c,
            Err(e) => {
                telemetry.write().status_message = format!("DXGI err: {e}");
                thread::sleep(Duration::from_millis(250));
                continue 'hot_swap;
            }
        };

        let target_fps = cfg_snapshot.preset.target_fps();
        let bitrate = cfg_snapshot.preset.bitrate_bps();
        let mut encoder = match MfH264Encoder::new(
            capturer.width,
            capturer.height,
            target_fps,
            bitrate,
            cfg_snapshot.low_latency_hw,
            cfg_snapshot.low_latency_hw,
        ) {
            Ok(e) => e,
            Err(e) => {
                telemetry.write().status_message = format!("Encoder err: {e}");
                break 'hot_swap;
            }
        };

        // Inform iPhone of new display resolution / refresh rate and send immediate IDR keyframe
        let cfg_payload = encode_stream_config(
            (capturer.width & !1) as u16,
            (capturer.height & !1) as u16,
            target_fps as u16,
        );
        if send_packet(stream, PacketType::StreamConfig, 0, 0, &cfg_payload).is_err() {
            break 'hot_swap;
        }
        encoder.force_keyframe();

        {
            let mut tel = telemetry.write();
            tel.state = ConnectionState::Streaming;
            tel.encoder_label = encoder.encoder_name.clone();
            tel.status_message = format!(
                "{} · {}×{}",
                if display.is_primary { "Primary" } else { "Extend" },
                capturer.width,
                capturer.height
            );
        }

        let mut frames_in_window = 0u32;
        let mut bytes_in_window = 0u64;
        let mut stat_window = Instant::now();
        let mut last_ping_sent = Instant::now();
        let frame_interval = Duration::from_micros(1_000_000 / target_fps.max(1) as u64);
        let mut next_frame_at = Instant::now();

        while !shutdown_flag.load(Ordering::Relaxed)
            && streaming_wanted.load(Ordering::Relaxed)
            && session_alive.load(Ordering::Relaxed)
        {
            if reconfigure_flag.load(Ordering::Relaxed) {
                // Hot-swap display / quality preset seamlessly on the same TCP connection!
                continue 'hot_swap;
            }

            // Sync live audio toggle
            audio_enabled_atomic.store(config.read().audio_enabled, Ordering::Relaxed);

            // Drain any queued WASAPI audio chunks first (keeps audio ultra-low-latency)
            while let Ok(chunk) = audio_rx.try_recv() {
                let ts_us = start_instant.elapsed().as_micros() as u64;
                if send_packet(stream, PacketType::AudioFrame, 0, ts_us, &chunk.pcm_i16_le).is_err()
                {
                    break 'hot_swap;
                }
                bytes_in_window += chunk.pcm_i16_le.len() as u64;
            }

            // Reply to any Ping from iPhone via single writer thread
            let pong_ts = pending_pong_ts.swap(u64::MAX, Ordering::Relaxed);
            if pong_ts != u64::MAX {
                if send_packet(stream, PacketType::Pong, 0, pong_ts, &[]).is_err() {
                    break 'hot_swap;
                }
            }

            if keyframe_requested.swap(false, Ordering::Relaxed) {
                encoder.force_keyframe();
            }

            if last_ping_sent.elapsed() > Duration::from_secs(2) {
                last_ping_sent = Instant::now();
                let ts = start_instant.elapsed().as_micros() as u64;
                if send_packet(stream, PacketType::Ping, 0, ts, &[]).is_err() {
                    break 'hot_swap;
                }
            }

            // Precise deadline pacing (1ms OS timer accuracy via timeBeginPeriod(1))
            let now = Instant::now();
            if now < next_frame_at {
                let wait = next_frame_at - now;
                if wait > Duration::from_millis(2) {
                    thread::sleep(wait - Duration::from_millis(1));
                }
                while Instant::now() < next_frame_at {
                    std::hint::spin_loop();
                }
            }
            next_frame_at = (next_frame_at + frame_interval).max(Instant::now());

            // Capture DXGI frame (zero-copy 8MB clone eliminated!)
            let dynamic_fps = config.read().dynamic_fps;
            let timeout_ms = if dynamic_fps { 10 } else { 2 };
            match capturer.capture_frame(timeout_ms) {
                Ok(CaptureResult::FrameReady { stride }) => {
                    let bgra = capturer.frame_bgra();
                    if let Ok(encoded_pkts) = encoder.encode_bgra(bgra, stride) {
                        let ts_us = start_instant.elapsed().as_micros() as u64;
                        for pkt in encoded_pkts {
                            let flags = if pkt.is_keyframe { FLAG_KEYFRAME } else { 0 };
                            if send_packet(stream, PacketType::VideoFrame, flags, ts_us, &pkt.data)
                                .is_err()
                            {
                                break 'hot_swap;
                            }
                            frames_in_window += 1;
                            bytes_in_window += pkt.data.len() as u64;
                        }
                    }
                }
                Ok(CaptureResult::Timeout) => {
                    // When dynamic_fps is OFF, resend cached frame only if needed or keep smooth pacing
                }
                Ok(CaptureResult::AccessLost) => {
                    // Display mode changed (e.g. Win+P / resolution change) -> hot-swap cleanly!
                    thread::sleep(Duration::from_millis(120));
                    continue 'hot_swap;
                }
                Err(_) => {
                    thread::sleep(Duration::from_millis(120));
                    continue 'hot_swap;
                }
            }

            let win_secs = stat_window.elapsed().as_secs_f32();
            if win_secs >= 0.5 {
                let fps = frames_in_window as f32 / win_secs;
                let mbps = (bytes_in_window as f32 * 8.0) / (win_secs * 1_000_000.0);
                {
                    let mut tel = telemetry.write();
                    tel.current_fps = fps;
                    tel.bitrate_mbps = mbps;
                }
                frames_in_window = 0;
                bytes_in_window = 0;
                stat_window = Instant::now();
            }
        }
    }

    session_alive.store(false, Ordering::Relaxed);
    let _ = stream.shutdown(Shutdown::Both);
    if let Some(h) = reader_handle {
        let _ = h.join();
    }
    if let Some(h) = audio_handle {
        let _ = h.join();
    }
}
