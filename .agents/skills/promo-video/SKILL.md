---
name: promo-video
description: >-
  Generate privacy-safe, YouTube-ready 1080p promo and feature showcase videos (plus matching
  1280x720 thumbnails and chapter descriptions) for Redstart. Spins up isolated sandbox
  `redstart-server` hosts (`workstation` + `gpu-box`) with a streaming mock ACP agent,
  choreographs synchronized Desktop Web (Chrome CDP) and Android emulator (`redstart_api36`)
  interactions, renders branded Intro/Outro bumpers, animated motion-text callouts from
  `timeline.json`, and a 1280x720 YouTube thumbnail from real captured frames, and masters
  H.264 + AAC stereo with an existing royalty-free human-produced soundtrack. Use when the
  user asks to record a promo video, feature demo clip, YouTube showcase, thumbnail, or
  cross-device screen recording.
---

# Redstart Promo Video Skill

Produces repeatable, zero-PII, YouTube-ready `1920×1080` H.264 + AAC promo videos showcasing
Redstart's real Web UI and Android app running live against disposable sandbox hosts.

## Prerequisites

- Built `redstart-server` binary (`cargo build -p redstart-server`)
- Google Chrome + `ffmpeg` / `ffprobe`
- Node.js (`node --experimental-websocket` on Node 20, or Node 22+)
- For `--with-android` (default): Android debug APK (`./android/gradlew -p android assembleDebug`)
  and `redstart_api36` AVD (auto-booted headless and cleanly shut down if not already running)

## Quick Start (Full End-to-End YouTube Master)

```bash
node --experimental-websocket .agents/skills/promo-video/scripts/build-youtube-video.mjs \
  --record \
  --out /tmp/redstart-promo-out/redstart-promo-youtube.mp4
```

Outputs in `/tmp/redstart-promo-out/`:
- `redstart-promo-youtube.mp4` — Final YouTube 1080p master (Intro + synced Web & Android + motion callouts + Outro + CC0 chill lo-fi audio at `-15 LUFS`)
- `youtube-description.txt` — Ready-to-paste YouTube chapters and music credit
- `youtube-thumbnail.png` — Crisp `1280×720` YouTube thumbnail composited from real captured Web & Android frames
- `promo-web.mp4`, `promo-android.mp4`, `promo-side-by-side.mp4`, `timeline.json` — Raw synced assets for re-editing

## Switch Agent vs. Move to Host Demo (`--scenario switch-teleport`)

Desktop Web 1:1 walkthrough contrasting **Switch agent** (mid-session handoff / remote agent tunnel
where files stay on `workstation`) against **Move to host** (peer-to-peer Worktree Teleport that
bundles commits, dirty WIP, and hidden checkpoints to `gpu-box` with zero `git push`), plus a
dual-modal `1280×720` YouTube thumbnail:

```bash
node --experimental-websocket .agents/skills/promo-video/scripts/build-youtube-video.mjs \
  --record --scenario switch-teleport \
  --in-dir /tmp/redstart-switch-teleport-out \
  --out /tmp/redstart-switch-teleport-out/redstart-switch-teleport-youtube.mp4
```

## Private Shell (E2EE PTY) Demo (`--scenario private-shell`)

Desktop Web showcase of Redstart's end-to-end encrypted, agent-blind **Private Shell** (`P-256 ECDH + AES-256-GCM`):
bottom-docked VS Code pane, zero shell history (`HISTFILE=<disabled>`), real MCP `suggest_terminal_command` human review bar,
launching a real full-screen TUI (`omp --no-session`) with 1-click Full Screen + live `Connected · omp` badge, active-process
close guard, and auto-close on `exit`:

```bash
node --experimental-websocket .agents/skills/promo-video/scripts/build-youtube-video.mjs \
  --record --scenario private-shell \
  --in-dir /tmp/redstart-private-shell-out \
  --out /tmp/redstart-private-shell-out/redstart-private-shell-youtube.mp4
```

## Hands-Free Mode Feature Demo (`--scenario hands-free` + `brad-voice`)

Records the real Android OLED Hands-Free Mode (`HandsFreeModeOverlay`) side-by-side with Desktop
Web, pulsing the oscilloscope 1-to-1 with real WAV RMS envelopes synthesized via `brad-voice`
(user lines) + Kokoro `af_heart` (Redstart spoken prompts), adding animated speech caption pills,
and auto-ducking the background music under speech:

