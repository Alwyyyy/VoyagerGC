PRs welcome! Please open an issue first to explain the bug or idea so we can agree on the approach before spending time writing code.

Keep commit messages short and clear (skim `git log` for our style).

Before opening a PR, make sure the workspace builds and passes checks:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Please keep Windows-only code behind `#[cfg(windows)]` so Linux CI stays green, and never commit local IPs, pairing tickets, or config files.
