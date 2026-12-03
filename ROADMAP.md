# Redstart Roadmap

This is a living, prioritized roadmap organized into **Now / Next / Later** by impact, designed to leverage the full **Agent Client Protocol (ACP)** surface area on Android. Completed work moves off this roadmap and into [`CHANGELOG.md`](CHANGELOG.md).

## Now

- **Camera, Vision & Document Scanning**
  - **Snap & Ask (Camera Capture)** — Take a photo directly from the composer (whiteboard, hardware rack, monitor error) and send as an ACP `image` prompt.
  - **ML Kit Document Scanner** — Auto-edge detection, perspective deskew, and multi-page capture for receipts, forms, and diagrams straight into your agent.
  - **Live OCR / Label Reader** — Point the camera at serial numbers, MAC addresses, or stack traces and insert extracted text into your prompt.
- **Hands-Free Hardware & Sensor Controls**
  - **Volume-Key Push-to-Talk** — Hold Volume Up/Down while Redstart is open to talk without looking at the screen.
  - **Bluetooth / Pixel Buds Media Button** — Start/stop voice prompts or interrupt spoken replies from earbuds.
  - **NFC Tag Triggers** — Tap an NFC tag on your desk, 3D printer, or server rack to open a specific repo/session or fire a preset prompt.
  - **One-Tap Location Context** — Opt-in GPS / city context chip for errands, travel, or local queries (never background-tracked).
- **Prebuilt server binaries & container images** — Publish tagged multi-platform `redstart-server` binaries (Linux `x86_64`/`aarch64`, macOS `arm64`/`x86_64`, Windows `x86_64`) via GitHub Releases with a one-line installer script (and `cargo-binstall` / Homebrew support), plus prebuilt multi-arch OCI images on GHCR so users don't need a Rust toolchain installed.

## Next

- **Podman Containerfile & Quadlet** — Optional rootless Podman sandbox packaging `redstart-server` + agent CLIs for isolated workspaces.

## Google Play Store Release Readiness

Everything needed to take Redstart from local sideloading to a public Google Play Store listing:

- **16 KB page-size & multi-ABI native builds** — Configure Rust linker flags (`-Wl,-z,max-page-size=16384`) for Android 15+ 16 KB page-size compliance (required by Google Play for API 35+ apps) and ship `arm64-v8a` + `x86_64` `.so` libraries.
- **Release signing, R8 & `.aab` packaging** — Generate an upload keystore (stored in GitHub Secrets, never committed), enable R8 minification with JNA/UniFFI ProGuard keep rules, bundle native debug symbols, and build signed Android App Bundles (`./gradlew bundleRelease`) with Play App Signing.
- **Store assets & adaptive launcher icon** — Add Android adaptive launcher icons (`mipmap-*`), 512×512 Play Store icon, 1024×500 feature graphic, and phone/tablet screenshots.
- **Policy & Play Console requirements** — Publish a public Privacy Policy page (zero telemetry, user-hosted endpoints only), complete Play Console Data Safety / Content Rating (IARC) / App Access forms, and clear Google Play's **14-day / 12-tester closed testing** gate for new personal developer accounts.
- **Automated release workflow** — Tag-triggered GitHub Actions workflow (`v*`) that builds the signed `.aab` and uploads it to the Play Console Internal/Closed testing track (plus F-Droid/GitHub Releases APK).
