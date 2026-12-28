# AGENTS.md — Redstart

Guidance for AI agents and contributors working in this repository.

## Project Overview

**Redstart** is a Tailscale-native Agent Client Protocol (ACP) host server, built-in MASH-stack Web UI, Android Jetpack Compose client, and universal iOS & iPadOS SwiftUI client powered by Rust and Mozilla UniFFI. It lets you stay connected to persistent local coding agents (`agy acp` or any stdio ACP server) from your browser, iPhone/iPad, or Android phone over your private tailnet—with zero third-party cloud relays.

## Repository Layout

- `crates/redstart-protocol/` — Shared ACP JSON-RPC 2.0 request builders, response/notification parsers, and `$/ping` framing. Pure Rust, zero `unsafe`.
- `crates/redstart-server/` — Persistent ACP host server (`redstart-server`) that supervises long-lived ACP child processes across disconnects, serves the built-in MASH + Pico CSS Web UI, owns the SQLite + FTS5 session/message database, exposes workspace/host inspector APIs and a Streamable HTTP MCP server, negotiates `Sec-WebSocket-Protocol`, handles `$/ping` locally, exposes `/healthz`, and supports optional bearer/`?token=` auth. Pure Rust, zero `unsafe`.
- `crates/redstart-core/` — Rust WebSocket + ACP client core (`RedstartClient`, `RedstartEvent`, `RedstartEventListener`) exported to Kotlin and Swift via UniFFI (`cdylib` + `staticlib` + `rlib` + `uniffi-bindgen` CLI). Uses `rustls` (`webpki-roots`) so Android and iOS builds require no OpenSSL.
- `android/` — Thin Kotlin + Jetpack Compose Material 3 Android app (`cc.westness.redstart`) consuming generated `uniffi.redstart_core` bindings.
- `ios/` — Universal SwiftUI iOS & iPadOS 18+ app (`cc.westness.redstart`, generated via XcodeGen from `ios/project.yml`) consuming the local `RedstartCore` Swift Package (`RedstartCoreFFI.xcframework` + generated Swift UniFFI bindings built via `scripts/build-ios-core.sh`).
- `deploy/` — `systemd --user` unit template (`redstart-server.service`) for running persistently behind `tailscale serve`.
- `.github/workflows/ci.yml` — Runs Rust formatting, `clippy`, Deno TS checks, and test gates (`rust`), builds and tests the Android APK (`android-apk`), and compiles + tests the iOS Simulator build (`ios-sim`).
- `Cargo.toml`, `rustfmt.toml`, `.editorconfig` — Shared Rust workspace lints, formatting rules, and editor settings.

## Engineering Invariants

1. **Tailnet-first, zero third-party relays:** Redstart binds locally (`127.0.0.1`) and relies on Tailscale (`tailscale serve`) for TLS and identity-verified access. Never introduce external cloud relays or telemetry dependencies.
2. **Rust owns the logic; Kotlin & Swift stay thin:** All ACP protocol framing, WebSocket lifecycle, reconnect/replay buffering, and local persistence belong in `redstart-protocol` / `redstart-core`. Keep `android/` focused on Material 3 Compose UI, ViewModel state mapping, and Android OS integration (notifications, foreground service, IME), and keep `ios/` focused on SwiftUI views, `@Observable` store mapping, and Apple OS integration (Keychain, `UNUserNotificationCenter`, `AVSpeechSynthesizer` / `SFSpeechRecognizer`, `PhotosPicker`).
3. **Strict Rust build hygiene:**
   - Workspace lints enforce `clippy::all`, `clippy::pedantic`, and `clippy::cognitive_complexity` as warnings (treated as errors in CI via `-D warnings`, with thresholds in `clippy.toml`).
   - `unsafe_code = "forbid"` is enforced across `redstart-protocol` and `redstart-server`. `redstart-core` allows `unsafe_code` strictly for UniFFI's generated FFI scaffolding; hand-written Rust code must remain 100% safe.
   - Avoid `unwrap()` / `expect()` in production paths; use typed `thiserror` errors across the UniFFI boundary (`RedstartError`) and `anyhow` in the CLI/daemon.
   - Keep modules focused across Rust, TypeScript, Kotlin, and Swift (enforced by `scripts/check-file-sizes.sh` with a 500-line ceiling for new files) and genuinely decompose by responsibility—extracting cohesive types and pure helpers to reduce cyclomatic/cognitive complexity rather than mechanically splitting large files.
