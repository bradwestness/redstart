# Redstart for iOS & iPadOS

Native SwiftUI client (iOS 18.0+, universal iPhone & iPad) sharing the exact same `redstart-core` Rust UniFFI library as the Android app.

## Prerequisites (macOS)

- Xcode 16+ (with an iOS 18+ Simulator runtime installed)
- Rust toolchain (`rustup`)
- [XcodeGen](https://github.com/yonaskolb/XcodeGen): `brew install xcodegen`

## Quick Start

1. Build the Rust `RedstartCoreFFI.xcframework` and generate Swift UniFFI bindings:
   ```bash
   # Fast Apple Silicon Simulator build:
   ./scripts/build-ios-core.sh --sim-only

   # Full Device (arm64) + Simulator (arm64) release build:
   ./scripts/build-ios-core.sh
   ```
2. Generate `ios/Redstart.xcodeproj` from `ios/project.yml`:
   ```bash
   xcodegen generate --spec ios/project.yml
   ```
3. Open `ios/Redstart.xcodeproj` in Xcode (or run simulator tests from CLI):
   ```bash
   xcodebuild test \
     -project ios/Redstart.xcodeproj \
     -scheme Redstart \
     -destination 'platform=iOS Simulator,name=iPhone 16' \
     CODE_SIGNING_ALLOWED=NO
   ```

## Architecture

- `ios/Packages/RedstartCore/` — Local Swift Package wrapping the generated `RedstartCoreFFI.xcframework` and UniFFI Swift bindings (`redstart_core.swift`).
- `ios/Redstart/Sources/` — Thin SwiftUI (`@Observable`, `NavigationSplitView`) views, Keychain token storage, host profiles, QR pairing (`redstart://connect?...`), unified multi-host sidebar, and live chat timeline/markdown/interactive cards.
- `ios/RedstartTests/` — XCTest unit tests covering host/Keychain storage, pairing URIs, timeline reduction, markdown/diff UniFFI round-trips, unified menu filtering, and App Store manifest/plist readiness.

## Archiving & App Store Release

See [`docs/App-Store-Release.md`](../docs/App-Store-Release.md) for signing, archiving via [`scripts/archive-ios.sh`](../scripts/archive-ios.sh), TestFlight uploads, and App Store Connect submission assets (`assets/app-store/`).
