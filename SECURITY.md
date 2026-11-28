# Security Policy

## Cryptographic Design

Voyager GC protects control, telemetry, input, and media traffic with a single-layer transport design:

- **Session encryption:** `ChaCha20-Poly1305` AEAD (`crates/voyager-transport/src/crypto.rs`) with 256-bit random per-host session keys generated from `OsRng`.
- **Direction-separated nonces:** Host and client derive non-overlapping 96-bit nonces (`peer_role_prefix || monotonic_counter`) to prevent nonce reuse on bidirectional UDP streams.
- **Host identity:** Each host generates an `Ed25519` keypair (`ed25519-dalek`) embedded in its `voyager://v1/...` pairing ticket.
- **Stray packet rejection:** Any UDP datagram failing AEAD tag verification is dropped silently before wire deserialization.

## Handling Pairing Tickets

A `voyager://v1/...` pairing ticket contains the host's symmetric session key. Treat pairing tickets and QR codes like private credentials:

- Never paste a live pairing ticket into public GitHub issues, pull requests, or screenshots.
- Host configuration files (`%APPDATA%\VoyagerGC\host-config.json` on Windows, `~/.config/voyager-gc/host-config.json` on Linux/macOS) are stored outside the repository and ignored by `.gitignore`.

## Reporting a Vulnerability

If you find a cryptographic flaw, authentication bypass, memory safety issue in FFI/Win32 bindings, or command injection bug in game launching:

1. Do **not** open a public issue with exploit details.
2. Open a private GitHub Security Advisory on `https://github.com/Alwyyyy/VoyagerGC/security/advisories/new`.
3. Include affected crate/file paths, reproduction steps, and expected impact.
