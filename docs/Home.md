# Redstart

**Redstart** is a Tailscale-native web, voice, and mobile client for **Agent Client Protocol (ACP)** coding agents. It pairs a persistent Rust ACP host server (`redstart-server`) and built-in MASH-stack Web UI with a native Android Jetpack Compose app powered by a shared Rust client core (`redstart-core`) over Mozilla UniFFI.

## Why Redstart?

The name **Redstart** comes from the songbird known for its bright flame-orange tail—from Old English *rēadsteort* (*steort* = **"tail"**), a nod to running privately over your **Tailscale tailnet** with zero third-party cloud relays.

- **Zero third-party relays:** Everything stays private on your Tailnet via `127.0.0.1` + `tailscale serve`.
- **Voice-first mobile UX:** Hold-to-talk Push-to-Talk input with live partial transcripts and streaming sentence-by-sentence Android TTS replies (with Markdown and code blocks stripped automatically).
- **Agent-agnostic ACP:** Defaults to `agy acp`, and works with any stdio ACP agent (Claude Code, Codex, Gemini CLI, OpenCode, Goose, etc.).
- **Mobile TUI feel:** Bottom-anchored streaming conversation, Markdown + diff code cards, collapsible thinking traces, expandable tool logs, one-tap permission approvals, `/` slash commands, and a compact TUI status strip for Model / Mode / Effort and context usage.

## Documentation

- **[[Getting Started|Getting-Started]]** — Install `redstart-server`, expose it over Tailscale Serve, open the Web UI or pair your phone via QR code, and build the Android app.
- **[[Redstart Server|Redstart-Server]]** — CLI flags, environment variables, systemd service setup, endpoints, and using other ACP agents.
- **[[Android App|Android-App]]** — Push-to-Talk, streaming TTS, TUI controls, session management, and local Android dev workflow.
- **[[Architecture|Architecture]]** — Workspace crate layout, UniFFI bindings, ACP JSON-RPC lifecycle, and `initialize` caching.
