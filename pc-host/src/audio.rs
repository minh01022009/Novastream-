use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

// KSDATAFORMAT_SUBTYPE_IEEE_FLOAT = {00000003-0000-0010-8000-00aa00389b71}
const SUBTYPE_IEEE_FLOAT_DATA1: u32 = 0x00000003;

pub struct AudioChunk {
    pub pcm_i16_le: Vec<u8>,
}

pub struct AudioFormatInfo {
    pub sample_rate: u32,
    pub channels: u8,
}

/// Captures Windows system audio via WASAPI Loopback (zero virtual driver required)
/// and emits low-latency 16-bit Stereo PCM chunks (~10ms each) for USB streaming.
pub fn spawn_wasapi_loopback(
    running: Arc<AtomicBool>,
    enabled: Arc<AtomicBool>,
    tx: SyncSender<AudioChunk>,
) -> Option<(AudioFormatInfo, thread::JoinHandle<()>)> {
    let (fmt_tx, fmt_rx) = std::sync::mpsc::sync_channel::<Option<AudioFormatInfo>>(1);

    let handle = thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

            let enumerator: IMMDeviceEnumerator =
                match CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) {
                    Ok(e) => e,
                    Err(_) => {
                        let _ = fmt_tx.send(None);
                        return;
                    }
                };

            let device = match enumerator.GetDefaultAudioEndpoint(eRender, eConsole) {
                Ok(d) => d,
                Err(_) => {
                    let _ = fmt_tx.send(None);
                    return;
                }
            };

            let audio_client: IAudioClient = match device.Activate(CLSCTX_ALL, None) {
                Ok(c) => c,
                Err(_) => {
                    let _ = fmt_tx.send(None);
                    return;
                }
            };

            let mix_fmt_ptr = match audio_client.GetMixFormat() {
                Ok(p) => p,
                Err(_) => {
                    let _ = fmt_tx.send(None);
                    return;
                }
            };

            let fmt = *mix_fmt_ptr;
            let sample_rate = fmt.nSamplesPerSec;
            let src_channels = fmt.nChannels.max(1) as usize;
            let bits = fmt.wBitsPerSample;
            let is_float = if fmt.wFormatTag == WAVE_FORMAT_IEEE_FLOAT {
                true
            } else if fmt.wFormatTag == WAVE_FORMAT_EXTENSIBLE {
                let ext = &*(mix_fmt_ptr as *const WAVEFORMATEXTENSIBLE);
                let sub = ext.SubFormat;
                sub.data1 == SUBTYPE_IEEE_FLOAT_DATA1
            } else {
                false
            };

            // 20ms shared-mode loopback buffer for low latency without underruns
            let buffer_duration_100ns = 200_000i64;
            let init_res = audio_client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                buffer_duration_100ns,
                0,
                mix_fmt_ptr as *const WAVEFORMATEX,
                None,
            );
            CoTaskMemFree(Some(mix_fmt_ptr as *const _));

            if init_res.is_err() {
                let _ = fmt_tx.send(None);
                return;
            }

            let capture_client: IAudioCaptureClient = match audio_client.GetService() {
                Ok(c) => c,
                Err(_) => {
                    let _ = fmt_tx.send(None);
                    return;
                }
            };

            if audio_client.Start().is_err() {
                let _ = fmt_tx.send(None);
                return;
            }

            let _ = fmt_tx.send(Some(AudioFormatInfo {
                sample_rate,
                channels: 2,
            }));

            let mut out_pcm: Vec<u8> = Vec::with_capacity(4096);

            while running.load(Ordering::Relaxed) {
                let mut pkt_frames = capture_client.GetNextPacketSize().unwrap_or(0);
                if pkt_frames == 0 {
                    thread::sleep(Duration::from_millis(4));
                    continue;
                }

                while pkt_frames > 0 && running.load(Ordering::Relaxed) {
                    let mut data_ptr = std::ptr::null_mut();
                    let mut num_frames = 0u32;
                    let mut flags = 0u32;

                    if capture_client
                        .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                        .is_err()
                    {
                        break;
                    }

                    let send_now = enabled.load(Ordering::Relaxed) && num_frames > 0;
                    if send_now {
                        let is_silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
                        out_pcm.clear();
                        out_pcm.reserve(num_frames as usize * 4);

                        if is_silent || data_ptr.is_null() {
                            // Do not spam silent packets over USB when PC has no sound playing
                        } else if is_float && bits == 32 {
                            let samples = std::slice::from_raw_parts(
                                data_ptr as *const f32,
                                num_frames as usize * src_channels,
                            );
                            let mut non_zero = false;
                            for f in 0..num_frames as usize {
                                let base = f * src_channels;
                                let l = samples[base].clamp(-1.0, 1.0);
                                let r = if src_channels >= 2 {
                                    samples[base + 1].clamp(-1.0, 1.0)
                                } else {
                                    l
                                };
                                let li = (l * 32767.0) as i16;
                                let ri = (r * 32767.0) as i16;
                                if li != 0 || ri != 0 {
                                    non_zero = true;
                                }
                                out_pcm.extend_from_slice(&li.to_le_bytes());
                                out_pcm.extend_from_slice(&ri.to_le_bytes());
                            }
                            if non_zero {
                                let _ = tx.try_send(AudioChunk {
                                    pcm_i16_le: out_pcm.clone(),
                                });
                            }
                        } else if fmt.wFormatTag == WAVE_FORMAT_PCM && bits == 16 {
                            let samples = std::slice::from_raw_parts(
                                data_ptr as *const i16,
                                num_frames as usize * src_channels,
                            );
                            for f in 0..num_frames as usize {
                                let base = f * src_channels;
                                let li = samples[base];
                                let ri = if src_channels >= 2 {
                                    samples[base + 1]
                                } else {
                                    li
                                };
                                out_pcm.extend_from_slice(&li.to_le_bytes());
                                out_pcm.extend_from_slice(&ri.to_le_bytes());
                            }
                            if !out_pcm.is_empty() {
                                let _ = tx.try_send(AudioChunk {
                                    pcm_i16_le: out_pcm.clone(),
                                });
                            }
                        }
                    }

                    let _ = capture_client.ReleaseBuffer(num_frames);
                    pkt_frames = capture_client.GetNextPacketSize().unwrap_or(0);
                }
            }

            let _ = audio_client.Stop();
        }
    });

    match fmt_rx.recv_timeout(Duration::from_secs(2)) {
        Ok(Some(info)) => Some((info, handle)),
        _ => None,
    }
}
