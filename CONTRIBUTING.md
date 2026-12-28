# Contributing to Redstart

Thank you for your interest in contributing to **Redstart**.

## Prerequisites

- [Rust](https://www.rust-lang.org/tools/install) (stable, edition 2024) with `rustfmt` and `clippy`
- [Deno](https://deno.com/) for Web UI TypeScript checks and unit tests (`cd crates/redstart-server && deno task test`)
- For local Android APK builds: JDK 17, Android SDK + NDK, `rustup target add aarch64-linux-android`, and `cargo-ndk`
- For local iOS & iPadOS builds (macOS): Xcode 16+, `xcodegen`, and `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`

## Repository Principles

1. **Tailnet-first security:** `redstart-server` binds to `127.0.0.1` by default and expects Tailscale (`tailscale serve`) or another private zero-trust tunnel—never a third-party cloud relay.
2. **Rust core, thin mobile UIs:** Keep ACP protocol handling, WebSocket transport, and state logic in `crates/redstart-protocol` and `crates/redstart-core` (exposed to Kotlin and Swift via UniFFI). Keep `android/` focused on Jetpack Compose UI and Android platform integration, and `ios/` focused on SwiftUI and Apple platform integration.
3. **Cross-platform parity:** Maintain feature parity across the built-in Web UI, Android, and iOS whenever a change is not OS-specific.
4. **Strict build hygiene:** `./scripts/check-file-sizes.sh`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` (with `clippy::pedantic`), and `cargo test` must pass cleanly. `unsafe_code = "forbid"` applies to `redstart-protocol` and `redstart-server`, and hand-written code in `redstart-core` must remain safe.
5. **Test changes end-to-end:** Add unit tests for protocol framing in `redstart-protocol`, WebSocket integration tests in `crates/redstart-core/tests/`, Deno tests for Web UI TypeScript, JVM/Robolectric tests for Android, and XCTests for iOS.

## Local Development Workflow

```bash
# Format, lint, and test the Rust workspace
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test

# Verify UniFFI Kotlin and Swift bindings generate cleanly
cargo build -p redstart-core
cargo run -p redstart-core --bin uniffi-bindgen -- generate \
  --library target/debug/libredstart_core.so \
  --language kotlin \
  --out-dir android/app/src/main/java
cargo run -p redstart-core --bin uniffi-bindgen -- generate \
  --library target/debug/libredstart_core.so \
  --language swift \
  --out-dir /tmp/redstart-uniffi-swift

# On macOS, build the iOS Simulator XCFramework and generate the Xcode project
./scripts/build-ios-core.sh --sim-only
(cd ios && xcodegen generate)
```

## Documentation & Changelog

- Add notable user-facing changes under `## [Unreleased]` in [`CHANGELOG.md`](CHANGELOG.md) following [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
- Keep [`ROADMAP.md`](ROADMAP.md) strictly forward-looking (**Now / Next / Later**).

## Pull Requests

1. Fork the repository and create a branch from `main`.
2. Make focused, well-tested changes.
3. Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`.
4. Open a pull request describing the motivation, design trade-offs, and test coverage.
