use windows::core::Interface;
use windows::Win32::Devices::Display::{
    SetDisplayConfig, SDC_APPLY, SDC_TOPOLOGY_CLONE, SDC_TOPOLOGY_EXTEND, SDC_TOPOLOGY_EXTERNAL,
    SDC_TOPOLOGY_INTERNAL,
};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
    DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_NOT_FOUND, DXGI_ERROR_WAIT_TIMEOUT,
    DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayTopology {
    /// Only one desktop screen is active (PC Only or Second Screen Only)
    Single,
    /// Multiple outputs share the exact same desktop origin (Win+P Duplicate / Clone)
    Duplicate,
    /// Multiple independent desktop regions (Win+P Extend)
    Extend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsDisplayMode {
    PcOnly,
    Duplicate,
    Extend,
    SecondOnly,
}

impl WindowsDisplayMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::PcOnly => "PC",
            Self::Duplicate => "Dup",
            Self::Extend => "Ext",
            Self::SecondOnly => "2nd",
        }
    }
}

/// Apply Windows Win+P display topology directly via SetDisplayConfig.
pub fn apply_windows_display_mode(mode: WindowsDisplayMode) -> Result<(), String> {
    let flag = match mode {
        WindowsDisplayMode::PcOnly => SDC_TOPOLOGY_INTERNAL,
        WindowsDisplayMode::Duplicate => SDC_TOPOLOGY_CLONE,
        WindowsDisplayMode::Extend => SDC_TOPOLOGY_EXTEND,
        WindowsDisplayMode::SecondOnly => SDC_TOPOLOGY_EXTERNAL,
    };
    unsafe {
        let ret = SetDisplayConfig(None, None, flag | SDC_APPLY);
        if ret == 0 {
            Ok(())
        } else {
            Err(format!("SetDisplayConfig returned {ret}"))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayRect {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayInfo {
    pub id: usize,
    pub adapter_index: u32,
    pub output_index: u32,
    pub name: String,
    pub adapter_name: String,
    pub rect: DisplayRect,
    pub is_primary: bool,
    #[allow(dead_code)]
    pub is_virtual_hint: bool,
}

impl DisplayInfo {
    pub fn short_label(&self) -> String {
        let tag = if self.is_primary { "Primary" } else { "Ext" };
        format!(
            "Display {} · {}×{} ({})",
            self.id + 1,
            self.rect.width,
            self.rect.height,
            tag
        )
    }
}

/// Fingerprint of the current active display layout (changes immediately on any Win+P switch).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplaySnapshot {
    pub topology: DisplayTopology,
    pub displays: Vec<DisplayInfo>,
    pub signature: Vec<(String, i32, i32, u32, u32)>,
}

/// Enumerate all attached displays across every GPU adapter, deduplicating Clone/Duplicate outputs
/// so Duplicate mode always captures the working primary GPU output without black-screen errors.
pub fn snapshot_displays() -> DisplaySnapshot {
    let mut raw_list: Vec<DisplayInfo> = Vec::new();
    unsafe {
        let factory: IDXGIFactory1 = match CreateDXGIFactory1() {
            Ok(f) => f,
            Err(_) => {
                return DisplaySnapshot {
                    topology: DisplayTopology::Single,
                    displays: Vec::new(),
                    signature: Vec::new(),
                }
            }
        };

        let mut adapter_idx = 0u32;
        loop {
            let adapter: IDXGIAdapter1 = match factory.EnumAdapters1(adapter_idx) {
                Ok(a) => a,
                Err(_) => break,
            };
            let adapter_desc = adapter.GetDesc1().ok();
            let adapter_name = adapter_desc
                .map(|d| utf16_slice_to_string(&d.Description))
                .unwrap_or_else(|| format!("GPU {}", adapter_idx));

            let mut output_idx = 0u32;
            loop {
                let output = match adapter.EnumOutputs(output_idx) {
                    Ok(o) => o,
                    Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(_) => break,
                };
                if let Ok(desc) = output.GetDesc() {
                    if desc.AttachedToDesktop.as_bool() {
                        let r = desc.DesktopCoordinates;
                        let width = (r.right - r.left).max(1) as u32;
                        let height = (r.bottom - r.top).max(1) as u32;
                        let is_primary = r.left == 0 && r.top == 0;
                        let name = utf16_slice_to_string(&desc.DeviceName);
                        let lower_adapter = adapter_name.to_lowercase();
                        // On Optimus laptops with Virtual Display Driver, virtual monitor typically attaches to non-Intel or higher DISPLAY number
                        let is_virtual_hint = lower_adapter.contains("virtual")
                            || lower_adapter.contains("indirect")
                            || !is_primary;

                        raw_list.push(DisplayInfo {
                            id: raw_list.len(),
                            adapter_index: adapter_idx,
                            output_index: output_idx,
                            name,
                            adapter_name: adapter_name.clone(),
                            rect: DisplayRect {
                                left: r.left,
                                top: r.top,
                                width,
                                height,
                            },
                            is_primary,
                            is_virtual_hint,
                        });
                    }
                }
                output_idx += 1;
            }
            adapter_idx += 1;
        }
    }

    // Build exact raw signature BEFORE deduplicating so switching PC Only <-> Duplicate is still detected!
    let signature: Vec<(String, i32, i32, u32, u32)> = raw_list
        .iter()
        .map(|d| {
            (
                d.name.clone(),
                d.rect.left,
                d.rect.top,
                d.rect.width,
                d.rect.height,
            )
        })
        .collect();

    // Detect Duplicate (Clone) mode: >=2 outputs sharing the exact same origin (left, top)
    let mut unique_rects: Vec<DisplayInfo> = Vec::new();
    let mut has_clone_overlap = false;
    for d in raw_list {
        if let Some(existing) = unique_rects
            .iter()
            .find(|e| e.rect.left == d.rect.left && e.rect.top == d.rect.top)
        {
            let _ = existing;
            has_clone_overlap = true;
        } else {
            unique_rects.push(d);
        }
    }

    // Re-index cleanly 0..N
    for (i, d) in unique_rects.iter_mut().enumerate() {
        d.id = i;
    }

    let topology = if unique_rects.len() >= 2 {
        DisplayTopology::Extend
    } else if has_clone_overlap {
        DisplayTopology::Duplicate
    } else {
        DisplayTopology::Single
    };

    DisplaySnapshot {
        topology,
        displays: unique_rects,
        signature,
    }
}

pub fn enumerate_displays() -> Vec<DisplayInfo> {
    snapshot_displays().displays
}

fn utf16_slice_to_string(slice: &[u16]) -> String {
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..end])
}

pub enum CaptureResult {
    /// New or cursor-updated frame is ready in `DxgiCapturer::frame_bgra()`.
    FrameReady { stride: u32 },
    Timeout,
    AccessLost,
}

struct CursorBackup {
    x: i32,
    y: i32,
    w: usize,
    h: usize,
    pixels: Vec<u8>,
}

pub struct DxgiCapturer {
    _device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    staging: ID3D11Texture2D,
    desktop_bgra: Vec<u8>,
    last_stride: u32,
    cursor_backup: Option<CursorBackup>,
    cursor_visible: bool,
    cursor_x: i32,
    cursor_y: i32,
    cursor_shape: Vec<u8>,
    cursor_info: DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    pub width: u32,
    pub height: u32,
    #[allow(dead_code)]
    pub rect: DisplayRect,
}

unsafe fn create_staging_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
) -> Result<ID3D11Texture2D, String> {
    let staging_desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };

    let mut staging = None;
    device
        .CreateTexture2D(&staging_desc, None, Some(&mut staging))
        .map_err(|e| format!("CreateTexture2D staging failed: {e}"))?;
    staging.ok_or_else(|| "Missing staging texture".into())
}

