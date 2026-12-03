# Changelog

All notable changes to **Redstart** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Security
- **Server, Protocol, Core & Android Antagonistic Security Hardening (`redstart-protocol`, `redstart-core`, `redstart-server`, `android/`):**
  - Enforced authentication and `Cache-Control: no-store` on `/pair` and `/pair.svg` (with authenticated blob loading in the Web UI), strict loopback + no-proxy + no-`Origin` checks on `POST /mcp`, same-origin `Origin` validation on WebSocket upgrades (CSWSH protection), constant-time token comparison, private `0600` permissions on `--svg` output, and `--no-mdns` opt-out.
  - Eliminated stored/reflected XSS in the Web UI Markdown renderer (`renderInlineMd` placeholder tokenization) and permission question forms, added `X-Content-Type-Options: nosniff` + `Content-Security-Policy: default-src 'none'; sandbox` + `Content-Disposition: attachment` on active `/workspace/raw` MIME types, rejected NDJSON multi-line smuggling in `normalize_inbound_message` / `AgentHandle::send_line`, and hardened `workspace.rs` / `git_graph.rs` with `--literal-pathspecs`, bounded regular-file & git stdout reads, and non-symlink-following directory walks.
  - Hardened Android against drive-by prompt injection and host/token hijacking: added explicit user confirmation dialogs for `redstart://trigger`, external `redstart://connect`, and workstation `open_url_on_phone` requests; prevented cross-host bearer token forwarding across mDNS/QR/settings flows; refused cleartext `ws://` bearer token transmission to non-loopback hosts in `redstart-core`; disabled `android:allowBackup`; gated external Markdown image fetches behind explicit tap with bounded/downsampled bitmap decoding; and disabled redirects / auth-retry leaks in `WorkspaceClient`.

### Changed
- **Redesigned Brand Logo, Android Adaptive + Monochrome Icon & Web Favicon (`assets/`, `android/`, `redstart-server`):**
  - Replaced the legacy outlined bird badge with a modern minimalist flowing soaring redstart mark (pure white wings/body + flame-orange forked tail on a smooth radial midnight-navy background) with generous circular safe-zone padding.
  - Added Android 13+ Material You `<monochrome>` adaptive icon layer (`mipmap-*/ic_launcher_monochrome.png`), vector radial gradient `<background>` (`drawable/ic_launcher_background.xml`), updated in-app dark/light header medallions, and synchronized `assets/icon.png`, `assets/logo.png`, and `assets/qr-emblem.png` across the Web UI and `/pair` QR page.

### Added
- **Interactive Cross-Agent Question Cards, Well-Known Tool Parity & Background Attention Alerts (`redstart-server`, `android/`):**
  - Added interactive tappable question cards (`ToolAskQuestionCard` on Android and matching form cards in the Web UI) for tool-based question flows across ACP agents — Antigravity (`ask_question`), Claude Code / Qwen (`AskUserQuestion`), Codex (`request_user_input`), and OpenCode (`question`) — with `(Recommended)` highlights, radio/checkbox multi-select, custom `"Other…"` input, and clean `"Answered"` state once replied.
  - Extended well-known tool card formatting across all 7 ACP agents: Codex `update_plan` (`plan`/`step`), Gemini CLI `write_todos` (`todos`/`description`), `google_web_search` / `WebSearch`, `web_fetch` / `webfetch` / `WebFetch`, `save_memory`, and `ExitPlanMode`.
  - Added tactile system haptics (`RedstartHaptics`, `VIBRATE` permission) and cross-session / background notifications (`RedstartNotifications`, quiet background `RedstartTurnService` listener when connected, session-scoped notification IDs with tap-to-open `EXTRA_SESSION_ID`, glowing attention dots in the top bar & Sessions drawer, and browser Web Notifications + tab title indicators in the Web UI) whenever an agent asks a question, requests permission, or finishes waiting for a response.
- **Inline Media Previews in Tool Cards (`redstart-protocol`, `redstart-server`, `android/`):**
  - Replaced raw `"Showing binary file of type ..."` placeholders in `read` tool cards with inline image previews (lazy authenticated fetch from `/workspace/raw`, bounded downsampled decoding, LRU caching, pixel dimension & MIME badges, compact collapsed filenames, and tap-to-zoom fullscreen lightbox on Android; matching inline `<img>`, `<audio>`, and `<video>` previews in the Web UI).
  - Normalized ACP inline `image` tool content blocks in `redstart-protocol` so media tool responses render consistently across agents.
