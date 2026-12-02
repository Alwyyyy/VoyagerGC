<p align="center">
  <img src="assets/banner.jpg" alt="Voyager GC Banner" width="100%" />
</p>

<h1 align="center">Voyager GC</h1>

<p align="center">
  <strong>Voyager Game Cloud, by Alwyyyy</strong>
</p>

<p align="center">
  A low-latency personal game cloud written in Rust and Kotlin. Stream PC games to your Android phone over <strong>LAN</strong>, <strong>Tailscale</strong>, or <strong>WAN P2P</strong> with encrypted UDP, hardware H.264, and virtual Xbox controller support.
</p>

<p align="center">
  <a href="#what-it-does">What it does</a> ·
  <a href="#how-to-use">How to use</a> ·
  <a href="#connection-modes">Connection modes</a> ·
  <a href="#compatibility">Compatibility</a> ·
  <a href="#build-from-source">Build from source</a> ·
  <a href="#credits">Credits</a>
</p>

<p align="center">
  <a href="https://github.com/Alwyyyy/VoyagerGC/actions/workflows/ci.yml"><img src="https://github.com/Alwyyyy/VoyagerGC/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="https://github.com/Alwyyyy/VoyagerGC/releases"><img src="https://img.shields.io/github/v/release/Alwyyyy/VoyagerGC?color=blue" alt="Releases" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT" /></a>
</p>

> [!IMPORTANT]
> **This project is still under active development (early beta).**
> Performance, latency, stability, and UI are continuously being improved. You may encounter occasional bugs, stutters, or breaking changes between builds while the streaming pipeline is still being tuned.

---

## What it does

| Component | Details |
| :--- | :--- |
| **Video** | Captures the Windows desktop via **DXGI Desktop Duplication**, encodes H.264 through **Windows Media Foundation** (`NVENC`, `AMF`, `QSV`, or software fallback), and decodes on Android using hardware `MediaCodec`. |
| **Audio** | Captures 48 kHz stereo system audio via **WASAPI Loopback**, compresses 4:1 with IMA-ADPCM, and plays low-latency PCM through Android `AudioTrack`. |
| **Controller** | Translates physical Bluetooth/USB telescopic gamepads and the built-in on-screen touch overlay into a virtual Xbox 360 controller on Windows via **ViGEmBus**. |
| **Transport** | Streams video, audio, and input over one **ChaCha20-Poly1305** encrypted UDP port (`48900`) with **XOR-FEC** packet loss recovery and adaptive bitrate (ABR). |
| **Display & Privacy** | Supports **Private (Monitor Off)**, **Ghost Background**, and **Desktop** modes with custom resolution/FPS (`30–120 fps`) and a display watchdog that restores your monitors on exit. |

---

## How to use

### 1. Prepare your Windows PC

1. **Install [ViGEmBus](https://github.com/nefarius/ViGEmBus/releases)** so Windows can emulate an Xbox 360 controller from your phone.
2. *(Recommended for playing outside home Wi-Fi)* **Install [Tailscale](https://tailscale.com/download)** on both your PC and your Android phone and sign in to the same account.
3. Download and run `VoyagerGC-Setup-*-win64.exe` (or `voyager-gc-host-win64.exe`) from [Releases](https://github.com/Alwyyyy/VoyagerGC/releases).
4. The host will open `http://127.0.0.1:48900` in your browser showing your **Pairing QR Code**, detected GPU encoder, and your Steam / custom game library.

```powershell
# Optional CLI commands
voyager-gc-host.exe serve --port 48900 --wan
voyager-gc-host.exe scan --wan
```

### 2. Connect from your Android phone

1. Install `VoyagerGC-*-android-arm64.apk` on your Android 9+ phone.
2. Make sure your phone is on the **same Wi-Fi** as your PC, or has **Tailscale** turned on.
3. Open **Voyager GC**, tap **Scan QR** (or **Paste URI**), and scan the QR code on your PC dashboard.
4. Choose your preferred **Resolution / FPS**, **Launch Mode**, and tap any game (or **Desktop**) to start streaming.
5. In-game, you can toggle the **Stats HUD**, switch **Touch Gamepad** on/off, or press **Exit** to stop the stream cleanly.

---

## Connection modes

| Mode | When it is used | Notes |
| :--- | :--- | :--- |
| **LAN Direct** | PC and phone are on the same local Wi-Fi | Lowest latency (typically 1–5 ms) |
| **Tailscale VPN** | Both devices run Tailscale (4G/5G / outside Wi-Fi) | Best option behind CGNAT / home routers without port forwarding |
| **WAN P2P (STUN)** | Direct UDP hole-punching over the internet | Works when router NAT / UPnP allows direct P2P |
| **Cloud Relay** | Fallback when direct P2P & Tailscale are unavailable | Optional relay configured in the Host dashboard |

---

## Compatibility

| Platform | Minimum Version | Notes |
| :--- | :--- | :--- |
| **Windows Host** | Windows 10 / 11 (64-bit) | Static CRT `.exe` (no VC++ Redistributable needed) |
| **Android Client** | Android 9.0+ (API 28, `arm64-v8a`) | Embedded Rust JNI core + hardware `MediaCodec` |
| **Linux** | x86_64 | Protocol, transport, and CLI client build and pass CI |

---

## Build from source

```bash
cargo test --workspace
cargo build --release --workspace
```

To build the Android APK locally (requires Android SDK 35, NDK 27, and `rustup target add aarch64-linux-android`):

```powershell
.\scripts\build-android.ps1 -AndroidSdk $env:ANDROID_HOME
```

For protocol internals, FEC math, and transport architecture, see [ARCHITECTURE.md](ARCHITECTURE.md).

---

## Credits

- **[Apollo](https://github.com/ClassicOldSong/Apollo) / Sunshine** for the virtual display (`SudoVDA`), monitor-off privacy workflow, and localhost web UI approach.
- **[Moonlight](https://github.com/moonlight-stream/moonlight-android)** for low-latency mobile decoding and frame pacing inspiration.
- **[Tailscale](https://tailscale.com)** for seamless P2P mesh connectivity and NAT traversal inspiration.
- **[ViGEmBus](https://github.com/nefarius/ViGEmBus)** for virtual Xbox 360 controller emulation on Windows.

---

## License

MIT License. See [LICENSE](LICENSE).
