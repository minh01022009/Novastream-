use std::ptr;

use windows::core::{Interface, GUID, VARIANT};
use windows::Win32::Media::MediaFoundation::{
    eAVEncH264VProfile_Main, ICodecAPI, IMFActivate, IMFMediaBuffer, IMFMediaEventGenerator,
    IMFSample, IMFTransform, MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, METransformHaveOutput,
    METransformNeedInput, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFStartup,
    MFTEnumEx, MFMediaType_Video, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFVideoInterlace_Progressive, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE,
    MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT, MFT_FRIENDLY_NAME_Attribute,
    MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO, MFSTARTUP_NOSOCKET,
    MF_EVENT_FLAG_NO_WAIT, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};

// Standard Windows CodecAPI GUIDs
const CODECAPI_AV_LOW_LATENCY_MODE: GUID = GUID::from_u128(0x9c27891a_ed7a_40e1_88e8_b22727a024ee);
const CODECAPI_AV_ENC_MPV_DEFAULT_B_PICTURE_COUNT: GUID =
    GUID::from_u128(0x8d390aac_dc5c_4200_b57f_814d04babab2);
const CODECAPI_AV_ENC_VIDEO_FORCE_KEY_FRAME: GUID =
    GUID::from_u128(0x398c1b98_8353_475a_9ef2_8f265d260345);
const CODECAPI_AV_ENC_COMMON_QUALITY_VS_SPEED: GUID =
    GUID::from_u128(0x98332df8_03cd_476b_89fa_3f9e442d1a07);
const CODECAPI_AV_ENC_COMMON_RATE_CONTROL_MODE: GUID =
    GUID::from_u128(0x1c0608e9_370c_4710_8a58_cb6181c42423);

pub struct EncodedPacket {
    pub data: Vec<u8>,
    pub is_keyframe: bool,
}

pub struct MfH264Encoder {
    mft: IMFTransform,
    event_gen: Option<IMFMediaEventGenerator>,
    codec_api: Option<ICodecAPI>,
    width: u32,
    height: u32,
    fps: u32,
    frame_index: u64,
    provides_samples: bool,
    is_async: bool,
    has_need_input: bool,
    nv12_scratch: Vec<u8>,
    pub encoder_name: String,
    #[allow(dead_code)]
    pub is_hardware: bool,
}

impl MfH264Encoder {
    pub fn new(
        width: u32,
        height: u32,
        fps: u32,
        bitrate_bps: u32,
        prefer_hardware: bool,
        low_latency: bool,
    ) -> Result<Self, String> {
        let enc_w = width & !1;
        let enc_h = height & !1;
        if enc_w < 16 || enc_h < 16 {
            return Err("Invalid encoder resolution".into());
        }

        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)
                .map_err(|e| format!("MFStartup failed: {e}"))?;

            // Build ordered candidate list: Hardware (NVIDIA NVENC first, then Intel QSV) -> Sync MFT fallback
            let mut candidates: Vec<(IMFTransform, bool, String)> = Vec::new();
            if prefer_hardware {
                candidates.extend(enumerate_h264_mfts(
                    MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
                    true,
                ));
            }
            candidates.extend(enumerate_h264_mfts(
                MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
                false,
            ));

            // Prefer NVIDIA NVENC over Intel QSV when both are present on Optimus laptops
            candidates.sort_by_key(|(_, is_hw, name)| {
                let lower = name.to_lowercase();
                if *is_hw && lower.contains("nvidia") {
                    0
                } else if *is_hw {
                    1
                } else {
                    2
                }
            });

            let mut last_err = String::from("No H.264 Media Foundation encoder available");
            for (mft, is_hw, raw_name) in candidates {
                match Self::init_with_mft(
                    mft,
                    is_hw,
                    raw_name,
                    enc_w,
                    enc_h,
                    fps,
                    bitrate_bps,
                    low_latency,
                ) {
                    Ok(enc) => return Ok(enc),
                    Err(e) => {
                        last_err = e;
                    }
                }
            }

            Err(last_err)
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn init_with_mft(
        mft: IMFTransform,
        is_hardware: bool,
        raw_name: String,
        enc_w: u32,
        enc_h: u32,
        fps: u32,
        bitrate_bps: u32,
        low_latency: bool,
    ) -> Result<Self, String> {
        let mut is_async = false;
        if let Ok(attrs) = mft.GetAttributes() {
            if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0 {
                is_async = true;
                let _ = attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1);
            }
        }

