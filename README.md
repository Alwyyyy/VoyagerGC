<p align="center">
  <img src="assets/banner.jpg" alt="Voyager GC Banner" width="100%" />
</p>

# Voyager GC

[![CI](https://github.com/Alwyyyy/VoyagerGC/actions/workflows/ci.yml/badge.svg)](https://github.com/Alwyyyy/VoyagerGC/actions/workflows/ci.yml)
[![Release](https://github.com/Alwyyyy/VoyagerGC/actions/workflows/release.yml/badge.svg)](https://github.com/Alwyyyy/VoyagerGC/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**Voyager GC** (Voyager Game Cloud) is a project I made for my own personal game cloud. I built it in Rust because I got tired of running Apollo/Sunshine, Moonlight, and Tailscale all at the same time just to play PC games on my phone, so I combined the ideas I liked from all of them into a single app.

Instead of stacking a VPN on top of a game streamer (which causes double encryption and extra latency), everything runs over one encrypted UDP port (`ChaCha20-Poly1305`) with built-in STUN P2P hole-punching, hardware H.264, and a local web dashboard.

---

## Download

Grab the latest builds from [GitHub Releases](https://github.com/Alwyyyy/VoyagerGC/releases):

- **Windows 10 / 11 (64-bit):** `VoyagerGC-Setup-*-win64.exe` (installer) or standalone `voyager-gc-host-win64.exe`
- **Android 9+ (ARM64):** `VoyagerGC-*-android-arm64.apk`

If you want virtual controller support and a virtual second monitor (for monitor-off / background play), also install [ViGEmBus](https://github.com/nefarius/ViGEmBus) and [SudoVDA](https://github.com/ClassicOldSong/Apollo).

---

## How it works

- **Local Web Dashboard & Tray:** Launching `voyager-gc-host.exe` opens `http://127.0.0.1:48900` in your browser and sits in the Windows system tray. You can scan the pairing QR code, manage Steam/custom games, and check live stream stats from there.
- **No-desktop launch:** Auto-scans your Steam library (plus any `.exe` you add manually) and keeps a splash screen up until the game window actually renders.
- **One encrypted UDP port:** Video, 48 kHz audio (4:1 IMA-ADPCM), and controller input all travel over a single `ChaCha20-Poly1305` UDP port (`48900`).
- **LAN + WAN P2P:** Finds your PC directly on local Wi-Fi, or uses RFC 5389 STUN + UDP hole-punching (`--wan`) when you are away from home. No separate VPN needed.
- **Hardware H.264 + Auto-Hz Frame Pacer:** Uses DXGI/GDI + Windows Media Foundation (`AMDh264Encoder`, NVENC, or QSV) on PC, and on Android reads your phone's real refresh rate (`60/90/120Hz`) with `Surface.setFrameRate()` and `Choreographer` VSync pacing.
- **Touch Gamepad + Physical Controllers:** Comes with an on-screen touch gamepad overlay if you don't have a controller handy, or passes through Bluetooth/USB controllers via `ViGEmBus`.
- **XOR-FEC & Display Watchdog:** Recovers dropped Wi-Fi packets on the fly, auto-reconnects if your phone switches networks, and restores your monitors cleanly when you exit.

---

## Compatibility

| Platform | Minimum Version | Notes |
| :--- | :--- | :--- |
| Windows Host | Windows 10 / 11 (64-bit) | Static CRT `.exe` (no VC++ Redistributable needed) |
| Android Client | Android 9.0+ (API 28, `arm64-v8a`) | Embedded Rust JNI core + hardware `MediaCodec` |
| Linux | x86_64 | Protocol, transport, and CLI client build and pass CI |

---

## Quick Start

### 1. Start the Host on PC

Run the installer (it automatically adds the Windows Firewall UDP `48900` rule) or double-click `voyager-gc-host.exe`. It will open `http://127.0.0.1:48900` with your pairing QR code.

```powershell
# Or run from PowerShell
voyager-gc-host.exe serve --port 48900 --wan

# Check GPU encoder, drivers, Steam games, and STUN reachability
voyager-gc-host.exe scan --wan
```

### 2. Connect from Android

1. Install `VoyagerGC-*-android-arm64.apk` on your phone.
2. Tap **Scan QR** and point your camera at the QR code on your PC dashboard (or tap **Paste URI** to enter the `voyager://v1/...` ticket).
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

If you want to see how the wire protocol, FEC math, and transport work under the hood, check [ARCHITECTURE.md](ARCHITECTURE.md).

---

## Credits

This project wouldn't exist without the ideas and open-source tools from:

- **[Apollo](https://github.com/ClassicOldSong/Apollo) / Sunshine** for the virtual display (`SudoVDA`), monitor-off privacy workflow, and localhost web UI approach.
- **[Moonlight](https://github.com/moonlight-stream/moonlight-android)** for showing how low-latency mobile decoding and VSync frame pacing should feel.
- **[Tailscale](https://tailscale.com)** for the P2P NAT traversal, STUN hole-punching, and single-layer WireGuard-style encryption inspiration.
- **[ViGEmBus](https://github.com/nefarius/ViGEmBus)** for virtual Xbox 360 controller emulation on Windows.

---

## License

MIT License. See [LICENSE](LICENSE).
