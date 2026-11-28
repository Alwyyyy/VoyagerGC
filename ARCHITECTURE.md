# Voyager GC: Technical Architecture Specification

This document describes the protocol, transport, media pipeline, and Windows host lifecycle implemented in Voyager GC.

## 1. System Topology

```mermaid
flowchart LR
    subgraph PC["Windows PC Host (voyager-gc-host)"]
        SCAN["Steam Registry & VDF Scanner"]
        DISP["Win32 Display Watchdog + Off-Screen Rescue"]
        CAP["Live Screen Capture & JPEG/HW Encoder"]
        AUD["Audio Framer (Virtual Sink / WASAPI Process Loopback)"]
        FEC["MTU Shard Packetizer + Dynamic XOR-FEC"]
        INPUT["ViGEmBus XUSB Gamepad Bridge"]
        STUN["RFC 5389 STUN Client + UDP Hole-Puncher"]
        UDP_H["ChaCha20-Poly1305 Encrypted UDP Endpoint"]
    end

    subgraph NET["Network Path (Automatic Race)"]
        LAN["LAN Direct UDP (<1 ms)"]
        WAN["WAN P2P NAT Traversal (STUN + Hole-Punch)"]
    end

    subgraph MOBILE["Android / Rust Client (voyager-client-core)"]
        UDP_C["ChaCha20-Poly1305 Encrypted UDP Endpoint"]
        REASM["FrameReassembler + XOR-FEC Recovery"]
        PACE["Zero-Queue FramePacer"]
        SOC["MediaCodec SoC Capability Profiler"]
        UI["Zero-Desktop Game Library & Splash UI"]
    end

    SCAN --> UDP_H
    DISP --> UDP_H
    CAP --> FEC --> UDP_H
    AUD --> UDP_H
    STUN --> UDP_H
    UDP_H --> INPUT

    UDP_H <--> LAN <--> UDP_C
    UDP_H <--> WAN <--> UDP_C

    UDP_C --> REASM --> PACE --> UI
    SOC --> UDP_C
```

## 2. Design Decisions

1. **Single runtime and single encryption layer:** Control, telemetry, video shards, audio frames, gamepad input, and NAT hole-punch packets travel over one authenticated `ChaCha20-Poly1305` UDP socket. This avoids running separate VPN and streaming daemons that encrypt the same media packets twice.
2. **Game-first zero-desktop lifecycle:** Instead of mirroring the Windows desktop immediately, the host exposes a game library (auto-scanned from Steam plus custom entries), holds the client on a game splash state while launching, polls Win32 top-level windows until the game renders, and transitions to `InGame`.
3. **Display safety via RAII:** `DisplayWatchdogGuard` implements Rust `Drop`. Normal disconnect, process errors, or `Ctrl+C` automatically restore extended multi-monitor topology (`DisplaySwitch.exe /extend`) and wake standby panels (`WM_SYSCOMMAND` with `SC_MONITORPOWER = -1`).
4. **Zero-bufferbloat streaming:** Every video frame is fragmented into 1150-byte shards (safe below 1280-byte LTE/IPv6 MTU) with interleaved XOR parity shards sized dynamically by the EWMA Adaptive Bitrate controller (`AbrController`).

## 3. Wire Protocol (`voyager-protocol`)

Every datagram carries a 6-byte unencrypted-before-AEAD wire header (`VGC1` magic bytes + little-endian `u16` protocol version) serialized with `bincode` inside the AEAD payload:

