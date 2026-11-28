# Voyager GC — Technical Architecture Specification

This document explains the internal design decisions of **Voyager GC** for contributors, reviewers, and academic evaluation.

## 1. Design Goals

1. **Single-Runtime Efficiency:** Consolidate streaming host logic, NAT-ready transport, and client state machines into a single Rust workspace (eliminating multi-runtime Go/Java GC pauses and cross-process packet copying).
2. **Game-First Zero-Desktop UX:** Abstract away the Windows desktop by exposing a Game Library, holding the mobile client on a game-branded Splash Screen during startup, and transitioning only once the game window is live.
3. **Zero-Bufferbloat Adaptive Streaming:** Treat mobile Wi-Fi/Bluetooth 2.4 GHz coexistence and cellular jitter as first-class constraints via continuous RTT/loss-driven bitrate & FEC adaptation.
4. **Display Safety by Construction:** Use Rust RAII (`Drop`) guards and signal hooks so physical monitors are guaranteed to be restored even if the host exits abruptly.

---

## 2. Wire Protocol (`voyager-protocol`)

All control, telemetry, video, audio, and input messages share one binary framed protocol serialized with compact fixed headers (`VGC1` magic + packet type + sequence + timestamp microseconds):

| Packet Type | Direction | Purpose |
| :--- | :--- | :--- |
| `HandshakeHello` / `HandshakeAck` | Bidirectional | Version negotiation, client SoC profile, session token verification |
| `LibraryRequest` / `LibraryResponse` | Client ↔ Host | Transfers scanned + custom games with cover metadata |
| `LaunchGame` | Client → Host | Requests a game UUID + launch mode (`PrivateMonitorOff`, `GhostBackground`, `Desktop`) |
| `SessionStateUpdate` | Host → Client | Drives UI transitions: `Library` → `LaunchingSplash` → `WaitingForWindow` → `InGame` → `Stopped` |
| `VideoPacket` / `AudioPacket` | Host → Client | Encoded H.264/HEVC NAL chunks & Opus low-delay frames with FEC group metadata |
| `GamepadInput` | Client → Host | Compact 20-byte controller state (buttons bitmask, triggers, dual sticks, gyro) |
| `TelemetryFeedback` | Client → Host | Periodic RTT, jitter, decode latency, and packet loss driving the ABR controller |

---

## 3. Adaptive Bitrate & Coexistence Controller (`abr.rs`)

Static bitrate streaming accumulates massive latency when the wireless link briefly stalls (e.g., Bluetooth 2.4 GHz gamepad polling sharing a phone's single 2.4 GHz antenna with Wi-Fi).

`AbrController` computes an exponentially weighted moving average (EWMA) of network RTT and jitter every telemetry tick:
- **Severe Stall / Loss (`loss >= 3%` or `rtt > baseline + 40 ms`):** Immediate multiplicative decrease (`bitrate *= 0.65`) and FEC boost (`up to 25%`) within one telemetry interval to drain queues immediately.
- **2.4 GHz Bluetooth Coexistence Mode:** When jitter variance indicates periodic radio switching, caps burst ceiling and tightens MTU slice target so queued packets never exceed 1 frame duration.
- **Recovery (`loss == 0%` and `rtt` stable for consecutive intervals):** Gentle additive increase (`+500 kbps` per stable window) up to the client's ceiling.

---

## 4. Mobile Chipset Safety Profiler (`device.rs`)

Budget and mid-range mobile SoCs frequently support high display refresh rates (120 Hz UI) while capping hardware video decoding at `1080p @ 60 fps` (causing MediaCodec initialization failures like `Error -5` when apps naively request native `2400×1080 @ 120 fps`).

`DeviceProfile::negotiate_stream_target()` enforces:
1. Pixel-rate budget check (`width * height * fps <= max_pixels_per_sec`).
2. Hardware width/height bounds (`width <= max_decode_width`, `height <= max_decode_height`).
3. Aspect-ratio preservation (`20:9` downscaling such as `2400×1080` → `1600×720 @ 60 fps`) so screens stay full-width without stretching or decoder crashes.

---

## 5. Display Safety & Zero-Desktop Lifecycle (`voyager-host`)

1. **Startup:** `DisplayManager` captures active monitor count and virtual desktop dimensions.
2. **Launch (`PrivateMonitorOff`):** Activates the virtual display, isolates rendering to the stream screen, and executes `rescue_offscreen_windows()` to move any window stuck on stale multi-monitor coordinates into the active client viewport.
3. **Splash → InGame Detection:** `GameLauncher` monitors active Win32 top-level windows (`EnumWindows`, `IsWindowVisible`, `DwmGetWindowAttribute` cloaked check) until the target game window is rendered, then emits `SessionState::InGame`.
4. **Guaranteed Recovery:** `DisplayWatchdogGuard` implements `Drop` so normal exit, disconnect, or `Ctrl+C` always runs `DisplaySwitch /extend` (when dual monitors were originally active) and broadcasts `WM_SYSCOMMAND (SC_MONITORPOWER = -1)` to wake standby panels.
