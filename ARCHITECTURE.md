# Voyager GC: Technical Architecture Specification

This document describes the protocol, transport, hardware media pipeline, Windows host engine, and Android JNI client implemented in Voyager GC (`v0.3.0`).

## 1. System Topology

```mermaid
flowchart LR
    subgraph PC["Windows PC Host (voyager-gc-host.exe)"]
        SCAN["Steam Registry & VDF Scanner"]
        DISP["Win32 Display Watchdog + Off-Screen Rescue"]
        DXGI["DXGI Desktop Duplication / GDI Capture"]
        H264["Media Foundation H.264 MFT (AMDh264 / NVENC / QSV)"]
        WASAPI["WASAPI Loopback -> 4:1 IMA-ADPCM"]
        FEC["MTU Shard Packetizer + Dynamic XOR-FEC"]
        VIGEM["ViGEmBus Virtual Xbox 360 Controller"]
        STUN["RFC 5389 STUN Client + UDP Hole-Puncher"]
        UDP_H["ChaCha20-Poly1305 Encrypted UDP Endpoint"]
    end

    subgraph NET["Network Path (Automatic Race)"]
        LAN["LAN Direct UDP"]
        WAN["WAN P2P NAT Traversal (STUN + Hole-Punch)"]
    end

    subgraph MOBILE["Android Client (Kotlin + libvoyager_client_core.so)"]
        UDP_C["Rust Tokio Encrypted UDP Endpoint (JNI)"]
        REASM["FrameReassembler + XOR-FEC Recovery"]
        ADPCM["IMA-ADPCM Decoder -> AudioTrack"]
        MC["Hardware MediaCodec (video/avc) -> SurfaceView"]
        SOC["MediaCodecList SoC Capability Profiler"]
        UI["Zero-Desktop Game Library, Splash & Gamepad UI"]
    end

    SCAN --> UDP_H
    DISP --> UDP_H
    DXGI --> H264 --> FEC --> UDP_H
    WASAPI --> UDP_H
    STUN --> UDP_H
    UDP_H --> VIGEM

    UDP_H <--> LAN <--> UDP_C
    UDP_H <--> WAN <--> UDP_C

    UDP_C --> REASM --> MC --> UI
    UDP_C --> ADPCM
    SOC --> UDP_C
```

## 2. Design Decisions

1. **Single runtime and single encryption layer:** Control, telemetry, H.264 video shards, IMA-ADPCM audio frames, gamepad input, and NAT hole-punch packets travel over one authenticated `ChaCha20-Poly1305` UDP socket. This avoids running separate VPN and streaming daemons that encrypt the same media packets twice.
2. **Game-first zero-desktop lifecycle:** Instead of mirroring the Windows desktop immediately, the host exposes a game library (auto-scanned from Steam plus custom entries), holds the client on a game splash state while launching, polls Win32 top-level windows until the game renders, and transitions to `InGame`.
3. **Display safety via RAII:** `DisplayWatchdogGuard` implements Rust `Drop`. Normal disconnect, process errors, or `Ctrl+C` automatically restore extended multi-monitor topology (`DisplaySwitch.exe /extend`) and wake standby panels (`WM_SYSCOMMAND` with `SC_MONITORPOWER = -1`).
4. **Zero-bufferbloat streaming:** Every video frame is fragmented into 1150-byte shards (safe below 1280-byte LTE/IPv6 MTU) with interleaved XOR parity shards sized dynamically by the EWMA Adaptive Bitrate controller (`AbrController`).

## 3. Wire Protocol (`voyager-protocol`)

Every datagram carries a 6-byte wire header (`VGC1` magic bytes + little-endian `u16` protocol version) serialized with `bincode` inside the `ChaCha20-Poly1305` AEAD payload:

| Packet | Direction | Purpose |
| :--- | :--- | :--- |
| `NatPunch` | Bidirectional | Opens stateful NAT pinholes before handshaking over WAN |
| `HandshakeHello` / `HandshakeAck` | Bidirectional | Exchanges SoC decoder capabilities, negotiates safe resolution/FPS, and advertises host encoder |
| `LibraryRequest` / `LibraryResponse` | Client to Host | Transfers scanned Steam titles and custom user games |
| `AddManualGame` | Client to Host | Adds a custom executable and optional cover path to host config |
| `LaunchGame` / `StopSession` | Client to Host | Starts or stops a game in `PrivateMonitorOff`, `GhostBackground`, or `Desktop` mode |
| `SessionStateUpdate` | Host to Client | Drives client state transitions (`Library`, `LaunchingSplash`, `WaitingForWindow`, `InGame`, `Stopped`) |
| `StartStream` / `StopStream` | Client to Host | Starts or stops live desktop capture and encrypted video/audio streaming (`H264AnnexB` or `JpegBaseline`) |
| `VideoShard` | Host to Client | MTU-safe video data shard or interleaved XOR-FEC parity shard |
| `AudioFrame` | Host to Client | 48 kHz stereo 4:1 IMA-ADPCM audio payload with monotonic sequence number |
| `GamepadInput` | Client to Host | Compact controller state injected into `ViGEmBus` (`XGamepad`) with UDP reorder guard |
| `TelemetryFeedback` / `AbrUpdate` | Bidirectional | Reports RTT, jitter, packet loss, and decode time; receives updated bitrate, FEC ratio, and IDR keyframe trigger |
| `Ping` / `Pong` | Bidirectional | Microsecond-precision RTT measurement |