        // Configure output type (H.264) FIRST
        let out_type = MFCreateMediaType().map_err(|e| format!("MFCreateMediaType out: {e}"))?;
        out_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| format!("out major: {e}"))?;
        out_type
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
            .map_err(|e| format!("out subtype: {e}"))?;
        out_type
            .SetUINT32(&MF_MT_AVG_BITRATE, bitrate_bps)
            .map_err(|e| format!("out bitrate: {e}"))?;
        out_type
            .SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(enc_w, enc_h))
            .map_err(|e| format!("out frame size: {e}"))?;
        out_type
            .SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))
            .map_err(|e| format!("out frame rate: {e}"))?;
        out_type
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(|e| format!("out interlace: {e}"))?;
        let _ = out_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1));
        let _ = out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32);

        mft.SetOutputType(0, &out_type, 0)
            .map_err(|e| format!("{raw_name}: SetOutputType H.264 failed: {e}"))?;

        // Configure input type (NV12)
        let in_type = MFCreateMediaType().map_err(|e| format!("MFCreateMediaType in: {e}"))?;
        in_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| format!("in major: {e}"))?;
        in_type
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
            .map_err(|e| format!("in subtype: {e}"))?;
        in_type
            .SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(enc_w, enc_h))
            .map_err(|e| format!("in frame size: {e}"))?;
        in_type
            .SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))
            .map_err(|e| format!("in frame rate: {e}"))?;
        in_type
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(|e| format!("in interlace: {e}"))?;
        let _ = in_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1));

        mft.SetInputType(0, &in_type, 0)
            .map_err(|e| format!("{raw_name}: SetInputType NV12 failed: {e}"))?;

        // Low-latency, max speed & Zero B-frames tuning via ICodecAPI
        let codec_api: Option<ICodecAPI> = mft.cast().ok();
        if let Some(ref api) = codec_api {
            if low_latency {
                let v_true = VARIANT::from(true);
                let _ = api.SetValue(&CODECAPI_AV_LOW_LATENCY_MODE, &v_true);
                // Prioritize encoding speed over compression complexity (0 = fastest)
                let v_speed = VARIANT::from(0u32);
                let _ = api.SetValue(&CODECAPI_AV_ENC_COMMON_QUALITY_VS_SPEED, &v_speed);
                // Low-delay VBR rate control (3 = eAVEncCommonRateControlMode_LowDelayVBR)
                let v_rc = VARIANT::from(3u32);
                let _ = api.SetValue(&CODECAPI_AV_ENC_COMMON_RATE_CONTROL_MODE, &v_rc);
            }
            let v_zero = VARIANT::from(0u32);
            let _ = api.SetValue(&CODECAPI_AV_ENC_MPV_DEFAULT_B_PICTURE_COUNT, &v_zero);
        }

        let out_stream_info = mft
            .GetOutputStreamInfo(0)
            .map_err(|e| format!("GetOutputStreamInfo: {e}"))?;
        let provides_samples =
            (out_stream_info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32)) != 0;

        let event_gen: Option<IMFMediaEventGenerator> = if is_async {
            mft.cast().ok()
        } else {
            None
        };

        let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
        let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);

        let short_name = shorten_encoder_name(&raw_name, is_hardware);
        let nv12_len = (enc_w as usize * enc_h as usize * 3) / 2;
        Ok(Self {
            mft,
            event_gen,
            codec_api,
            width: enc_w,
            height: enc_h,
            fps,
            frame_index: 0,
            provides_samples,
            is_async,
            has_need_input: false,
            nv12_scratch: vec![0u8; nv12_len],
            encoder_name: short_name,
            is_hardware,
        })
    }

    pub fn force_keyframe(&self) {
        if let Some(ref api) = self.codec_api {
            unsafe {
                let v_one = VARIANT::from(1u32);
                let _ = api.SetValue(&CODECAPI_AV_ENC_VIDEO_FORCE_KEY_FRAME, &v_one);
            }
        }
    }

    pub fn encode_bgra(
        &mut self,
        bgra: &[u8],
        src_stride: u32,
    ) -> Result<Vec<EncodedPacket>, String> {
        bgra_to_nv12(
            bgra,
            src_stride as usize,
            self.width as usize,
            self.height as usize,
            &mut self.nv12_scratch,
        );

        unsafe {
            let mut packets = Vec::new();

            // Async hardware MFTs require waiting for METransformNeedInput before ProcessInput
            if self.is_async {
                if !self.has_need_input {
                    if let Some(ref eg) = self.event_gen {
                        loop {
                            let ev = eg
                                .GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))
                                .map_err(|e| format!("Async MFT GetEvent failed: {e}"))?;
                            let ev_type = ev
                                .GetType()
                                .map_err(|e| format!("Async MFT GetType failed: {e}"))?;
                            if ev_type == METransformNeedInput.0 as u32 {
                                break;
                            } else if ev_type == METransformHaveOutput.0 as u32 {
                                self.pull_one_output(&mut packets)?;
                            }
                        }
                    }
                }
                self.has_need_input = false;
            }

            let sample: IMFSample =
                MFCreateSample().map_err(|e| format!("MFCreateSample: {e}"))?;
            let buffer: IMFMediaBuffer = MFCreateMemoryBuffer(self.nv12_scratch.len() as u32)
                .map_err(|e| format!("MFCreateMemoryBuffer: {e}"))?;

            let mut dst_ptr = ptr::null_mut();
            buffer
                .Lock(&mut dst_ptr, None, None)
                .map_err(|e| format!("buffer.Lock: {e}"))?;
            ptr::copy_nonoverlapping(
                self.nv12_scratch.as_ptr(),
                dst_ptr,
                self.nv12_scratch.len(),
            );
            buffer.Unlock().map_err(|e| format!("buffer.Unlock: {e}"))?;
            buffer
                .SetCurrentLength(self.nv12_scratch.len() as u32)
                .map_err(|e| format!("SetCurrentLength: {e}"))?;
            sample
                .AddBuffer(&buffer)
                .map_err(|e| format!("AddBuffer: {e}"))?;

            let duration_100ns = 10_000_000i64 / self.fps.max(1) as i64;
            let pts_100ns = self.frame_index as i64 * duration_100ns;
            let _ = sample.SetSampleTime(pts_100ns);
            let _ = sample.SetSampleDuration(duration_100ns);
            self.frame_index += 1;

            self.mft
                .ProcessInput(0, &sample, 0)
                .map_err(|e| format!("ProcessInput failed: {e}"))?;

            if self.is_async {
                // Wait for immediate output (zero B-frames) so static frames never stay stuck in GPU queue
                if let Some(ref eg) = self.event_gen {
                    loop {
                        match eg.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)) {
                            Ok(ev) => {
                                let ev_type = ev.GetType().unwrap_or(0);
                                if ev_type == METransformHaveOutput.0 as u32 {
                                    self.pull_one_output(&mut packets)?;
                                    // Drain any extra queued outputs non-blockingly then return
                                    while let Ok(next_ev) = eg.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                                        let nt = next_ev.GetType().unwrap_or(0);
                                        if nt == METransformHaveOutput.0 as u32 {
                                            self.pull_one_output(&mut packets)?;
                                        } else if nt == METransformNeedInput.0 as u32 {
                                            self.has_need_input = true;
                                            break;
                                        }
                                    }
                                    break;
                                } else if ev_type == METransformNeedInput.0 as u32 {
                                    self.has_need_input = true;
                                    break;
                                }
                            }
                            Err(_) => break,
                        }
                    }
                }
            } else {
                loop {
                    if !self.pull_one_output(&mut packets)? {
                        break;
                    }
                }
            }

            Ok(packets)
        }
    }

    unsafe fn pull_one_output(&self, packets: &mut Vec<EncodedPacket>) -> Result<bool, String> {
        let mut out_sample: Option<IMFSample> = None;
        if !self.provides_samples {
            let s = MFCreateSample().map_err(|e| format!("out MFCreateSample: {e}"))?;
            let out_info = self
                .mft
                .GetOutputStreamInfo(0)
                .map_err(|e| format!("GetOutputStreamInfo: {e}"))?;
            let alloc_size = out_info.cbSize.max(512 * 1024);
            let b = MFCreateMemoryBuffer(alloc_size)
                .map_err(|e| format!("out MFCreateMemoryBuffer: {e}"))?;
            s.AddBuffer(&b).map_err(|e| format!("out AddBuffer: {e}"))?;
            out_sample = Some(s);
        }

        let mut out_bufs = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: std::mem::ManuallyDrop::new(out_sample),
            dwStatus: 0,
            pEvents: std::mem::ManuallyDrop::new(None),
        }];

        let mut status = 0u32;
        let res = self.mft.ProcessOutput(0, &mut out_bufs, &mut status);

        let sample_opt = std::mem::ManuallyDrop::take(&mut out_bufs[0].pSample);
        let _events_opt = std::mem::ManuallyDrop::take(&mut out_bufs[0].pEvents);

        match res {
            Ok(()) => {
                if let Some(s) = sample_opt {
                    if let Ok(contiguous) = s.ConvertToContiguousBuffer() {
                        let mut data_ptr = ptr::null_mut();
                        let mut cur_len = 0u32;
                        if contiguous
                            .Lock(&mut data_ptr, None, Some(&mut cur_len))
                            .is_ok()
                        {
                            let bytes =
                                std::slice::from_raw_parts(data_ptr, cur_len as usize).to_vec();
                            let _ = contiguous.Unlock();
                            if !bytes.is_empty() {
                                let is_keyframe = contains_h264_idr_or_sps(&bytes);
                                packets.push(EncodedPacket {
                                    data: bytes,
                                    is_keyframe,
                                });
                            }
                        }
                    }
                }
                Ok(true)
            }
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(false),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                if let Ok(new_type) = self.mft.GetOutputAvailableType(0, 0) {
                    let _ = self.mft.SetOutputType(0, &new_type, 0);
                }
                Ok(true)
            }
            Err(e) => Err(format!("ProcessOutput failed: {e}")),
        }
    }
}

