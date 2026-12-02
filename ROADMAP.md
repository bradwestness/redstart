# Redstart Roadmap

This is a living, prioritized roadmap organized into **Now / Next / Later** by impact, designed to leverage the full **Agent Client Protocol (ACP)** surface area on Android. Completed work moves off this roadmap and into [`CHANGELOG.md`](CHANGELOG.md).

## Now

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
- **Signed Android releases** — Automated signed APK / F-Droid / Play Store release workflow on `v*` tags.
