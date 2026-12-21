# Redstart Roadmap

This is a living, prioritized roadmap organized into **Now / Next / Later** by impact, designed to leverage the full **Agent Client Protocol (ACP)** surface area across Web UI and Android. Completed work moves off this roadmap and into [`CHANGELOG.md`](CHANGELOG.md).

## Now

### Agent-Extensible Workspace & Shared Core Capabilities

> **Architectural rule for this track:** All schemas, wire protocols, reducers, layout/rail topology, and state machines MUST live centrally in **`redstart-protocol`** and **`redstart-core`** (exported over UniFFI, with host-owned supervision and persistence in **`redstart-server`**) and be parity-locked with golden contract fixtures. Both the Web UI (Maud/HTMX + thin TS) and Android (Jetpack Compose Material 3) stay thin renderers over the same shared abstraction—never duplicating domain logic or state transitions per client.

- **Host-Side Pooled LSP Code Intelligence** — Lazy, bounded per-`(workspace_root, language)` `LspManager` actor in `redstart-server` (auto-discovering installed servers such as `rust-analyzer`, `deno lsp`, `typescript-language-server`, `pyright`/`ruff`, `gopls`, `clangd`, and `kotlin-language-server` with idle teardown and concurrency caps) exposing token-efficient MCP tools (`lsp_diagnostics`, `lsp_hover`, `lsp_definition`, `lsp_references`, `lsp_symbols`) to *every* ACP agent on the host. Shared diagnostic/summary models in `redstart-protocol` and `redstart-core` also feed inline error/warning badges in the Workspace Inspector, Diff Viewer, and a Live Diagnostics dynamic panel across Web and Android.
- **Multi-Tab Persistent PTY Panes & OSC 7501 Program Status** — Extend `PtySessionRegistry` and the streaming UTF-8 OSC parser (`pty_osc_filter.rs`) to support user-labeled persistent PTY tabs (surviving detach until explicitly closed or host restart, with authenticated cross-device E2EE handoff) and in-memory **OSC 7501** status parsing (`working`, `idle`, `needs_input`, `done`, `error`). Preserve Private Shell's strict agent-blind, RAM-only E2EE guarantees while centralizing tab/status protocol frames, reconnect state, and Needs Attention / push routing in `redstart-protocol`, `redstart-server`, and `redstart-core` so Web and Android render thin tabbed shell strips and live status badges.
- **Visual Session Tree & Live DAG Agent Hub** — Unify session lineage (`omp`/ACP `_meta` forks, revisions, continuations, subagents) and durable multi-agent Run DAGs into one core topology/hub model and coordinate-free semantic rail graph in `redstart-protocol` + `redstart-core` (`ClientCoreActor` + UniFFI). Web UI (`Alt+A` / toolbar pill) and Android (active pill + bottom sheet) render the same precomputed tree, live status, and `turn_telemetry` summaries with one-tap transcript jump, mid-flight follow-up steering, fork/branch from turn, early DAG wake, rewind-retry, and cancel.

## Later

- **Additional Contextual Feature-Discovery Nudges** — Extend the cross-platform coach-mark system with strictly contextual nudges for hidden gestures and collapsed powers: tap-to-comment inline diff review (first diff opened with hunks), Android mic slide-left hands-free PTT lock (after first hold-to-talk), clickable Changes Pill (`+N -M` turn-diff reviewer), isolated Git worktrees inside `+ New Session` (when running multiple sessions in the same repo), Android `+` Attach Document Scanner/OCR, and the multi-agent/multi-host Needs Attention Inbox.
- **Native iOS / iPadOS Client** — Native SwiftUI client sharing the same `redstart-core` Rust UniFFI library, extending Redstart beyond the built-in Web PWA on Apple devices.
- **Canonical ACP v2 upgrade (once `schema-v2.0.0` reaches GA)** — Use the `_meta.redstart.supportedCanonicalVersions` handshake seam in `initialize` to negotiate v2 natively with v2-capable agents (non-blocking steering, subagents, background work) while continuing to serve canonical v1 to older Play Store APKs.

## Google Play Store Release Readiness

Remaining milestone to promote Redstart from Closed Beta to a public Google Play Store listing:

- **Clear Closed Testing gate & promote to Production** — Complete Google Play's **14-day / 12-tester closed testing** requirement on the `alpha` Closed Testing track and submit for Production access.
