# Contributing to Redstart

Thank you for your interest in contributing to **Redstart**.

## Prerequisites

- [Rust](https://www.rust-lang.org/tools/install) (stable, edition 2024) with `rustfmt` and `clippy`
- For local Android APK builds: JDK 17, Android SDK (API 35) + NDK 27, `rustup target add aarch64-linux-android`, and `cargo-ndk`

## Repository Principles

1. **Tailnet-first security:** `redstart-bridge` binds to `127.0.0.1` by default and expects Tailscale (`tailscale serve`) or another private zero-trust tunnel—never a third-party cloud relay.
2. **Rust core, thin Android UI:** Keep ACP protocol handling, WebSocket transport, and state logic in `crates/redstart-protocol` and `crates/redstart-core` (exposed via UniFFI). Keep `android/` focused on Jetpack Compose UI and Android platform integration.
3. **Strict build hygiene:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` (with `clippy::pedantic`), and `cargo test` must pass cleanly. `unsafe_code = "forbid"` applies to `redstart-protocol` and `redstart-bridge`, and hand-written code in `redstart-core` must remain safe.
4. **Test changes end-to-end:** Add unit tests for protocol framing in `redstart-protocol` and WebSocket integration tests in `crates/redstart-core/tests/`.

## Local Development Workflow

```bash
# Format, lint, and test the Rust workspace
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test

# Verify UniFFI Kotlin bindings generate cleanly
cargo build -p redstart-core
cargo run -p redstart-core --bin uniffi-bindgen -- generate \
  --library target/debug/libredstart_core.so \
  --language kotlin \
  --out-dir android/app/src/main/java
```

## Documentation & Changelog

- Add notable user-facing changes under `## [Unreleased]` in [`CHANGELOG.md`](CHANGELOG.md) following [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
- Keep [`ROADMAP.md`](ROADMAP.md) strictly forward-looking (**Now / Next / Later**).

## Pull Requests

1. Fork the repository and create a branch from `main`.
2. Make focused, well-tested changes.
3. Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`.
4. Open a pull request describing the motivation, design trade-offs, and test coverage.