impl Drop for MfH264Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        }
    }
}

unsafe fn enumerate_h264_mfts(
    flags: windows::Win32::Media::MediaFoundation::MFT_ENUM_FLAG,
    is_hw: bool,
) -> Vec<(IMFTransform, bool, String)> {
    let out_info = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };

    let mut activates_ptr: *mut Option<IMFActivate> = ptr::null_mut();
    let mut count = 0u32;

    if MFTEnumEx(
        MFT_CATEGORY_VIDEO_ENCODER,
        flags,
        None,
        Some(&out_info),
        &mut activates_ptr,
        &mut count,
    )
    .is_err()
        || count == 0
        || activates_ptr.is_null()
    {
        return Vec::new();
    }

    let slice = std::slice::from_raw_parts(activates_ptr, count as usize);
    let mut results = Vec::new();

    for act_opt in slice {
        if let Some(act) = act_opt {
            let friendly = get_friendly_name(act).unwrap_or_else(|| {
                if is_hw {
                    "HW H.264 MFT".into()
                } else {
                    "Microsoft H.264 MFT".into()
                }
            });
            if let Ok(mft) = act.ActivateObject::<IMFTransform>() {
                results.push((mft, is_hw, friendly));
            }
        }
    }

    for i in 0..count as usize {
        ptr::drop_in_place(activates_ptr.add(i));
    }
    CoTaskMemFree(Some(activates_ptr as *const _));

    results
}

