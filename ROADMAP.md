# Redstart Roadmap

This is a living, prioritized roadmap organized into **Now / Next / Later** by impact, designed to leverage the full **Agent Client Protocol (ACP)** surface area on Android. Completed work moves off this roadmap and into [`CHANGELOG.md`](CHANGELOG.md).

## Now

- **Driving Mode v2 — Zero-tap hands-free voice loop, cues & spoken elicitations** — Upgrade Android Driving Mode so zero tapping is required between entering and exiting: add acoustic-echo-cancelled voice barge-in (speaking while the agent is replying immediately pauses TTS, cancels the active turn if still streaming, and captures the new prompt), subtle audio earcons for listening/sent/thinking/interrupted states, a glanceable 1–2 word state indicator (`Listening`, `Thinking…`, `Speaking`, `Needs input`, `Paused`) paired with distinct state animations, and hands-free voice handling for permissions and elicitations (reading prompts/options aloud to resolve simple approve/deny or multiple-choice answers by voice, while safely announcing and pausing for sensitive or multi-field screen-only forms).
- **Multi-format server-side export for rendered SVG, Mermaid & Math cards (`SVG`, `WebP`, `PNG`, `JPG`)** — Extend `redstart-server`'s SVG rendering endpoint so all format conversion (sanitized vector SVG plus pure-Rust server-side rasterization to WebP, PNG, and JPG with consistent theme, padding, resolution, and native alpha/transparency preservation for SVG/PNG/WebP with an optional solid theme backdrop for JPG or opaque exports) happens centrally on the host. Replace the Web UI's hidden `Shift+click` export and Android's PNG-only save button with a unified tap-to-open compact format picker menu (anchored popover on desktop/mobile Web UI; Material 3 `DropdownMenu` on Android, saving raster formats to `Pictures/Redstart` and `.svg` to `Downloads/Redstart` via `MediaStore.Downloads`).
- **Inline workspace images, audio & video in Markdown replies** — Resolve `![caption](file:///...)`, repo-relative (`./screenshots/demo.png`), and absolute host media paths in agent Markdown messages against the active session `cwd` via authenticated `/workspace/raw` (with HTTP `Range` support for smooth audio/video scrubbing and `/api/render/svg` sanitization for local `.svg` files). Render inline image cards and inline audio/video players across both Web UI and Android, sharing one unified authenticated transport and routing all downloads (artifacts, original media clips, and multi-format SVG/image exports) through `WorkspaceDownloadCoordinator` / `WorkspaceDownloadService`.
- **Android System Status Bar & Live Updates Polish** — Replace `R.mipmap.ic_launcher` notification icons with crisp monochrome vector status-bar icons distinct per state (active download, active agent turn, permission approval / question awaiting input, and future background PTY sessions). Ensure ongoing downloads and active turns surface reliably in the system status bar without sound/vibration clutter (silent `IMPORTANCE_DEFAULT` channels + Android 16 `Live Updates` promoted ongoing progress chips where supported), plus an in-app active-download progress badge with one-tap cancel.
- **Prebuilt server binaries & container images** — Publish tagged multi-platform `redstart-server` binaries (Linux `x86_64`/`aarch64`, macOS `arm64`/`x86_64`, Windows `x86_64`) with `SHA256SUMS.txt` via GitHub Releases, a one-line installer script (`cargo-binstall` / Homebrew support), plus prebuilt multi-arch OCI images on GHCR so users don't need a Rust toolchain installed.
- **Cross-Platform Server Self-Update & Opt-In Escape Hatch** — Build on the shipped Client ↔ Server Version Handshake (`"self_update"` capability seam) once prebuilt release binaries are published: add a cross-platform `redstart-server update` subcommand (Linux/macOS atomic rename + service-manager respawn via Axum graceful shutdown; Windows `.exe.old` swap + Task Scheduler relaunch; automatic package-manager/container/read-only guard with SHA-256 verification) and an opt-in, checksum-verified `POST /api/server/update` escape hatch triggered directly from Android/Web UI when `"self_update"` is advertised.

## Next

- **End-to-end encrypted, agent-blind PTY terminal passthrough** — Add a direct human-only interactive shell (`portable-pty` over a dedicated `/ws/pty` endpoint with ephemeral ECDH + AEAD frame encryption on top of Tailscale TLS) across both Web UI (vendored `xterm.js`) and Android (pure-Rust VT100 state in `redstart-core` + Compose terminal grid with an extra-key toolbar). Never touches ACP agents, SQLite transcripts, FTS5, or logs—ideal for running `keytool`, `sudo`, `ssh`, `gh auth login`, or editing secrets privately from your phone or browser, with an optional read-only `suggest_terminal_command` MCP handoff.
- **Podman Containerfile & Quadlet** — Optional rootless Podman sandbox packaging `redstart-server` + agent CLIs for isolated workspaces.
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
