# Changelog

All notable changes to **Redstart** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- **Pairing URI & Branded QR Onboarding (`redstart-protocol` & `redstart-bridge`):** Added `PairingUri` (`redstart://connect?...`), `redstart-bridge pair` CLI with Tailscale `MagicDNS` auto-detection and cross-platform Unicode half-block terminal QR output (`EcLevel::H`), plus built-in `/pair` and `/pair.svg` endpoints embedding the Redstart bird emblem inside the QR code.
- **Shared Protocol Crate (`redstart-protocol`):** ACP JSON-RPC 2.0 request builders (`initialize`, `session/new`, `session/load`, `session/list`, `session/prompt`, `$/ping`), `AgentInfo` and `session/update` text-delta parsers, and local ping handling.
- **Persistent Host Bridge (`redstart-bridge`):** Supervised single-process ACP stdio-to-WebSocket daemon (`Axum` + `Tokio`) with automatic restart, `Sec-WebSocket-Protocol` subprotocol negotiation, local `$/ping` heartbeats, `/healthz` status endpoint, and optional bearer/`?token=` auth.
- **UniFFI Rust Client Core (`redstart-core`):** Async `rustls` WebSocket + ACP client (`RedstartClient`, `RedstartEvent`, `RedstartEventListener`) exported to Kotlin via Mozilla UniFFI, bundled `uniffi-bindgen` binary, and end-to-end WebSocket streaming integration tests.
- **Android Jetpack Compose Shell (`android/`):** Material 3 dark-theme Android app (`cc.westness.redstart`) wired to `uniffi.redstart_core` with Tailscale URL input, live connection status, and streaming prompt/response chat UI.
- **Deployment & CI:** `deploy/redstart-bridge.service` `systemd --user` template and `.github/workflows/ci.yml` covering Rust checks plus `cargo-ndk` + UniFFI + Gradle `arm64-v8a` APK builds.
