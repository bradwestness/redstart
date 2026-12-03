# Redstart Roadmap

This is a living, prioritized roadmap organized into **Now / Next / Later** by impact, designed to leverage the full **Agent Client Protocol (ACP)** surface area on Android. Completed work moves off this roadmap and into [`CHANGELOG.md`](CHANGELOG.md).

## Now

- **Wave 1 — Richer Tool & Code Visibility**
  - **Diff & terminal output cards** — Color-tinted unified diffs (`+`/`-`) for file edits and collapsible monospace terminal output with one-tap copy.
  - **Live 1-line thinking ticker** — Stream the latest reasoning line inside the collapsed `Thinking…` pill while a turn is active.
  - **Code block polish** — Language badge, horizontal scroll for wide lines, and per-block copy button on fenced code blocks.
- **Wave 2 — Multi-Host & Repo Ergonomics**
  - **Saved workstation profiles** — Switch between multiple Tailscale hosts/containers from the drawer, each remembering URL, token, default `cwd`, and last active agent.
  - **Quick repo (`cwd`) switcher** — Pick a recent or preset project directory directly when starting a new session.
  - **Session search & pinning** — Filter drawer sessions by title/path and pin favorite threads to the top alongside local Archiving.
- **Wave 3 — Voice & Hands-Free Upgrades**
  - **Hands-free conversation loop** — Optional mode that listens → sends → speaks the reply → automatically listens again.
  - **Raw audio prompts (`audio` ACP block)** — Record and send direct audio clips for agents advertising `promptCapabilities.audio`.
  - **Read-aloud per turn** — Tap a speaker icon on any reply to hear it spoken on demand even when auto-TTS is muted.
- **Wave 4 — Android System Integration**
  - **Quick Settings Tile & Home-Screen Shortcut** — One-tap voice prompt straight from the Android notification shade or launcher.
  - **Export / Share transcript** — Share the current session as clean Markdown to Notes, Obsidian, or email.
  - **Haptic & subtle audio cues** — Tactile feedback on turn completion and permission prompts.
- **Prebuilt bridge binaries & container images** — Publish tagged multi-platform `redstart-bridge` binaries (Linux `x86_64`/`aarch64`, macOS `arm64`/`x86_64`, Windows `x86_64`) via GitHub Releases with a one-line installer script (and `cargo-binstall` / Homebrew support), plus prebuilt multi-arch OCI images on GHCR so users don't need a Rust toolchain installed.

## Next

- **Podman Containerfile & Quadlet** — Optional rootless Podman sandbox packaging `redstart-bridge` + agent CLIs for isolated workspaces.

## Google Play Store Release Readiness

Everything needed to take Redstart from local sideloading to a public Google Play Store listing:

- **16 KB page-size & multi-ABI native builds** — Configure Rust linker flags (`-Wl,-z,max-page-size=16384`) for Android 15+ 16 KB page-size compliance (required by Google Play for API 35+ apps) and ship `arm64-v8a` + `x86_64` `.so` libraries.
- **Release signing, R8 & `.aab` packaging** — Generate an upload keystore (stored in GitHub Secrets, never committed), enable R8 minification with JNA/UniFFI ProGuard keep rules, bundle native debug symbols, and build signed Android App Bundles (`./gradlew bundleRelease`) with Play App Signing.
- **Store assets & adaptive launcher icon** — Add Android adaptive launcher icons (`mipmap-*`), 512×512 Play Store icon, 1024×500 feature graphic, and phone/tablet screenshots.
- **Policy & Play Console requirements** — Publish a public Privacy Policy page (zero telemetry, user-hosted endpoints only), complete Play Console Data Safety / Content Rating (IARC) / App Access forms, and clear Google Play's **14-day / 12-tester closed testing** gate for new personal developer accounts.
- **Automated release workflow** — Tag-triggered GitHub Actions workflow (`v*`) that builds the signed `.aab` and uploads it to the Play Console Internal/Closed testing track (plus F-Droid/GitHub Releases APK).
