# Redstart Roadmap

This is a living, prioritized roadmap organized into **Now / Next / Later** by impact, designed to leverage the full **Agent Client Protocol (ACP)** surface area on Android. Completed work moves off this roadmap and into [`CHANGELOG.md`](CHANGELOG.md).

## Now


### UI Overhaul (Native Studio — Streamlined, Borderless & Cross-Platform)

Ordered by dependency so each phase builds cleanly on the last across Web UI and Android without rework:

- **Phase 2 — Chat Canvas, Top Bar & Unified Floating Composer Dock** — Replace the multi-row bordered composer with a single elevated floating composer container (textarea above, borderless attach/model/mode/git/mic rail below), add a centered reading measure (`~820px` max-width) on desktop Web and Android tablet, soften timeline surfaces (borderless tinted user prompts, lighter tool-run rows, borderless tinted inline code, unified code/mermaid blocks), and simplify the top bar to `Title` + concise `repo · host · agent` (fixing the mobile Web path-chip / notification-bell overlap and Android's truncated filesystem path).
- **Phase 3 — Streamlined Sidebar, Workspace Inspector & Diff Viewer** — Replace bordered `[host]` sidebar badges with quiet inline metadata, hover-reveal desktop row actions, and add readable fallbacks for untitled UUID sessions; collapse the 7-band Workspace `Changes` header into a compact single-line branch/action bar (eliminating orphan-wrapped `Push` buttons and bordered summary boxes); flatten `Host` telemetry into hairline-separated sparkline sections; and remove the duplicate filename sub-bar in the Diff Viewer.
- **Phase 4 — Native-Grade Modals & Flows** — Standardize all 7 dialogs onto one hairline/tonal modal grammar with progressive disclosure: lead `+ New Session` with Project + Agent + Start (collapsing manual directory browsing/worktree options and deduping recent directories), fix the split tab bar in `Hosts` and collapse `Add Bookmark` behind `+ Add host`, flatten the 11 stacked `MCP Hub` catalog cards into edge-to-edge hairline rows, drop redundant inline status badges in `Preferences` and reconcile `Browser Notifications` into one control, and unify `Schedules`, `Teleport`, and `Matrix` controls.
- **Phase 5 — Mobile Web, Android Parity & Visual Regression Polish** — Mirror Phases 2–4 in Jetpack Compose (replace `1dp` outlined filter/tab boxes with tonal/underline Material 3 controls, prevent phone composer chip clipping, cap tablet reading measure, keep contextual nudges non-overlapping) and refresh `assets/screenshots/` showcase PNGs via `capture-screenshots`.

### Platform & Capabilities
- **End-to-end encrypted, agent-blind PTY terminal passthrough** — Add a direct human-only interactive shell (`portable-pty` over a dedicated `/ws/pty` endpoint with token-authenticated ephemeral ECDH + AEAD frame encryption) across both Web UI (vendored `xterm.js`) and Android (pure-Rust VT100 state in `redstart-core` + Compose terminal grid with an extra-key toolbar). Restricted by default to encrypted `wss://` (Tailscale HTTPS) or local loopback (`localhost`/`127.0.0.1`)—matching browser WebCrypto Secure Context rules—with a clear setup prompt if accessed over plaintext LAN. Designed to prevent inadvertent secret leakage: never touches ACP agents, SQLite transcripts, FTS5, replay buffers, or logs; disables shell history (`HISTFILE=/dev/null`) and unsafe OSC 52 clipboard reads; enables Android `FLAG_SECURE` + `IME_FLAG_NO_PERSONALIZED_LEARNING` while open; and keeps the optional `suggest_terminal_command` MCP handoff strictly one-way, control-char-sanitized, and human-confirmed (never auto-executed)—ideal for running `keytool`, `sudo`, `ssh`, `gh auth login`, or editing secrets privately from your phone or browser.

## Next

- **Podman Containerfile, Quadlet & GHCR multi-arch OCI images** — Optional rootless Podman sandbox and prebuilt multi-arch OCI images on GHCR packaging `redstart-server` + agent CLIs so isolated workspace sandboxes can join your tailnet as first-class ephemeral Redstart hosts selectable right from the host switcher.

## Later

- **Scoped Cross-Tailnet Session & Diff Review Sharing** — Leverage Tailscale node sharing across separate tailnets to share *one* active session or inline tap-to-comment diff review (read-only or co-steered) with a teammate or secondary device without exposing other repos, sessions, or host operations.
- **GMS-Free Android `foss` Build Flavor (F-Droid Readiness)** — Add a `gms` vs `foss` Android flavor dimension isolating the 3 Play Services / ML Kit dependencies (QR code scanner, Document Scanner, on-device OCR) behind a clean bridge with manual pairing and standard camera fallbacks, enabling de-Googled / F-Droid builds alongside zero-relay UnifiedPush.
- **Additional Contextual Feature-Discovery Nudges** — Extend the cross-platform coach-mark system with strictly contextual nudges for hidden gestures and collapsed powers: tap-to-comment inline diff review (first diff opened with hunks), Android mic slide-left hands-free PTT lock (after first hold-to-talk), clickable Changes Pill (`+N -M` turn-diff reviewer), isolated Git worktrees inside `+ New Session` (when running multiple sessions in the same repo), Android `+` Attach Document Scanner/OCR, and the multi-agent/multi-host Needs Attention Inbox.
- **Pure-Rust Host Kokoro-82M TTS Voice Endpoint (`POST /api/tts/stream`)** — Add an opt-in, pure-Rust Kokoro-82M text-to-speech engine to `redstart-server` (Apache-2.0, CPU-fast, pure-Rust phonemizer with zero Python or `espeak-ng` system deps, on-demand SHA-256-verified model weights cached in `~/.cache/redstart/models/`, bounded concurrency, compressed Opus streaming for cellular Driving Mode + loudness normalization, and instant stream cancellation on barge-in). Advertise `"host_tts"` via the Client ↔ Server capability handshake, allow designating a **Primary Tailnet TTS Host** so thin hosts (laptops, Pi, VPS) and mobile clients share one fast synthesis host without duplicating model weights, and sync voice & playback preferences across hosts/clients (voice selection, optional style blending and per-agent voice presets, native pitch-preserving speed `0.5x–2.0x`, auto-speak/code-skip verbosity, and host-vs-system fallback preference).
- **Fleet Terminal Client (`redstart attach` CLI/TUI)** — Lightweight desktop terminal client (`redstart run` / `redstart attach [--host <name>]`) connecting to your local or any tailnet `redstart-server` daemon so you can start and steer a session from any terminal and walk away with the exact same live session synced on your phone and Web UI.
- **Native iOS / iPadOS Client** — Native SwiftUI client sharing the same `redstart-core` Rust UniFFI library, extending Redstart beyond the built-in Web PWA on Apple devices.
- **Canonical ACP v2 upgrade (once `schema-v2.0.0` reaches GA)** — Use the `_meta.redstart.supportedCanonicalVersions` handshake seam in `initialize` to negotiate v2 natively with v2-capable agents (non-blocking steering, subagents, background work) while continuing to serve canonical v1 to older Play Store APKs.

## Google Play Store Release Readiness

Remaining milestone to promote Redstart from Closed Beta to a public Google Play Store listing:

- **Clear Closed Testing gate & promote to Production** — Complete Google Play's **14-day / 12-tester closed testing** requirement on the `alpha` Closed Testing track, submit for Production access, and optionally add F-Droid metadata.
