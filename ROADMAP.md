# Redstart Roadmap

This is a living, prioritized roadmap organized into **Now / Next / Later** by impact, designed to leverage the full **Agent Client Protocol (ACP)** surface area across Web UI and Android. Completed work moves off this roadmap and into [`CHANGELOG.md`](CHANGELOG.md).

## Now

- **Sandboxed Virtual Display, Live Feed & Guarded Computer Use (`redstart-protocol`, `redstart-server`, `redstart-core`, Web UI & Android)** — Tailscale-native, zero-cloud-relay GUI automation and live remote viewing centralized in the shared Rust core so Web and Android clients stay thin:
  - **Shared Protocol & E2EE Viewport Streaming (`redstart-protocol` + `redstart-core`):** Define canonical encrypted binary frame types (reusing Private Shell's `P-256 ECDH + AES-256-GCM` channel pattern) for adaptive screen-frame streaming, pointer/scroll/keyboard input events, live agent target-reticle overlays, and control-state handoff (`watching` / `agent_driving` / `human_control` / `paused`), exported to Web and Android via `redstart-core` UniFFI.
  - **Strictly Sandboxed Browser Viewport Only — Zero Extra Setup (`redstart-server`):** Auto-discover the host's existing Chromium browser (`google-chrome`, `chromium`, `brave`, `msedge`) and drive an isolated `--headless=new` + isolated `--user-data-dir` session natively in pure Rust over loopback Chrome DevTools Protocol (CDP `Page.startScreencast` + `Input.dispatch*`) behind a `VirtualDisplayBackend` trait (leaving an optional Podman/headless-Wayland seam for non-browser GUI apps later). Works cross-platform and headless with zero X11/Wayland/VNC/Node installs, and enforces a hard architectural boundary — agents **never** attach to, capture, or inject input into the user's real physical display, mouse, or keyboard.
  - **Live Feed & One-Tap Human Takeover (Web UI & Android):** Stream the virtual display live inside a dockable Web viewport and Android sheet with virtual trackpad/tap-to-click + keyboard input, a persistent 1-tap **Pause / Take Control** kill switch, and seamless `wait_for_human` handoff so the user can complete logins, 2FA, CAPTCHAs, or final approvals directly from their phone or browser before handing control back.
  - **Opt-In Capability-Gated Computer Use MCP Tools:** Expose strictly opt-in (`--enable-computer-use` + dedicated Tailscale `desktop` capability) MCP tools (`desktop_screenshot`, `desktop_click`, `desktop_type`, `desktop_scroll`, `desktop_key`, `desktop_open_url`) scoped exclusively to the sandboxed virtual display, with per-action visual reticles on the live feed and confirmation gates on high-risk actions.

## Next

- **Additional Contextual Feature-Discovery Nudges** — Extend the cross-platform coach-mark system with strictly contextual nudges for hidden gestures and collapsed powers: tap-to-comment inline diff review (first diff opened with hunks), Android mic slide-left hands-free PTT lock (after first hold-to-talk), clickable Changes Pill (`+N -M` turn-diff reviewer), isolated Git worktrees inside `+ New Session` (when running multiple sessions in the same repo), Android `+` Attach Document Scanner/OCR, and the multi-agent/multi-host Needs Attention Inbox.
- **Native iOS / iPadOS Client** — Native SwiftUI client sharing the same `redstart-core` Rust UniFFI library, extending Redstart beyond the built-in Web PWA on Apple devices.
- **Canonical ACP v2 upgrade (once `schema-v2.0.0` reaches GA)** — Use the `_meta.redstart.supportedCanonicalVersions` handshake seam in `initialize` to negotiate v2 natively with v2-capable agents (non-blocking steering, subagents, background work) while continuing to serve canonical v1 to older Play Store APKs.

## Google Play Store Release Readiness

Remaining milestone to promote Redstart from Closed Beta to a public Google Play Store listing:

- **Clear Closed Testing gate & promote to Production** — Complete Google Play's **14-day / 12-tester closed testing** requirement on the `alpha` Closed Testing track and submit for Production access.
