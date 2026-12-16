use windows::core::Interface;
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
    DXGI_OUTDUPL_FRAME_INFO,
};

#[derive(Debug, Clone, Copy)]
pub struct DisplayRect {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone)]
pub struct DisplayInfo {
    pub id: usize,
    pub adapter_index: u32,
    pub output_index: u32,
    #[allow(dead_code)]
    pub name: String,
    #[allow(dead_code)]
    pub adapter_name: String,
    pub rect: DisplayRect,
    pub is_primary: bool,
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

/// Enumerate all attached displays across every GPU adapter (Intel UHD + NVIDIA RTX 3060 + Virtual Display).
pub fn enumerate_displays() -> Vec<DisplayInfo> {
    let mut list = Vec::new();
    unsafe {
        let factory: IDXGIFactory1 = match CreateDXGIFactory1() {
            Ok(f) => f,
            Err(_) => return list,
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
                        let id = list.len();
                        list.push(DisplayInfo {
                            id,
                            adapter_index: adapter_idx,
                            output_index: output_idx,
                            name: utf16_slice_to_string(&desc.DeviceName),
                            adapter_name: adapter_name.clone(),
                            rect: DisplayRect {
                                left: r.left,
                                top: r.top,
                                width,
                                height,
                            },
                            is_primary,
                        });
                    }
                }
                output_idx += 1;
            }
            adapter_idx += 1;
        }
    }
    list
}

fn utf16_slice_to_string(slice: &[u16]) -> String {
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..end])
}

pub enum CaptureResult {
    Frame {
        bgra: Vec<u8>,
        #[allow(dead_code)]
        width: u32,
        #[allow(dead_code)]
        height: u32,
        stride: u32,
    },
    Timeout,
    AccessLost,
}

pub struct DxgiCapturer {
    _device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    staging: ID3D11Texture2D,
    pub width: u32,
    pub height: u32,
    pub rect: DisplayRect,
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

            let width = display.rect.width;
            let height = display.rect.height;

            let staging_desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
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
            let staging = staging.ok_or("Missing staging texture")?;

            Ok(Self {
                _device: device,
                context,
                duplication,
                staging,
                width,
                height,
                rect: display.rect,
            })
        }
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
                let res = resource.ok_or("Null desktop resource")?;
                let tex: ID3D11Texture2D = res
                    .cast()
                    .map_err(|e| format!("Cast desktop texture failed: {e}"))?;

                self.context.CopyResource(&self.staging, &tex);

                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.context
                    .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .map_err(|e| format!("Map staging texture failed: {e}"))?;

                let row_pitch = mapped.RowPitch as usize;
                let total_bytes = row_pitch * self.height as usize;
                let src = std::slice::from_raw_parts(mapped.pData as *const u8, total_bytes);
                let bgra = src.to_vec();

                self.context.Unmap(&self.staging, 0);

                Ok(CaptureResult::Frame {
                    bgra,
                    width: self.width,
                    height: self.height,
                    stride: mapped.RowPitch,
                })
            })();

            let _ = self.duplication.ReleaseFrame();
            tex_result
        }
    }
}
