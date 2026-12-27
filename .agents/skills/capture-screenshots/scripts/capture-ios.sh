#!/usr/bin/env bash
# Captures privacy-safe Dark & Light iPhone and iPad screenshots of the native Redstart iOS app
# against the isolated demo redstart-server (mock ACP agents + beacon-api repo).
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/../../../.." && pwd)"
OUT_DIR="${1:-$REPO_ROOT/assets/screenshots}"
DEMO_PORT="${REDSTART_DEMO_PORT:-19123}"
DEMO_ROOT="${REDSTART_DEMO_ROOT:-/tmp/redstart-demo}"
DEMO_REPO="$DEMO_ROOT/projects/beacon-api"
BUNDLE_ID="cc.westness.redstart"

IPHONE_UDID="${IPHONE_UDID:-$(xcrun simctl list devices available | grep -m1 'iPhone 18 Pro (' | sed -E 's/.*\(([0-9A-F-]+)\).*/\1/')}"
IPAD_UDID="${IPAD_UDID:-$(xcrun simctl list devices available | grep -m1 'iPad Pro 13-inch' | sed -E 's/.*\(([0-9A-F-]+)\).*/\1/')}"

if [[ -z "$IPHONE_UDID" ]]; then
  echo "No iPhone simulator found." >&2
  exit 1
fi

mkdir -p "$OUT_DIR"

echo "==> Building Redstart.app for iOS Simulator (arm64)..."
cd "$REPO_ROOT"
if [[ ! -d ios/Packages/RedstartCore/RedstartCoreFFI.xcframework ]]; then
  ./scripts/build-ios-core.sh --sim-only --debug
fi
xcodegen generate --spec ios/project.yml
xcodebuild build \
  -project ios/Redstart.xcodeproj \
  -scheme Redstart \
  -destination "platform=iOS Simulator,id=$IPHONE_UDID" \
  -derivedDataPath ios/DerivedData \
  ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO \
  -quiet

APP_PATH="$REPO_ROOT/ios/DerivedData/Build/Products/Debug-iphonesimulator/Redstart.app"
if [[ ! -d "$APP_PATH" ]]; then
  echo "Built app not found at $APP_PATH" >&2
  exit 1
fi

echo "==> Starting isolated demo redstart-server on 127.0.0.1:$DEMO_PORT..."
NODE_BIN="$(command -v node)"
SERVER_BIN="$(command -v redstart-server || echo "$HOME/.local/bin/redstart-server")"
REDSTART_SERVER_BIN="$SERVER_BIN" "$NODE_BIN" \
  "$REPO_ROOT/.agents/skills/capture-screenshots/scripts/capture-web.mjs" \
  --skip-web --keep-server --port "$DEMO_PORT" --demo-root "$DEMO_ROOT" \
  >/tmp/redstart-ios-demo-server.log 2>&1 &
DEMO_PID=$!

cleanup() {
  kill "$DEMO_PID" 2>/dev/null || true
  rm -rf "$DEMO_ROOT" /tmp/redstart-ios-demo-server.log
}
trap cleanup EXIT

for _ in $(seq 1 60); do
  if curl -sf "http://127.0.0.1:$DEMO_PORT/healthz" >/dev/null 2>&1; then
    break
  fi
  sleep 0.25
done
curl -sf "http://127.0.0.1:$DEMO_PORT/healthz" >/dev/null

prepare_sim() {
  local udid="$1"
  xcrun simctl boot "$udid" 2>/dev/null || true
  xcrun simctl bootstatus "$udid" -b
  xcrun simctl status_bar "$udid" override \
    --time "9:41" \
    --dataNetwork wifi \
    --wifiMode active \
    --wifiBars 3 \
    --batteryState charged \
    --batteryLevel 100
  xcrun simctl install "$udid" "$APP_PATH"
}

capture_shot() {
  local udid="$1"
  local theme="$2"
  local column="$3"
  local sheet="$4"
  local ws_tab="$5"
  local wait_secs="$6"
  local out_file="$7"

  xcrun simctl ui "$udid" appearance "$theme"
  xcrun simctl terminate "$udid" "$BUNDLE_ID" 2>/dev/null || true
  sleep 0.4

  SIMCTL_CHILD_REDSTART_DEMO_URL="ws://127.0.0.1:$DEMO_PORT/acp" \
  SIMCTL_CHILD_REDSTART_DEMO_NAME="devbox" \
  SIMCTL_CHILD_REDSTART_DEMO_CWD="$DEMO_REPO" \
  SIMCTL_CHILD_REDSTART_DEMO_SESSION="demo-rate-limiter" \
  SIMCTL_CHILD_REDSTART_DEMO_THEME="$theme" \
  SIMCTL_CHILD_REDSTART_DEMO_COLUMN="$column" \
  SIMCTL_CHILD_REDSTART_DEMO_SHEET="$sheet" \
  SIMCTL_CHILD_REDSTART_DEMO_WORKSPACE_TAB="$ws_tab" \
    xcrun simctl launch "$udid" "$BUNDLE_ID" >/dev/null

  sleep "$wait_secs"
  xcrun simctl io "$udid" screenshot --type=png "$out_file" >/dev/null
  echo "Captured $out_file"
}

echo "==> Capturing iPhone 18 Pro screenshots ($IPHONE_UDID)..."
prepare_sim "$IPHONE_UDID"

capture_shot "$IPHONE_UDID" dark  detail  ""                 ""        4 "$OUT_DIR/ios-chat.png"
capture_shot "$IPHONE_UDID" light detail  ""                 ""        4 "$OUT_DIR/ios-chat-light.png"
capture_shot "$IPHONE_UDID" dark  sidebar ""                 ""        4 "$OUT_DIR/ios-menu.png"
capture_shot "$IPHONE_UDID" light sidebar ""                 ""        4 "$OUT_DIR/ios-menu-light.png"
capture_shot "$IPHONE_UDID" dark  detail  workspaceInspector changes   5 "$OUT_DIR/ios-workspace.png"
capture_shot "$IPHONE_UDID" light detail  workspaceInspector changes   5 "$OUT_DIR/ios-workspace-light.png"

xcrun simctl terminate "$IPHONE_UDID" "$BUNDLE_ID" 2>/dev/null || true
xcrun simctl status_bar "$IPHONE_UDID" clear 2>/dev/null || true

if [[ -n "$IPAD_UDID" ]]; then
  echo "==> Capturing iPad Pro 13-inch screenshots ($IPAD_UDID)..."
  prepare_sim "$IPAD_UDID"
  open -a Simulator --args -CurrentDeviceUDID "$IPAD_UDID" || true
  sleep 2
  osascript -e 'tell application "System Events" to tell process "Simulator" to click menu item "Landscape Left" of menu "Orientation" of menu item "Orientation" of menu "Device" of menu bar 1' 2>/dev/null || true
  sleep 1

  capture_shot "$IPAD_UDID" dark  sidebar "" "" 4 "$OUT_DIR/ipad-chat.png"
  capture_shot "$IPAD_UDID" light sidebar "" "" 4 "$OUT_DIR/ipad-chat-light.png"

  xcrun simctl terminate "$IPAD_UDID" "$BUNDLE_ID" 2>/dev/null || true
  xcrun simctl status_bar "$IPAD_UDID" clear 2>/dev/null || true
fi

echo "==> Done! Screenshots saved in $OUT_DIR"
