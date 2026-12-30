# Redstart Roadmap

This is a living, prioritized roadmap organized into **Now / Next / Later** by impact, designed to leverage the full **Agent Client Protocol (ACP)** surface area across Web UI and Android. Completed work moves off this roadmap and into [`CHANGELOG.md`](CHANGELOG.md).

## Now

- **Additional Contextual Feature-Discovery Nudges** — Extend the cross-platform coach-mark system with strictly contextual nudges for hidden gestures and collapsed powers: tap-to-comment inline diff review (first diff opened with hunks), Android mic slide-left hands-free PTT lock (after first hold-to-talk), clickable Changes Pill (`+N -M` turn-diff reviewer), isolated Git worktrees inside `+ New Session` (when running multiple sessions in the same repo), Android `+` Attach Document Scanner/OCR, and the multi-agent/multi-host Needs Attention Inbox.

## Next

- **Smart Speaker & Local Voice Satellite Integration (`redstart-server`)** — Add zero-cloud LAN Cast v2 spoken announcements to Google Home / Nest / Chromecast speakers (turn completions, attention alerts, and approval prompts via local TTS) and a Home Assistant Assist / Wyoming MCP Conversation Agent bridge for local two-way smart-speaker voice control (plus optional Alexa Custom Skill webhook docs for Echo households).
- **Optional Full-Desktop Container Backend (`VirtualDisplayBackend`)** — Add an opt-in Podman/Docker headless Wayland/compositor backend behind the existing `VirtualDisplayBackend` trait for non-browser desktop GUI apps while preserving the strict isolated-sandbox boundary (never attaching to the user's physical display).
- **Canonical ACP v2 upgrade (once `schema-v2.0.0` reaches GA)** — Use the `_meta.redstart.supportedCanonicalVersions` handshake seam in `initialize` to negotiate v2 natively with v2-capable agents (non-blocking steering, subagents, background work) while continuing to serve canonical v1 to older Play Store APKs.

## Google Play Store Release Readiness

Remaining milestone to promote Redstart from Closed Beta to a public Google Play Store listing:

- **Clear Closed Testing gate & promote to Production** — Complete Google Play's **14-day / 12-tester closed testing** requirement on the `alpha` Closed Testing track and submit for Production access.
