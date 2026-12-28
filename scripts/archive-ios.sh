#!/usr/bin/env bash
# Archives the Redstart iOS & iPadOS app for App Store Connect / TestFlight distribution.
#
# Usage:
#   ./scripts/archive-ios.sh --team TEAMID [--build-number 42]
#   ./scripts/archive-ios.sh --team TEAMID --upload \
#     --asc-key-path ~/AuthKey_XXXX.p8 --asc-key-id XXXX --asc-issuer-id UUID
#
# Options:
#   --team ID             Apple Developer 10-character Team ID (or set APPLE_TEAM_ID)
#   --build-number N      CFBundleVersion integer (or set IOS_BUILD_NUMBER; defaults to project.yml)
#   --skip-core           Skip rebuilding RedstartCoreFFI.xcframework
#   --export              Export a signed .ipa to ios/build/export/
#   --upload              Upload directly to App Store Connect via xcodebuild -exportArchive
#   --asc-key-path PATH   App Store Connect API .p8 key path (for headless CI/CLI upload)
#   --asc-key-id ID       App Store Connect API Key ID
#   --asc-issuer-id UUID  App Store Connect API Issuer ID
#   --open                Open the resulting .xcarchive in Xcode Organizer
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IOS_DIR="$ROOT_DIR/ios"
BUILD_DIR="$IOS_DIR/build"
ARCHIVE_PATH="$BUILD_DIR/Redstart.xcarchive"
EXPORT_DIR="$BUILD_DIR/export"

TEAM_ID="${APPLE_TEAM_ID:-}"
BUILD_NUMBER="${IOS_BUILD_NUMBER:-}"
SKIP_CORE=0
DO_EXPORT=0
DO_UPLOAD=0
OPEN_ORGANIZER=0
ASC_KEY_PATH="${APP_STORE_CONNECT_API_KEY_PATH:-}"
ASC_KEY_ID="${APP_STORE_CONNECT_API_KEY_ID:-}"
ASC_ISSUER_ID="${APP_STORE_CONNECT_API_ISSUER_ID:-}"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --team) TEAM_ID="${2:?--team requires a value}"; shift 2 ;;
    --build-number) BUILD_NUMBER="${2:?--build-number requires a value}"; shift 2 ;;
    --skip-core) SKIP_CORE=1; shift ;;
    --export) DO_EXPORT=1; shift ;;
    --upload) DO_UPLOAD=1; shift ;;
    --open) OPEN_ORGANIZER=1; shift ;;
    --asc-key-path) ASC_KEY_PATH="${2:?--asc-key-path requires a value}"; shift 2 ;;
    --asc-key-id) ASC_KEY_ID="${2:?--asc-key-id requires a value}"; shift 2 ;;
    --asc-issuer-id) ASC_ISSUER_ID="${2:?--asc-issuer-id requires a value}"; shift 2 ;;
    -h|--help)
      sed -n '2,18p' "$0"
      exit 0
      ;;
    *)
      echo "error: unknown option: $1" >&2
      exit 1
      ;;
  esac
done

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "error: scripts/archive-ios.sh must be run on macOS with Xcode installed." >&2
  exit 1
fi

command -v xcodebuild >/dev/null 2>&1 || { echo "error: xcodebuild not found" >&2; exit 1; }
command -v xcodegen >/dev/null 2>&1 || { echo "error: xcodegen not found (brew install xcodegen)" >&2; exit 1; }

if [[ -z "$TEAM_ID" ]]; then
  echo "error: pass --team <10-char Apple Team ID> or set APPLE_TEAM_ID." >&2
  exit 1
fi

if [[ -n "$BUILD_NUMBER" ]] && ! [[ "$BUILD_NUMBER" =~ ^[0-9]+$ ]]; then
  echo "error: --build-number must be a positive integer (got '$BUILD_NUMBER')." >&2
  exit 1
fi

if (( SKIP_CORE == 0 )); then
  echo "==> Building Release RedstartCoreFFI.xcframework (arm64 device + simulator)"
  "$ROOT_DIR/scripts/build-ios-core.sh"
fi

echo "==> Generating Xcode project via XcodeGen"
(cd "$IOS_DIR" && xcodegen generate)

rm -rf "$ARCHIVE_PATH" "$EXPORT_DIR"
mkdir -p "$BUILD_DIR"

AUTH_ARGS=()
if [[ -n "$ASC_KEY_PATH" ]]; then
  if [[ -z "$ASC_KEY_ID" || -z "$ASC_ISSUER_ID" ]]; then
    echo "error: --asc-key-path requires both --asc-key-id and --asc-issuer-id." >&2
    exit 1
  fi
  AUTH_ARGS+=(
    -authenticationKeyPath "$ASC_KEY_PATH"
    -authenticationKeyID "$ASC_KEY_ID"
    -authenticationKeyIssuerID "$ASC_ISSUER_ID"
  )
fi

ARCHIVE_ARGS=(
  -project "$IOS_DIR/Redstart.xcodeproj"
  -scheme Redstart
  -configuration Release
  -destination "generic/platform=iOS"
  -archivePath "$ARCHIVE_PATH"
  -allowProvisioningUpdates
  "DEVELOPMENT_TEAM=$TEAM_ID"
  "CODE_SIGN_STYLE=Automatic"
)
if [[ -n "$BUILD_NUMBER" ]]; then
  ARCHIVE_ARGS+=("CURRENT_PROJECT_VERSION=$BUILD_NUMBER")
fi
if (( ${#AUTH_ARGS[@]} > 0 )); then
  ARCHIVE_ARGS+=("${AUTH_ARGS[@]}")
fi

echo "==> Archiving Redstart (Release, generic/platform=iOS)"
xcodebuild archive "${ARCHIVE_ARGS[@]}"

echo "==> Archive created at: $ARCHIVE_PATH"

if (( DO_EXPORT == 1 || DO_UPLOAD == 1 )); then
  EXPORT_PLIST="$BUILD_DIR/ExportOptions.plist"
  DEST="export"
  if (( DO_UPLOAD == 1 )); then
    DEST="upload"
  fi
  cat > "$EXPORT_PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>destination</key>
	<string>${DEST}</string>
	<key>method</key>
	<string>app-store-connect</string>
	<key>signingStyle</key>
	<string>automatic</string>
	<key>teamID</key>
	<string>${TEAM_ID}</string>
	<key>uploadSymbols</key>
	<true/>
	<key>manageAppVersionAndBuildNumber</key>
	<true/>
</dict>
</plist>
EOF

  EXPORT_ARGS=(
    -exportArchive
    -archivePath "$ARCHIVE_PATH"
    -exportOptionsPlist "$EXPORT_PLIST"
    -exportPath "$EXPORT_DIR"
    -allowProvisioningUpdates
  )
  if (( ${#AUTH_ARGS[@]} > 0 )); then
    EXPORT_ARGS+=("${AUTH_ARGS[@]}")
  fi

  echo "==> Running xcodebuild -exportArchive (destination=$DEST)"
  xcodebuild "${EXPORT_ARGS[@]}"
fi

if (( OPEN_ORGANIZER == 1 )); then
  open "$ARCHIVE_PATH"
fi

echo "==> Done."