4. **Idiomatic HTMX first; zero-Node vanilla TypeScript + Deno when justified; vector icons by default:**
   - Prefer **idiomatic HTMX + Maud server-rendered partials** (`web_partials.rs`, `web_schedules.rs`, `web_routes.rs`, declarative `hx-*` triggers, and `hx-swap-oob`) whenever possible for server-backed views and interactions.
   - Use **modular, strict, ES-module vanilla TypeScript** (`crates/redstart-server/assets/ts/`, stripped to `.js` at compile time in pure Rust via `oxc` in `build.rs`, and served as content-fingerprinted immutable assets via `web_assets.rs` + a Maud `<script type="importmap">` + single `<script type="module">` entry point `@rs/ui`) only when it provides a meaningful UX improvement that cannot be accomplished with HTMX alone (e.g., live WebSocket ACP streaming, keyed in-place timeline patching, Push-to-Talk/TTS audio, local drafts, and drag-and-drop file uploads). Avoid Node.js, `npm`, `package.json`, `node_modules`, and JS bundlers. Keep every `.ts` module focused (`<= 500` lines), avoid `any` or cheap `as unknown` casts, and verify via Deno (`deno task fmt:check`, `deno task lint`, `deno task check`, `deno task test`) plus `scraper` HTML/HTMX assertions in `crates/redstart-server/tests/web_ui_html.rs`.
   - **Use Lucide SVG, Material Icons, and SF Symbols (never raw Unicode glyphs or emoji for UI icons):** Use crisp inline Lucide SVGs (`lucide(...)` in Rust/Maud, `lucideSvg(...)` in JS, and inline Lucide SVGs on `site/`) in web UIs, vector Material Icons (`Icons.Default.*` / `Icons.Rounded.*`) on Android, and SF Symbols (`Image(systemName: ...)`) on iOS. Avoid raw glyphs (`×`, `←`, `→`, `↓`, `↑`, `✓`, `✕`, `▸`, `○`, `☾`, `☀`, emoji) as UI icons.
5. **Web UI ↔ Android ↔ iOS feature parity:** Any feature, UX improvement, workspace/git visualization, Preferences change, or bug fix MUST maintain parity across the built-in Web UI (`crates/redstart-server/src/web*.rs` + `assets/ts/`), Android (`android/`), and iOS (`ios/`) whenever possible. The only permitted exceptions are OS-specific hardware/platform integrations that cannot be implemented elsewhere (e.g., Android volume-key Push-to-Talk, Bluetooth media-button triggers, NFC tag intents, foreground service notifications, Home Screen widgets, or browser PWA install prompts).
6. **End-to-end test coverage:** Every new protocol message, server behavior, or `RedstartClient` capability must have unit tests in `redstart-protocol` and/or WebSocket integration tests in `crates/redstart-core/tests/`. New Android pure helpers and key Compose UI components should be covered by JVM unit tests and Robolectric Compose UI tests under `android/app/src/test/` (keeping Kotlin warning-free with `allWarningsAsErrors = true` and Detekt-clean via `android/detekt.yml`). New iOS pure helpers, models, and state transitions should be covered by XCTests under `ios/RedstartTests/`.
7. **Deterministic, flake-free tests (never sleep-then-assert):**
   - Never rely on a single fixed `tokio::time::sleep(...)`, `std::thread::sleep(...)`, `Thread.sleep(...)`, or `delay(...)` before asserting asynchronous state, child-process I/O, or event delivery. Always synchronize via explicit signals (`watch`, `Notify`, `oneshot`, `CountDownLatch`) or poll the target predicate in a short loop (`10–25 ms`) with a generous CI-safe deadline (`>= 2–3 s`).
   - Never assert concurrency or liveness using tight wall-clock thresholds (e.g., `elapsed < 250 ms` or `< 450 ms`) that break under loaded 2-vCPU CI runners; assert observable concurrency directly (e.g., peak `AtomicUsize` in-flight count `>= 2`) and keep any upper-bound safety timeout generous (`>= 2 s`).
   - Account for OS kernel behaviors in cross-platform tests (e.g., Linux `PID 1` zombie reap delay after `SIGKILL`, `ETXTBSY` under concurrent `fork`/`exec`, and Windows file-handle locks during temp-dir cleanup).
   - Serialize tests that touch process-global singletons or env vars via a dedicated mutex, and always use unique temp directories per test.

## Convergent Adversarial Review (`review-loop`)

Before committing or pushing any non-trivial new feature, protocol/auth/storage change, concurrency or lifecycle refactor, Web UI JS/HTMX module, SVG/renderer change, or Android ViewModel/service update:

1. **Run the repository's `review-loop` skill** (`.agents/skills/review-loop/SKILL.md` via `run_workflow` using `.agents/skills/review-loop/scripts/review_loop.py`) scoped to the newly added or modified files (typically 2–18 files, `min_severity="high"`, `max_rounds=4`), using angles tailored to the touched surface:
   - **Security & Input Validation** (auth/tokens, XSS/SVG/HTML/URL sanitization, intents/permissions, path/command bounds)
   - **Concurrency, Lifecycle & State Races** (WebSocket/HTTP/snapshot races, session switches, coroutine/lock ordering, foreground services & teardown)
   - **Resource Bounds & Leak Hygiene** (Blob/ObjectURLs, timers/listeners/observers, SQLite/cache/subprocess bounds, `O(N)` parsers)
   - **Protocol, Edge Cases & Cross-Platform Parity** (malformed payloads, offline/cancel recovery, Maud/HTMX/Android/iOS parity)
