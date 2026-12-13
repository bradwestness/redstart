# Redstart Roadmap

This is a living, prioritized roadmap organized into **Now / Next / Later** by impact, designed to leverage the full **Agent Client Protocol (ACP)** surface area on Android. Completed work moves off this roadmap and into [`CHANGELOG.md`](CHANGELOG.md).

## Now

### Pre-1.0 Architecture: Single-Writer Actors & Shared Rust Core
- **Track 1 — Monotonic `catalog_rev` & WS `session_catalog_changed` Push (`redstart-server`, Web UI & Android):** Expose monotonic `catalog_rev: u64` on `/api/sessions`, `/api/fleet/sessions`, `/open`, and `/snapshot`, push `session_catalog_changed` notifications over WebSocket from `AgentSessionActor` and session metadata routes so clients stop polling/guessing freshness and drop stale responses (`rev < applied_rev`), and unify any remaining per-agent protocol caches (`init_cache`, `pending_rpcs`, `replay_ring`) on child reset.
- **Track 2 — Server Infrastructure Actors & Shared Protocol Domain Logic (`redstart-server`, `redstart-protocol`):** Convert `TerminalManager`, `RemoteTunnelHostRegistry`, and `AgentRegistry` / `MeshRegistry` to single-writer actor managers with `watch` snapshots, and lift duplicated unified-menu, smart-launch, and structured diff/fold logic into `redstart-protocol` with shared golden test fixtures.
- **Track 3 — Web UI Thin Single-Writer Store (`redstart-server/assets/ts/`):** Replace direct global `state.*` mutations and ad-hoc `*Seq` / `*InFlight` globals with a small zero-Node `Store<S, A>` + keyed `AbortController` effect slots driven by server `rev`.
- **Track 4 — Mobile Shared Rust Core & Thin Android Shell (`redstart-core`, `android/`):** Move mobile HTTP/JSON clients, duplicated timeline/diff/markdown/menu reducers, and a single-writer `ClientCoreActor` into `crates/redstart-core` exported over UniFFI—leaving Android a thin Compose + OS-bridge shell and making a future iOS SwiftUI client inherit 100% of core logic on day 1.

### Platform & Capabilities
- **Podman Containerfile, Quadlet & GHCR multi-arch OCI images** — Optional rootless Podman sandbox and prebuilt multi-arch OCI images on GHCR packaging `redstart-server` + agent CLIs so isolated workspace sandboxes can join your tailnet as first-class ephemeral Redstart hosts selectable right from the host switcher.

## Later

- **Scoped Cross-Tailnet Session & Diff Review Sharing** — Leverage Tailscale node sharing across separate tailnets to share *one* active session or inline tap-to-comment diff review (read-only or co-steered) with a teammate or secondary device without exposing other repos, sessions, or host operations.
- **GMS-Free Android `foss` Build Flavor (F-Droid Readiness)** — Add a `gms` vs `foss` Android flavor dimension isolating the 3 Play Services / ML Kit dependencies (QR code scanner, Document Scanner, on-device OCR) behind a clean bridge with manual pairing and standard camera fallbacks, enabling de-Googled / F-Droid builds alongside zero-relay UnifiedPush.
- **Additional Contextual Feature-Discovery Nudges** — Extend the cross-platform coach-mark system with strictly contextual nudges for hidden gestures and collapsed powers: tap-to-comment inline diff review (first diff opened with hunks), Android mic slide-left hands-free PTT lock (after first hold-to-talk), clickable Changes Pill (`+N -M` turn-diff reviewer), isolated Git worktrees inside `+ New Session` (when running multiple sessions in the same repo), Android `+` Attach Document Scanner/OCR, and the multi-agent/multi-host Needs Attention Inbox.
- **Pure-Rust Host Kokoro-82M TTS Voice Endpoint (`POST /api/tts/stream`)** — Add an opt-in, pure-Rust Kokoro-82M text-to-speech engine to `redstart-server` (Apache-2.0, CPU-fast, pure-Rust phonemizer with zero Python or `espeak-ng` system deps, on-demand SHA-256-verified model weights cached in `~/.cache/redstart/models/`, bounded concurrency, compressed Opus streaming for cellular Hands-Free Mode + loudness normalization, and instant stream cancellation on barge-in). Advertise `"host_tts"` via the Client ↔ Server capability handshake, allow designating a **Primary Tailnet TTS Host** so thin hosts (laptops, Pi, VPS) and mobile clients share one fast synthesis host without duplicating model weights, and sync voice & playback preferences across hosts/clients (voice selection, optional style blending and per-agent voice presets, native pitch-preserving speed `0.5x–2.0x`, auto-speak/code-skip verbosity, and host-vs-system fallback preference).
- **Fleet Terminal Client (`redstart attach` CLI/TUI)** — Lightweight desktop terminal client (`redstart run` / `redstart attach [--host <name>]`) connecting to your local or any tailnet `redstart-server` daemon so you can start and steer a session from any terminal and walk away with the exact same live session synced on your phone and Web UI.
- **Native iOS / iPadOS Client** — Native SwiftUI client sharing the same `redstart-core` Rust UniFFI library, extending Redstart beyond the built-in Web PWA on Apple devices.
- **Canonical ACP v2 upgrade (once `schema-v2.0.0` reaches GA)** — Use the `_meta.redstart.supportedCanonicalVersions` handshake seam in `initialize` to negotiate v2 natively with v2-capable agents (non-blocking steering, subagents, background work) while continuing to serve canonical v1 to older Play Store APKs.

## Google Play Store Release Readiness

Remaining milestone to promote Redstart from Closed Beta to a public Google Play Store listing:

- **Clear Closed Testing gate & promote to Production** — Complete Google Play's **14-day / 12-tester closed testing** requirement on the `alpha` Closed Testing track, submit for Production access, and optionally add F-Droid metadata.
