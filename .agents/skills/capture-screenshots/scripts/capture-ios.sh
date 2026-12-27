#!/usr/bin/env bash
# Captures privacy-safe Dark & Light iPhone and iPad screenshots of the native Redstart iOS app
# against the isolated demo redstart-server (mock ACP agents + beacon-api repo).
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/../../../.." && pwd)"
FEATURES_ONLY=0
OUT_DIR="$REPO_ROOT/assets/screenshots"
for arg in "$@"; do
  if [[ "$arg" == "--features-only" ]]; then
    FEATURES_ONLY=1
  else
    OUT_DIR="$arg"
  fi
done

DEMO_PORT="${REDSTART_DEMO_PORT:-19123}"
DASH_PORT="${REDSTART_DASH_PORT:-19124}"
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

echo "==> Starting local beacon-api demo dashboard on 127.0.0.1:$DASH_PORT..."
python3 "$REPO_ROOT/.agents/skills/capture-screenshots/scripts/demo-dashboard-server.py" "$DASH_PORT" \
  >/tmp/redstart-ios-dash.log 2>&1 &
DASH_PID=$!

echo "==> Starting isolated demo redstart-server on 127.0.0.1:$DEMO_PORT..."
NODE_BIN="$(command -v node)"
SERVER_BIN="$(command -v redstart-server || echo "$HOME/.local/bin/redstart-server")"
REDSTART_SERVER_BIN="$SERVER_BIN" "$NODE_BIN" \
  "$REPO_ROOT/.agents/skills/capture-screenshots/scripts/capture-web.mjs" \
  --skip-web --keep-server --port "$DEMO_PORT" --demo-root "$DEMO_ROOT" \
  >/tmp/redstart-ios-demo-server.log 2>&1 &
DEMO_PID=$!

cleanup() {
  kill "$DEMO_PID" "$DASH_PID" 2>/dev/null || true
  rm -rf "$DEMO_ROOT" /tmp/redstart-ios-demo-server.log /tmp/redstart-ios-dash.log
}
trap cleanup EXIT

for _ in $(seq 1 60); do
  if curl -sf "http://127.0.0.1:$DEMO_PORT/healthz" >/dev/null 2>&1; then
    break
  fi
  sleep 0.25
done
curl -sf "http://127.0.0.1:$DEMO_PORT/healthz" >/dev/null

# Pre-create a sandboxed Virtual Browser display pointing at the demo rate-limiter dashboard.
VD_RES="$(curl -sf -X POST "http://127.0.0.1:$DEMO_PORT/api/vdisplay/sessions" \
  -H 'Content-Type: application/json' \
  -d "{\"url\":\"http://127.0.0.1:$DASH_PORT/dashboard\",\"width\":1280,\"height\":800}" 2>/dev/null || true)"
if [[ -n "$VD_RES" ]]; then
  echo "==> Pre-created Virtual Browser session: $VD_RES"
  sleep 2
else
  echo "==> Note: Virtual Browser creation returned empty (headless Chrome may be unavailable on this host)"
fi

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
  local agent_id="${8:-}"
  local hf_phase="${9:-}"
  local pty_cmd="${10:-}"

  xcrun simctl ui "$udid" appearance "$theme"
  xcrun simctl terminate "$udid" "$BUNDLE_ID" 2>/dev/null || true
  sleep 0.4

  SIMCTL_CHILD_REDSTART_DEMO_URL="ws://127.0.0.1:$DEMO_PORT/acp" \
  SIMCTL_CHILD_REDSTART_DEMO_NAME="devbox" \
  SIMCTL_CHILD_REDSTART_DEMO_CWD="$DEMO_REPO" \
  SIMCTL_CHILD_REDSTART_DEMO_AGENT="$agent_id" \
  SIMCTL_CHILD_REDSTART_DEMO_SESSION="demo-rate-limiter" \
  SIMCTL_CHILD_REDSTART_DEMO_THEME="$theme" \
  SIMCTL_CHILD_REDSTART_DEMO_COLUMN="$column" \
  SIMCTL_CHILD_REDSTART_DEMO_SHEET="$sheet" \
  SIMCTL_CHILD_REDSTART_DEMO_WORKSPACE_TAB="$ws_tab" \
  SIMCTL_CHILD_REDSTART_DEMO_HANDS_FREE="$hf_phase" \
  SIMCTL_CHILD_REDSTART_DEMO_PTY_CMD="$pty_cmd" \
    xcrun simctl launch "$udid" "$BUNDLE_ID" >/dev/null

  sleep "$wait_secs"
  xcrun simctl io "$udid" screenshot --type=png "$out_file" >/dev/null
  echo "Captured $out_file"
}

