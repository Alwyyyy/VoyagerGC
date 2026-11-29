<p align="center">
  <img src="assets/banner.jpg" alt="Voyager GC Banner" width="100%" />
</p>

# Voyager GC

[![CI](https://github.com/Alwyyyy/VoyagerGC/actions/workflows/ci.yml/badge.svg)](https://github.com/Alwyyyy/VoyagerGC/actions/workflows/ci.yml)
[![Release](https://github.com/Alwyyyy/VoyagerGC/actions/workflows/release.yml/badge.svg)](https://github.com/Alwyyyy/VoyagerGC/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**Voyager GC** (Voyager Game Cloud) turns your Windows PC into a personal game cloud host you can play from Android over LAN or WAN, built in Rust.

---

## Download

Grab the latest builds from [GitHub Releases](https://github.com/Alwyyyy/VoyagerGC/releases):

- **Windows 10 / 11 (64-bit):** `VoyagerGC-Setup-*-win64.exe` (installer) or standalone `voyager-gc-host-win64.exe`
- **Android 9+ (ARM64):** `VoyagerGC-*-android-arm64.apk`

Optional signed Windows drivers for virtual gamepad and virtual second monitor:
[ViGEmBus](https://github.com/nefarius/ViGEmBus) and [SudoVDA](https://github.com/ClassicOldSong/Apollo).

---

## What It Does

- **Localhost Web Dashboard & System Tray:** Starting `voyager-gc-host.exe` opens `http://127.0.0.1:48900` automatically with a pairing QR code, game library manager, live stream telemetry, display recovery controls, and a Windows System Tray menu.
- **Game-first launch:** Auto-scans installed Steam games (plus manual custom games) and hides the desktop behind a splash screen until the game window is ready.
- **Single-layer encrypted UDP:** Control, H.264 video, audio, and controller input travel over one `ChaCha20-Poly1305` UDP port.
- **LAN + WAN P2P:** Auto-discovers hosts on local Wi-Fi and uses built-in RFC 5389 STUN + UDP hole-punching (`--wan`) for remote play without a separate VPN.
- **Hardware H.264 + WASAPI audio:** Captures via DXGI/GDI into Windows Media Foundation H.264 (`AMDh264Encoder`, NVENC, or QSV) and streams 48 kHz WASAPI loopback audio compressed with 4:1 IMA-ADPCM.
- **Auto-Hz VSync Frame Pacer (up to 120Hz):** Reads your phone's real display refresh rate (`60/90/120Hz`), locks `Surface.setFrameRate()`, and paces decoded frames onto hardware `Choreographer` VSync with latest-frame-wins low latency.
- **Virtual Touch Gamepad + Physical Controllers:** Built-in multi-touch Xbox gamepad overlay when playing without a controller, plus automatic Bluetooth/USB controller passthrough via `ViGEmBus`.
- **Auto-Reconnect & Windows Firewall Setup:** Measures live Ping/Pong RTT, automatically re-races LAN + WAN STUN if your phone switches networks, and opens UDP `48900` in Windows Firewall during install.
- **Adaptive bitrate & XOR-FEC:** Recovers dropped wireless packets on the fly and guards against 2.4 GHz Wi-Fi/Bluetooth stalls and mid-range mobile decoder limits (`Error -5`).
- **Display watchdog:** Restores multi-monitor setups and wakes standby screens automatically if the host exits (`Drop` guard + `restore-displays`).

---

## Compatibility

| Platform | Minimum Version | Notes |
| :--- | :--- | :--- |
| Windows Host | Windows 10 / 11 (64-bit) | Self-contained `.exe` (no VC++ Redistributable required) |
| Android Client | Android 9.0+ (API 28, `arm64-v8a`) | Embedded Rust JNI core + hardware `MediaCodec` |
| Linux | x86_64 | Protocol, transport, and CLI client build and pass CI tests |

---

## Quick Start

### Run the Host on PC

Double-click `voyager-gc-host.exe` (or run from PowerShell) to start the host, system tray icon, and local Web Dashboard at `http://127.0.0.1:48900`:

```powershell
# Start the host, WAN STUN discovery, system tray, and localhost Web Dashboard
voyager-gc-host.exe serve --port 48900 --wan

# Optional: inspect GPU encoder, drivers, displays, Steam library, and WAN STUN
voyager-gc-host.exe scan --wan
```

### Connect from Android

1. Install `VoyagerGC-*-android-arm64.apk` on your phone.
2. Open **Voyager GC**, tap **Scan QR**, and point your camera at the QR code on your PC dashboard (or tap **Paste URI** to enter the `voyager://v1/...` ticket manually).
3. Pick a game and play.

---

## Build from Source

```bash
cargo test --workspace
cargo build --release --workspace
```

To build the Android APK locally (requires Android SDK 35, NDK 27, and `rustup target add aarch64-linux-android`):

```powershell
.\scripts\build-android.ps1 -AndroidSdk $env:ANDROID_HOME
```

For protocol internals, FEC math, and architecture diagrams, see [ARCHITECTURE.md](ARCHITECTURE.md).

---

## License

MIT License. See [LICENSE](LICENSE).
