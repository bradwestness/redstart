#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
NDK_VERSION="27.2.12479018"
CMDLINE_TOOLS_URL="https://dl.google.com/android/repository/commandlinetools-linux-11076708_latest.zip"
AVD_NAME="redstart_api35"

echo "==> [1/5] Ensuring JDK 17 and Gradle via Homebrew..."
if ! brew list openjdk@17 &>/dev/null; then
    printf 'y\n' | brew install openjdk@17
fi
if ! command -v gradle &>/dev/null; then
    printf 'y\n' | brew install gradle
fi

JAVA_HOME="$(brew --prefix openjdk@17)/libexec/openjdk.jdk/Contents/Home"
if [[ ! -d "$JAVA_HOME" ]]; then
    JAVA_HOME="$(brew --prefix openjdk@17)"
fi
export JAVA_HOME
export PATH="$JAVA_HOME/bin:$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$PATH"

echo "    JAVA_HOME=$JAVA_HOME"
java -version

echo "==> [2/5] Ensuring Rust Android targets and cargo-ndk..."
rustup target add x86_64-linux-android aarch64-linux-android
if ! command -v cargo-ndk &>/dev/null; then
    cargo install cargo-ndk --locked
fi

echo "==> [3/5] Installing Android SDK command-line tools into $ANDROID_HOME..."
mkdir -p "$ANDROID_HOME/cmdline-tools"
if [[ ! -x "$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" ]]; then
    TMP_ZIP="$(mktemp --suffix=.zip)"
    TMP_DIR="$(mktemp -d)"
    trap 'rm -rf "$TMP_ZIP" "$TMP_DIR"' EXIT
    curl -fsSL "$CMDLINE_TOOLS_URL" -o "$TMP_ZIP"
    unzip -q "$TMP_ZIP" -d "$TMP_DIR"
    rm -rf "$ANDROID_HOME/cmdline-tools/latest"
    mv "$TMP_DIR/cmdline-tools" "$ANDROID_HOME/cmdline-tools/latest"
fi

echo "==> [4/5] Installing Android SDK platform, NDK $NDK_VERSION, and x86_64 emulator image..."
(set +o pipefail; yes | sdkmanager --sdk_root="$ANDROID_HOME" --licenses >/dev/null || true)
sdkmanager --sdk_root="$ANDROID_HOME" \
    "platform-tools" \
    "platforms;android-35" \
    "build-tools;35.0.0" \
    "ndk;$NDK_VERSION" \
    "emulator" \
    "system-images;android-35;google_apis;x86_64"

echo "==> [5/5] Writing android/local.properties and creating AVD '$AVD_NAME'..."
cat > "$REPO_ROOT/android/local.properties" <<EOF
sdk.dir=$ANDROID_HOME
EOF

if ! avdmanager list avd -c | grep -qx "$AVD_NAME"; then
    echo "no" | avdmanager create avd \
        --name "$AVD_NAME" \
        --package "system-images;android-35;google_apis;x86_64" \
        --device "pixel_6"
fi

echo ""
echo "Android dev environment ready!"
echo "  ANDROID_HOME=$ANDROID_HOME"
echo "  ANDROID_NDK_HOME=$ANDROID_HOME/ndk/$NDK_VERSION"
echo "  AVD=$AVD_NAME"
echo ""
echo "Next:"
echo "  $ANDROID_HOME/emulator/emulator -avd $AVD_NAME &"
echo "  ./scripts/dev-android.sh"
