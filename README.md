# Voyager GC (Voyager Game Cloud)

> **Deep-Space Personal Game Cloud Engine written in Rust.**
> Inspired by NASA's *Voyager 2* — billions of kilometers away from Earth, yet still streaming clear frames and telemetry home without giving up.

**Voyager GC** turns your personal Windows PC into a **game-first personal cloud console** for your Android phone. Unlike generic remote-desktop tools, Voyager GC focuses on **zero-desktop game launching**, **single-layer encrypted UDP transport**, **real-time adaptive bitrate (ABR)**, **mobile chipset safety profiling**, and **automatic physical monitor protection**.

---

## Why Voyager GC?

Traditional open-source PC-to-Mobile setups require gluing together 3–4 separate runtimes (C++ streaming host + Go VPN overlay + Java mobile client + manual IP/PIN pairing). That creates overhead, double encryption, static-bitrate bufferbloat when 2.4 GHz Wi-Fi collides with Bluetooth controllers, and broken multi-monitor setups after disconnect.

Voyager GC unifies the host, transport, adaptive control, and portable client core into **one Rust workspace** while delegating Windows kernel drivers (`ViGEmBus` for virtual gamepads, `SudoVDA` for virtual displays) to proven signed drivers.

### Core Features
1. **Console Game Library & Manual Add:** Auto-discovers installed Steam titles (via Windows Registry + `libraryfolders.vdf` + `appmanifest_*.acf` + official cover art) and supports adding custom `.exe` games.
2. **Zero-Desktop Splash Screen Flow:** Selecting a game shows its artwork/splash state on mobile while the PC launches the title, tracks the Win32 `HWND` readiness in the background, and transitions directly into the game.
3. **Three Launch Modes:**
   - **Private Mode (Monitor Off):** Disables physical PC monitors during play, rescues off-screen windows onto the active virtual display, and guarantees dual-monitor restoration via an RAII watchdog on exit.
   - **Ghost Mode (New Screen / Co-Use):** Designed for shared home PCs — isolates the game window & per-process audio (`WASAPI Process Loopback`) so family members can keep using the PC undisturbed.
   - **Desktop Mode:** Standard direct access when needed.
4. **Single-Layer Encrypted Transport & QR Pairing:** Ed25519 identity + ChaCha20-Poly1305 AEAD over a single UDP port, LAN auto-discovery beacon (`0–2 ms`), and seamless NAT/P2P ticket format for remote play.
5. **Real-Time Adaptive Bitrate (ABR) & Dynamic FEC:** Reacts to RTT spikes, jitter, and 2.4 GHz Wi-Fi + Bluetooth coexistence stalls within frames instead of letting queues build up.
6. **Anti Error -5 Chipset Profiler:** Negotiates safe max resolution, FPS, and codec limits for mid-range mobile SoCs (e.g., capping hardware decoders at `1080p60` or `720p60` full-screen `20:9`).

---

## Architecture Overview

```mermaid
flowchart LR
    subgraph Host["PC Host (voyager-host.exe - Rust)"]
        S["Steam & Manual\nGame Scanner"] --> L["Zero-Desktop\nGame Launcher"]
        D["RAII Display Guard\n& Window Rescue"] --> C["Video / Audio Pipeline\n(DXGI + AMF/NVENC/QSV\n+ WASAPI Loopback)"]
        L --> C
        C --> T1["voyager-transport\n1-Port UDP + ChaCha20-Poly1305\n+ LAN Beacon / P2P"]
        T1 --> G["ViGEmBus Input\nBridge"]
    end

    subgraph Shared["Shared Core (voyager-protocol)"]
        P["Binary Wire Protocol\nABR & Dynamic FEC\nQR Pairing Tickets\nChipset Profiler"]
    end

    subgraph Mobile["Android Client (VoyagerGC.apk)"]
        T2["voyager-client-core\n(Rust NDK .so)"] --> DEC["AMediaCodec\nLow-Latency Surface"]
        IN["Telescopic Gamepad\n(JK03 / Xbox / Touch)"] --> T2
        UI["Kotlin Console UI\nGame Library & Splash"] --> T2
    end

    T1 <==>|"Single Encrypted UDP Stream\nLAN Direct or P2P Remote"| T2
```

See [ARCHITECTURE.md](ARCHITECTURE.md) for the complete protocol, ABR state machine, and academic technical specification.

---

## Workspace Structure

| Path | Role |
| :--- | :--- |
| `crates/voyager-protocol` | Wire packet schema, real-time ABR + FEC controller, Game Library models, QR Pairing Tickets, and mobile SoC decoder profiler |
| `crates/voyager-transport` | Single-layer ChaCha20-Poly1305 AEAD crypto, async Tokio UDP session multiplexing, and LAN discovery beacon |
| `crates/voyager-host` | Windows Cloud Host CLI/daemon (`voyager-gc-host.exe`), live Steam scanner, Win32 Display Watchdog & Window Rescue, Zero-Desktop launcher |
| `crates/voyager-client-core` | Portable Rust client engine (builds as both `voyager-gc-client` CLI test tool and `cdylib` native library for Android JNI) |
| `android/` | Android Kotlin/Compose console client project (`MainActivity`, `VoyagerBridge`, `GamepadHandler`) |

---

## Quick Start (Build & Test)

### Prerequisites
- **Rust** (`1.80+`, Cargo)
- **Windows 10/11** for full host display & registry features (`voyager-protocol`, `voyager-transport`, and `voyager-client-core` are cross-platform)
- Optional for full streaming drivers on Windows: [ViGEmBus](https://github.com/nefarius/ViGEmBus) & [SudoVDA](https://github.com/ClassicOldSong/Apollo)

### Build & Run Tests
```bash
cargo test --workspace
cargo build --release --workspace
```

### Run the PC Cloud Host
```bash
# Scan installed Steam games and print the discovered Game Library
cargo run -p voyager-host -- scan

# Start the Voyager GC Host (prints a scannable pairing QR code & listens on UDP)
cargo run -p voyager-host -- serve --port 48900
```

### Test Locally with the Rust CLI Client
```bash
# Connect to a running host using its pairing ticket, fetch the game library, and run an ABR telemetry check
cargo run -p voyager-client-core --bin voyager-gc-client -- connect --ticket <PAIRING_TICKET>
```

---

## Roadmap
- [x] **Phase 1 (Foundation):** Unified Rust Cargo Workspace, binary wire protocol, ChaCha20-Poly1305 single-layer UDP transport, LAN discovery, QR pairing tickets, ABR + FEC controller, Steam auto-scanner, Win32 Display Watchdog + Window Rescue, Zero-Desktop launch state machine, Android client scaffold, and CI workflow.
- [ ] **Phase 2 (Media & P2P Relay):** Direct DXGI/AMF/NVENC zero-copy frame encoder integration, `iroh` QUIC/UDP WAN hole-punching relay, and WASAPI per-process audio isolation.
- [ ] **Phase 3 (Release Packaging):** Signed Windows `.exe` installer bundling `ViGEmBus` + `SudoVDA` and release `.apk` with `AMediaCodec` hardware surface decoding.

---

## License

Licensed under the [MIT License](LICENSE).
