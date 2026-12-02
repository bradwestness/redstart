#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
NDK_VERSION="27.2.12479018"
export ANDROID_HOME
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/$NDK_VERSION}"

if command -v brew &>/dev/null && brew list openjdk@17 &>/dev/null; then
    JAVA_HOME="$(brew --prefix openjdk@17)/libexec/openjdk.jdk/Contents/Home"
    [[ -d "$JAVA_HOME" ]] || JAVA_HOME="$(brew --prefix openjdk@17)"
    export JAVA_HOME
    export PATH="$JAVA_HOME/bin:$PATH"
fi
export PATH="$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$PATH"

ABI="x86_64"
INSTALL=1
for arg in "$@"; do
    case "$arg" in
        --device|--arm64) ABI="arm64-v8a" ;;
        --all) ABI="all" ;;
        --no-install) INSTALL=0 ;;
        *)
            echo "Usage: $0 [--device|--arm64|--all] [--no-install]" >&2
            exit 1
            ;;
    esac
done

cd "$REPO_ROOT"

echo "==> [1/3] Building redstart-core and generating UniFFI Kotlin bindings..."
cargo build -p redstart-core
cargo run -p redstart-core --bin uniffi-bindgen -- generate \
    --library target/debug/libredstart_core.so \
    --language kotlin \
    --out-dir android/app/src/main/java

echo "==> [2/3] Cross-compiling libredstart_core.so for Android ($ABI)..."
if [[ "$ABI" == "all" ]]; then
    cargo ndk -t arm64-v8a -t x86_64 -o android/app/src/main/jniLibs build -p redstart-core
else
    cargo ndk -t "$ABI" -o android/app/src/main/jniLibs build -p redstart-core
fi

echo "==> [3/3] Building Android debug APK..."
cd "$REPO_ROOT/android"
GRADLE_CMD="./gradlew"
[[ -x "$GRADLE_CMD" ]] || GRADLE_CMD="gradle"
if [[ "$INSTALL" -eq 1 ]] && adb devices 2>/dev/null | awk 'NR>1 && $2=="device" {found=1} END {exit !found}'; then
    "$GRADLE_CMD" installDebug
    adb shell am start -n cc.westness.redstart/.MainActivity
    echo "Installed and launched Redstart on connected Android device/emulator."
else
    "$GRADLE_CMD" assembleDebug
    echo "Built APK: $REPO_ROOT/android/app/build/outputs/apk/debug/app-debug.apk"
    if [[ "$INSTALL" -eq 1 ]]; then
        echo "(No adb device/emulator currently online; start one with: emulator -avd redstart_api35)"
    fi
fi