| Packet | Direction | Purpose |
| :--- | :--- | :--- |
| `NatPunch` | Bidirectional | Opens stateful NAT pinholes before handshaking over WAN |
| `HandshakeHello` / `HandshakeAck` | Bidirectional | Exchanges SoC decoder capabilities, negotiates safe resolution/FPS, and advertises host encoder |
| `LibraryRequest` / `LibraryResponse` | Client to Host | Transfers scanned Steam titles and custom user games |
| `AddManualGame` | Client to Host | Adds a custom executable and optional cover path to host config |
| `LaunchGame` / `StopSession` | Client to Host | Starts or stops a game in `PrivateMonitorOff`, `GhostBackground`, or `Desktop` mode |
| `SessionStateUpdate` | Host to Client | Drives client state transitions (`Library`, `LaunchingSplash`, `WaitingForWindow`, `InGame`, `Stopped`) |
| `StartStream` / `StopStream` | Client to Host | Starts or stops live desktop capture and encrypted video/audio streaming |
| `VideoShard` | Host to Client | MTU-safe video data shard or interleaved XOR-FEC parity shard |
| `AudioFrame` | Host to Client | 48 kHz stereo framed audio payload with monotonic sequence number |
| `GamepadInput` | Client to Host | Compact controller state mapped to `XusbGamepadReport` with UDP reorder guard |
| `TelemetryFeedback` / `AbrUpdate` | Bidirectional | Reports RTT, jitter, packet loss, and decode time; receives updated bitrate and FEC ratio |
| `Ping` / `Pong` | Bidirectional | Microsecond-precision RTT measurement |

## 4. Dynamic Interleaved XOR-FEC (`media.rs`)

Wireless gaming on 2.4 GHz Wi-Fi with a Bluetooth controller suffers brief burst drops when the phone's single 2.4 GHz radio switches antennas. TCP-style retransmission adds a full round-trip stall to every affected frame.

`packetize_video_frame` splits an encoded frame into `D` equal-sized data shards and computes `P = ceil(D * fec_percentage / 100)` interleaved parity shards:

- Parity group `g` (`0 <= g < P`) is the bitwise XOR of every data shard `i` where `i % P == g`.
- Because groups interleave consecutively across data indices, a consecutive burst drop of up to `P` packets affects at most one shard per parity group.
- `FrameReassembler` reconstructs every dropped shard in place without waiting for retransmission, and immediately evicts older incomplete frames so stale frames never pile up in the decode queue.

## 5. P2P WAN NAT Traversal (`wan.rs`)

When started with `--wan`, the host runs an RFC 5389 STUN Binding Request directly on its bound streaming `UdpSocket` against public STUN servers (`stun.cloudflare.com:3478`, `stun.l.google.com:19302`):

1. Validates the 32-bit STUN Magic Cookie (`0x2112A442`) and 96-bit cryptographic Transaction ID.
2. Decodes `XOR-MAPPED-ADDRESS` (IPv4 and IPv6) with fallback to `MAPPED-ADDRESS`.
3. Embeds the discovered external `IP:port` into the `PairingTicket` (`wan_endpoint`).
4. When `VoyagerClient::connect_with_ticket` runs, it simultaneously races LAN discovery (`lan_hint` / broadcast beacon) against WAN UDP hole-punching (`NatPunch` + `HandshakeHello`). Whichever authenticated path responds first becomes the active session route.

## 6. Mobile Chipset Safety Profiler (`device.rs`)

Mid-range phones often ship with 120 Hz displays while capping hardware `MediaCodec` decoding at 1080p 60 fps. Naive clients that request native display dimensions trigger decoder initialization failures (`Error -5`).

`DeviceProfile::negotiate_stream_target` enforces three checks before streaming begins:

1. Hardware pixel-rate ceiling (`width * height * fps <= max_pixels_per_sec`).
2. Per-axis hardware decoder limits (`max_decode_width`, `max_decode_height`).
3. Aspect-ratio preservation (for example scaling a 20:9 `2400x1080` screen down to `1600x720 @ 60 fps` instead of distorting to 16:9).

## 7. External Signed Windows Drivers

Voyager GC intentionally keeps kernel-mode drivers external rather than bundling unsigned binaries:

- **ViGEmBus** (`Nefarius Virtual Gamepad Emulation Bus`): virtual Xbox 360 (`XUSB_REPORT`) controller target.
- **SudoVDA** (`SudoMaker Virtual Display Adapter`): headless virtual monitor for `PrivateMonitorOff` and `GhostBackground` modes.

`voyager-gc-host scan` checks Windows Registry service keys and `EnumDisplayDevicesW` natively at startup to report driver readiness.