impl DxgiCapturer {
    pub fn new(display: &DisplayInfo) -> Result<Self, String> {
        unsafe {
            let factory: IDXGIFactory1 =
                CreateDXGIFactory1().map_err(|e| format!("CreateDXGIFactory1 failed: {e}"))?;
            let adapter = factory
                .EnumAdapters1(display.adapter_index)
                .map_err(|e| format!("EnumAdapters1 failed: {e}"))?;
            let output = adapter
                .EnumOutputs(display.output_index)
                .map_err(|e| format!("EnumOutputs failed: {e}"))?;
            let output1: IDXGIOutput1 = output
                .cast()
                .map_err(|e| format!("Cast IDXGIOutput1 failed: {e}"))?;

            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(|e| format!("D3D11CreateDevice failed: {e}"))?;

            let device = device.ok_or("Missing D3D11Device")?;
            let context = context.ok_or("Missing D3D11DeviceContext")?;

            let duplication = output1
                .DuplicateOutput(&device)
                .map_err(|e| format!("DuplicateOutput failed: {e}"))?;

            // CRITICAL: Use actual GPU duplication ModeDesc dimensions, NOT scaled DesktopCoordinates!
            // Prevents silent CopyResource black-screen failures when DPI scaling differs (e.g. 125% vs 100%).
            let dup_desc = duplication.GetDesc();
            let width = if dup_desc.ModeDesc.Width > 0 {
                dup_desc.ModeDesc.Width
            } else {
                display.rect.width
            };
            let height = if dup_desc.ModeDesc.Height > 0 {
                dup_desc.ModeDesc.Height
            } else {
                display.rect.height
            };

            let staging = create_staging_texture(&device, width, height, DXGI_FORMAT_B8G8R8A8_UNORM)?;

            Ok(Self {
                _device: device,
                context,
                duplication,
                staging,
                desktop_bgra: Vec::new(),
                last_stride: width * 4,
                cursor_backup: None,
                cursor_visible: false,
                cursor_x: 0,
                cursor_y: 0,
                cursor_shape: Vec::new(),
                cursor_info: DXGI_OUTDUPL_POINTER_SHAPE_INFO::default(),
                width,
                height,
                rect: display.rect,
            })
        }
    }

