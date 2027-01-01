# Redstart

**Redstart** is a Tailscale-native web, voice, and mobile client for **Agent Client Protocol (ACP)** coding agents. It pairs a persistent Rust ACP host server (`redstart-server`) and built-in MASH-stack Web UI with native **iOS/iPadOS** (SwiftUI) and **Android** (Jetpack Compose) apps powered by a shared Rust client core (`redstart-core`) over Mozilla UniFFI.

## Why Redstart?

The name **Redstart** comes from the songbird known for its bright flame-orange tail—from Old English *rēadsteort* (*steort* = **"tail"**), a nod to running privately over your **Tailscale tailnet** with zero third-party cloud relays.

- **Zero third-party relays:** Everything stays private on your Tailnet via `127.0.0.1` + `tailscale serve`.
- **Voice-first mobile & LAN speaker UX:** Hold-to-talk Push-to-Talk, Hands-Free Voice Cockpit, streaming sentence-by-sentence TTS replies, direct audio clip recording, and zero-cloud LAN Google Cast speaker announcements.
- **Agent-agnostic ACP:** Defaults to `agy acp`, and works with any stdio ACP agent (Claude Code, Codex, Gemini CLI, OpenCode, Goose, etc.).
- **Mobile IDE & multi-host power:** Bottom-anchored streaming conversation, Markdown + diff code cards with tap-to-comment review, collapsible thinking traces, expandable tool logs, LSP diagnostics, isolated Git worktrees, Worktree Teleport, Cross-OS Matrix Verify, and MCP Hub management.

## Documentation

- **[[Getting Started|Getting-Started]]** — Install `redstart-server`, expose it over Tailscale Serve, open the Web UI or pair your phone via QR code, and build the mobile apps.
- **[[Redstart Server|Redstart-Server]]** — CLI flags, environment variables, systemd service setup, endpoints, and using other ACP agents.
- **[[Smart Speakers & Voice|Smart-Speakers]]** — Zero-cloud LAN Google Home / Cast speaker announcements, local TTS, Home Assistant Assist, Siri Shortcuts, and opt-in Alexa skill setup.
- **[[Android App|Android-App]]** — Push-to-Talk, Hands-Free Mode, streaming TTS, Composer Markdown, mobile IDE/Git/LSP tools, and local Android dev workflow.
- **[[iOS & iPadOS App|iOS-App]]** — Native SwiftUI iPhone & iPad client, Hands-Free voice cockpit, Composer Markdown, Git/LSP inspector, Host Power Tools, and XcodeGen dev workflow.
- **[[Architecture|Architecture]]** — Workspace crate layout, UniFFI bindings, ACP JSON-RPC lifecycle, and `initialize` caching.
- **[[App Store Release|App-Store-Release]]** — Signing, archiving, TestFlight, and App Store Connect release guide for iOS & iPadOS.
- **[[Play Store Release|Play-Store-Release]]** — Signed `.aab` builds, side-by-side dev installs, and Google Play Console release guide for Android.
