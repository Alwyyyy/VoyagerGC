# Voyager GC

[![CI](https://github.com/Alwyyyy/VoyagerGC/actions/workflows/ci.yml/badge.svg)](https://github.com/Alwyyyy/VoyagerGC/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/rust-2021%20edition-orange.svg)](https://www.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Version](https://img.shields.io/badge/version-0.2.0-teal.svg)](Cargo.toml)

**Voyager GC** (Voyager Game Cloud) is an open-source, Rust-based personal game cloud engine that turns a Windows gaming PC into a private console host reachable over LAN or WAN. Named after NASA's *Voyager 2* probe, it focuses on maintaining responsive control and clear video frames across constrained wireless links.

---

## Why Voyager GC Exists

Streaming PC games to a phone outside the home normally requires chaining three independent stacks: a VPN overlay (Tailscale or WireGuard), a desktop streaming server (Sunshine or Apollo), and a separate mobile client (Moonlight). That stack works, yet introduces real friction:

- **Double encryption and context switches:** Video packets get encrypted once by the streaming server and again by a separate user-space VPN process.
- **Desktop-first launch friction:** Connecting drops the phone onto the Windows desktop, where small icons and off-screen multi-monitor windows have to be managed by hand.
- **Static bitrate stalls on 2.4 GHz Wi-Fi + Bluetooth:** When a phone's shared 2.4 GHz radio stalls during Bluetooth controller polling, fixed-bitrate streams build up frame queues instead of shedding load.
- **Mid-range mobile decoder crashes (`Error -5`):** Requesting native 120 Hz display dimensions from a phone whose hardware decoder caps at 1080p 60 fps causes immediate stream initialization failure.

Voyager GC consolidates host discovery, NAT traversal, encrypted UDP transport, game library management, display safety, and adaptive media packetization into one Rust workspace.

---

## Architecture Overview

```mermaid
flowchart LR
    subgraph Host["Windows PC Host (voyager-gc-host.exe)"]
        Scanner["Steam Registry & VDF Scanner"]
        Watchdog["RAII Display Watchdog & Window Rescue"]
        Capture["Screen Capture + Audio Framer"]
        Fec["MTU Shards + Dynamic XOR-FEC"]
        Stun["RFC 5389 STUN + UDP Hole-Punch"]
        UdpH["ChaCha20-Poly1305 UDP Endpoint"]
        Pad["ViGEmBus XUSB Input Bridge"]
    end

    subgraph Path["Automatic Path Race"]
        Lan["LAN Direct UDP"]
        Wan["WAN P2P STUN Hole-Punch"]
    end

    subgraph Client["Client Core (Rust CLI / Android JNI)"]
        UdpC["ChaCha20-Poly1305 UDP Endpoint"]
        Reasm["FrameReassembler + XOR-FEC Recovery"]
        Pacer["Zero-Queue FramePacer"]
        Profiler["SoC MediaCodec Safety Profiler"]
        Ui["Zero-Desktop Game Library & Splash UI"]
    end

    Scanner --> UdpH
    Watchdog --> UdpH
    Capture --> Fec --> UdpH
    Stun --> UdpH
    UdpH --> Pad

    UdpH <--> Lan <--> UdpC
    UdpH <--> Wan <--> UdpC

    UdpC --> Reasm --> Pacer --> Ui
    Profiler --> UdpC
```

Full wire format, FEC math, STUN parsing, and display watchdog internals are documented in [ARCHITECTURE.md](ARCHITECTURE.md).

---

## Architectural Comparison

| Area | Multi-App Stack (Apollo/Sunshine + Moonlight + Tailscale) | Voyager GC (`v0.2.0`) |
| :--- | :--- | :--- |
| Runtime & Packaging | 3 separate installs (Go daemon + C++ server + Android client) | Single Rust workspace (`voyager-gc-host.exe` 2.8 MB, `voyager-gc-client.exe` 1.4 MB) |
| Transport Encryption | 2 layers (streaming cipher inside VPN tunnel) | 1 layer (`ChaCha20-Poly1305` AEAD over a single UDP port) |
| WAN Discovery | External VPN mesh daemon | Built-in RFC 5389 STUN client + simultaneous UDP hole-punching on the stream socket |
| Packet Loss Recovery | Retransmit or fixed FEC | Dynamic interleaved XOR-FEC sized live by EWMA RTT/jitter (`AbrController`) |
| Launch UX | Desktop mirror or per-app manual config | Dynamic Steam Registry scan + manual add + Zero-Desktop Splash state machine |
| Multi-Monitor Safety | Manual restore after abrupt exit | Rust RAII `DisplayWatchdogGuard` (`Drop`) + Win32 off-screen window rescue |
| Mobile Decoder Guard | Manual client resolution/FPS tuning | Automatic `DeviceProfile` pixel-rate clamp preserving 20:9 aspect ratio |

---

## Verified Local Measurements

Measured on Windows 11 (`x86_64-pc-windows-msvc`, Rust `1.100.1`, release build) during end-to-end verification:

| Check | Measured Result |
| :--- | :--- |
| Automated test suite (`cargo test --workspace`) | 17/17 unit and async integration tests passing |
| Linter (`cargo clippy --workspace --all-targets -- -D warnings`) | 0 warnings, 0 errors |
| Release host binary (`voyager-gc-host.exe`) | 2,879.5 KB (2.8 MB) |
| Release client binary (`voyager-gc-client.exe`) | 1,422.5 KB (1.4 MB) |
| Release FFI/JNI library (`voyager_client_core.dll`) | 208.5 KB |
| Encrypted UDP loopback RTT (`Ping`/`Pong`) | 0.11 ms |
| RFC 5389 STUN WAN mapping (`stun.cloudflare.com:3478`) | 19.6 ms RTT |
| Live encrypted desktop capture benchmark (960x540 GDI + JPEG + 10% XOR-FEC + 48 kHz audio, 30 frames) | 30/30 valid frames, 25.7 fps, 50.4 KB avg frame, 10.64 Mbps, 35.46 ms capture-to-client avg, 0 drops |
| XOR-FEC burst drop test (`reconstructs_missing_video_shards_using_dynamic_xor_fec`) | Byte-exact reconstruction of 18.75 KB frame after 3 consecutive dropped UDP shards |

*Note: Phase 2 live capture uses CPU Win32 GDI + JPEG baseline so the full encrypted transport and XOR-FEC pipeline runs without external codec DLLs. Direct GPU zero-copy H.264/HEVC encoding (AMD AMF / NVENC / QSV) is scheduled for Phase 3.*

---

## Workspace Layout

| Path | Role |
| :--- | :--- |
| [crates/voyager-protocol](crates/voyager-protocol) | Binary wire schema (`VGC1`), EWMA ABR controller, interleaved XOR-FEC packetizer/reassembler, QR pairing tickets, Steam/custom library models, SoC decoder profiler |
| [crates/voyager-transport](crates/voyager-transport) | Single-layer `ChaCha20-Poly1305` AEAD crypto, async Tokio UDP endpoint, LAN broadcast beacon, RFC 5389 STUN client and UDP hole-punching |
| [crates/voyager-host](crates/voyager-host) | Windows host CLI/daemon (`voyager-gc-host`), Registry Steam scanner, Win32 display watchdog and window rescue, live screen capture, audio framing, `ViGEmBus`/`SudoVDA` detection, XUSB gamepad mapping |
| [crates/voyager-client-core](crates/voyager-client-core) | Portable Rust client (`voyager-gc-client` CLI benchmark tool + `cdylib` C-ABI/JNI library for Android) |
| [android](android) | Android Kotlin + Jetpack Compose console client (`MainActivity`, `VoyagerBridge`, `GamepadHandler`) |

---

## Quick Start

### Prerequisites

- **Rust** (`stable`, edition 2021) with `rustfmt` and `clippy`. On Windows, use the `x86_64-pc-windows-msvc` toolchain.
- **Windows 10/11** for live display capture, Win32 watchdog, and Registry Steam scanning. All crates compile and pass tests on Linux as well.
- **Optional external signed Windows drivers** for virtual monitor and Xbox 360 controller emulation:
  - [ViGEmBus](https://github.com/nefarius/ViGEmBus)
  - [SudoVDA](https://github.com/ClassicOldSong/Apollo)

### Build and Test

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

### Connect and Benchmark Locally

```powershell
# Connect via pairing ticket, inspect library/RTT/ABR, and stream 30 live encrypted desktop frames
.\target\release\voyager-gc-client.exe connect --ticket "<PAIRING_TICKET_URI>" --stream-frames 30
```

---

## Roadmap

### Phase 1: Foundation (Completed)
- [x] Unified 4-crate Rust workspace with GitHub Actions CI (`windows-latest` + `ubuntu-latest`)
- [x] Binary `VGC1` wire protocol, `ChaCha20-Poly1305` single-layer UDP transport, and LAN broadcast beacon
- [x] QR pairing tickets (`voyager://v1/...`) with `Ed25519` host identity
- [x] Dynamic Windows Registry Steam scanner (`libraryfolders.vdf` + `appmanifest_*.acf` + cover lookup)
- [x] Win32 RAII `DisplayWatchdogGuard`, off-screen window rescue, and Zero-Desktop splash state machine
- [x] EWMA ABR controller with 2.4 GHz Bluetooth coexistence guard and mobile SoC decoder profiler
- [x] Android Kotlin/Compose console UI scaffold (`Library`, `+ Add Game`, `Splash`, `In-Game`)

### Phase 2: Media Pipeline and P2P NAT Traversal (Completed)
- [x] Pure-Rust RFC 5389 STUN client (`XOR-MAPPED-ADDRESS` IPv4/IPv6) on the host UDP socket
- [x] Simultaneous LAN Direct vs WAN P2P UDP hole-punching race in `VoyagerClient`
- [x] MTU-safe video fragmentation (1150-byte shards) with dynamic interleaved XOR-FEC burst-loss recovery
- [x] Live Windows screen capture (`StretchBlt` + `GetDIBits`) and JPEG frame streaming over encrypted UDP
- [x] 48 kHz stereo audio packet framing (`VirtualSink` and `WasapiProcessLoopback` isolation modes)
- [x] Native Win32 driver readiness probing (`ViGEmBus` and `SudoVDA`) and `XusbGamepadReport` mapping

### Phase 3: Hardware MediaCodec and Release Packaging (Planned)
- [ ] Zero-copy DXGI Desktop Duplication piped directly into hardware H.264/HEVC encoders (AMD AMF, NVIDIA NVENC, Intel QSV)
- [ ] Live `ViGEmBus` IOCTL controller injection and `SudoVDA` dynamic virtual monitor lifecycle
- [ ] Live WASAPI audio capture and Opus encoding
- [ ] Cross-compiled Android NDK `.so` (`cargo-ndk`) wired to `AMediaCodec` hardware `Surface` decoding and signed `.apk` release

---

## Contributing and Security

- Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request.
- Read [SECURITY.md](SECURITY.md) for cryptographic architecture details and vulnerability reporting.
- Licensed under the [MIT License](LICENSE).
