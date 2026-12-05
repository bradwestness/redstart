# Redstart Roadmap

This is a living, prioritized roadmap organized into **Now / Next / Later** by impact, designed to leverage the full **Agent Client Protocol (ACP)** surface area on Android. Completed work moves off this roadmap and into [`CHANGELOG.md`](CHANGELOG.md).

## Now

- **Canonical ACP v2 upgrade (once `schema-v2.0.0` reaches GA)** — Use the `_meta.redstart.supportedCanonicalVersions` handshake seam in `initialize` to negotiate v2 natively with v2-capable agents (non-blocking steering, subagents, background work) while continuing to serve canonical v1 to older Play Store APKs.
- **End-to-end encrypted, agent-blind PTY terminal passthrough** — Add a direct human-only interactive shell (`portable-pty` over a dedicated `/ws/pty` endpoint with ephemeral ECDH + AEAD frame encryption on top of Tailscale TLS) across both Web UI (vendored `xterm.js`) and Android (pure-Rust VT100 state in `redstart-core` + Compose terminal grid with an extra-key toolbar). Never touches ACP agents, SQLite transcripts, FTS5, or logs—ideal for running `keytool`, `sudo`, `ssh`, `gh auth login`, or editing secrets privately from your phone or browser, with an optional read-only `suggest_terminal_command` MCP handoff.
- **Prebuilt server binaries & container images** — Publish tagged multi-platform `redstart-server` binaries (Linux `x86_64`/`aarch64`, macOS `arm64`/`x86_64`, Windows `x86_64`) with `SHA256SUMS.txt` via GitHub Releases, a one-line installer script (`cargo-binstall` / Homebrew support), plus prebuilt multi-arch OCI images on GHCR so users don't need a Rust toolchain installed.
- **Client ↔ Server Version Handshake & Cross-Platform Self-Update Escape Hatch** — Advertise `serverVersion`, monotonic `apiVersion`, `minClientApiVersion`, and `capabilities` in `initialize._meta.redstart` and authenticated `/healthz` so Android handles outdated servers gracefully (soft update banner with capability-gated features vs. clear hard-incompatibility screen instead of cryptic errors). Pair with a cross-platform `redstart-server update` subcommand (Linux/macOS atomic rename + service-manager respawn via Axum graceful shutdown; Windows `.exe.old` swap + Task Scheduler relaunch; automatic package-manager/read-only guard) and an opt-in, checksum-verified `POST /api/server/update` escape hatch triggered from the Android app when `"self_update"` is advertised.

## Next

- **Android Eyes-Free Driving Mode** — Full-screen, zero-text takeover built on top of Redstart's existing Hands-Free continuous voice loop (auto-listen + spoken TTS replies) so nothing on screen tempts you to read while driving. Replaces the chat transcript with a live **audio oscilloscope / waveform visualizer** driven by microphone RMS (`voiceRmsDb`), agent thinking pulses, and TTS speech output—paired with keep-screen-on support, large high-contrast eyes-free controls (interrupt, pause/resume listening, exit), and a fluid quick-entry gesture right from the normal chat screen (e.g., **swiping up on the mic/PTT composer button**, with swipe-down to dismiss).
- **Podman Containerfile & Quadlet** — Optional rootless Podman sandbox packaging `redstart-server` + agent CLIs for isolated workspaces.
- **Homelab & Tailnet MCP Tools** — Expand `redstart-server`'s built-in MCP server with additional host/tailnet capabilities:
  - Event-driven triggers (`watch_threshold`) — Complement cron schedules with event hooks (PID exit, disk/GPU threshold, git branch push) that wake an agent and notify your phone.
- **Phone-Bridge & Multi-Agent Team MCP Tools** —
  - `request_phone_input` — User-initiated photo, ML Kit document scan, or quick confirmation requests from an agent when physical-world context is needed.
  - `shared_blackboard` & `ask_council` — Project-scoped shared scratchpads and parallel multi-agent review fan-out across `agy`, `qwen`, `claude`, `codex`, `gemini`, `opencode`, and `goose`.
  - Approval-gated homelab ops — Structured one-tap approve/deny cards for higher-impact host actions (restarting a service/container, running backups, or deploying a build).

## Google Play Store Release Readiness

Remaining milestone to promote Redstart from Closed Beta to a public Google Play Store listing:

- **Clear Closed Testing gate & promote to Production** — Complete Google Play's **14-day / 12-tester closed testing** requirement on the `alpha` Closed Testing track, submit for Production access, and optionally add F-Droid metadata.