- **Live Tailscale VPN Detection & Auto-Reconnect (`android/`):**
  - Added `TailscaleVpnMonitor` (`ConnectivityManager.NetworkCallback` + `.ts.net` / `100.64.0.0/10` / `fd7a:115c:a1e0::/48` detection) so Android shows a friendly **"Connect to Tailscale first"** card with one-tap **Open Tailscale** (falling back to system VPN settings) and **Retry** on startup or when a server is unreachable, and automatically reconnects the moment Tailscale VPN comes back up.
- **ACP Agent Compatibility Test Bed & Live `redstart-server probe` (`redstart-server`, `redstart-core`):**
  - Added `crates/redstart-core/tests/agent_compat.rs` exercising end-to-end protocol conformance across all 7 discovered ACP agent dialects (`agy`, `qwen`, `claude`, `codex`, `gemini`, `opencode`, `goose`), including legacy `models`/`modes`, grouped `configOptions`, `qwenQuestions` `AskUserQuestion`, `"error": null`, partial `tool_call_update`, and `session/list` `id` fallbacks.
  - Added `redstart-server probe [--agent <id>] [--prompt]` (`crates/redstart-server/src/probe.rs`) to test installed ACP CLIs on the host and report handshake, capability, session, config, and unhandled notification status.
- **Structured Tool Call Formatting & Syntax Highlighting Polish (`redstart-protocol`, `redstart-server`, `android/`):**
  - Formatted arbitrary JSON tool payloads into readable `Key: Value` per-line output across `redstart-protocol`, Android, and the Web UI, with dedicated visual cards for well-known tools (`update_steps`/`todo_write` checklists with `N/M` progress badges, `invoke_subagent` role/type pills, `search_web`, `send_message`, and phone actions).
  - Fixed syntax highlighting for line-numbered `read` tool outputs, file-scoped `edit` cards, and git history / commit diff views across both Android and the Web UI.

### Fixed
- **Reliability, Concurrency & Lifecycle Fixes (`redstart-core`, `redstart-server`, `android/`):**
  - Fixed self-referential `call_rpc` permanent deadlock on `disconnect()` / reconnect, FFI re-entrancy deadlocks (dedicated FIFO event dispatcher), connect/disconnect epoch races, `"error": null` handling, and missing `Drop` cleanup in `RedstartClient`.
  - Fixed `terminal/wait_for_exit` head-of-line deadlock and lost-wakeup race (`watch::channel`), `agent.rs` 100% CPU busy-spin on handle drop, bidirectional stdin/stdout pipe deadlock, non-UTF-8 stdout/stderr reader crashes, `server.rs` `phone_action_rx` close busy-spin, replay duplication, and non-blocking deduplicated SQLite FTS5 indexing + transactional `ServerDb` upserts.
  - Fixed Android multi-sentence TTS cutoff (`VoiceController`), API 33+ `Geocoder` hang (`DeviceCaptureHelpers`), `SyntaxHighlighter` $O(N^2)$ main-thread allocations, Android 15 `RedstartTurnService` `onTimeout()`, `LanDiscovery` callback leaks, `RedstartViewModel` thread-safety/replay races/unpin sync/cleanup, large transcript export (`FileProvider`), and top bar folder icon staying highlighted after closing the Workspace sheet.

### Changed
- **Renamed `redstart-bridge` → `redstart-server` & Made Web UI Default (`redstart-server`, `android/`, `docs/`):**
  - Renamed crate, binary, systemd unit, and MCP server from `redstart-bridge` to `redstart-server` (`crates/redstart-server/`, `deploy/redstart-server.service`, `docs/Redstart-Server.md`, `ServerDb`, `ServerConfig`, `ServerUrlResolver`).
  - Served the built-in MASH + Pico CSS Web UI by default on `GET /` and `GET /acp` in browsers while transparently upgrading `Upgrade: websocket` requests on the same routes for ACP clients.
  - Added a **Pair Phone** QR modal (`<dialog>`) in the Web UI top bar that automatically opens once as a first-run experience (`localStorage`-backed).

