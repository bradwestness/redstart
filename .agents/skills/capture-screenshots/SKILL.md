---
name: capture-screenshots
description: >-
  Use this skill when the user asks to capture, refresh, or regenerate illustrative
  Web UI and Android screenshots for Redstart's README or project site (Cover Flow
  showcase), or to spin up an isolated demo repository and mock ACP agent for UI demos.
---

# Capture Redstart Showcase Screenshots

Generates privacy-safe, deterministic screenshots for [README.md](../../../README.md) and the 3D Cover Flow showcase in [site/index.html](../../../site/index.html) without touching the user's real `redstart-server`, SQLite database, Tailscale config, or personal repositories.

## Target Outputs

All 6 showcase PNGs live in `assets/screenshots/`:

| File | Platform | What it shows |
|---|---|---|
| `web-workspace.png` | Web UI (Dark, 1440×900) | 3-pane workspace, grouped tool runs, Rust code block, live Git Changes |
| `web-git-history.png` | Web UI (Dark, 1440×900) | Multi-branch SVG Git commit rail graph + completed plan chip |
| `web-light.png` | Web UI (Light, 1440×900) | Crisp Light theme across sidebar, timeline, and Git graph |
| `android-chat.png` | Android | Chat timeline, grouped tool runs, Rust code card, plan/model chips, PTT button |
| `android-hands-free.png` | Android | Hands-Free Mode v2 Speaking state with glowing Antigravity oscilloscope, barge-in halo, and glanceable pill |
| `android-hands-free-listening.png` | Android | Hands-Free Mode v2 Listening state themed to Qwen Code violet palette |
| `android-drawer.png` | Android | Navigation drawer with workstation header, multi-agent chips, sessions, bottom 4-button dock |
| `android-history.png` | Android | Workspace bottom sheet showing native multi-branch Git commit rail graph |

## Prerequisites

1. Build `redstart-server` if `target/release/redstart-server` (or `target/debug/redstart-server`) is missing or stale:
   ```bash
   cargo build --release -p redstart-server
   ```
2. Headless Chrome/Chromium (`google-chrome`, `chromium`, or `CHROME_BIN`) and Node.js 22+ on `$PATH`.
3. For Android screenshots: an Android emulator or device connected via `adb`, with the debug APK installed (`./android/gradlew -p android assembleDebug`).

## Step 1 — Capture All 3 Web UI Screenshots

Run [capture-web.mjs](./scripts/capture-web.mjs), which calls [setup-demo-env.sh](./scripts/setup-demo-env.sh), boots an isolated `redstart-server` backed by [mock-acp-agent.py](./scripts/mock-acp-agent.py), captures all 3 Web UI PNGs, and cleans up automatically:

```bash
node .agents/skills/capture-screenshots/scripts/capture-web.mjs \
  --out-dir assets/screenshots
```

Verify every captured PNG visually before continuing (check for crisp dark/light contrast, zero real hostnames/usernames, no pair QR modal overlay, and populated Git Changes / SVG Commit Graph panels).

## Step 2 — Capture All 3 Android Screenshots

Re-run the script with `--keep-server` (and `--skip-web` if Web shots are already done) so the exact same isolated demo server stays up on `127.0.0.1:19123`:

```bash
node .agents/skills/capture-screenshots/scripts/capture-web.mjs \
  --skip-web --keep-server --port 19123
```

In a second command (or while the server runs in the background):

1. Forward loopback to the emulator/device (permitted by `network_security_config.xml` for `127.0.0.1`):
   ```bash
   adb reverse tcp:19123 tcp:19123
   ```
2. **Preferred: use an Android Emulator** (so your personal phone's saved host profiles/preferences aren't altered). Connect the app to:
   - **URL:** `ws://127.0.0.1:19123/acp`
   - **Workstation name:** `devbox`
   - **Working directory:** `/tmp/redstart-demo/projects/beacon-api`
   - **Token:** *(empty)*
3. Wait for the `Add token-bucket rate limiter` session to load, then capture each view:
   ```bash
   # 1. Main chat view
   adb exec-out screencap -p > assets/screenshots/android-chat.png

   # 2. Open navigation drawer, then capture
   adb exec-out screencap -p > assets/screenshots/android-drawer.png

   # 3. Close drawer, open Workspace -> History tab, then capture
   adb exec-out screencap -p > assets/screenshots/android-history.png
   ```
4. Tear down port forwarding and stop the demo server:
   ```bash
   adb reverse --remove tcp:19123
   rm -rf /tmp/redstart-demo
   ```

## Step 3 — Visual Inspection & Cleanup Checklist

- Inspect all 6 PNGs directly using `read_file` to confirm:
  - No personal paths, usernames, real Tailscale hostnames, or tokens appear anywhere.
  - All code cards, grouped tool pills, plan chips, and Git commit graphs render cleanly with zero clipping.
  - Android status bar and navigation insets look clean.
- Confirm `/tmp/redstart-demo` is removed and `git status` only shows the intended updated PNGs under `assets/screenshots/`.
