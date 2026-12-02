# Redstart Roadmap

This is a living, prioritized roadmap organized into **Now / Next / Later** by impact. Completed work moves off this roadmap and into [`CHANGELOG.md`](CHANGELOG.md).

## Now

- **Session switcher & resume UI** — List existing persistent ACP sessions (`session/list`), resume them (`session/load`), and remember the last active session and tailnet URL on Android via DataStore.
- **Tool-call & permission approval cards** — Render incoming ACP tool calls and `session/request_permission` prompts as native Material 3 approve/deny cards.
- **Reconnect & missed-event replay buffer** — Ring-buffer recent `session/update` notifications in `redstart-bridge` (keyed by sequence ID) so Android catches up cleanly after Doze/network switches without losing streaming output.

## Next

- **Rich Markdown & syntax-highlighted diffs** — Render fenced code blocks, inline code, and unified diffs cleanly inside the Jetpack Compose message list.
- **Android foreground service & notifications** — Keep an active turn alive in the background and fire a local Android notification when the agent finishes a turn or waits for approval.
- **Podman Containerfile & Quadlet** — Optional rootless Podman sandbox packaging `redstart-bridge` + `agy acp` for isolated phone-driven workspaces.

## Later

- **Multi-host tailnet profiles** — Switch between multiple Tailscale workstations/containers with per-host tokens and default working directories.
- **Voice prompt input** — Hold-to-talk Nextel-style push-to-talk input directly from the prompt bar.
- **Signed Android releases** — Automated signed APK / F-Droid / Play Store release workflow on `v*` tags.
