//! Shared binary wire protocol between Windows PC Host and iPhone Client over USB TCP.
//!
//! Frame layout (Big-Endian):
//!   [0..2]   Magic: 0x4E 0x53 ("NS")
//!   [2]      PacketType (u8)
//!   [3]      Flags (u8) - bit 0: keyframe (for VideoFrame)
//!   [4..8]   Payload length in bytes (u32 BE)
//!   [8..16]  Timestamp in microseconds (u64 BE)
//!   [16..]   Payload bytes

pub const MAGIC: [u8; 2] = [0x4E, 0x53];
pub const HEADER_SIZE: usize = 16;
pub const DEFAULT_PORT: u16 = 9840;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketType {
    /// PC -> iPhone: H.264 Annex-B frame (may contain SPS/PPS + IDR or P-slice)
    VideoFrame = 0x01,
    /// PC -> iPhone: Stream metadata (width u16, height u16, fps u16, codec u8)
    StreamConfig = 0x02,
    /// Bidirectional: Keepalive / latency ping
    Ping = 0x03,
    Pong = 0x04,
    /// PC -> iPhone: Low-latency PCM Int16 LE audio chunk (~10ms)
    AudioFrame = 0x05,
    /// PC -> iPhone: Audio format metadata (sample_rate u32 BE, channels u8, bits u8)
    AudioConfig = 0x06,
    /// iPhone -> PC: Normalized touch/mouse input event
    InputEvent = 0x10,
    /// iPhone -> PC: Request an immediate IDR keyframe
    RequestKeyframe = 0x11,
}

impl PacketType {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0x01 => Some(Self::VideoFrame),
            0x02 => Some(Self::StreamConfig),
            0x03 => Some(Self::Ping),
            0x04 => Some(Self::Pong),
            0x05 => Some(Self::AudioFrame),
            0x06 => Some(Self::AudioConfig),
            0x10 => Some(Self::InputEvent),
            0x11 => Some(Self::RequestKeyframe),
            _ => None,
        }
    }
}

pub const FLAG_KEYFRAME: u8 = 0x01;

#[derive(Debug, Clone, Copy)]
pub struct PacketHeader {
    pub packet_type: PacketType,
    pub flags: u8,
    pub payload_len: u32,
    pub timestamp_us: u64,
}

impl PacketHeader {
    pub fn encode(&self) -> [u8; HEADER_SIZE] {
        let mut buf = [0u8; HEADER_SIZE];
        buf[0..2].copy_from_slice(&MAGIC);
        buf[2] = self.packet_type as u8;
        buf[3] = self.flags;
        buf[4..8].copy_from_slice(&self.payload_len.to_be_bytes());
        buf[8..16].copy_from_slice(&self.timestamp_us.to_be_bytes());
        buf
    }

    pub fn decode(buf: &[u8; HEADER_SIZE]) -> Option<Self> {
        if buf[0..2] != MAGIC {
            return None;
        }
        let packet_type = PacketType::from_u8(buf[2])?;
        let flags = buf[3];
        let payload_len = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
        let timestamp_us = u64::from_be_bytes([
            buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
        ]);
        Some(Self {
            packet_type,
            flags,
            payload_len,
            timestamp_us,
        })
    }
}

/// Input action codes sent from iPhone -> PC
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputAction {
    Move = 0x01,
    LeftDown = 0x02,
    LeftUp = 0x03,
    RightClick = 0x04,
    Scroll = 0x05,
}

impl InputAction {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0x01 => Some(Self::Move),
            0x02 => Some(Self::LeftDown),
            0x03 => Some(Self::LeftUp),
            0x04 => Some(Self::RightClick),
            0x05 => Some(Self::Scroll),
            _ => None,
        }
    }
}

/// 17-byte InputEvent payload:
///   [0]      action (u8)
///   [1..5]   x_norm (f32 BE, 0.0..1.0)
///   [5..9]   y_norm (f32 BE, 0.0..1.0)
///   [9..13]  delta_x (f32 BE)
///   [13..17] delta_y (f32 BE)
#[derive(Debug, Clone, Copy)]
pub struct TouchInputPacket {
    pub action: InputAction,
    pub x_norm: f32,
    pub y_norm: f32,
    pub delta_x: f32,
    pub delta_y: f32,
}

impl TouchInputPacket {
    pub const SIZE: usize = 17;

    pub fn decode(buf: &[u8]) -> Option<Self> {
        if buf.len() < Self::SIZE {
            return None;
        }
        let action = InputAction::from_u8(buf[0])?;
        let x_norm = f32::from_be_bytes([buf[1], buf[2], buf[3], buf[4]]);
        let y_norm = f32::from_be_bytes([buf[5], buf[6], buf[7], buf[8]]);
        let delta_x = f32::from_be_bytes([buf[9], buf[10], buf[11], buf[12]]);
        let delta_y = f32::from_be_bytes([buf[13], buf[14], buf[15], buf[16]]);
        Some(Self {
            action,
            x_norm,
            y_norm,
            delta_x,
            delta_y,
        })
    }
}

pub fn encode_stream_config(width: u16, height: u16, fps: u16) -> [u8; 7] {
    let mut buf = [0u8; 7];
    buf[0..2].copy_from_slice(&width.to_be_bytes());
    buf[2..4].copy_from_slice(&height.to_be_bytes());
    buf[4..6].copy_from_slice(&fps.to_be_bytes());
    buf[6] = 1; // Codec 1 = H.264 Annex-B
    buf
}

pub fn encode_audio_config(sample_rate: u32, channels: u8, bits_per_sample: u8) -> [u8; 6] {
    let mut buf = [0u8; 6];
    buf[0..4].copy_from_slice(&sample_rate.to_be_bytes());
    buf[4] = channels;
    buf[5] = bits_per_sample;
    buf
}