```bash
node --experimental-websocket .agents/skills/promo-video/scripts/build-youtube-video.mjs \
  --record --scenario hands-free \
  --in-dir /tmp/redstart-hands-free-out \
  --out /tmp/redstart-hands-free-out/redstart-hands-free-youtube.mp4
```

## Re-mastering Without Re-recording (~12s)

After a capture exists in `--in-dir`, tweak intro copy, callouts (`timeline.json`), or music without re-running the emulator:

```bash
node --experimental-websocket .agents/skills/promo-video/scripts/build-youtube-video.mjs \
  --in-dir /tmp/redstart-promo-out \
  --title "Redstart · Cross-Host Agents" \
  --tagline "Approve commands on Android. Jump hosts over Tailscale." \
  --track bubbles \
  --music-offset 12
```

## Background Music (Existing Human-Made Royalty-Free Tracks Only)

Built-in verified YouTube-safe instrumental presets (cached in `/tmp/redstart-promo-cache/`,
with required attribution auto-written to `youtube-description.txt`):

- `--track leopard-print-elevator` *(default)* — **Kevin MacLeod** — *Leopard Print Elevator* (CC BY 4.0, upbeat smooth lounge-jazz groove)
- `--track chill-wave` — **Kevin MacLeod** — *Chill Wave* (CC BY 4.0, smooth upbeat synth-chill)
- `--track limit-70` — **Kevin MacLeod** — *Limit 70* (CC BY 4.0, relaxed ~103 BPM groove)
- `--track monarch` — **Loyalty Freak Music** — *Monarch of the street* (CC0 1.0, jazzy chillhop)
- `--track shimmer` / `--track bubbles` — **HoliznaCC0** — *Public Domain Lofi* (CC0 1.0, chill lo-fi)
- `--music /path/to/track.mp3 --music-offset 8` — Use any local royalty-free / CC0 track

## Thumbnail Generation (`youtube-thumbnail.png`)

`build-youtube-video.mjs` automatically renders a `1280×720` YouTube thumbnail compositing real
frames from `promo-web.mp4` and `promo-android.mp4` (`scripts/render-thumbnail.mjs`). Pass
`--thumb-line1`, `--thumb-line2`, `--thumb-subtitle`, `--thumb-web-sec`, or `--thumb-android-sec`
to `build-youtube-video.mjs`, or iterate on the thumbnail alone in ~2 seconds:

```bash
node --experimental-websocket .agents/skills/promo-video/scripts/render-thumbnail.mjs \
  --in-dir /tmp/redstart-promo-out \
  --line1 "Local AI Agents." \
  --line2 "Any Device." \
  --subtitle "Desktop Web ↔ Android · Over Tailscale" \
  --web-sec 14.8 --android-sec 41.0
```

## Creating a New Feature-Focused Promo Video

1. **Customize the sandbox repos / scripted agent replies** in:
   - `scripts/setup-demo-fleet.sh` (disposable Git repos + branches + realistic diffs)
   - `scripts/mock-live-agent.py` (host-aware sessions, streaming code/plan/tool/permission replies)
2. **Choreograph the feature beats** in `scripts/record-promo-video.mjs`:
   - Call `markCue(step, title, subtitle, accentHex)` before each beat so `timeline.json` records exact wall-clock `startSec`/`endSec` for animated motion callouts and YouTube chapters.
   - Drive Desktop Web via `browser.clickSmooth` / `browser.typeSmooth` (`scripts/promo-cdp.mjs`).
   - Drive Android via `tapNode` / `typeAndroidText` / `waitForNode` (`scripts/promo-android.mjs`).
3. **Render & visually inspect** `youtube-thumbnail.png` plus keyframes from Intro (`t=2s`), each callout beat, and Outro (`t=end-2s`) with `ffmpeg` + image inspection before uploading.
## Interactive Manual Sandbox (No Scripted Choreography)

To explore or record manually with QuickTime / OBS / `adb shell screenrecord`:

```bash
node .agents/skills/promo-video/scripts/start-promo-sandbox.mjs
```

## Privacy & Cleanup Guarantees

- All disposable Git repos, SQLite DBs, and XDG directories live under `/tmp/redstart-promo-demo` and are deleted automatically on exit.
- No personal paths, Tailscale hostnames, auth tokens, or real `~/.local/share/redstart` history are ever touched.
- `promo-cdp.mjs` continuously scrubs `/tmp/redstart-promo-demo/...` display paths to `~/projects/...` and hides update popovers.
- `promo-android.mjs` restores Android SystemUI demo mode and removes `adb reverse` rules on exit.
