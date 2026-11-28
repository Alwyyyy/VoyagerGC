# Contributing to Voyager GC

Contributions, bug reports, hardware encoder tests, and Android NDK improvements are welcome.

## Development Setup

1. Install Rust (`stable`, edition 2021) with `rustfmt` and `clippy`.
   - On Windows, use the `x86_64-pc-windows-msvc` toolchain with Visual Studio Build Tools.
2. Clone the repository:
   ```bash
   git clone https://github.com/Alwyyyy/VoyagerGC.git
   cd VoyagerGC
   ```
3. Run the local verification checks before opening a pull request:
   ```bash
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```

## Coding Standards

- Keep all four crates (`voyager-protocol`, `voyager-transport`, `voyager-host`, `voyager-client-core`) compiling cleanly on both Windows and Linux (`ubuntu-latest` runs in GitHub Actions CI).
- Gate Windows-only Win32 calls behind `#[cfg(windows)]` and provide deterministic cross-platform fallbacks under `#[cfg(not(windows))]`.
- Do not commit personal IP addresses, pairing tickets, local host configs (`host-config.json`), or hardcoded user directory paths.
- Add unit tests for any change to wire packets, FEC recovery, ABR logic, STUN parsing, or Steam VDF/ACF scanning.

## Pull Request Process

1. Create a focused branch (`feat/...`, `fix/...`, or `docs/...`).
2. Fill in the pull request template with what changed and how you tested it.
3. Wait for the `Voyager GC CI` workflow (Windows + Ubuntu) to pass before merging.
