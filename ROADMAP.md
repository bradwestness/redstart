# Redstart Roadmap

This is a living, prioritized roadmap organized into **Now / Next / Later** by impact, designed to leverage the full **Agent Client Protocol (ACP)** surface area on Android. Completed work moves off this roadmap and into [`CHANGELOG.md`](CHANGELOG.md).

## Now

- **Host-side thin-client offloading & ACP v2 GA readiness** — Continue moving shared session/UI complexity from Web JS and Android Kotlin onto `redstart-server` so both clients stay thin renderers and future CLI changes never require an APK release:
  - **Host-owned session open & history reconciliation** — Replace duplicated client-side replay buffering and fuzzy suffix merges (`history.js`, `SessionHistoryReconciler.kt`) with a single host snapshot (`items`, `plan`, `configOptions`, `usage`, `pendingPermissions`, `activeTurn`, `replaySeq`).
  - **Host-merged session catalog (`GET /api/sessions`)** — Return ACP sessions already merged with SQLite pin/archive/title/cwd metadata and live active-turn badges in one call.
  - **Host-enriched tool & plan classification** — Classify `AskUserQuestion`, checklist plans, media previews, and structured KV summaries once on the host so Web and Android render identical cards without duplicated regexes.
  - **Host-managed prompt retries & missing-session recovery** — Move transient busy-turn backoff and `"session not found"` reload retries onto `redstart-server`.
  - **Canonical ACP v2 upgrade (once `schema-v2.0.0` reaches GA)** — Use the `_meta.redstart.supportedCanonicalVersions` handshake seam in `initialize` to negotiate v2 natively with v2-capable agents (non-blocking steering, subagents, background work) while continuing to serve canonical v1 to older Play Store APKs.
- **End-to-end encrypted, agent-blind PTY terminal passthrough** — Add a direct human-only interactive shell (`portable-pty` over a dedicated `/ws/pty` endpoint with ephemeral ECDH + AEAD frame encryption on top of Tailscale TLS) across both Web UI (vendored `xterm.js`) and Android (pure-Rust VT100 state in `redstart-core` + Compose terminal grid with an extra-key toolbar). Never touches ACP agents, SQLite transcripts, FTS5, or logs—ideal for running `keytool`, `sudo`, `ssh`, `gh auth login`, or editing secrets privately from your phone or browser, with an optional read-only `suggest_terminal_command` MCP handoff.
- **Prebuilt server binaries & container images** — Publish tagged multi-platform `redstart-server` binaries (Linux `x86_64`/`aarch64`, macOS `arm64`/`x86_64`, Windows `x86_64`) via GitHub Releases with a one-line installer script (and `cargo-binstall` / Homebrew support), plus prebuilt multi-arch OCI images on GHCR so users don't need a Rust toolchain installed.

## Next

- **Podman Containerfile & Quadlet** — Optional rootless Podman sandbox packaging `redstart-server` + agent CLIs for isolated workspaces.
- **Homelab & Tailnet MCP Tools** — Expand `redstart-server`'s built-in MCP server with additional host/tailnet capabilities:
  - `tailnet_peers` — Live Tailscale peer inventory (online status, MagicDNS names, OS) via `tailscale status --json`.
  - `gpu_processes` — Live GPU VRAM/compute process breakdown (`nvidia-smi` / `rocm-smi`) for local LLMs and ML workloads.
  - `send_file_to_phone` — Push generated artifacts (APKs, screenshots, PDFs, log bundles) directly to connected phones via Taildrop or short-lived authenticated downloads.
  - Event-driven triggers (`watch_threshold`) — Complement cron schedules with event hooks (PID exit, disk/GPU threshold, git branch push) that wake an agent and notify your phone.
- **Phone-Bridge & Multi-Agent Team MCP Tools** —
  - `speak_on_phone` & `copy_to_phone_clipboard` — Hands-free spoken status announcements and one-tap copyable snippets pushed to Android.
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
