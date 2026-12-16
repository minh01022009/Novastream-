use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::RwLock;

use crate::capture::{enumerate_displays, CaptureResult, DisplayInfo, DxgiCapturer};
use crate::encoder::MfH264Encoder;
use crate::input::inject_touch_input;
use crate::protocol::{
    encode_stream_config, PacketType, TouchInputPacket, DEFAULT_PORT, FLAG_KEYFRAME,
};
use crate::usb_net::{
    bind_usb_listener, configure_low_latency_stream, detect_iphone_usb_adapter,
    read_packet_blocking, send_packet, UsbAdapterInfo,
};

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
            low_latency_hw: true,
            dynamic_fps: true,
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
        // Prefer secondary (non-primary) display if present (e.g. Virtual Display)
        let default_display_idx = displays
            .iter()
            .position(|d| !d.is_primary)
            .unwrap_or(0);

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

    pub fn cycle_display(&self) {
        let count = self.telemetry.read().displays.len();
        if count > 1 {
            let mut cfg = self.config.write();
            cfg.selected_display_idx = (cfg.selected_display_idx + 1) % count;
            self.reconfigure_flag.store(true, Ordering::Relaxed);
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

                // 2. Accept iPhone client over USB TCP
                reconfigure_flag.store(false, Ordering::Relaxed);
                let mut client: Option<TcpStream> = None;
                let mut last_usb_check = Instant::now();

                while !shutdown_flag.load(Ordering::Relaxed)
                    && streaming_wanted.load(Ordering::Relaxed)
                    && !reconfigure_flag.load(Ordering::Relaxed)
                {
                    match listener.accept() {
                        Ok((stream, _peer)) => {
                            if configure_low_latency_stream(&stream).is_ok() {
                                client = Some(stream);
                                break;
                            }
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(40));
                            if last_usb_check.elapsed() > Duration::from_secs(3) {
                                last_usb_check = Instant::now();
                                if detect_iphone_usb_adapter().is_none() {
                                    break;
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

fn run_streaming_session(
    stream: &mut TcpStream,
    config: &Arc<RwLock<HostConfig>>,
    telemetry: &Arc<RwLock<HostTelemetry>>,
    streaming_wanted: &Arc<AtomicBool>,
    reconfigure_flag: &Arc<AtomicBool>,
    shutdown_flag: &Arc<AtomicBool>,
) {
    let start_instant = Instant::now();

    let (display, cfg_snapshot) = {
        let cfg = config.read().clone();
        let displays = enumerate_displays();
        if displays.is_empty() {
            telemetry.write().status_message = "No active display found".into();
            return;
        }
        let idx = cfg.selected_display_idx.min(displays.len() - 1);
        let disp = displays[idx].clone();
        telemetry.write().displays = displays;
        (disp, cfg)
    };

    let mut capturer = match DxgiCapturer::new(&display) {
        Ok(c) => c,
        Err(e) => {
            telemetry.write().status_message = format!("DXGI err: {e}");
            return;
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
            return;
        }
    };

    // Send initial StreamConfig packet
    let cfg_payload = encode_stream_config(
        (capturer.width & !1) as u16,
        (capturer.height & !1) as u16,
        target_fps as u16,
    );
    if send_packet(stream, PacketType::StreamConfig, 0, 0, &cfg_payload).is_err() {
        return;
    }
    encoder.force_keyframe();

    {
        let mut tel = telemetry.write();
        tel.state = ConnectionState::Streaming;
        tel.encoder_label = encoder.encoder_name.clone();
        tel.status_message = format!("Live · {}×{}", capturer.width, capturer.height);
    }

    reconfigure_flag.store(false, Ordering::Relaxed);

    // Spawn dedicated blocking reader thread so incoming touch/pong packets never corrupt framing
    let reader_alive = Arc::new(AtomicBool::new(true));
    let keyframe_requested = Arc::new(AtomicBool::new(false));
    let pending_pong_ts = Arc::new(AtomicU64::new(u64::MAX));

    let reader_handle = if let Ok(mut read_stream) = stream.try_clone() {
        let reader_alive_c = Arc::clone(&reader_alive);
        let keyframe_req_c = Arc::clone(&keyframe_requested);
        let pending_pong_c = Arc::clone(&pending_pong_ts);
        let config_c = Arc::clone(config);
        let telemetry_c = Arc::clone(telemetry);
        let display_rect = capturer.rect;
        Some(thread::spawn(move || {
            while let Ok((hdr, payload)) = read_packet_blocking(&mut read_stream) {
                match hdr.packet_type {
                    PacketType::InputEvent => {
                        if config_c.read().touch_input_enabled {
                            if let Some(touch) = TouchInputPacket::decode(&payload) {
                                inject_touch_input(&touch, display_rect);
                            }
                        }
                    }
                    PacketType::RequestKeyframe => {
                        keyframe_req_c.store(true, Ordering::Relaxed);
                    }
                    PacketType::Ping => {
                        pending_pong_c.store(hdr.timestamp_us, Ordering::Relaxed);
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
            reader_alive_c.store(false, Ordering::Relaxed);
        }))
    } else {
        None
    };

    let mut frames_in_window = 0u32;
    let mut bytes_in_window = 0u64;
    let mut stat_window = Instant::now();
    let mut last_ping_sent = Instant::now();
    let mut last_frame_time = Instant::now();
    let frame_interval = Duration::from_micros(1_000_000 / target_fps.max(1) as u64);

    while !shutdown_flag.load(Ordering::Relaxed)
        && streaming_wanted.load(Ordering::Relaxed)
        && !reconfigure_flag.load(Ordering::Relaxed)
        && reader_alive.load(Ordering::Relaxed)
    {
        // Reply to any Ping from iPhone via single writer thread
        let pong_ts = pending_pong_ts.swap(u64::MAX, Ordering::Relaxed);
        if pong_ts != u64::MAX {
            if send_packet(stream, PacketType::Pong, 0, pong_ts, &[]).is_err() {
                break;
            }
        }

        if keyframe_requested.swap(false, Ordering::Relaxed) {
            encoder.force_keyframe();
        }

        // Send periodic ping every 2s to measure USB RTT and keep connection warm
        if last_ping_sent.elapsed() > Duration::from_secs(2) {
            last_ping_sent = Instant::now();
            let ts = start_instant.elapsed().as_micros() as u64;
            if send_packet(stream, PacketType::Ping, 0, ts, &[]).is_err() {
                break;
            }
        }

        // Pace capture to target FPS
        let elapsed = last_frame_time.elapsed();
        if elapsed < frame_interval {
            let sleep_ms = (frame_interval - elapsed).as_millis().min(4) as u64;
            if sleep_ms > 0 {
                thread::sleep(Duration::from_millis(sleep_ms));
            }
        }

        // Capture frame via DXGI Desktop Duplication
        let timeout_ms = if config.read().dynamic_fps { 12 } else { 4 };
        match capturer.capture_frame(timeout_ms) {
            Ok(CaptureResult::Frame { bgra, stride, .. }) => {
                last_frame_time = Instant::now();
                if let Ok(encoded_pkts) = encoder.encode_bgra(&bgra, stride) {
                    let ts_us = start_instant.elapsed().as_micros() as u64;
                    for pkt in encoded_pkts {
                        let flags = if pkt.is_keyframe { FLAG_KEYFRAME } else { 0 };
                        if send_packet(stream, PacketType::VideoFrame, flags, ts_us, &pkt.data)
                            .is_err()
                        {
                            let _ = stream.shutdown(Shutdown::Both);
                            if let Some(h) = reader_handle {
                                let _ = h.join();
                            }
                            return;
                        }
                        frames_in_window += 1;
                        bytes_in_window += pkt.data.len() as u64;
                    }
                }
            }
            Ok(CaptureResult::Timeout) => {
                // Static screen: dynamic FPS stays cool with 0 traffic
            }
            Ok(CaptureResult::AccessLost) => {
                break;
            }
            Err(_) => break,
        }

        // Update live telemetry every 500ms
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

    let _ = stream.shutdown(Shutdown::Both);
    if let Some(h) = reader_handle {
        let _ = h.join();
    }
}