### Added
- **Working Directory Folder Picker & Web/Android Parity Baseline (`redstart-server`, `android/`, `AGENTS.md`):**
  - Added `/workspace/dirs` (with `/acp/workspace/dirs` alias) for host directory browsing, `~` expansion, partial-path prefix autocomplete, and `.git` repo detection, wired into both Web UI's New Session dialog (`Tab` autocomplete, `↑ Up` / `~` navigation, git badges) and Android's `NewSessionRepoBottomSheet`.
  - Upgraded `/workspace/commit` to return structured commit metadata (`author`, `author_email`, `timestamp`, `subject`, `body`, `parents`, per-file `+added`/`-removed`/`binary` stats, and clean patches) rendered in a wide modal viewer on Web UI (with line-numbered diff tables) and a rich Material 3 commit header + per-file diff view on Android.
  - Closed Web/Android parity gaps: added live Workspace → Files search, file-preview `"Ask"` prompt reference insertion, and slash-command autocomplete popup to the Web UI; aligned Android's Export Transcript icon to Download; codified the Web UI ↔ Android feature parity invariant in `AGENTS.md`.
- **Bluetooth / Pixel Buds Media Button & Multi-Branch Git History Rail Graph (`redstart-server`, `android/`):**
  - Added opt-in **Bluetooth / Earbuds Button** control (`MediaButtonController.kt`, `MediaSession`) inside **Session Audio** so tapping Pixel Buds or a Bluetooth headset starts/stops voice prompts or interrupts spoken TTS replies hands-free, with unit tests in `MediaButtonControllerTest.kt`.
  - Added server-computed multi-branch Git DAG rail-line history (`crates/redstart-server/src/git_graph.rs`, `/workspace/history`, `/workspace/commit`) with SVG Bézier rails in the Web UI and Compose `Canvas` rails on Android for both full-repo and per-file history.
  - Added full GitHub Flavored Markdown (tables, images, blockquotes, task lists, horizontal rules, clickable links), theme-aware Web UI syntax highlighting, inline Lucide SVG icons, interactive `AskUserQuestion` cards, cross-platform multi-GPU host stats via `sysinfo`, and server-owned `/api/state` session resume across Web and Android.
- **Android Camera, ML Kit Document Scanner, On-Device OCR, Location Context, Volume-Key PTT & NFC Triggers (`android/`):**
  - Replaced the composer's single image icon with an **Attach & Capture** (`+`) bottom sheet (`AttachActionBottomSheet` in `StatusStrip.kt`) offering **Take Photo** (`FileProvider` + `TakePicture`), **Scan Document** (Google ML Kit Document Scanner with auto-edge detection, perspective deskew, and multi-page capture), **Scan Text (OCR)** (on-device ML Kit Latin Text Recognition inserting extracted text straight into the prompt), **Photo Library**, and **Attach Location** (one-tap opt-in coarse GPS + reverse-geocoded city context, never background-tracked).
  - Added **Volume-Key Push-to-Talk** toggle to **Session Audio** so holding Volume Up or Volume Down triggers hands-free voice capture while Redstart is open.
  - Added **NFC Tag Triggers** (`redstart://trigger?cwd=...&prompt=...&agent=...&autoSend=true` deep-link + `NDEF_DISCOVERED` intent filter in `AndroidManifest.xml`, parsed by `DeviceCaptureHelpers.parseTriggerUri` with unit tests in `DeviceCaptureHelpersTest.kt`).
- **Bridge-Owned SQLite + FTS5 Database & MASH + Pico CSS Web UI (`redstart-bridge`, `android/`):**
  - Added `BridgeDb` (`crates/redstart-bridge/src/db.rs`, `sqlx` SQLite + `FTS5`) persisting pinned/archived session metadata and live-indexed conversation turns in `~/.local/share/redstart/redstart.db`, exposed via `/api/meta` and `/api/search` (with `/acp/*` aliases).
  - Added a built-in **MASH stack (Maud + Axum + SQLx + HTMX) + vendored Pico CSS** 3-pane Web UI served directly from `redstart-bridge` at `/ui` and `/acp/ui` (agent switcher, FTS5 search, Active/Pinned/Archived/All filters, live ACP WebSocket chat, config pickers, image upload, permission cards, transcript export, and Changes/Files/Host Workspace Inspector).
  - Synced Android pins, archives, and search queries with the bridge's `/api/meta` and `/api/search` endpoints so phone and web stay in sync automatically.
