# Android App

The Android app (`cc.westness.redstart`) is a native Material 3 Jetpack Compose client backed by `redstart-core` via Mozilla UniFFI.

## Key Features

### Push-to-Talk & Streaming Spoken Replies
- **Hybrid Tap-to-Toggle + Hold-to-Talk:** When the prompt box is empty, a circular flame-orange microphone button sits in the primary thumb position. Quick-tap to latch hands-free dictation (accumulating across pauses until tapped again to send), or press and hold to speak with haptic feedback, live RMS audio level bar, and real-time partial transcripts.
- **Streaming TTS:** Tap the speaker icon in the top bar to toggle spoken replies (persisted across launches). As assistant text streams in, sentences are cleaned of Markdown formatting and fenced code blocks and spoken via Android `TextToSpeech`.
- **Barge-in:** Pressing Push-to-Talk or tapping the speaker icon while speaking immediately interrupts TTS.

### Eyes-Free Driving Mode
Swipe up from the microphone button (or tap **Driving Mode** in Preferences) to enter a zero-tap, full-screen OLED hands-free voice cockpit:

| Speaking · Barge-In Armed (Antigravity) | Listening · Agent-Branded Cockpit (Qwen Code) |
| :---: | :---: |
| ![Android Driving Mode Speaking](https://raw.githubusercontent.com/bradwestness/redstart/main/assets/screenshots/android-driving.png) | ![Android Driving Mode Listening](https://raw.githubusercontent.com/bradwestness/redstart/main/assets/screenshots/android-driving-listening.png) |

- **Zero-tap hands-free loop:** Temporarily activates spoken replies, always-listening capture, and auto-send on entry (restoring your prior voice preferences atomically on exit), keeps the screen awake, and suppresses underlying dialogs/sheets and chat text.
- **Acoustic-echo-cancelled voice barge-in:** Uses `VOICE_COMMUNICATION` with hardware `AcousticEchoCanceler` + `NoiseSuppressor` and adaptive noise-floor tracking so speaking while the agent is replying immediately pauses TTS, cancels the active streaming turn, and captures your new prompt—without ever contending with `SpeechRecognizer`.
- **Subtle synthesized audio earcons:** Pure-Kotlin click-free cues signal `Listening`, `Sent`, `Thinking`, `Interrupted`, `Needs input`, `Confirmed`, and `Screen-only` transitions.
- **Glanceable 1–2 word state indicator & 60fps waveforms:** Displays only a high-contrast 1–2 word state pill (`Listening`, `Thinking…`, `Speaking`, `Needs input`, `Paused`, `Ready`, `Offline`) paired with distinct phosphor animations tinted to your current agent's brand palette (`Antigravity`, `Claude Code`, `Qwen Code`, `Codex`, `Gemini CLI`, `OpenCode`, `Goose`).
- **Spoken permissions & elicitations:** Reads approve/deny permissions and single-choice questions/boolean/enum elicitations aloud so you can resolve them by voice (strictly refusing `allow_always` escalation on ambiguous affirmatives and honoring negated commands), while safely announcing and pausing for URL, multi-field, multi-select, or sensitive/credential forms.

### Mobile-First Agent TUI
- **Bottom-anchored stream:** Messages stream up from above the composer like a console TUI.
- **Rich rendering:** Full Markdown rendering, monospace code/diff cards with copy buttons, flame-accented `❯` prompt rows, collapsible thinking traces, expandable tool-call logs, and a collapsible plan progress banner.
- **TUI status strip:** Pinned live activity pill (`Thinking…`, `Running…`, `Responding…`, `Speaking…`) alongside horizontally scrollable Model / Mode / Effort chips (opening a Material 3 bottom sheet wired to `session/set_config_option`) and a context token usage pill.
- **Slash commands & cancellation:** Typing `/` opens a vertical command picker populated from ACP `available_commands_update`; active turns can be stopped immediately via `session/cancel`.

### Sessions & Onboarding
- **QR & deep-link pairing:** Handles `redstart://connect?...` deep links and includes a native Google ML Kit barcode scanner.
- **Navigation drawer:** Tap the circular Redstart bird badge in the top-left corner to switch between recent sessions, start a new session, scan a QR code, edit connection settings, or switch between System / Light / Dark themes.

## Android 15+ 16 KB Page-Size Compliance

Rust native targets (`aarch64-linux-android`, `x86_64-linux-android`) are configured in `.cargo/config.toml` with `-Wl,-z,max-page-size=16384` and `-Wl,-z,common-page-size=16384`, and JNA is pinned to `5.17.0@aar` so `libredstart_core.so` and `libjnidispatch.so` pass 16 KB ELF RELRO alignment checks.