    pub fn frame_bgra(&self) -> &[u8] {
        &self.desktop_bgra
    }

    pub fn capture_frame(&mut self, timeout_ms: u32) -> Result<CaptureResult, String> {
        unsafe {
            let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;

            match self
                .duplication
                .AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource)
            {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(CaptureResult::Timeout),
                Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => {
                    return Ok(CaptureResult::AccessLost)
                }
                Err(e) => return Err(format!("AcquireNextFrame error: {e}")),
            }

            let tex_result = (|| -> Result<CaptureResult, String> {
                // 1. Update hardware cursor visibility & position
                if frame_info.LastMouseUpdateTime != 0 {
                    self.cursor_visible = frame_info.PointerPosition.Visible.as_bool();
                    self.cursor_x = frame_info.PointerPosition.Position.x;
                    self.cursor_y = frame_info.PointerPosition.Position.y;
                }

                // 2. Fetch updated cursor bitmap when shape changes
                if frame_info.PointerShapeBufferSize > 0 {
                    let needed = frame_info.PointerShapeBufferSize as usize;
                    if self.cursor_shape.len() < needed {
                        self.cursor_shape.resize(needed, 0);
                    }
                    let mut req_size = 0u32;
                    let mut shape_info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
                    if self
                        .duplication
                        .GetFramePointerShape(
                            frame_info.PointerShapeBufferSize,
                            self.cursor_shape.as_mut_ptr() as *mut _,
                            &mut req_size,
                            &mut shape_info,
                        )
                        .is_ok()
                    {
                        self.cursor_info = shape_info;
                    }
                }

                let desktop_updated =
                    frame_info.LastPresentTime != 0 || self.desktop_bgra.is_empty();
                let mouse_updated =
                    frame_info.LastMouseUpdateTime != 0 || frame_info.PointerShapeBufferSize > 0;

                if !desktop_updated && !mouse_updated {
                    return Ok(CaptureResult::Timeout);
                }

                if desktop_updated {
                    // Fresh desktop frame overwrites the entire buffer; old cursor patch no longer applies
                    self.cursor_backup = None;

                    let res = resource.ok_or("Null desktop resource")?;
                    let tex: ID3D11Texture2D = res
                        .cast()
                        .map_err(|e| format!("Cast desktop texture failed: {e}"))?;

                    // Safety: if GPU mode changed size/format mid-stream, trigger clean AccessLost hot-swap
                    let mut tex_desc = D3D11_TEXTURE2D_DESC::default();
                    tex.GetDesc(&mut tex_desc);
                    if tex_desc.Width != self.width || tex_desc.Height != self.height {
                        return Ok(CaptureResult::AccessLost);
                    }

                    self.context.CopyResource(&self.staging, &tex);

                    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                    self.context
                        .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                        .map_err(|e| format!("Map staging texture failed: {e}"))?;

                    let row_pitch = mapped.RowPitch as usize;
                    let total_bytes = row_pitch * self.height as usize;
                    let src = std::slice::from_raw_parts(mapped.pData as *const u8, total_bytes);
                    if self.desktop_bgra.len() != total_bytes {
                        self.desktop_bgra.resize(total_bytes, 0);
                    }
                    self.desktop_bgra.copy_from_slice(src);
                    self.last_stride = mapped.RowPitch;

                    self.context.Unmap(&self.staging, 0);
                } else {
                    // Only cursor moved: restore tiny 32x32 patch (~4KB) instead of cloning 8.3MB!
                    self.restore_cursor_backup();
                }

                if self.desktop_bgra.is_empty() {
                    return Ok(CaptureResult::Timeout);
                }

                if self.cursor_visible && !self.cursor_shape.is_empty() {
                    self.save_and_composite_cursor();
                }

                Ok(CaptureResult::FrameReady {
                    stride: self.last_stride,
                })
            })();

            let _ = self.duplication.ReleaseFrame();
            tex_result
        }
    }

    fn restore_cursor_backup(&mut self) {
        if let Some(backup) = self.cursor_backup.take() {
            let stride = self.last_stride as usize;
            let row_bytes = backup.w * 4;
            for row in 0..backup.h {
                let dy = (backup.y + row as i32) as usize;
                let dx = backup.x as usize;
                let dst_off = dy * stride + dx * 4;
                let src_off = row * row_bytes;
                if dst_off + row_bytes <= self.desktop_bgra.len()
                    && src_off + row_bytes <= backup.pixels.len()
                {
                    self.desktop_bgra[dst_off..dst_off + row_bytes]
                        .copy_from_slice(&backup.pixels[src_off..src_off + row_bytes]);
                }
            }
        }
    }

    fn save_and_composite_cursor(&mut self) {
        let shape_type = self.cursor_info.Type;
        let cw = self.cursor_info.Width as i32;
        let mut ch = self.cursor_info.Height as i32;
        let pitch = self.cursor_info.Pitch as usize;
        if cw <= 0 || ch <= 0 || pitch == 0 {
            return;
        }

        let is_mono = shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32;
        if is_mono {
            ch /= 2;
        }

        let fw = self.width as i32;
        let fh = self.height as i32;
        let dst_stride = self.last_stride as usize;

        // Save exact clipped rectangle under cursor (typically <= 4-16 KB)
        let x0 = self.cursor_x.clamp(0, fw);
        let y0 = self.cursor_y.clamp(0, fh);
        let x1 = (self.cursor_x + cw).clamp(0, fw);
        let y1 = (self.cursor_y + ch).clamp(0, fh);
        if x1 > x0 && y1 > y0 {
            let bw = (x1 - x0) as usize;
            let bh = (y1 - y0) as usize;
            let row_bytes = bw * 4;
            let mut pixels = vec![0u8; row_bytes * bh];
            for row in 0..bh {
                let src_off = (y0 as usize + row) * dst_stride + (x0 as usize) * 4;
                let dst_off = row * row_bytes;
                if src_off + row_bytes <= self.desktop_bgra.len() {
                    pixels[dst_off..dst_off + row_bytes]
                        .copy_from_slice(&self.desktop_bgra[src_off..src_off + row_bytes]);
                }
            }
            self.cursor_backup = Some(CursorBackup {
                x: x0,
                y: y0,
                w: bw,
                h: bh,
                pixels,
            });
        }

        let dst = &mut self.desktop_bgra;

        for sy in 0..ch {
            let dy = self.cursor_y + sy;
            if dy < 0 || dy >= fh {
                continue;
            }
            for sx in 0..cw {
                let dx = self.cursor_x + sx;
                if dx < 0 || dx >= fw {
                    continue;
                }
                let dst_idx = (dy as usize) * dst_stride + (dx as usize) * 4;
                if dst_idx + 3 >= dst.len() {
                    continue;
                }

                if is_mono {
                    let byte_idx = (sy as usize) * pitch + (sx as usize) / 8;
                    let xor_idx = ((sy + ch) as usize) * pitch + (sx as usize) / 8;
                    if xor_idx >= self.cursor_shape.len() {
                        continue;
                    }
                    let mask = 0x80u8 >> ((sx as usize) & 7);
                    let and_bit = (self.cursor_shape[byte_idx] & mask) != 0;
                    let xor_bit = (self.cursor_shape[xor_idx] & mask) != 0;
                    match (and_bit, xor_bit) {
                        (false, false) => {
                            dst[dst_idx] = 0;
                            dst[dst_idx + 1] = 0;
                            dst[dst_idx + 2] = 0;
                        }
                        (false, true) => {
                            dst[dst_idx] = 255;
                            dst[dst_idx + 1] = 255;
                            dst[dst_idx + 2] = 255;
                        }
                        (true, true) => {
                            dst[dst_idx] = 255 - dst[dst_idx];
                            dst[dst_idx + 1] = 255 - dst[dst_idx + 1];
                            dst[dst_idx + 2] = 255 - dst[dst_idx + 2];
                        }
                        (true, false) => {}
                    }
                } else if shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32 {
                    let src_idx = (sy as usize) * pitch + (sx as usize) * 4;
                    if src_idx + 3 >= self.cursor_shape.len() {
                        continue;
                    }
                    let sb = self.cursor_shape[src_idx] as u32;
                    let sg = self.cursor_shape[src_idx + 1] as u32;
                    let sr = self.cursor_shape[src_idx + 2] as u32;
                    let sa = self.cursor_shape[src_idx + 3] as u32;
                    if sa == 0 {
                        continue;
                    }
                    let inv_a = 255 - sa;
                    dst[dst_idx] = ((sb * sa + dst[dst_idx] as u32 * inv_a) / 255) as u8;
                    dst[dst_idx + 1] = ((sg * sa + dst[dst_idx + 1] as u32 * inv_a) / 255) as u8;
                    dst[dst_idx + 2] = ((sr * sa + dst[dst_idx + 2] as u32 * inv_a) / 255) as u8;
                } else if shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32 {
                    let src_idx = (sy as usize) * pitch + (sx as usize) * 4;
                    if src_idx + 3 >= self.cursor_shape.len() {
                        continue;
                    }
                    let sb = self.cursor_shape[src_idx];
                    let sg = self.cursor_shape[src_idx + 1];
                    let sr = self.cursor_shape[src_idx + 2];
                    let mask = self.cursor_shape[src_idx + 3];
                    if mask != 0 {
                        dst[dst_idx] ^= sb;
                        dst[dst_idx + 1] ^= sg;
                        dst[dst_idx + 2] ^= sr;
                    } else {
                        dst[dst_idx] = sb;
                        dst[dst_idx + 1] = sg;
                        dst[dst_idx + 2] = sr;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_enumerate_and_open_all_displays() {
        let displays = enumerate_displays();
        println!("Found {} display(s):", displays.len());
        for d in &displays {
            println!(
                "  [{}] name={} adapter=[{}] {} output={} rect=({},{},{}x{}) primary={}",
                d.id,
                d.name,
                d.adapter_index,
                d.adapter_name,
                d.output_index,
                d.rect.left,
                d.rect.top,
                d.rect.width,
                d.rect.height,
                d.is_primary
            );
            match DxgiCapturer::new(d) {
                Ok(mut cap) => {
                    let res = cap.capture_frame(50);
                    println!(
                        "    -> DxgiCapturer::new OK, capture_frame={:?}",
                        res.as_ref().map(|r| match r {
                            CaptureResult::FrameReady { stride } =>
                                format!("FrameReady(stride={})", stride),
                            CaptureResult::Timeout => "Timeout".into(),
                            CaptureResult::AccessLost => "AccessLost".into(),
                        })
                    );
                }
                Err(e) => {
                    println!("    -> DxgiCapturer::new FAILED: {}", e);
                }
            }
        }
    }
}
