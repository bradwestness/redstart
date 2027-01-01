# Redstart Roadmap

This is a living, prioritized roadmap organized into **Now / Next / Later** by impact, designed to leverage the full **Agent Client Protocol (ACP)** surface area across Web UI, Android, and iOS/iPadOS. Completed work moves off this roadmap and into [`CHANGELOG.md`](CHANGELOG.md).

## 1.0.0 Launch Gate

Remaining external distribution milestones before tagging `v1.0.0`:

- **Apple App Store (iOS & iPadOS)** — Clear App Review on the initial submission (`Redstart Client`) and verify the automated `.github/workflows/ios-release.yml` App Store Connect upload on tag.
- **Google Play Store (Android)** — Complete Google Play's **14-day / 12-tester closed testing** requirement on the `alpha` Closed Testing track and promote to Production.

## Now

- **Additional Contextual Feature-Discovery Nudges** — Extend the cross-platform coach-mark system with strictly contextual nudges for hidden gestures and collapsed powers: tap-to-comment inline diff review (first diff opened with hunks), mobile mic slide-left hands-free PTT lock (after first hold-to-talk), clickable Changes Pill (`+N -M` turn-diff reviewer), isolated Git worktrees inside `+ New Session` (when running multiple sessions in the same repo), Android `+` Attach Document Scanner/OCR, and the multi-agent/multi-host Needs Attention Inbox.

## Next

- **Optional Full-Desktop Container Backend (`VirtualDisplayBackend`)** — Add an opt-in Podman/Docker headless Wayland/compositor backend behind the existing `VirtualDisplayBackend` trait for non-browser desktop GUI apps while preserving the strict isolated-sandbox boundary (never attaching to the user's physical display).
- **Canonical ACP v2 upgrade (once `schema-v2.0.0` reaches GA)** — Use the `_meta.redstart.supportedCanonicalVersions` handshake seam in `initialize` to negotiate v2 natively with v2-capable agents (non-blocking steering, subagents, background work) while continuing to serve canonical v1 to older mobile store builds.
