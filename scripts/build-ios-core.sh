#!/usr/bin/env bash
# Builds `redstart-core` as a static library XCFramework and generates UniFFI Swift bindings
# into `ios/Packages/RedstartCore/` for the Redstart iOS/iPadOS SwiftUI app.
#
# Usage:
#   ./scripts/build-ios-core.sh                # Device (arm64) + Simulator (arm64) XCFramework (release)
#   ./scripts/build-ios-core.sh --sim-only     # Apple Silicon Simulator only (fast local / CI iteration)
#   ./scripts/build-ios-core.sh --device-only  # iOS Device (aarch64-apple-ios) only (fast release archive)
#   ./scripts/build-ios-core.sh --debug        # Use debug profile instead of release
#   ./scripts/build-ios-core.sh --x86-sim      # Include x86_64-apple-ios simulator slice (lipo fat sim)
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PKG_DIR="$ROOT_DIR/ios/Packages/RedstartCore"
SWIFT_OUT="$PKG_DIR/Sources/RedstartCore"
XCFRAMEWORK_OUT="$PKG_DIR/RedstartCoreFFI.xcframework"
STAGE_DIR="$ROOT_DIR/target/ios-xcframework-stage"

SIM_ONLY=0
DEVICE_ONLY=0
INCLUDE_X86_SIM=0
PROFILE="release"
CARGO_PROFILE_FLAG="--release"

for arg in "$@"; do
  case "$arg" in
    --sim-only) SIM_ONLY=1 ;;
    --device-only) DEVICE_ONLY=1 ;;
    --x86-sim) INCLUDE_X86_SIM=1 ;;
    --debug)
      PROFILE="debug"
      CARGO_PROFILE_FLAG=""
      ;;
    -h|--help)
      sed -n '2,11p' "$0"
      exit 0
      ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 1
      ;;
  esac
done

if (( SIM_ONLY == 1 && DEVICE_ONLY == 1 )); then
  echo "error: --sim-only and --device-only cannot be combined." >&2
  exit 1
fi

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "error: scripts/build-ios-core.sh must be run on macOS with Xcode installed." >&2
  exit 1
fi

command -v cargo >/dev/null 2>&1 || { echo "error: cargo not found" >&2; exit 1; }
command -v rustup >/dev/null 2>&1 || { echo "error: rustup not found" >&2; exit 1; }
command -v xcodebuild >/dev/null 2>&1 || { echo "error: xcodebuild not found (install full Xcode)" >&2; exit 1; }

cd "$ROOT_DIR"

HOST_ARCH="$(uname -m)"
if [[ "$HOST_ARCH" == "x86_64" ]]; then
  PRIMARY_SIM_TARGET="x86_64-apple-ios"
else
  PRIMARY_SIM_TARGET="aarch64-apple-ios-sim"
fi

TARGETS=()
if (( DEVICE_ONLY == 0 )); then
  TARGETS+=("$PRIMARY_SIM_TARGET")
fi
if (( SIM_ONLY == 0 )); then
  TARGETS+=("aarch64-apple-ios")
fi
if (( DEVICE_ONLY == 0 && INCLUDE_X86_SIM == 1 )) && [[ "$PRIMARY_SIM_TARGET" != "x86_64-apple-ios" ]]; then
  TARGETS+=("x86_64-apple-ios")
fi

echo "==> Ensuring Rust iOS targets are installed: ${TARGETS[*]}"
for target in "${TARGETS[@]}"; do
  rustup target add "$target"
done

export IPHONEOS_DEPLOYMENT_TARGET="18.0"

echo "==> Building redstart-core ($PROFILE) for: ${TARGETS[*]}"
for target in "${TARGETS[@]}"; do
  cargo build -p redstart-core --lib --target "$target" $CARGO_PROFILE_FLAG
done

echo "==> Generating Swift UniFFI bindings"
rm -rf "$STAGE_DIR" "$XCFRAMEWORK_OUT"
mkdir -p "$STAGE_DIR/bindings" "$STAGE_DIR/headers" "$SWIFT_OUT"

BINDGEN_TARGET="${TARGETS[0]}"
BINDGEN_LIB="$ROOT_DIR/target/$BINDGEN_TARGET/$PROFILE/libredstart_core.a"
cargo run -p redstart-core --bin uniffi-bindgen -- generate \
  --library "$BINDGEN_LIB" \
  --language swift \
  --out-dir "$STAGE_DIR/bindings"

cp "$STAGE_DIR/bindings/redstart_core.swift" "$SWIFT_OUT/redstart_core.swift"
cp "$STAGE_DIR/bindings/redstart_coreFFI.h" "$STAGE_DIR/headers/redstart_coreFFI.h"
cp "$STAGE_DIR/bindings/redstart_coreFFI.modulemap" "$STAGE_DIR/headers/module.modulemap"

XCFRAMEWORK_ARGS=(-create-xcframework)
if (( DEVICE_ONLY == 0 )); then
  SIM_LIB="$ROOT_DIR/target/$PRIMARY_SIM_TARGET/$PROFILE/libredstart_core.a"
  if (( INCLUDE_X86_SIM == 1 )) && [[ "$PRIMARY_SIM_TARGET" != "x86_64-apple-ios" ]]; then
    mkdir -p "$STAGE_DIR/sim-universal"
    lipo -create \
      "$ROOT_DIR/target/aarch64-apple-ios-sim/$PROFILE/libredstart_core.a" \
      "$ROOT_DIR/target/x86_64-apple-ios/$PROFILE/libredstart_core.a" \
      -output "$STAGE_DIR/sim-universal/libredstart_core.a"
    SIM_LIB="$STAGE_DIR/sim-universal/libredstart_core.a"
  fi
  XCFRAMEWORK_ARGS+=(-library "$SIM_LIB" -headers "$STAGE_DIR/headers")
fi
if (( SIM_ONLY == 0 )); then
  XCFRAMEWORK_ARGS+=(
    -library "$ROOT_DIR/target/aarch64-apple-ios/$PROFILE/libredstart_core.a"
    -headers "$STAGE_DIR/headers"
  )
fi
XCFRAMEWORK_ARGS+=(-output "$XCFRAMEWORK_OUT")

echo "==> Creating RedstartCoreFFI.xcframework"
xcodebuild "${XCFRAMEWORK_ARGS[@]}"

echo "==> Done: $XCFRAMEWORK_OUT and $SWIFT_OUT/redstart_core.swift"
