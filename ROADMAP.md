# Redstart Roadmap

This is a living, prioritized roadmap organized into **Now / Next / Later** by impact, designed to leverage the full **Agent Client Protocol (ACP)** surface area on Android. Completed work moves off this roadmap and into [`CHANGELOG.md`](CHANGELOG.md).

## Now

- **Experimental ACP v2 & RFD features via Redstart v1 extensions** — Normalize ACP v2 Preview and stabilized RFD capabilities on the host into vendor-agnostic Redstart-namespaced v1 extensions (`result._meta.redstart.extensions`, following `fast_model`) so Web and Android get v2 UX today without agent-specific switching, and upgrade seamlessly when agents adopt v2 GA:
  - **Phase 1 (`prompt_queue` + `steer`, `elicitation`)** —
    - `prompt_queue` *(+ `steer`)* — Host-owned per-session FIFO prompt queue with cross-device sync, mid-turn edit/cancel, automatic dispatch on turn completion, and transparent pass-through to native ACP v2 queueing / `_session/steering` when supported.
    - `elicitation` — Unified structured input extension bridging ACP `elicitation/create` (`form` JSON-Schema fields + `url` out-of-band/OAuth flows with phone-bridge launch) and vendor `AskUserQuestion` prompts into one canonical Web + Android card.
  - **Phase 2 (`session_compact`, `system_prompt`, `inline_commands`)** —
    - `session_compact` — Universal context-compaction action (accessible from the context-usage meter) mapped by the host to native `session/compact` or `/compact`, with canonical compaction dividers in the timeline.
    - `system_prompt` — Canonical `_meta.redstart.systemPromptAppend` on `session/new` (e.g., a "Voice / Mobile Concise Mode" toggle) mapped to native ACP `systemPrompt` or vendor hooks such as `agy`'s `_meta.antigravity.systemPrompt.append`.
    - `inline_commands` *(+ `replay_complete`)* — Host-cached `availableCommands` injected inline into `session/new` / `session/load` / `session/resume` responses alongside `_meta.redstart.replayComplete` to eliminate `/` autocomplete lag and replay race conditions.
  - **Phase 3 (`subagents`, `auth_lifecycle`)** —
    - `subagents` — Unified `_meta.redstart.subagent` activity cards normalizing ACP v2 `subagent_update` and v1 vendor subagent tool calls (`invoke_subagent`, `Task`, `_meta.parentToolUseId`) into collapsible live status cards.
    - `auth_lifecycle` — Canonical `_meta.redstart.auth` status, `auth/logout`, and actionable re-auth prompts for agents advertising `authMethods` / `auth.logout` (such as `agy` and `qwen`).
- **Canonical ACP v2 upgrade (once `schema-v2.0.0` reaches GA)** — Use the `_meta.redstart.supportedCanonicalVersions` handshake seam in `initialize` to negotiate v2 natively with v2-capable agents (non-blocking steering, subagents, background work) while continuing to serve canonical v1 to older Play Store APKs.
- **End-to-end encrypted, agent-blind PTY terminal passthrough** — Add a direct human-only interactive shell (`portable-pty` over a dedicated `/ws/pty` endpoint with ephemeral ECDH + AEAD frame encryption on top of Tailscale TLS) across both Web UI (vendored `xterm.js`) and Android (pure-Rust VT100 state in `redstart-core` + Compose terminal grid with an extra-key toolbar). Never touches ACP agents, SQLite transcripts, FTS5, or logs—ideal for running `keytool`, `sudo`, `ssh`, `gh auth login`, or editing secrets privately from your phone or browser, with an optional read-only `suggest_terminal_command` MCP handoff.
- **Prebuilt server binaries & container images** — Publish tagged multi-platform `redstart-server` binaries (Linux `x86_64`/`aarch64`, macOS `arm64`/`x86_64`, Windows `x86_64`) via GitHub Releases with a one-line installer script (and `cargo-binstall` / Homebrew support), plus prebuilt multi-arch OCI images on GHCR so users don't need a Rust toolchain installed.

## Next

- **Podman Containerfile & Quadlet** — Optional rootless Podman sandbox packaging `redstart-server` + agent CLIs for isolated workspaces.
- **Homelab & Tailnet MCP Tools** — Expand `redstart-server`'s built-in MCP server with additional host/tailnet capabilities:
  - Event-driven triggers (`watch_threshold`) — Complement cron schedules with event hooks (PID exit, disk/GPU threshold, git branch push) that wake an agent and notify your phone.
- **Phone-Bridge & Multi-Agent Team MCP Tools** —
  - `request_phone_input` — User-initiated photo, ML Kit document scan, or quick confirmation requests from an agent when physical-world context is needed.
  - `shared_blackboard` & `ask_council` — Project-scoped shared scratchpads and parallel multi-agent review fan-out across `agy`, `qwen`, `claude`, `codex`, `gemini`, `opencode`, and `goose`.
  - Approval-gated homelab ops — Structured one-tap approve/deny cards for higher-impact host actions (restarting a service/container, running backups, or deploying a build).

## Google Play Store Release Readiness

Everything needed to take Redstart from local sideloading to a public Google Play Store listing:

- **16 KB page-size & multi-ABI native builds** — Configure Rust linker flags (`-Wl,-z,max-page-size=16384`) for Android 15+ 16 KB page-size compliance (required by Google Play for API 35+ apps) and ship `arm64-v8a` + `x86_64` `.so` libraries.
- **Release signing, R8 & `.aab` packaging** — Generate an upload keystore (stored in GitHub Secrets, never committed), enable R8 minification with JNA/UniFFI ProGuard keep rules, bundle native debug symbols, and build signed Android App Bundles (`./gradlew bundleRelease`) with Play App Signing.
- **Store assets & adaptive launcher icon** — Add Android adaptive launcher icons (`mipmap-*`), 512×512 Play Store icon, 1024×500 feature graphic, and phone/tablet screenshots.
- **Policy & Play Console requirements** — Publish a public Privacy Policy page (zero telemetry, user-hosted endpoints only), complete Play Console Data Safety / Content Rating (IARC) / App Access forms, and clear Google Play's **14-day / 12-tester closed testing** gate for new personal developer accounts.
- **Automated release workflow** — Tag-triggered GitHub Actions workflow (`v*`) that builds the signed `.aab` and uploads it to the Play Console Internal/Closed testing track (plus F-Droid/GitHub Releases APK).