echo "==> Capturing iPhone 18 Pro screenshots ($IPHONE_UDID)..."
prepare_sim "$IPHONE_UDID"

PTY_DEMO_CMD='export PROMPT="devbox:~/projects/beacon-api $ " PS1="devbox:~/projects/beacon-api $ "; clear; printf "devbox:~/projects/beacon-api $ printf \"HISTFILE=%%s\\n\" \"\${HISTFILE:-<disabled>}\"\nHISTFILE=%s\n" "${HISTFILE:-<disabled>}"; printf "devbox:~/projects/beacon-api $ git status -sb\n"; git status -sb'

if [[ "$FEATURES_ONLY" -eq 0 ]]; then
  capture_shot "$IPHONE_UDID" dark  detail  ""                 ""        4 "$OUT_DIR/ios-chat.png"
  capture_shot "$IPHONE_UDID" light detail  ""                 ""        4 "$OUT_DIR/ios-chat-light.png"
  capture_shot "$IPHONE_UDID" dark  sidebar ""                 ""        4 "$OUT_DIR/ios-menu.png"
  capture_shot "$IPHONE_UDID" light sidebar ""                 ""        4 "$OUT_DIR/ios-menu-light.png"
  capture_shot "$IPHONE_UDID" dark  detail  workspaceInspector changes   5 "$OUT_DIR/ios-workspace.png"
  capture_shot "$IPHONE_UDID" light detail  workspaceInspector changes   5 "$OUT_DIR/ios-workspace-light.png"
fi

capture_shot "$IPHONE_UDID" dark  detail  privateShell       ""        6 "$OUT_DIR/ios-private-shell.png"       ""     ""          "$PTY_DEMO_CMD"
capture_shot "$IPHONE_UDID" light detail  privateShell       ""        6 "$OUT_DIR/ios-private-shell-light.png" ""     ""          "$PTY_DEMO_CMD"
capture_shot "$IPHONE_UDID" dark  detail  virtualBrowser     ""        6 "$OUT_DIR/ios-virtual-browser.png"
capture_shot "$IPHONE_UDID" light detail  virtualBrowser     ""        6 "$OUT_DIR/ios-virtual-browser-light.png"
capture_shot "$IPHONE_UDID" dark  detail  ""                 ""        4 "$OUT_DIR/ios-hands-free.png"          ""     "speaking"
capture_shot "$IPHONE_UDID" dark  detail  ""                 ""        4 "$OUT_DIR/ios-hands-free-listening.png" "qwen" "listening"

xcrun simctl terminate "$IPHONE_UDID" "$BUNDLE_ID" 2>/dev/null || true
xcrun simctl status_bar "$IPHONE_UDID" clear 2>/dev/null || true

if [[ "$FEATURES_ONLY" -eq 0 && -n "$IPAD_UDID" ]]; then
  echo "==> Capturing iPad Pro 13-inch screenshots ($IPAD_UDID)..."
  prepare_sim "$IPAD_UDID"

  capture_shot "$IPAD_UDID" dark  sidebar "" "" 4 "$OUT_DIR/ipad-chat.png"
  capture_shot "$IPAD_UDID" light sidebar "" "" 4 "$OUT_DIR/ipad-chat-light.png"

  xcrun simctl terminate "$IPAD_UDID" "$BUNDLE_ID" 2>/dev/null || true
  xcrun simctl status_bar "$IPAD_UDID" clear 2>/dev/null || true
fi

echo "==> Done! Screenshots saved in $OUT_DIR"