- **Built-In Bridge MCP Server & Rich Media/Markdown File Previews (`redstart-bridge`, `android/`):**
  - Added an MCP Streamable HTTP server (`POST /mcp` & `/acp/mcp`) in `crates/redstart-bridge/src/mcp.rs` exposing `host_stats`, `git_summary`, `git_diff`, `notify_phone`, and `open_url_on_phone` to any connected ACP agent (automatically attached as `redstart-bridge` MCP server on Android sessions, with `redstart/phone_action` push notifications & URL handoff).
  - Added `/workspace/raw` media serving and binary detection in `redstart-bridge`, plus rendered/source Markdown previews (`MarkdownText`), inline image previews (`BitmapFactory`), and clean binary/media metadata cards in `WorkspaceInspectorSheet.kt`.
- **Workspace & Host Inspector (`redstart-bridge`, `android/`):**
  - Added authenticated bridge endpoints `/workspace/git`, `/workspace/diff`, `/workspace/files`, `/workspace/file`, and `/host/stats` (with `/acp/*` aliases and strict path-traversal containment) in `crates/redstart-bridge/src/workspace.rs`.
  - Added the tabbed **Workspace** bottom sheet (`Changes`, `Files`, `Host`) in Android with syntax-highlighted diff & file previews, one-tap **"Ask"** (`resource_link`) attachment into the composer, live workstation CPU/RAM/disk/GPU telemetry, a clickable git branch pill in the status strip, and a TopAppBar Workspace button.
- **Wave 4 — Android System Integration, Quick Settings Tile, Transcript Export & Theme-Aware Syntax Highlighting (`android/`):**
  - Added the **Redstart Voice** Android Quick Settings tile (`RedstartVoiceTileService.kt`) and static launcher app shortcuts (**Voice Prompt** & **New Session** via `res/xml/shortcuts.xml`) for one-tap voice entry from the notification shade or home screen.
  - Added one-tap Markdown transcript export/share (`TranscriptExporter.kt`) right in the TopAppBar (`Share` icon) and subtle haptic cues on turn completion and permission prompts.
  - Added theme-aware **GitHub Dark / GitHub Light** syntax highlighting (`SyntaxHighlighter.kt`) for code blocks and unified diffs, unified **Session Audio** controls in the TopAppBar, crisp Material vector icons throughout, and a brighter steel-blue Redstart medallion icon.
- **Wave 3 — Voice & Hands-Free Upgrades + Idle Background Session Indexing (`android/`):**
  - Added **Hands-Free Conversation Loop** in **Voice & Speech** (auto-rearms listening cleanly after each spoken reply finishes) and **Direct Audio Prompts** (`AudioClipRecorder.kt` recording AAC/M4A `audio/mp4` clips for ACP agents advertising `promptCapabilities.audio`).
  - Added a per-turn read-aloud speaker button next to the copy icon on every agent reply footer (`MessageCards.kt`) so any individual turn can be spoken on demand.
  - Added polite idle background session indexing (`SessionSearchIndex.kt` + `RedstartViewModel.kt`) that silently indexes unindexed historical sessions when connected and idle, cancelling immediately whenever you type, speak, or switch sessions.
- **Wave 2 — Multi-Host Profiles, Repo Switcher, Filter Chips & Full-Text Conversation Search (`android/`):**
  - Added on-device SQLite `FTS4` conversation search (`SessionSearchIndex.kt`) that automatically indexes loaded and live session turns, surfacing matching 1-line message snippets right inside the drawer search results alongside title and `cwd` matching.
  - Replaced the collapsible archived list with a clean drawer search bar + `Active` (default) / `Pinned` / `Archived` / `All` filter chips and local session pinning (`Pin to top` in `SessionActionsBottomSheet`).
  - Added saved workstation profiles (`HostProfile`) in the drawer and a `NewSessionRepoBottomSheet` quick `cwd` directory picker when starting a new session.
