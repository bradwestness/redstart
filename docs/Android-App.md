# Android App

The Android app (`cc.westness.redstart`) is a native Material 3 Jetpack Compose client backed by `redstart-core` via Mozilla UniFFI.

## Key Features

### Push-to-Talk & Streaming Spoken Replies
- **Hybrid Tap-to-Toggle + Hold-to-Talk:** When the prompt box is empty, a circular flame-orange microphone button sits in the primary thumb position. Quick-tap to latch hands-free dictation (accumulating across pauses until tapped again to send), or press and hold to speak with haptic feedback, live RMS audio level bar, and real-time partial transcripts.
- **Streaming TTS:** Tap the speaker icon in the top bar to toggle spoken replies (persisted across launches). As assistant text streams in, sentences are cleaned of Markdown formatting and fenced code blocks and spoken via Android `TextToSpeech`.
- **Barge-in:** Pressing Push-to-Talk or tapping the speaker icon while speaking immediately interrupts TTS.

### Hands-Free Mode
Swipe up from the microphone button (or enable **Hands-Free Mode** in Preferences) to enter a zero-tap, full-screen OLED voice cockpit:

| Speaking · Barge-In Armed (Antigravity) | Listening · Agent-Branded Cockpit (Qwen Code) |
| :---: | :---: |
| ![Android Hands-Free Mode Speaking](https://raw.githubusercontent.com/bradwestness/redstart/main/assets/screenshots/android-hands-free.png) | ![Android Hands-Free Mode Listening](https://raw.githubusercontent.com/bradwestness/redstart/main/assets/screenshots/android-hands-free-listening.png) |

- **Zero-tap hands-free loop:** Temporarily activates spoken replies, always-listening capture, and auto-send on entry (restoring your prior voice preferences atomically on exit), keeps the screen awake, and suppresses underlying dialogs/sheets and chat text.
- **Acoustic-echo-cancelled voice barge-in:** Uses `VOICE_COMMUNICATION` with hardware `AcousticEchoCanceler` + `NoiseSuppressor` and adaptive noise-floor tracking so speaking while the agent is replying immediately pauses TTS, cancels the active streaming turn, and captures your new prompt—without ever contending with `SpeechRecognizer`.
- **Subtle synthesized audio earcons:** Pure-Kotlin click-free cues signal `Listening`, `Sent`, `Thinking`, `Interrupted`, `Needs input`, `Confirmed`, and `Screen-only` transitions.
- **Glanceable 1–2 word state indicator & 60fps waveforms:** Displays only a high-contrast 1–2 word state pill (`Listening`, `Thinking…`, `Speaking`, `Needs input`, `Paused`, `Ready`, `Offline`) paired with distinct phosphor animations tinted to your current agent's brand palette (`Antigravity`, `Claude Code`, `Qwen Code`, `Codex`, `Gemini CLI`, `OpenCode`, `Goose`).
- **Spoken permissions & elicitations:** Reads approve/deny permissions and single-choice questions/boolean/enum elicitations aloud so you can resolve them by voice (strictly refusing `allow_always` escalation on ambiguous affirmatives and honoring negated commands), while safely announcing and pausing for URL, multi-field, multi-select, or sensitive/credential forms.

### Mobile-First Agent TUI & IDE
- **Bottom-anchored stream:** Messages stream up from above the composer like a console TUI.
- **Rich rendering & Composer Markdown:** Full Markdown rendering, Mermaid diagrams, LaTeX math, monospace code/diff cards with copy buttons, live inline Markdown syntax highlighting inside the composer (`VisualTransformation` with `OffsetMapping.Identity`), a toggleable formatting toolbar with live preview and hardware keyboard shortcuts (`Ctrl/Meta+B/I/E/Shift+X/Shift+C`), collapsible thinking traces, expandable tool-call logs, and a collapsible plan progress banner.
- **Workspace, Git & LSP Inspector:** Browse files (with VS Code file nesting and `.gitattributes` `linguist-generated` awareness), inspect diffs, tap diff lines to stage anchored `path:line` inline review comments, stage/unstage/commit/branch/stash/sync, view visual commit history, create/clean up isolated Git worktrees, and inspect live LSP diagnostics.
- **TUI status strip:** Pinned live activity pill (`Thinking…`, `Running…`, `Responding…`, `Speaking…`) alongside horizontally scrollable Model / Mode / Effort chips, a clickable `+N -M` Turn Changes pill, and context token usage/telemetry.
- **Slash commands, attachments & voice:** Typing `/` opens a vertical command picker populated from ACP `available_commands_update`; attach photos, ML Kit Document Scanner/OCR captures, files, or direct audio clips; active turns can be stopped immediately via `session/cancel`.
- **Host Power Tools, E2EE Shell & Virtual Browser:** Manage multi-host sessions and Needs Attention approvals, trigger Worktree Teleport and Cross-OS Matrix Verify, configure MCP Hub servers and LAN Google Cast speakers, open an end-to-end encrypted (`P-256` + `AES-256-GCM`) interactive terminal, or observe/take over a sandboxed Virtual Browser session.

### Sessions & Onboarding
- **QR & deep-link pairing:** Handles `redstart://connect?...` deep links and includes a native Google ML Kit barcode scanner.
- **Navigation drawer:** Tap the circular Redstart bird badge in the top-left corner to switch between recent sessions, start a new session, scan a QR code, edit connection settings, or switch between System / Light / Dark themes.

## Android 15+ 16 KB Page-Size Compliance

Rust native targets (`aarch64-linux-android`, `x86_64-linux-android`) are configured in `.cargo/config.toml` with `-Wl,-z,max-page-size=16384` and `-Wl,-z,common-page-size=16384`, and JNA is pinned to `5.19.1@aar` so `libredstart_core.so` and `libjnidispatch.so` pass 16 KB ELF RELRO alignment checks.
