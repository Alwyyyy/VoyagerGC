# Voyager GC

[![CI](https://github.com/Alwyyyy/VoyagerGC/actions/workflows/ci.yml/badge.svg)](https://github.com/Alwyyyy/VoyagerGC/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/rust-2021%20edition-orange.svg)](https://www.rust-lang.org/)
[![Android](https://img.shields.io/badge/android-API%2028%2B%20ARM64-3DDC84.svg)](android)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Version](https://img.shields.io/badge/version-0.3.0-teal.svg)](Cargo.toml)

**Voyager GC** (Voyager Game Cloud) is an open-source, Rust-based personal game cloud engine that turns a Windows gaming PC into a private console host reachable from Android over LAN or WAN. Named after NASA's *Voyager 2* probe, it focuses on maintaining responsive control and clear hardware-encoded video across constrained wireless links.

---

## Why Voyager GC Exists

Streaming PC games to a phone outside the home normally requires chaining three independent stacks: a VPN overlay (Tailscale or WireGuard), a desktop streaming server (Sunshine or Apollo), and a separate mobile client (Moonlight). That stack works, yet introduces real friction:

- **Double encryption and context switches:** Video packets get encrypted once by the streaming server and again by a separate user-space VPN process.
- **Desktop-first launch friction:** Connecting drops the phone onto the Windows desktop, where small icons and off-screen multi-monitor windows have to be managed by hand.
- **Static bitrate stalls on 2.4 GHz Wi-Fi + Bluetooth:** When a phone's shared 2.4 GHz radio stalls during Bluetooth controller polling, fixed-bitrate streams build up frame queues instead of shedding load.
- **Mid-range mobile decoder crashes (`Error -5`):** Requesting native 120 Hz display dimensions from a phone whose hardware decoder caps at 1080p 60 fps causes immediate stream initialization failure.

Voyager GC consolidates host discovery, NAT traversal, encrypted UDP transport, hardware H.264 video encoding, WASAPI audio loopback, virtual Xbox 360 input, game library management, display safety, and an Android JNI client into one repository.

---

## Architecture Overview

```mermaid
flowchart LR
    subgraph Host["Windows PC Host (voyager-gc-host.exe)"]
        Scanner["Steam Registry & VDF Scanner"]
        Watchdog["RAII Display Watchdog & Window Rescue"]
        Capture["DXGI Desktop Duplication / GDI Capture"]
        H264["Media Foundation H.264 MFT (AMDh264 / NVENC / QSV)"]
        Audio["WASAPI Loopback -> 4:1 IMA-ADPCM"]
        Fec["MTU Shards + Dynamic XOR-FEC"]
        Stun["RFC 5389 STUN + UDP Hole-Punch"]
        UdpH["ChaCha20-Poly1305 UDP Endpoint"]
        Pad["ViGEmBus Virtual Xbox 360 Controller"]
    end

    subgraph Path["Automatic Path Race"]
        Lan["LAN Direct UDP"]
        Wan["WAN P2P STUN Hole-Punch"]
    end

    subgraph Client["Android App (Kotlin + libvoyager_client_core.so)"]
        UdpC["Rust Tokio Encrypted UDP Endpoint (JNI)"]
        Reasm["FrameReassembler + XOR-FEC Recovery"]
        Adpcm["IMA-ADPCM Decoder -> AudioTrack"]
        Mc["Hardware MediaCodec (video/avc) -> SurfaceView"]
        Profiler["SoC MediaCodec Safety Profiler"]
        Ui["Zero-Desktop Game Library, Splash & Gamepad UI"]
    end

    Scanner --> UdpH
    Watchdog --> UdpH
    Capture --> H264 --> Fec --> UdpH
    Audio --> UdpH
    Stun --> UdpH
    UdpH --> Pad

    UdpH <--> Lan <--> UdpC
    UdpH <--> Wan <--> UdpC

    UdpC --> Reasm --> Mc --> Ui
    UdpC --> Adpcm
    Profiler --> UdpC
```

Full wire format, Media Foundation H.264 MFT setup, IMA-ADPCM math, XOR-FEC recovery, and STUN parsing are documented in [ARCHITECTURE.md](ARCHITECTURE.md).

---

## Architectural Comparison

| Area | Multi-App Stack (Apollo/Sunshine + Moonlight + Tailscale) | Voyager GC (`v0.3.0`) |
| :--- | :--- | :--- |
| Runtime & Packaging | 3 separate installs (Go daemon + C++ server + Android client) | Single Rust host binary (`2.93 MB`) + Android APK with embedded ARM64 Rust engine (`1.78 MB .so`) |
| Transport Encryption | 2 layers (streaming cipher inside VPN tunnel) | 1 layer (`ChaCha20-Poly1305` AEAD over a single UDP port) |
| WAN Discovery | External VPN mesh daemon | Built-in RFC 5389 STUN client + simultaneous UDP hole-punching on the stream socket |
| Video Encode / Decode | Platform-specific C++ encoders + Moonlight client | DXGI / GDI capture -> Windows Media Foundation H.264 HW MFT (`AMDh264Encoder`/NVENC/QSV) -> Android `MediaCodec` `SurfaceView` |
| Audio Capture & Codec | External virtual sink + Opus C library | Live Windows WASAPI Loopback -> pure-Rust 4:1 stereo IMA-ADPCM -> Android low-latency `AudioTrack` |
| Virtual Gamepad | C++ ViGEmClient wrapper | Pure-Rust `vigem-client` injecting `XGamepad` reports into signed `ViGEmBus` |
| Packet Loss Recovery | Retransmit or fixed FEC | Dynamic interleaved XOR-FEC sized live by EWMA RTT/jitter (`AbrController`) |
| Launch UX & Safety | Desktop mirror, manual monitor restore | Steam Registry scan + manual add + Zero-Desktop Splash + RAII `DisplayWatchdogGuard` (`Drop`) |

---

## Verified Local Measurements

Measured on Windows 11 (`x86_64-pc-windows-msvc`, Rust `1.100.1`, AMD Radeon GPU, Android NDK `27.2.12479018`, Gradle `8.13`):

| Check | Measured Result |
| :--- | :--- |
| Automated test suite (`cargo test --workspace`) | 21/21 unit and integration tests passing (including live Media Foundation H.264 Annex-B encode and 4:1 IMA-ADPCM round-trip) |
| Linter (`cargo clippy --workspace --all-targets -- -D warnings`) | 0 warnings, 0 errors |
| Windows Host binary (`voyager-gc-host.exe`) | 2,929.5 KB (2.86 MB) |
| Windows Client CLI (`voyager-gc-client.exe`) | 1,438.0 KB (1.40 MB) |
| Android ARM64 Rust library (`libvoyager_client_core.so`) | 1,776.3 KB (1.73 MB) |
| Android debug APK (`app-debug.apk`, embedded `arm64-v8a` `.so`) | 23.12 MB |
| Encrypted UDP loopback RTT (`Ping`/`Pong`) | 0.15 ms |
| RFC 5389 STUN WAN mapping (`stun.cloudflare.com:3478`) | 19.6 ms RTT |
| Live hardware H.264 stream (`AMDh264Encoder`, 1280x720, 30 frames + WASAPI loopback audio + 10% XOR-FEC) | 30/30 valid H.264 Annex-B frames (2 keyframes), 60 ADPCM packets (115,200 decoded PCM samples), 40.6 KB avg frame, 4.31 Mbps, **15.85 ms capture-to-client avg**, 1 live XOR-FEC recovery, 0 frame drops |

---

## Workspace Layout

| Path | Role |
| :--- | :--- |
| [crates/voyager-protocol](crates/voyager-protocol) | Binary wire schema (`VGC1`), EWMA ABR controller, interleaved XOR-FEC packetizer/reassembler, pure-Rust 4:1 stereo IMA-ADPCM codec, QR pairing tickets, SoC decoder profiler |
| [crates/voyager-transport](crates/voyager-transport) | Single-layer `ChaCha20-Poly1305` AEAD crypto, async Tokio UDP endpoint, LAN broadcast beacon, RFC 5389 STUN client and UDP hole-punching |
| [crates/voyager-host](crates/voyager-host) | Windows host (`voyager-gc-host`), DXGI Desktop Duplication, Windows Media Foundation H.264 MFT, WASAPI loopback audio, `ViGEmBus` virtual Xbox 360 injection, Steam Registry scanner, Win32 display watchdog |
| [crates/voyager-client-core](crates/voyager-client-core) | Portable Rust client (`voyager-gc-client` CLI + `cdylib` Android ARM64 JNI engine in [jni_android.rs](crates/voyager-client-core/src/jni_android.rs)) |
| [android](android) | Android Kotlin + Jetpack Compose console client (`MainActivity`, `VoyagerBridge`, `VideoSurfaceDecoder`, `AudioStreamPlayer`, `GamepadHandler`) |
| [scripts/build-android.ps1](scripts/build-android.ps1) | One-command script that cross-compiles `libvoyager_client_core.so` (`arm64-v8a`) and assembles `app-debug.apk` |

---

## Quick Start

### Prerequisites

- **Pre-built Downloads:** Download the Windows Setup Installer (`VoyagerGC-Setup-*-win64.exe`), standalone `.exe` binaries, or Android `.apk` from [GitHub Releases](https://github.com/Alwyyyy/VoyagerGC/releases).
- **Rust** (`stable`, edition 2021) with `rustfmt` and `clippy` (if building from source). On Windows, use `x86_64-pc-windows-msvc`.
- **Windows 10/11** for DXGI/GDI capture, Media Foundation H.264 encoding, WASAPI audio loopback, and Registry Steam scanning. All crates compile and pass tests on Linux CI as well.
- **External signed Windows drivers** (recommended for full virtual controller and headless monitor support):
  - [ViGEmBus](https://github.com/nefarius/ViGEmBus)
  - [SudoVDA](https://github.com/ClassicOldSong/Apollo)
- **For Android APK builds:** JDK 17/21, Android SDK (API 35), Android NDK 27, and `rustup target add aarch64-linux-android`.

### Build and Test the Rust Workspace

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release --workspace
```

### Run the PC Host

```powershell
# Audit GPU encoder, ViGEmBus/SudoVDA drivers, displays, Steam library, and WAN STUN reachability
.\target\release\voyager-gc-host.exe scan --wan

# Add a non-Steam or modded game manually
.\target\release\voyager-gc-host.exe add --title "Stardew Valley (Modded)" --exe "C:\Games\Stardew\StardewModdingAPI.exe"

# Start the encrypted UDP host with WAN STUN discovery and a scannable terminal QR ticket
.\target\release\voyager-gc-host.exe serve --port 48900 --wan

# Emergency utility to re-extend dual monitors and wake standby displays
.\target\release\voyager-gc-host.exe restore-displays
```

### Benchmark Live H.264 + WASAPI Streaming Locally

```powershell
# Connect via pairing ticket and stream 30 live hardware H.264 + WASAPI IMA-ADPCM frames
.\target\release\voyager-gc-client.exe connect --ticket "<PAIRING_TICKET_URI>" --stream-frames 30 --codec h264
```

### Build and Install the Android APK

```powershell
# Cross-compile Rust ARM64 JNI (.so) and build android/app/build/outputs/apk/debug/app-debug.apk
.\scripts\build-android.ps1 -AndroidSdk $env:ANDROID_HOME

# Install onto a connected Android device via ADB
adb install -r android\app\build\outputs\apk\debug\app-debug.apk
```

---

## Project Milestones

- [x] **Phase 1 (Foundation):** Unified 4-crate Rust workspace, `VGC1` wire protocol, `ChaCha20-Poly1305` single-layer UDP, LAN beacon, QR pairing tickets, Steam Registry scanner, RAII `DisplayWatchdogGuard`, EWMA ABR + 2.4 GHz Bluetooth guard, SoC decoder profiler, GitHub Actions CI.
- [x] **Phase 2 (Media & P2P NAT Traversal):** RFC 5389 STUN client (`XOR-MAPPED-ADDRESS` IPv4/IPv6), LAN Direct vs WAN P2P hole-punching race, 1150-byte MTU video sharding, dynamic interleaved XOR-FEC recovery, native Windows driver readiness probing.
- [x] **Phase 3 (Hardware Encode, Live Audio/Gamepad & Android APK):** DXGI Desktop Duplication + Windows Media Foundation hardware H.264 MFT (`AMDh264Encoder`/NVENC/QSV), live WASAPI loopback audio + pure-Rust 4:1 IMA-ADPCM codec, live `ViGEmBus` Xbox 360 controller injection (`vigem-client`), cross-compiled ARM64 Rust JNI engine (`libvoyager_client_core.so`), and installable Android APK (`MediaCodec` hardware `SurfaceView` + `AudioTrack`).

---

## Contributing and Security

- Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request.
- Read [SECURITY.md](SECURITY.md) for cryptographic architecture details and vulnerability reporting.
- Licensed under the [MIT License](LICENSE).
