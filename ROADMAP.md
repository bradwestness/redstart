# Redstart Roadmap

This is a living, prioritized roadmap organized into **Now / Next / Later** by impact, designed to leverage the full **Agent Client Protocol (ACP)** surface area on Android. Completed work moves off this roadmap and into [`CHANGELOG.md`](CHANGELOG.md).

## Now

- **Zero-friction Tailscale onboarding (`redstart-bridge setup` / `pair` + QR scan + mDNS)** — One-command host setup that configures `tailscale serve`, auto-detects the `wss://<node>.ts.net/acp` endpoint, prints a `redstart://connect?...` terminal QR code, and advertises `_redstart._tcp` mDNS on LAN for zero-tap Tailscale handoff; Android app adds a native **Scan QR** flow, mDNS discovery card, and Tailscale VPN status detection.
- **Full session lifecycle (`session/list`, `load`, `resume`, `close`)** — Native session drawer to browse, resume, and close persistent ACP sessions, persist the last active session/tailnet URL via DataStore, and attach `additionalDirectories`.
- **Interactive tool-call cards & permission approvals (`tool_call`, `tool_call_update`, `session/request_permission`)** — Collapsible tool execution cards with status badges, one-tap Allow/Deny approval cards, and a Stop button wired to `session/cancel`.
- **Reconnect & missed-event replay buffer** — Ring-buffer recent `session/update` notifications in `redstart-bridge` (keyed by sequence ID) so Android catches up cleanly after Doze or Wi-Fi/cellular handoffs without losing streamed output.
- **Dynamic slash command palette (`available_commands_update`)** — Typing `/` opens a tappable Material 3 sheet populated dynamically from the connected agent's advertised commands and skills.

## Next

- **Live execution plan tracker (`plan` updates)** — Collapsible pinned progress pill at the top of the chat showing the agent's current checklist and step states.
- **Dynamic model, mode & effort picker (`configOptions` & `session/set_config_option`)** — Top-bar chips driven directly by the agent's advertised `configOptions` (model selection, Ask/Architect/Code mode, thinking effort) with zero hardcoded model lists.
- **Collapsible thought traces (`agent_thought_chunk`)** — Stream agent reasoning into an expandable "Thinking..." block to keep mobile chat threads readable.
- **Rich Markdown & native diff viewer (`diff` blocks)** — Render fenced code blocks, inline code, and ACP `diff` payloads with syntax highlighting before and after approval.
- **Multimodal image prompts & Android Share Sheet (`promptCapabilities.image` & `embeddedContext`)** — Attach screenshots/camera photos or share images and links from any Android app straight into an active ACP session.
- **Android foreground service & actionable notifications** — Keep active turns alive in the background and fire local notifications (with inline Approve/Deny actions) when the agent finishes or requests permission.
- **Podman Containerfile & Quadlet** — Optional rootless Podman sandbox packaging `redstart-bridge` + `agy acp` for isolated phone-driven workspaces.

## Later

- **Live terminal output cards (`terminal/*` capabilities)** — Stream command output cleanly in collapsible terminal blocks with copy/scroll support.
- **Per-session MCP server profiles (`mcpServers`)** — Attach HTTP/SSE MCP servers from saved mobile profiles when creating or loading a session.
- **Multi-host tailnet profiles** — Switch between multiple Tailscale workstations/containers with per-host tokens and default working directories.
- **Push-to-talk voice input (`promptCapabilities.audio` / on-device STT)** — Nextel-style hold-to-talk button in the prompt bar for hands-free prompts.

## Google Play Store Release Readiness

Everything needed to take Redstart from local sideloading to a public Google Play Store listing:

- **16 KB page-size & multi-ABI native builds** — Configure Rust linker flags (`-Wl,-z,max-page-size=16384`) for Android 15+ 16 KB page-size compliance (required by Google Play for API 35+ apps) and ship `arm64-v8a` + `x86_64` `.so` libraries.
- **Release signing, R8 & `.aab` packaging** — Generate an upload keystore (stored in GitHub Secrets, never committed), enable R8 minification with JNA/UniFFI ProGuard keep rules, bundle native debug symbols, and build signed Android App Bundles (`./gradlew bundleRelease`) with Play App Signing.
- **Store assets & adaptive launcher icon** — Add Android adaptive launcher icons (`mipmap-*`), 512×512 Play Store icon, 1024×500 feature graphic, and phone/tablet screenshots.
- **Policy & Play Console requirements** — Publish a public Privacy Policy page (zero telemetry, user-hosted endpoints only), complete Play Console Data Safety / Content Rating (IARC) / App Access forms, and clear Google Play's **14-day / 12-tester closed testing** gate for new personal developer accounts.
- **Automated release workflow** — Tag-triggered GitHub Actions workflow (`v*`) that builds the signed `.aab` and uploads it to the Play Console Internal/Closed testing track (plus F-Droid/GitHub Releases APK).