- **Wave 1 UX Polish — Tool/Diff Visibility, Composer Dock & Local Session Archiving (`redstart-protocol`, `redstart-core`, `android/`):**
  - Added full-width row-tinted unified diff rendering (`+`/`-`/`@@`), `+N -M` diff summary chips on collapsed tool cards, line-count badges, horizontal scroll (`softWrap = false`), and copy confirmation feedback on fenced code & tool output blocks.
  - Added a live 1-line reasoning ticker inside the collapsed `Thinking…` pill while an agent is actively thinking.
  - Unified the bottom controls into a single elevated composer dock with a full-height rounded-square Mic / Send / Stop button, capability-gated ACP session actions, clean JSON-RPC error formatting, local session archiving (`Archived (N)` drawer section), and a `SessionActionsBottomSheet`.
- **Full ACP Capability Coverage (`redstart-protocol`, `redstart-bridge`, `redstart-core`, `android/`):**
  - Added `session/resume` (lightweight reconnect without full history replay), `session/fork` (one-tap branch icon in the session drawer), live `session_info_update` title updates, non-normal `stopReason` badges in turn footers, structured `resource`/`resource_link` (shared URLs) and `audio` prompt blocks, and per-session HTTP/SSE `mcpServers` in Connection Settings.
  - Added workstation-side `terminal/*` manager (`terminal/create`, `terminal/output`, `terminal/wait_for_exit`, `terminal/kill`, `terminal/release`) in `redstart-bridge`.
- **Multimodal Image Prompts, Android Share Sheet, Turn Stats, Interrupt/Steer & About/OSS Sheets (`redstart-protocol`, `redstart-core`, `android/`):**
  - Added ACP `image` content block support (`PromptImage`, `send_prompt_with_images`), native `PickVisualMedia` photo attachment with 1280px JPEG downscaling and preview thumbnails, and Android `ACTION_SEND` Share Sheet integration for sharing screenshots and text/links directly from any app into Redstart.
  - Added visualized per-turn thinking-vs-reply token bars, elapsed duration, tool call counts, one-tap reply copy, long-press context menus, and mid-turn voice/text interrupt & steer.
  - Added **About Redstart** and dynamically build-time-generated **Open Source Software** (Rust crates + Android libraries) bottom sheets, unified all flyouts onto Material 3 `ModalBottomSheet`, and added JVM + Robolectric Compose UI tests to CI.
- **LAN mDNS Auto-Discovery, Missed-Event Replay Buffer, Session Close & Additional Directories (`redstart-protocol`, `redstart-bridge`, `redstart-core`, `android/`):**
  - Advertised `_redstart._tcp.local.` over LAN mDNS (`mdns-sd`) carrying the host's Tailscale `wss://` endpoint, and added Android `NsdManager` discovery (`LanDiscovery.kt`) for one-tap home onboarding in Connection Settings.
  - Added a 512-frame `EventRingBuffer` in `redstart-bridge` keyed by monotonic sequence IDs (`latest_seq` in `/agents`, `?after=<seq>` replay on WebSocket reconnect).
  - Added `session/close` and `additionalDirectories` support across `redstart-protocol`, `redstart-core` (UniFFI), and the Android drawer + Connection Settings.
- **Foreground Service & Actionable Notifications (`android/`):**
  - Added `RedstartTurnService` (`dataSync` foreground service) to keep active ACP turns streaming reliably when the screen locks or you switch apps, with a live ongoing status notification and inline **Stop** button.
  - Added high-priority background notifications when a turn finishes (with a clean reply snippet) or when an agent requests permission (with inline **Approve** and **Deny** actions directly from the notification shade / lock screen).
- **Multi-Agent Bridge & Live ACP CLI Auto-Discovery (`redstart-bridge`, `android/`):**
  - Added `AgentRegistry` in `redstart-bridge` exposing `GET /agents` and `GET /acp/{agent}` with lazy on-demand spawning for secondary agents and live `$PATH` auto-discovery of installed ACP CLIs (`agy`, `qwen`, `claude-code-acp`, `codex-acp`, `gemini`, `opencode`, `goose`)—newly installed CLIs appear automatically without restarting the bridge.
  - Added `redstart-bridge discover` subcommand and repeatable `--agent id:Label=cmd args...` overrides.
  - Added automatic agent discovery and a one-tap **Agents** switcher in the Android navigation drawer (preserving per-agent sessions across switches).
  - Added automatic WebSocket reconnect with backoff, foreground `onResume()` reconnect, connection epoch guards, and a one-tap Reconnect banner.