2. **Fix every verified `critical`/`high` finding** and add targeted regression tests (Rust unit/integration tests, Deno `.test.ts` suites under `crates/redstart-server/assets/ts/tests/`, `scraper` HTML tests in `web_ui_html.rs`, Android JVM/Robolectric tests, or iOS XCTests under `ios/RedstartTests/`) before committing.
3. **Skip `review-loop` only for trivial changes** (docs-only edits, roadmap/changelog tweaks, single-line typo/copy fixes, or pure dependency version bumps).

## Branch & Pull Request Workflow

All changes MUST land on `main` via short-lived, semantically named Pull Requests—never commit or push directly to `main`, and avoid long-lived version branches:

1. **Always create a semantically named branch off up-to-date `main`:** Use conventional semantic prefixes (`feat/<slug>`, `fix/<slug>`, `refactor/<slug>`, `perf/<slug>`, `chore/<slug>`, or `docs/<slug>`) describing the change (e.g. `feat/minimalist-hands-free-mode`, `fix/diff-hunk-offsets`).
2. **Run `review-loop` & all verification gates on the branch** before opening or updating the PR.
3. **Open a Pull Request against `main`** (e.g. via `gh pr create`) with a concise summary, file links, and verification notes.
4. **Wait for required CI checks (`rust`, `android-apk`, and `ios-sim` when iOS/core files change)** to pass, then **squash-merge** into `main` (GitHub automatically deletes the merged remote branch). Immediately afterward, switch back to `main`, pull, run `git fetch --prune` (so stale `origin/<branch>` refs do not linger as dangling twigs in git history), and delete the merged local branch (`git branch -D <branch>`). When cutting a release, bump `Cargo.toml`, `Cargo.lock`, `android/app/build.gradle.kts`, and `ios/project.yml` in lockstep, finalize `CHANGELOG.md`, and cut the release tag (`vX.Y.Z`) directly on `main`.

## Repository Hygiene — Keep Everything In Sync

After every notable feature, protocol change, or bug fix, update all user-facing artifacts in the same PR/commit:

1. **`CHANGELOG.md`** — Add a concise entry under `## [Unreleased]` following [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
2. **`ROADMAP.md`** — Keep the roadmap strictly forward-looking in **Now / Next / Later** order. **Remove** items once shipped (they belong in `CHANGELOG.md`, not as checked boxes in `ROADMAP.md`).
3. **`README.md`** — Keep quick-start commands, architecture overview, and links accurate.
4. **UniFFI Kotlin & Swift API compatibility:** Whenever `#[uniffi::export]` types, struct fields, or signatures change in `crates/redstart-core/src/`, verify `uniffi-bindgen` generation for **both** Kotlin and Swift and update both `android/app/src/main/java/cc/westness/redstart/` and `ios/Redstart/` to match.

## Verification Commands

Before committing or pushing any change, run the full local Rust, Deno, and Android gates:

```bash
./scripts/check-file-sizes.sh
(cd crates/redstart-server && deno task fmt:check && deno task lint && deno task check && deno task test)
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
./android/gradlew -p android detekt testDebugUnitTest assembleDebug
```

To verify UniFFI Kotlin and Swift binding generation after changing `redstart-core`:

```bash
cargo build -p redstart-core
cargo run -p redstart-core --bin uniffi-bindgen -- generate \
  --library target/debug/libredstart_core.so \
  --language kotlin \
  --out-dir /tmp/redstart-uniffi-kotlin
cargo run -p redstart-core --bin uniffi-bindgen -- generate \
  --library target/debug/libredstart_core.so \
  --language swift \
  --out-dir /tmp/redstart-uniffi-swift
```

On macOS (or via the `ios-sim` CI job), build the XCFramework and run the iOS Simulator test suite:

```bash
./scripts/build-ios-core.sh --sim-only
(cd ios && xcodegen generate)
xcodebuild test -project ios/Redstart.xcodeproj -scheme Redstart -destination 'platform=iOS Simulator,name=iPhone 16'
```

## Visual UI Inspection & UX Polish Workflow

After any Android UI or layout change, when an Android device or emulator is connected via `adb`:

1. **Install & launch** the debug APK on the device.
2. **Capture live screenshots** of the main screen (and any modified drawers or bottom sheets) to a scratch path:
   ```bash
   adb exec-out screencap -p > /path/to/scratch/ui-check.png
   ```
3. **Visually inspect** each captured PNG before finishing, checking for:
   - Alignment, concentric corner radii, and consistent inner/outer padding
   - Unobstructed chat timeline and touch target ergonomics (especially the composer dock and Push-to-Talk button)
   - Text clipping, awkward wrapping, redundant labels, and contrast/hierarchy in dark and light themes
   - Clean, human-readable error/empty states
4. **Fix any visual rough edges** and re-verify before committing and pushing.