unsafe fn get_friendly_name(act: &IMFActivate) -> Option<String> {
    let len = act.GetStringLength(&MFT_FRIENDLY_NAME_Attribute).ok()?;
    let mut buf = vec![0u16; (len + 1) as usize];
    act.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut buf, None)
        .ok()?;
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

fn shorten_encoder_name(raw: &str, is_hw: bool) -> String {
    let lower = raw.to_lowercase();
    if lower.contains("nvidia") {
        "NVENC H.264".into()
    } else if lower.contains("intel") || lower.contains("quick sync") {
        "QuickSync H.264".into()
    } else if lower.contains("amd") {
        "AMD AMF H.264".into()
    } else if is_hw {
        "HW H.264".into()
    } else {
        "Windows H.264".into()
    }
}

#[inline]
fn pack_u64(high: u32, low: u32) -> u64 {
    ((high as u64) << 32) | (low as u64)
}

/// Multi-core parallel BT.601 BGRA -> NV12 conversion (~1ms for 1080p on 6-core CPU).
fn bgra_to_nv12(bgra: &[u8], src_stride: usize, width: usize, height: usize, nv12: &mut [u8]) {
    let y_plane_len = width * height;
    let (y_plane, uv_plane) = nv12.split_at_mut(y_plane_len);

    // Divide image into 4 even-height horizontal strips processed in parallel
    let num_strips = 4usize.min((height / 2).max(1));
    let rows_per_strip = ((height / 2 + num_strips - 1) / num_strips) * 2;

    std::thread::scope(|scope| {
        let mut y_rem = y_plane;
        let mut uv_rem = uv_plane;

        for strip_idx in 0..num_strips {
            let row_start = strip_idx * rows_per_strip;
            if row_start >= height {
                break;
            }
            let row_end = (row_start + rows_per_strip).min(height);
            let strip_rows = row_end - row_start;

            let (y_chunk, y_next) = y_rem.split_at_mut(strip_rows * width);
            let (uv_chunk, uv_next) = uv_rem.split_at_mut((strip_rows / 2) * width);
            y_rem = y_next;
            uv_rem = uv_next;

            scope.spawn(move || {
                for local_row in (0..strip_rows).step_by(2) {
                    let r0 = row_start + local_row;
                    let r1 = r0 + 1;
                    let src0 = &bgra[r0 * src_stride..r0 * src_stride + width * 4];
                    let src1 = &bgra[r1 * src_stride..r1 * src_stride + width * 4];
                    let (y0_out, y1_out) =
                        y_chunk[local_row * width..(local_row + 2) * width].split_at_mut(width);
                    let uv_out =
                        &mut uv_chunk[(local_row / 2) * width..(local_row / 2 + 1) * width];

                    for col in (0..width).step_by(2) {
                        let i0 = col * 4;
                        let i1 = i0 + 4;

                        let b00 = src0[i0] as i32;
                        let g00 = src0[i0 + 1] as i32;
                        let r00 = src0[i0 + 2] as i32;

                        let b01 = src0[i1] as i32;
                        let g01 = src0[i1 + 1] as i32;
                        let r01 = src0[i1 + 2] as i32;

                        let b10 = src1[i0] as i32;
                        let g10 = src1[i0 + 1] as i32;
                        let r10 = src1[i0 + 2] as i32;

                        let b11 = src1[i1] as i32;
                        let g11 = src1[i1 + 1] as i32;
                        let r11 = src1[i1 + 2] as i32;

                        y0_out[col] = (((66 * r00 + 129 * g00 + 25 * b00 + 128) >> 8) + 16) as u8;
                        y0_out[col + 1] =
                            (((66 * r01 + 129 * g01 + 25 * b01 + 128) >> 8) + 16) as u8;
                        y1_out[col] = (((66 * r10 + 129 * g10 + 25 * b10 + 128) >> 8) + 16) as u8;
                        y1_out[col + 1] =
                            (((66 * r11 + 129 * g11 + 25 * b11 + 128) >> 8) + 16) as u8;

                        // Average 2x2 chroma for sharp, artifact-free text
                        let ra = (r00 + r01 + r10 + r11) >> 2;
                        let ga = (g00 + g01 + g10 + g11) >> 2;
                        let ba = (b00 + b01 + b10 + b11) >> 2;
                        uv_out[col] = (((-38 * ra - 74 * ga + 112 * ba + 128) >> 8) + 128) as u8;
                        uv_out[col + 1] =
                            (((112 * ra - 94 * ga - 18 * ba + 128) >> 8) + 128) as u8;
                    }
                }
            });
        }
    });
}

