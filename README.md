<p align="center">
  <img src="assets/banner.jpg" alt="Voyager GC Banner" width="100%" />
</p>

<h1 align="center">Voyager GC</h1>

<p align="center">
  <strong>Personal PC-to-Android Game Streaming · by Alwyyyy</strong>
</p>

<p align="center">
  Stream your Windows PC games to Android with low latency over <strong>LAN</strong>, <strong>Tailscale</strong>, or <strong>WAN P2P</strong> — powered by Rust, DXGI, MediaCodec, and virtual Xbox 360 input.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/version-v1.0--beta-f59e0b?style=flat-square" alt="Version v1.0-beta" />
  <a href="https://github.com/Alwyyyy/VoyagerGC/releases"><img src="https://img.shields.io/github/v/release/Alwyyyy/VoyagerGC?include_prereleases&style=flat-square&color=2563eb" alt="Releases" /></a>
  <a href="https://github.com/Alwyyyy/VoyagerGC/actions/workflows/ci.yml"><img src="https://github.com/Alwyyyy/VoyagerGC/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg?style=flat-square" alt="License: MIT" /></a>
</p>

<p align="center">
  <a href="https://github.com/Alwyyyy/VoyagerGC/releases">
    <img src="assets/download-beta.png" alt="Download Voyager GC v1.0-beta" width="340" />
  </a>
  &nbsp;
  <a href="https://discord.gg/Xja55dAS5u">
    <img src="assets/discord-join.png" alt="Join Discord Community" width="340" />
  </a>
</p>

> [!NOTE]
> **Status: `v1.0-beta` (Public Beta, Not Final Stable)**  
> Core video/audio streaming, virtual Xbox input, and P2P networking are already optimized for daily play, while UI polish and edge-case fixes are still actively updated.

---

## Highlights

- **Low-Latency Video & Audio:** DXGI Desktop Duplication + Hardware H.264 (`NVENC` / `AMF` / `QSV`) paired with 48 kHz WASAPI audio and Android hardware `MediaCodec`.
- **Encrypted UDP + FEC:** ChaCha20-Poly1305 encrypted transport over UDP `48900` with XOR forward error correction and adaptive bitrate (ABR).
- **Controller Ready:** Supports Bluetooth/USB gamepads and a customizable on-screen classic Xbox layout (with editable button positions, shooter preset, and optional touch camera zone) mapped to Windows **ViGEmBus**.
- **Privacy Display Modes:** Supports **Private (Monitor Off)**, **Ghost Background**, and **Desktop** modes with custom resolution/FPS (`30–240 fps`).

---

## Quick Start

### 1. Windows PC (Host)
1. Install **[ViGEmBus](https://github.com/nefarius/ViGEmBus/releases)** (required for virtual Xbox controller).
2. *(Optional for playing outside home Wi-Fi)* Install **[Tailscale](https://tailscale.com/download)** on both PC and phone.
3. Download **`VoyagerGC-Setup-1.0-beta-win64.exe`** (or **`voyager-gc-host-win64.exe`**) from **[Releases](https://github.com/Alwyyyy/VoyagerGC/releases)** and run it — your browser opens `http://127.0.0.1:48900` with the pairing QR code.

### 2. Android Phone (Client)
1. Install **`VoyagerGC-1.0-beta-android-arm64.apk`** from **[Releases](https://github.com/Alwyyyy/VoyagerGC/releases)** (Android 9.0+, `arm64-v8a`).
2. Open **Voyager GC**, tap **Scan QR** (or **Paste URI**), and scan the QR code from your PC.
3. Pick a game or **Desktop** to start streaming.

---

## Build from Source

```bash
cargo test --workspace
cargo build --release -p voyager-host --bin voyager-gc-host
```

To build the Android APK locally (requires Android SDK 35, NDK 27, and `rustup target add aarch64-linux-android`):

```powershell
.\scripts\build-android.ps1 -AndroidSdk $env:ANDROID_HOME
```

---

## Credits & License

Inspired by **Apollo / Sunshine**, **Moonlight**, **Tailscale**, and **ViGEmBus**.  
Licensed under the [MIT License](LICENSE).

<p align="center">
  <a href="https://discord.gg/Xja55dAS5u">
    <img src="assets/discord-join.png" alt="Join Voyager GC on Discord" width="360" />
  </a>
</p>
