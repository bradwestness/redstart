#!/usr/bin/env bash
# Archives the Redstart iOS & iPadOS app for App Store Connect / TestFlight distribution.
#
# Usage:
#   ./scripts/archive-ios.sh --team TEAMID --profile "Redstart App Store" [--build-number 42] --open
#   ./scripts/archive-ios.sh --team TEAMID --profile "Redstart App Store" --build-number 42 --export
#   ./scripts/archive-ios.sh --team TEAMID --profile "Redstart App Store" --build-number 42 --upload \
#     --asc-key-path ~/.appstoreconnect/private_keys/AuthKey_XXXX.p8 --asc-key-id XXXX --asc-issuer-id UUID
#
# Options:
#   --team ID             Apple Developer 10-character Team ID (or set APPLE_TEAM_ID)
#   --profile NAME        App Store provisioning profile name for Manual Release signing (recommended)
#   --version X.Y.Z       Optional MARKETING_VERSION override (defaults to ios/project.yml)
#   --build-number N      CFBundleVersion integer (or set IOS_BUILD_NUMBER; defaults to project.yml)
#   --skip-core           Skip rebuilding RedstartCoreFFI.xcframework
#   --device-only         Build only aarch64-apple-ios in RedstartCoreFFI.xcframework (faster)
#   --export              Export a signed .ipa to ios/build/export/
#   --upload              Export signed .ipa and upload to App Store Connect via xcrun altool
#   --asc-key-path PATH   App Store Connect API .p8 key path (for --upload)
#   --asc-key-id ID       App Store Connect API Key ID (for --upload)
#   --asc-issuer-id UUID  App Store Connect API Issuer ID (for --upload)
#   --open                Open the resulting .xcarchive in Xcode Organizer
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IOS_DIR="$ROOT_DIR/ios"
BUILD_DIR="$IOS_DIR/build"
ARCHIVE_PATH="$BUILD_DIR/Redstart.xcarchive"
EXPORT_DIR="$BUILD_DIR/export"

TEAM_ID="${APPLE_TEAM_ID:-}"
PROFILE_NAME="${APPLE_PROVISIONING_PROFILE_NAME:-}"
VERSION_NAME="${IOS_VERSION_NAME:-}"
BUILD_NUMBER="${IOS_BUILD_NUMBER:-}"
SKIP_CORE=0
DEVICE_ONLY=0
DO_EXPORT=0
DO_UPLOAD=0
OPEN_ORGANIZER=0
ASC_KEY_PATH="${APP_STORE_CONNECT_API_KEY_PATH:-}"
ASC_KEY_ID="${APP_STORE_CONNECT_API_KEY_ID:-}"
ASC_ISSUER_ID="${APP_STORE_CONNECT_API_ISSUER_ID:-}"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --team) TEAM_ID="${2:?--team requires a value}"; shift 2 ;;
    --profile) PROFILE_NAME="${2:?--profile requires a value}"; shift 2 ;;
    --version) VERSION_NAME="${2:?--version requires a value}"; shift 2 ;;
    --build-number) BUILD_NUMBER="${2:?--build-number requires a value}"; shift 2 ;;
    --skip-core) SKIP_CORE=1; shift ;;
    --device-only) DEVICE_ONLY=1; shift ;;
    --export) DO_EXPORT=1; shift ;;
    --upload) DO_UPLOAD=1; shift ;;
    --open) OPEN_ORGANIZER=1; shift ;;
    --asc-key-path) ASC_KEY_PATH="${2:?--asc-key-path requires a value}"; shift 2 ;;
    --asc-key-id) ASC_KEY_ID="${2:?--asc-key-id requires a value}"; shift 2 ;;
    --asc-issuer-id) ASC_ISSUER_ID="${2:?--asc-issuer-id requires a value}"; shift 2 ;;
    -h|--help)
      sed -n '2,22p' "$0"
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