fn contains_h264_idr_or_sps(annex_b: &[u8]) -> bool {
    let mut i = 0;
    while i + 4 < annex_b.len() {
        if annex_b[i] == 0 && annex_b[i + 1] == 0 {
            let (sc_len, nal_idx) = if annex_b[i + 2] == 1 {
                (3, i + 3)
            } else if annex_b[i + 2] == 0 && annex_b[i + 3] == 1 {
                (4, i + 4)
            } else {
                i += 1;
                continue;
            };
            if nal_idx < annex_b.len() {
                let nal_type = annex_b[nal_idx] & 0x1F;
                if nal_type == 5 || nal_type == 7 {
                    return true;
                }
            }
            i += sc_len;
        } else {
            i += 1;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn test_real_hardware_h264_encode() {
        let w = 1280u32;
        let h = 720u32;
        let mut enc = MfH264Encoder::new(w, h, 60, 15_000_000, true, true)
            .expect("Encoder init failed");
        println!(
            "Activated encoder: {} (hw={}, async={})",
            enc.encoder_name, enc.is_hardware, enc.is_async
        );
        enc.force_keyframe();

        let stride = w * 4;
        let mut frame = vec![0u8; (stride * h) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let idx = y * stride as usize + x * 4;
                frame[idx] = (x & 0xFF) as u8;
                frame[idx + 1] = (y & 0xFF) as u8;
                frame[idx + 2] = 180;
                frame[idx + 3] = 255;
            }
        }

        let mut total_bytes = 0usize;
        let mut keyframes = 0usize;
        let t0 = Instant::now();
        for i in 0..10 {
            frame[0] = (i * 20) as u8;
            let pkts = enc.encode_bgra(&frame, stride).expect("encode_bgra failed");
            for p in pkts {
                total_bytes += p.data.len();
                if p.is_keyframe {
                    keyframes += 1;
                }
            }
        }
        let elapsed = t0.elapsed();
        println!(
            "Encoded 10 frames (720p) in {:?} ({:.2} ms/frame), total {} bytes, keyframes={}",
            elapsed,
            elapsed.as_secs_f64() * 1000.0 / 10.0,
            total_bytes,
            keyframes
        );
        assert!(total_bytes > 0, "Expected non-empty H.264 bitstream");
        assert!(keyframes >= 1, "Expected at least one SPS/IDR keyframe");
    }
}