## 4. Video Pipeline (`dxgi.rs` + `h264_encoder.rs`)

1. **Frame acquisition:** `DxgiDesktopCapturer` uses Direct3D 11 (`D3D11CreateDevice`) and `IDXGIOutput1::DuplicateOutput` to capture the desktop directly from GPU memory. If DXGI returns `E_ACCESSDENIED` (for example on a secure desktop or non-interactive service context), the host falls back to Win32 GDI `StretchBlt` + `GetDIBits` BGRA capture.
2. **Colorspace and scaling:** `bgra_to_scaled_nv12` converts and scales the captured frame into planar 4:2:0 NV12 buffers matching the negotiated stream resolution.
3. **Hardware H.264 Media Foundation MFT:** `MfH264Encoder` queries `MFTEnumEx` for hardware H.264 encoders first (`MFT_ENUM_FLAG_HARDWARE`, selecting `AMDh264Encoder` on AMD Radeon, NVENC on NVIDIA, or QSV on Intel) with fallback to the built-in Windows synchronous H.264 MFT. It configures `CODECAPI_AVLowLatencyMode = true`, updates `CODECAPI_AVEncCommonMeanBitRate` live from `AbrController`, and forces IDR keyframes (`CODECAPI_AVEncVideoForceKeyFrame`) when packet loss spikes.

## 5. Audio Loopback and Codec (`audio.rs` + `audio_codec.rs`)

`WasapiLoopbackCapturer` initializes `IAudioClient` in shared loopback mode (`AUDCLNT_STREAMFLAGS_LOOPBACK`) on the host render endpoint, converts IEEE float or 16-bit PCM into 48 kHz stereo frames, and compresses each 20 ms block (960 samples/channel) with pure-Rust stereo IMA-ADPCM (`encode_stereo_ima_adpcm`). This cuts audio bandwidth 4x (from 1.536 Mbps PCM to ~384 kbps) with zero lookahead latency and zero native C codec build dependencies across Windows, Linux, and Android ARM64.

## 6. Dynamic Interleaved XOR-FEC (`media.rs`)

`packetize_video_frame` splits an encoded frame into `D` equal-sized data shards and computes `P = ceil(D * fec_percentage / 100)` interleaved parity shards:

- Parity group `g` (`0 <= g < P`) is the bitwise XOR of every data shard `i` where `i % P == g`.
- A consecutive burst drop of up to `P` packets affects at most one shard per parity group.
- `FrameReassembler` reconstructs dropped shards in place without TCP-style retransmission stalls and immediately evicts older incomplete frames so stale frames never pile up in the decode queue.

## 7. P2P WAN NAT Traversal (`wan.rs`)

When started with `--wan`, the host runs an RFC 5389 STUN Binding Request directly on its bound streaming `UdpSocket` against `stun.cloudflare.com:3478` and `stun.l.google.com:19302`:

1. Validates the 32-bit STUN Magic Cookie (`0x2112A442`) and 96-bit cryptographic Transaction ID.
2. Decodes `XOR-MAPPED-ADDRESS` (IPv4 and IPv6) with fallback to `MAPPED-ADDRESS`.
3. Embeds the discovered external `IP:port` into `PairingTicket.wan_endpoint`.
4. `VoyagerClient` simultaneously races LAN discovery (`lan_hint` / broadcast beacon) against WAN UDP hole-punching (`NatPunch` + `HandshakeHello`). Whichever authenticated path responds first becomes the active session route.

## 8. Android Native Client (`android/` + `jni_android.rs`)

`voyager-client-core` cross-compiles to `arm64-v8a` (`libvoyager_client_core.so`) using Android NDK 27 and links into the Kotlin/Compose Android app via `jni`:

- **Transport & FEC in Rust:** Tokio UDP, `ChaCha20-Poly1305`, STUN hole-punching, XOR-FEC reassembly, and IMA-ADPCM decoding execute natively in Rust.
- **Hardware decoding in Android:** Complete H.264 Annex-B frames pass to `VideoSurfaceDecoder`, which feeds Android `MediaCodec` (`video/avc`, `KEY_LOW_LATENCY = 1`) bound directly to a `SurfaceView` with zero-queue `releaseOutputBuffer(idx, true)` rendering.
- **Low-latency audio & gamepad:** Decoded stereo PCM streams into `AudioTrack` (`PERFORMANCE_MODE_LOW_LATENCY`), while Bluetooth/USB gamepad events from `GamepadHandler` transmit directly to the host's `ViGEmBus` virtual Xbox 360 controller (`vigem-client`).
