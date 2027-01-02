[![Redstart Logo](https://raw.githubusercontent.com/bradwestness/redstart/main/assets/icon.png)](https://github.com/bradwestness/redstart)

# Redstart

[![CI](https://github.com/bradwestness/redstart/actions/workflows/ci.yml/badge.svg)](https://github.com/bradwestness/redstart/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-2024-DEA584)](https://www.rust-lang.org/)
[![Android](https://img.shields.io/badge/Android-Jetpack%20Compose-3DDC84)](https://developer.android.com/compose)
[![iOS](https://img.shields.io/badge/iOS%20%26%20iPadOS-SwiftUI-0A84FF)](https://apps.apple.com/us/app/redstart-client/id6853279548)
[![App Store](https://img.shields.io/badge/App%20Store-Redstart%20Client-0D96F6)](https://apps.apple.com/us/app/redstart-client/id6853279548)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](https://github.com/bradwestness/redstart/blob/main/LICENSE)

**Tailscale-native ACP host server, Web UI, Android (Jetpack Compose), and iOS/iPadOS (SwiftUI) clients powered by Rust and UniFFI.**

[Website](https://redstart.westness.cc) · [App Store (iOS & iPadOS)](https://apps.apple.com/us/app/redstart-client/id6853279548) · [Android Closed Beta](https://redstart.westness.cc/#android-beta) · [Setup Walkthrough](https://github.com/bradwestness/redstart/wiki/Getting-Started) · [Roadmap](https://github.com/bradwestness/redstart/blob/main/ROADMAP.md) · [Changelog](https://github.com/bradwestness/redstart/blob/main/CHANGELOG.md) · [Contributing](https://github.com/bradwestness/redstart/blob/main/CONTRIBUTING.md) · [Security](https://github.com/bradwestness/redstart/blob/main/SECURITY.md)

Redstart lets you talk to a persistent local coding agent (`agy acp` or any stdio ACP server) from your browser, iPhone/iPad, or Android phone over your private Tailscale tailnet—no third-party cloud relays, no SSH terminal juggling.

## Screenshots

### Built-in Web UI (Dark & Light Themes, Workspace Diffs & Git Graph)

![Redstart Web UI Workspace](assets/screenshots/web-workspace.png)

### Native iOS & iPadOS Client (SwiftUI)

| iOS Chat & Push-to-Talk | Workspace & Git Inspector | Unified Multi-Host Menu | iPadOS Split View |
| :---: | :---: | :---: | :---: |
| ![iOS Chat](assets/screenshots/ios-chat.png) | ![iOS Workspace](assets/screenshots/ios-workspace.png) | ![iOS Menu](assets/screenshots/ios-menu.png) | ![iPadOS Split View](assets/screenshots/ipad-chat.png) |

### Native Android Client (Jetpack Compose)

| Mobile TUI & Push-to-Talk | Unified Multi-Host Menu | Workspace & Git Graph |
| :---: | :---: | :---: |
| ![Android Chat](assets/screenshots/android-chat.png) | ![Android Drawer](assets/screenshots/android-drawer.png) | ![Android Git History](assets/screenshots/android-history.png) |

### Hands-Free Mode (Android)

Swipe up from the mic button for a zero-tap, full-screen OLED voice cockpit with acoustic-echo-cancelled voice barge-in, subtle audio earcons, glanceable 1–2 word state cues, spoken permissions & elicitations, and a 60fps phosphor oscilloscope tinted to your active agent's brand palette:

| Speaking · Barge-In Armed (Antigravity) | Listening · Agent-Branded Cockpit (Qwen Code) |
| :---: | :---: |
| ![Android Hands-Free Mode Speaking](assets/screenshots/android-hands-free.png) | ![Android Hands-Free Mode Listening](assets/screenshots/android-hands-free-listening.png) |

> **Download for iOS & iPadOS (App Store):**
> Install **[Redstart Client on the App Store](https://apps.apple.com/us/app/redstart-client/id6853279548)** (free, MIT-licensed, iOS & iPadOS 18+).
>
> **Join the Android Closed Beta (Google Play):**
> 1. Join the open tester group: **[redstart-testers@googlegroups.com](https://groups.google.com/g/redstart-testers)**
> 2. Opt in on the web: **[play.google.com/apps/testing/cc.westness.redstart](https://play.google.com/apps/testing/cc.westness.redstart)**
> 3. Install via the direct Play Store listing: **[play.google.com/store/apps/details?id=cc.westness.redstart](https://play.google.com/store/apps/details?id=cc.westness.redstart)** *(or grab the signed APK from **[GitHub Releases](https://github.com/bradwestness/redstart/releases/latest)**)*
>
> **Seeing a blank Play Store screen or "not found"?** Make sure the **Google Play Store app** is switched to the **same Google account** you used in your browser to join the group (check the profile avatar in the top-right of Play Store), then reopen the direct listing link above. Closed-testing apps do not appear in normal Play Store search.

## Why "Redstart"?

A **redstart** is a small songbird known for its bright flame-orange tail. Its name comes from Old English *rēadsteort* (*steort* = **"tail"**)—a nod to staying privately connected to your workstation over your **Tailscale tailnet** with zero cloud relays.

## Workspace Layout

- `crates/redstart-protocol` — Shared ACP JSON-RPC 2.0 request builders, response parsers, and `$/ping` framing.
- `crates/redstart-server` — Persistent ACP host server (`redstart-server`) with built-in MASH + Pico CSS Web UI, SQLite + FTS5 session/message store, workspace/host inspector, built-in MCP server, zero-token Tailscale identity, auto-discovered host mesh (`/api/host/manifest`), tailnet-shared MCP Hub, unified cross-host Recents & Smart `+ New` launcher, peer-to-peer Worktree Teleport & Cross-OS Build/Verify Matrix, auto-restart, `Sec-WebSocket-Protocol` negotiation, `$/ping` handling, `/healthz`, and optional bearer token auth.
- `crates/redstart-core` — Rust WebSocket + ACP client core (`RedstartClient`) exported to Kotlin and Swift via Mozilla **UniFFI** (`cdylib` + `staticlib` + `uniffi-bindgen`).
- `android/` — Thin Kotlin + Jetpack Compose Material 3 Android app consuming `uniffi.redstart_core`.
- `ios/` — Universal SwiftUI iOS & iPadOS 18+ app (`XcodeGen`) consuming `RedstartCore` (`RedstartCoreFFI.xcframework`).
- `deploy/` — `systemd --user` service template for running `redstart-server` persistently behind `tailscale serve`.

## Quick Start (Redstart Server)

> Looking for a complete step-by-step guide (Tailscale MagicDNS & HTTPS setup, background services on Linux/macOS/Windows, multi-agent discovery, and troubleshooting)? See the full **[Getting Started Walkthrough](https://github.com/bradwestness/redstart/wiki/Getting-Started)**.

Run the one-command interactive setup wizard (100% user-level — no `sudo`, Administrator elevation, or Rust toolchain required; downloads and SHA-256-verifies the latest tagged `redstart-server` release binary by default—or builds from source with `--from-source` / inside a local clone—discovers all installed ACP agents, generates a 256-bit `REDSTART_TOKEN`, optionally configures private Tailscale HTTPS + a persistent user-level `systemd` / `launchd` / Task Scheduler service, and prints your mobile pairing QR code & Web UI unlock URL):

```bash
# Homebrew (macOS / Linux)
brew install bradwestness/tap/redstart && redstart-server setup

# Linux / macOS (zero Rust or git clone required)
curl -fsSL https://raw.githubusercontent.com/bradwestness/redstart/main/scripts/setup-server.sh | bash

# Windows PowerShell (zero Rust or git clone required)
irm https://raw.githubusercontent.com/bradwestness/redstart/main/scripts/setup-server.ps1 | iex

# Or from an existing local clone:
./scripts/setup-server.sh          # Linux / macOS
.\scripts\setup-server.ps1         # Windows

# Update an existing user-space install in place:
redstart-server update

# Or re-run the setup wizard at any time:
redstart-server setup
```

*(Prefer building from source? Pass `--from-source` to the setup script, or run `cargo install --git https://github.com/bradwestness/redstart redstart-server --locked --force && redstart-server setup`.)*

## Generating Kotlin UniFFI Bindings & Building the Android Library

```bash
# Build host library and generate Kotlin bindings
cargo build -p redstart-core
cargo run -p redstart-core --bin uniffi-bindgen -- generate \
  --library target/debug/libredstart_core.so \
  --language kotlin \
  --out-dir android/app/src/main/java

# Cross-compile Android arm64 .so (requires rustup target add aarch64-linux-android + cargo-ndk + Android NDK)
cargo ndk -t arm64-v8a -o android/app/src/main/jniLibs build -p redstart-core --release
```

## Verification

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```