if (( DO_UPLOAD == 1 )); then
  if [[ -z "$ASC_KEY_ID" || -z "$ASC_ISSUER_ID" ]]; then
    echo "error: --upload requires --asc-key-id and --asc-issuer-id (plus --asc-key-path or ~/.appstoreconnect/private_keys/AuthKey_<ID>.p8)." >&2
    exit 1
  fi
fi

if (( SKIP_CORE == 0 )); then
  CORE_ARGS=()
  if (( DEVICE_ONLY == 1 )); then
    CORE_ARGS+=(--device-only)
  fi
  echo "==> Building Release RedstartCoreFFI.xcframework ${CORE_ARGS[*]:-(device + simulator)}"
  "$ROOT_DIR/scripts/build-ios-core.sh" "${CORE_ARGS[@]}"
fi

echo "==> Generating Xcode project via XcodeGen"
(cd "$IOS_DIR" && xcodegen generate)

rm -rf "$ARCHIVE_PATH" "$EXPORT_DIR"
mkdir -p "$BUILD_DIR"

ARCHIVE_ARGS=(
  -project "$IOS_DIR/Redstart.xcodeproj"
  -scheme Redstart
  -configuration Release
  -destination "generic/platform=iOS"
  -archivePath "$ARCHIVE_PATH"
  "REDSTART_APP_DEVELOPMENT_TEAM=$TEAM_ID"
)

if [[ -n "$PROFILE_NAME" ]]; then
  # Scoped strictly to the Redstart app target via project.yml so SwiftPM targets stay untouched.
  ARCHIVE_ARGS+=(
    "REDSTART_APP_CODE_SIGN_STYLE=Manual"
    "REDSTART_APP_CODE_SIGN_IDENTITY=Apple Distribution"
    "REDSTART_APP_PROVISIONING_PROFILE=$PROFILE_NAME"
  )
else
  ARCHIVE_ARGS+=(
    -allowProvisioningUpdates
    "REDSTART_APP_CODE_SIGN_STYLE=Automatic"
  )
fi

if [[ -n "$VERSION_NAME" ]]; then
  ARCHIVE_ARGS+=("MARKETING_VERSION=$VERSION_NAME")
fi
if [[ -n "$BUILD_NUMBER" ]]; then
  ARCHIVE_ARGS+=("CURRENT_PROJECT_VERSION=$BUILD_NUMBER")
fi

echo "==> Archiving Redstart (Release, generic/platform=iOS)"
xcodebuild archive "${ARCHIVE_ARGS[@]}"

echo "==> Archive created at: $ARCHIVE_PATH"

