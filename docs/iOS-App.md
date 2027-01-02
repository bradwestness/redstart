# iOS & iPadOS App

The iOS & iPadOS app (`cc.westness.redstart`, available on the **[Apple App Store as Redstart Client](https://apps.apple.com/us/app/redstart-client/id6853279548)**) is a native SwiftUI client targeting **iOS 18+** and **iPadOS 18+**, powered by the shared Rust `redstart-core` networking and ACP protocol library via Mozilla UniFFI (`RedstartCoreFFI.xcframework`).

## Key Features

### Unified Multi-Host & Multi-Agent Workspace
- **Cross-host sidebar & iPadOS split view:** Browse and search sessions across every Redstart host on your Tailscale tailnet from one sidebar (or persistent split-view column on iPadOS), with live unread/approval badges and instant host switching.
- **Smart `+ New Session` launcher:** Recommends the best online host and coding agent, supports isolated Git worktree creation/selection/cleanup, and browses remote directories.
- **QR & deep-link pairing:** Scan a host's `/pair` QR code with the camera or open `redstart://connect?...` deep links; host tokens are stored in the iOS Keychain.

### Rich Chat, Composer Markdown & Turn Telemetry
- **Streaming Markdown & diagrams:** Renders headings, tables, task lists, callouts, syntax-highlighted code/diff cards, server-rendered Mermaid diagrams and LaTeX math, collapsible thinking traces, and grouped tool activity cards.
- **Composer Markdown & Live Preview:** Tap the `textformat` button (or use `Cmd+B`, `Cmd+I`, `Cmd+E`, `Cmd+Shift+X`, `Cmd+Shift+C` on an external keyboard) to toggle the formatting strip (`Bold`, `Italic`, `Inline Code`, `Code Block`, `Strikethrough`, `Quote`) and live rendered preview card. Sent user bubbles render inline and fenced Markdown cleanly.
- **Attachments & Direct Audio Clips:** Attach photos (`PhotosPicker`), text/code files (`fileImporter`), or record native audio clips (`AVAudioRecorder`) sent directly as ACP multimodal audio blocks.
- **Turn Telemetry & Usage:** Inspect per-turn TTFT, active tokens/sec, phase breakdown (thinking/streaming/tool time), throughput sparkline, and provider account quotas.

### Voice & Hands-Free Cockpit
- **Push-to-Talk & Streaming TTS:** Tap or hold the microphone button for on-device-preferred dictation, with optional auto-send and streaming spoken agent replies (with configurable voice & speech rate synced across hosts).
- **Hands-Free OLED Voice Cockpit:** Full-screen eyes-free voice loop with agent-branded animations and spoken permission/elicitation prompts.

### Mobile IDE, Git & Host Power Tools
- **Workspace, Git & LSP Inspector:** Browse repository files (respecting VS Code file nesting and `.gitattributes` `linguist-generated`), inspect staged/unstaged diffs, tap diff lines to stage anchored `path:line` inline review comments into the composer, stage/unstage/commit/branch/stash/sync, view visual commit history, and inspect live LSP diagnostics.
- **Clickable Turn Changes Pill:** One-tap `+N -M` summary pill above the composer opens the turn's modified files directly in the inspector.
- **Host Power Tools & MCP Hub:** Trigger peer-to-peer Worktree Teleport, run Cross-OS Build/Verify Matrix jobs across Linux/macOS/Windows hosts, approve/reject Pending Host Ops, manage tailnet-shared MCP Hub servers (including OAuth 2.1 browser sign-in), and edit recurring cron schedules.
- **E2EE Private Shell & Sandboxed Virtual Browser:** Open an end-to-end encrypted (`P-256` ECDH + `AES-256-GCM`) interactive terminal or watch and take over an agent's sandboxed browser session.
- **Synced Preferences & LAN Speakers:** Sync preferences across hosts (`/api/fleet/prefs`), configure push alert endpoints, and scan/add local Google Cast speakers right from Preferences.

## Local iOS Development Workflow (macOS)

Requires **Xcode 16+**, **XcodeGen** (`brew install xcodegen`), and the Rust iOS targets (`rustup target add aarch64-apple-ios aarch64-apple-ios-sim`).

```bash
# 1. Build RedstartCoreFFI.xcframework and generate Swift UniFFI bindings
./scripts/build-ios-core.sh

# 2. Generate ios/Redstart.xcodeproj from ios/project.yml
(cd ios && xcodegen generate)

# 3. Run unit tests in the iOS Simulator
xcodebuild test \
  -project ios/Redstart.xcodeproj \
  -scheme Redstart \
  -destination 'platform=iOS Simulator,name=iPhone 16 Pro'
```

For TestFlight and App Store Connect archiving/signing, see [[App Store Release|App-Store-Release]].
