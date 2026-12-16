# Novastream

Ultra-low-latency **USB-only** second display for **Windows PC → iPhone** (using iPhone USB Tethering / Apple Mobile Device Ethernet).

## Architecture
- **`pc-host/` (Rust)**:
  - Strict USB-only networking (`Apple Mobile Device Ethernet`, `172.20.10.x:9840`, `TCP_NODELAY`)
  - DXGI Desktop Duplication capture (supports hybrid Intel UHD + NVIDIA RTX 3060 laptops & Virtual Display Driver)
  - Hardware H.264 Low-Latency encoder via Windows Media Foundation (NVENC / QuickSync, Zero B-frames)
  - Dynamic FPS (0 traffic when screen is static to keep iPhone cool)
  - Touch/Scroll input injection mapped to the streamed display
  - Minimalist Monochrome Dark Flyout UI (`egui`)
- **`ios-client/` (Native SwiftUI)**:
  - Hardware H.264 decode via `VideoToolbox` + `AVSampleBufferDisplayLayer` (60/120Hz)
  - Multi-touch overlay: 1-finger tap/drag (left click), long press (right click), 2-finger pan (scroll), 3-finger tap (HUD)
- **`.github/workflows/build-ios.yml`**:
  - Builds an unsigned `Novastream.ipa` on GitHub Actions (`macos-15`) ready to sign & install with **ESign**.

## Setup Guide

### 1. Create a Virtual Display on Windows (Second Monitor)
Install the open-source **Virtual Display Driver (MTT)** so Windows creates a real extended monitor:
1. Download & install [Virtual-Display-Driver](https://github.com/itsmikethetech/Virtual-Display-Driver/releases).
2. Open **Windows Display Settings** (or click the bottom-left monitor icon in Novastream) → set **Extend these displays** and arrange the virtual monitor where you want.
3. Tip for RTX 3060 laptops: In Virtual Display Driver settings, you can assign the virtual display to your RTX 3060 or Intel UHD; Novastream automatically enumerates displays across all GPUs.

### 2. Run PC Host (Windows)
```powershell
cd pc-host
cargo run --release
```
1. Plug your iPhone into the PC with **Personal Hotspot (USB Only)** enabled.
2. Novastream automatically detects the `Apple Mobile Device Ethernet` IP (e.g. `172.20.10.2:9840`).
3. Click the **Display** row to select your Virtual Display (e.g. `Display 2`).

### 3. Build & Install iPhone App (via ESign)
1. Push this repo to GitHub.
2. Go to **Actions → Build Unsigned iOS IPA → Run workflow**.
3. Download the **`Novastream-iOS-Unsigned-IPA`** artifact (`Novastream.ipa`).
4. Import `Novastream.ipa` into **ESign**, sign with your 1-year certificate, and install.
5. Open **Novastream** on iPhone, enter the USB IP shown on the PC host (e.g. `172.20.10.2`), and tap **Connect via USB**.