# Verify every non-system @rpath framework linked by Redstart is actually embedded inside Redstart.app/Frameworks/.
APP_BUNDLE="$ARCHIVE_PATH/Products/Applications/Redstart.app"
APP_BINARY="$APP_BUNDLE/Redstart"
echo "==> Verifying embedded @rpath frameworks in $APP_BUNDLE"
while IFS= read -r dep; do
  rel="${dep#@rpath/}"
  [[ "$rel" == *.framework/* ]] || continue
  if [[ ! -f "$APP_BUNDLE/Frameworks/$rel" ]]; then
    echo "error: missing embedded framework in archive: Frameworks/$rel (referenced as $dep)" >&2
    exit 1
  fi
  echo "  ✓ Frameworks/$rel"
done < <(otool -L "$APP_BINARY" | awk 'NR>1 && $1 ~ /^@rpath\// { print $1 }')

if (( DO_EXPORT == 1 || DO_UPLOAD == 1 )); then
  EXPORT_PLIST="$BUILD_DIR/ExportOptions.plist"
  if [[ -n "$PROFILE_NAME" ]]; then
    cat > "$EXPORT_PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>destination</key>
	<string>export</string>
	<key>method</key>
	<string>app-store-connect</string>
	<key>signingStyle</key>
	<string>manual</string>
	<key>signingCertificate</key>
	<string>Apple Distribution</string>
	<key>teamID</key>
	<string>${TEAM_ID}</string>
	<key>provisioningProfiles</key>
	<dict>
		<key>cc.westness.redstart</key>
		<string>${PROFILE_NAME}</string>
	</dict>
	<key>uploadSymbols</key>
	<true/>
	<key>stripSwiftSymbols</key>
	<true/>
</dict>
</plist>
EOF
  else
    cat > "$EXPORT_PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>destination</key>
	<string>export</string>
	<key>method</key>
	<string>app-store-connect</string>
	<key>signingStyle</key>
	<string>automatic</string>
	<key>teamID</key>
	<string>${TEAM_ID}</string>
	<key>uploadSymbols</key>
	<true/>
	<key>stripSwiftSymbols</key>
	<true/>
</dict>
</plist>
EOF
  fi

  EXPORT_ARGS=(
    -exportArchive
    -archivePath "$ARCHIVE_PATH"
    -exportOptionsPlist "$EXPORT_PLIST"
    -exportPath "$EXPORT_DIR"
  )
  if [[ -z "$PROFILE_NAME" ]]; then
    EXPORT_ARGS+=(-allowProvisioningUpdates)
  fi

  echo "==> Exporting signed IPA to $EXPORT_DIR"
  xcodebuild "${EXPORT_ARGS[@]}"

  IPA_PATH="$(find "$EXPORT_DIR" -maxdepth 1 -name '*.ipa' | head -n 1)"
  if [[ -z "$IPA_PATH" ]]; then
    echo "error: no .ipa produced in $EXPORT_DIR" >&2
    exit 1
  fi
  echo "==> Exported IPA: $IPA_PATH"

  echo "==> Verifying embedded frameworks inside $IPA_PATH"
  IPA_ENTRIES="$(unzip -Z1 "$IPA_PATH")"
  while IFS= read -r dep; do
    rel="${dep#@rpath/}"
    [[ "$rel" == *.framework/* ]] || continue
    if ! printf '%s\n' "$IPA_ENTRIES" | grep -Fxq "Payload/Redstart.app/Frameworks/$rel"; then
      echo "error: missing embedded framework in exported IPA: Payload/Redstart.app/Frameworks/$rel" >&2
      exit 1
    fi
    echo "  ✓ Payload/Redstart.app/Frameworks/$rel"
  done < <(otool -L "$APP_BINARY" | awk 'NR>1 && $1 ~ /^@rpath\// { print $1 }')

  if (( DO_UPLOAD == 1 )); then
    PRIVATE_KEYS_DIR="$HOME/.appstoreconnect/private_keys"
    EXPECTED_KEY="$PRIVATE_KEYS_DIR/AuthKey_${ASC_KEY_ID}.p8"
    CREATED_TEMP_KEY=0
    if [[ -n "$ASC_KEY_PATH" && "$ASC_KEY_PATH" != "$EXPECTED_KEY" ]]; then
      mkdir -p "$PRIVATE_KEYS_DIR"
      chmod 700 "$PRIVATE_KEYS_DIR"
      cp "$ASC_KEY_PATH" "$EXPECTED_KEY"
      chmod 600 "$EXPECTED_KEY"
      CREATED_TEMP_KEY=1
    fi
    cleanup_key() {
      if (( CREATED_TEMP_KEY == 1 )); then
        rm -f "$EXPECTED_KEY"
      fi
    }
    trap cleanup_key EXIT

    echo "==> Uploading $IPA_PATH to App Store Connect"
    xcrun altool --upload-app \
      --type ios \
      --file "$IPA_PATH" \
      --apiKey "$ASC_KEY_ID" \
      --apiIssuer "$ASC_ISSUER_ID"
  fi
fi

if (( OPEN_ORGANIZER == 1 )); then
  open "$ARCHIVE_PATH"
fi

echo "==> Done."