- **Push-to-Talk Voice Input & Streaming Spoken Replies (`android/`):**
  - Added a prominent hold-to-talk microphone button in the composer backed by Android `SpeechRecognizer` with haptic feedback, live RMS audio level bar, live partial transcript banner, and automatic send on release.
  - Added streaming sentence-by-sentence `TextToSpeech` voice replies with a TopAppBar speaker toggle (persisted in `SharedPreferences`), Markdown/code-block cleanup so code fences aren't read verbatim, barge-in interruption when pressing push-to-talk, and a `Speaking…` status pill.
- **Strict ACP Agent Compatibility (`redstart-bridge`):** Cached the ACP `initialize` response per child process lifetime in `AgentHandle` so reconnecting or concurrent clients receive the cached result with their own request ID without re-sending `initialize` to agents that only accept it once per process; automatically clears the cache on child restart.
- **TUI Conversation Stream & Compact ACP Status Strip (`redstart-protocol`, `redstart-core`, `android/`):**
  - Added full Markdown rendering (`MarkdownText`), monospace code/diff cards with copy buttons, flame-accented `❯` prompt rows, expandable tool-call detail/diff cards, auto-scroll, and a vertical `/` slash-command popup with descriptions.
  - Added ACP `configOptions` (plus legacy `models`/`modes`) and `usage_update` / `usage` parsing + `session/set_config_option` support over UniFFI.
  - Added a compact single-row `TuiStatusStrip` above the prompt bar displaying live activity (`Thinking…`, `Running…`, `Responding…`), tappable Model/Mode/Effort chips backed by a Material 3 `ModalBottomSheet`, and context token usage pills.
- **Android Onboarding, Sessions, ACP Cards & Design System (`redstart-protocol`, `redstart-core`, `android/`):**
  - Exported `parse_pairing_uri`, `list_sessions_parsed`, `cancel_turn`, `respond_permission`, and full ACP `session/update` events (`ThoughtDelta`, `ToolCall`, `PlanUpdate`, `AvailableCommands`, `PermissionRequest`) over UniFFI.
  - Added `redstart://connect` deep-link intent filter, native Google ML Kit QR scanner (`Scan QR`), Tailscale VPN status banner, persistent `SharedPreferences` config, `ModalNavigationDrawer` session switcher, collapsible plan tracker, collapsible thought traces, tool-call & one-tap permission approval cards, dynamic `/` slash command chips, and `session/cancel` Stop button.
  - Added cohesive Material 3 `RedstartTheme` design system matching the Redstart icon and `/pair` palette with System / Light / Dark mode support (defaulting to system theme).
- **Pairing URI & Branded QR Onboarding (`redstart-protocol` & `redstart-bridge`):** Added `PairingUri` (`redstart://connect?...`), `redstart-bridge pair` CLI with Tailscale `MagicDNS` auto-detection and cross-platform Unicode half-block terminal QR output (`EcLevel::H`), plus built-in `/pair` and `/pair.svg` endpoints embedding the Redstart bird emblem inside the QR code.
- **Shared Protocol Crate (`redstart-protocol`):** ACP JSON-RPC 2.0 request builders (`initialize`, `session/new`, `session/load`, `session/list`, `session/prompt`, `$/ping`), `AgentInfo` and `session/update` text-delta parsers, and local ping handling.
- **Persistent Host Bridge (`redstart-bridge`):** Supervised single-process ACP stdio-to-WebSocket daemon (`Axum` + `Tokio`) with automatic restart, `Sec-WebSocket-Protocol` subprotocol negotiation, local `$/ping` heartbeats, `/healthz` status endpoint, and optional bearer/`?token=` auth.
- **UniFFI Rust Client Core (`redstart-core`):** Async `rustls` WebSocket + ACP client (`RedstartClient`, `RedstartEvent`, `RedstartEventListener`) exported to Kotlin via Mozilla UniFFI, bundled `uniffi-bindgen` binary, and end-to-end WebSocket streaming integration tests.
- **Android Jetpack Compose Shell (`android/`):** Material 3 dark-theme Android app (`cc.westness.redstart`) wired to `uniffi.redstart_core` with Tailscale URL input, live connection status, and streaming prompt/response chat UI.
- **Deployment & CI:** `deploy/redstart-bridge.service` `systemd --user` template and `.github/workflows/ci.yml` covering Rust checks plus `cargo-ndk` + UniFFI + Gradle `arm64-v8a` APK builds.
