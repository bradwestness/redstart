# Redstart Roadmap

This is a living, prioritized roadmap organized into **Now / Next / Later** by impact, designed to leverage the full **Agent Client Protocol (ACP)** surface area on Android. Completed work moves off this roadmap and into [`CHANGELOG.md`](CHANGELOG.md).

## Now

- **Inline workspace images, audio & video in Markdown replies** — Resolve `![caption](file:///...)`, repo-relative (`./screenshots/demo.png`), and absolute host media paths in agent Markdown messages against the active session `cwd` via authenticated `/workspace/raw` (with HTTP `Range` support for smooth audio/video scrubbing and `/api/render/svg` sanitization for local `.svg` files). Render inline image cards and inline audio/video players across both Web UI and Android, sharing one unified authenticated transport and routing all downloads (artifacts, original media clips, and multi-format SVG/image exports) through `WorkspaceDownloadCoordinator` / `WorkspaceDownloadService`.
- **Android System Status Bar & Live Updates Polish** — Replace `R.mipmap.ic_launcher` notification icons with crisp monochrome vector status-bar icons distinct per state (active download, active agent turn, permission approval / question awaiting input, and future background PTY sessions). Ensure ongoing downloads and active turns surface reliably in the system status bar without sound/vibration clutter (silent `IMPORTANCE_DEFAULT` channels + Android 16 `Live Updates` promoted ongoing progress chips where supported), plus an in-app active-download progress badge with one-tap cancel.

## Next

- **Pure-Rust Host Kokoro-82M TTS Voice Endpoint (`POST /api/tts/stream`)** — Add an opt-in, pure-Rust Kokoro-82M text-to-speech engine to `redstart-server` (Apache-2.0, CPU-fast, pure-Rust phonemizer with zero Python or `espeak-ng` system deps, on-demand SHA-256-verified model weights cached in `~/.cache/redstart/models/`, bounded concurrency, and instant stream cancellation on barge-in). Advertise `"host_tts"` via the Client ↔ Server capability handshake and route **both Web UI and Android** (including Driving Mode) to stream host-synthesized audio instead of OS/browser system TTS—giving every platform one consistent neural voice (with voice selection and optional per-agent voice presets), with automatic fallback to system TTS only when host TTS is disabled or unavailable.
- **Cross-platform contextual feature-discovery nudges & coach marks** — Add a lightweight, non-intrusive anchored tooltip / spotlight nudge system across both Android and the Web UI to surface discoverable gestures and new capabilities in context (e.g., swipe-up on the mic for Driving Mode, diagram export formats, prompt queuing, `@` file mentions, and slash commands). Show at most one tip at a time, never interrupt active turns or Driving Mode, and persist per-tip dismissed/used state server-side in `redstart-server`'s SQLite store (synced across all browsers and Android devices, with a lightweight local cache to prevent flash-before-sync and a settings reset option) so a nudge dismissed or used on one client is never shown again on another.
- **End-to-end encrypted, agent-blind PTY terminal passthrough** — Add a direct human-only interactive shell (`portable-pty` over a dedicated `/ws/pty` endpoint with token-authenticated ephemeral ECDH + AEAD frame encryption) across both Web UI (vendored `xterm.js`) and Android (pure-Rust VT100 state in `redstart-core` + Compose terminal grid with an extra-key toolbar). Restricted by default to encrypted `wss://` (Tailscale HTTPS) or local loopback (`localhost`/`127.0.0.1`)—matching browser WebCrypto Secure Context rules—with a clear setup prompt if accessed over plaintext LAN. Designed to prevent inadvertent secret leakage: never touches ACP agents, SQLite transcripts, FTS5, replay buffers, or logs; disables shell history (`HISTFILE=/dev/null`) and unsafe OSC 52 clipboard reads; enables Android `FLAG_SECURE` + `IME_FLAG_NO_PERSONALIZED_LEARNING` while open; and keeps the optional `suggest_terminal_command` MCP handoff strictly one-way, control-char-sanitized, and human-confirmed (never auto-executed)—ideal for running `keytool`, `sudo`, `ssh`, `gh auth login`, or editing secrets privately from your phone or browser.
- **Podman Containerfile, Quadlet & GHCR multi-arch OCI images** — Optional rootless Podman sandbox and prebuilt multi-arch OCI images on GHCR packaging `redstart-server` + agent CLIs for isolated workspaces.
- **Homelab & Tailnet MCP Tools** — Expand `redstart-server`'s built-in MCP server with additional host/tailnet capabilities:
  - Event-driven triggers (`watch_threshold`) — Complement cron schedules with event hooks (PID exit, disk/GPU threshold, git branch push) that wake an agent and notify your phone.
- **Phone-Bridge & Multi-Agent Team MCP Tools** —
  - `request_phone_input` — User-initiated photo, ML Kit document scan, or quick confirmation requests from an agent when physical-world context is needed.
  - `shared_blackboard` & `ask_council` — Project-scoped shared scratchpads and parallel multi-agent review fan-out across `agy`, `qwen`, `claude`, `codex`, `gemini`, `opencode`, and `goose`.
  - Approval-gated homelab ops — Structured one-tap approve/deny cards for higher-impact host actions (restarting a service/container, running backups, or deploying a build).

## Later

- **Canonical ACP v2 upgrade (once `schema-v2.0.0` reaches GA)** — Use the `_meta.redstart.supportedCanonicalVersions` handshake seam in `initialize` to negotiate v2 natively with v2-capable agents (non-blocking steering, subagents, background work) while continuing to serve canonical v1 to older Play Store APKs.

## Google Play Store Release Readiness

Remaining milestone to promote Redstart from Closed Beta to a public Google Play Store listing:

- **Clear Closed Testing gate & promote to Production** — Complete Google Play's **14-day / 12-tester closed testing** requirement on the `alpha` Closed Testing track, submit for Production access, and optionally add F-Droid metadata.
