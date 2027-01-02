# Apple App Store & TestFlight Release Guide

This guide covers signing, archiving, uploading to **TestFlight**, and submitting **Redstart** (`cc.westness.redstart`) for **iOS & iPadOS App Store Review**.

---

## 1. One-Time App Store Connect Setup

1. **Confirm your Apple Developer Team ID:**
   - Sign in at [developer.apple.com/account](https://developer.apple.com/account) → **Membership details** and note your 10-character **Team ID**.
2. **Register the App ID (or let Xcode Automatic Signing create it):**
   - Go to **Certificates, Identifiers & Profiles → Identifiers → `+`** → **App IDs → App**.
   - Description: `Redstart`
   - Bundle ID (Explicit): `cc.westness.redstart`
3. **Create the App Store Connect record:**
   - Sign in at [appstoreconnect.apple.com](https://appstoreconnect.apple.com) → **Apps → `+` → New App**.
   - **Platforms:** iOS (universal builds include iPadOS automatically)
   - **Name:** `Redstart Client` *(App Store display name; `Redstart` on home screen via `CFBundleDisplayName`)*
   - **Primary Language:** English (U.S.)
   - **Bundle ID:** `cc.westness.redstart`
   - **SKU:** `cc.westness.redstart`
   - **User Access:** Full Access

---

## 2. Archive & Upload from macOS

### Option A: CLI Archive + Xcode Organizer (Manual App Store Profile)

On macOS with Xcode 16+, `xcodegen` (`brew install xcodegen`), and Rust installed (after installing your `Redstart App Store` distribution profile via **Xcode → Settings → Accounts → Download Manual Profiles**):

```bash
./scripts/archive-ios.sh --team YOUR_TEAM_ID --profile "Redstart App Store" --build-number 1 --device-only --open
```

This script:
1. Compiles `RedstartCoreFFI.xcframework` in Release mode for `aarch64-apple-ios` (`./scripts/build-ios-core.sh --device-only`).
2. Regenerates `ios/Redstart.xcodeproj` from `ios/project.yml` (bundling `PrivacyInfo.xcprivacy`, `AppIcon`, fonts, and `Info.plist`, with manual signing scoped strictly to the `Redstart` app target so `RedstartCore` SwiftPM targets stay untouched).
3. Runs `xcodebuild archive` (`Release`, `generic/platform=iOS`) to `ios/build/Redstart.xcarchive`.
4. Opens the archive in **Xcode Organizer**, where you can click **Validate App** → **Distribute App** → **App Store Connect → Upload**.

### Option B: Direct CLI Upload (Headless with App Store Connect API Key)

1. In **App Store Connect → Users and Access → Integrations → App Store Connect API**, generate a key with **App Manager** access, download `AuthKey_<KEY_ID>.p8`, and note the **Key ID** and **Issuer ID**.
2. Run:

```bash
./scripts/archive-ios.sh \
  --team YOUR_TEAM_ID \
  --profile "Redstart App Store" \
  --build-number 2 \
  --device-only \
  --upload \
  --asc-key-path ~/Downloads/AuthKey_XXXX.p8 \
  --asc-key-id XXXX \
  --asc-issuer-id XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX
```

> Increment `--build-number` (or `CURRENT_PROJECT_VERSION` in `ios/project.yml`) for every upload sharing the same `MARKETING_VERSION`.

### Option C: Automated GitHub Actions Releases (`.github/workflows/ios-release.yml`)

[`.github/workflows/ios-release.yml`](../.github/workflows/ios-release.yml) automatically builds `RedstartCoreFFI.xcframework` (`--device-only`), imports the distribution certificate & provisioning profile into an ephemeral macOS keychain, archives & exports a signed `.ipa`, and uploads it to **App Store Connect / TestFlight** on every `v*` tag push (or on demand via **Actions → Redstart iOS Release (App Store Connect) → Run workflow**).

Configure these 7 repository secrets once under **Settings → Secrets and variables → Actions** (or via `gh secret set`):

| Secret Name | Purpose |
|---|---|
| `APPLE_TEAM_ID` | 10-character Apple Developer Team ID |
| `APPLE_DIST_CERT_P12_BASE64` | Base64-encoded Apple Distribution `.p12` exported from Keychain Access |
| `APPLE_DIST_CERT_PASSWORD` | Export password for the `.p12` certificate |
| `APPLE_PROVISIONING_PROFILE_BASE64` | Base64-encoded App Store Connect `.mobileprovision` profile |
| `APPLE_ASC_API_KEY_P8_BASE64` | Base64-encoded App Store Connect API `AuthKey_<ID>.p8` private key (`App Manager` role) |
| `APPLE_ASC_API_KEY_ID` | 10-character App Store Connect API Key ID |
| `APPLE_ASC_API_ISSUER_ID` | App Store Connect API Issuer UUID |

---

## 3. App Store Connect Assets (Ready to Upload)

All screenshots in `assets/app-store/` are pre-flattened 8-bit opaque RGB PNGs (zero alpha channel, matching Apple's strict upload rules):

- **iPhone 6.3" Display (`1206×2622`, primary required slot):**
  1. `assets/app-store/iphone-01-chat.png`
  2. `assets/app-store/iphone-02-workspace.png`
  3. `assets/app-store/iphone-03-menu.png`
  4. `assets/app-store/iphone-04-hands-free.png`
  5. `assets/app-store/iphone-05-private-shell.png`
  6. `assets/app-store/iphone-06-virtual-browser.png`
- **iPad 13" Display (`2064×2752`, primary required slot):**
  1. `assets/app-store/ipad-01-chat.png`
  2. `assets/app-store/ipad-02-chat-light.png`
- **App Store Creative Assets (Woodland Field Guide key art, opaque 8-bit RGB):**
  - **Product Page Header (`3840×1646`, 21:9):** `assets/app-store/header-3840x1646.png`
  - **Search Results Image (`3840×2560`, 3:2):** `assets/app-store/search-results-3840x2560.png`
- **App Icon (`1024×1024`, opaque RGB):** Bundled directly in `ios/Redstart/Resources/Assets.xcassets/AppIcon.appiconset/AppIcon.png`.

---

## 4. App Store Listing Copy

- **App Name:** `Redstart Client`
- **Subtitle (30 chars max):** `Tailscale AI Coding Agents`
- **Category:** Primary: **Developer Tools** · Secondary: **Productivity**
- **Promotional Text:**
  > Stay connected to local AI coding agents on your workstations over your private Tailscale tailnet—with zero cloud relays, native git diffs, hands-free voice, and an E2EE private shell.
- **Description:**
  > Redstart is a Tailscale-native client for the open Agent Client Protocol (ACP). Stay connected to persistent local coding agents running on your own workstations (such as Claude Code, Codex, Gemini CLI, Qwen Code, OpenCode, Goose, or Antigravity) from your iPhone or iPad—over your private Tailnet or local network, with zero third-party cloud relays.
  >
  > **Key Features**
  > - **Unified Multi-Host & Multi-Agent Menu:** Switch seamlessly between sessions across all of your workstations and coding agents from one searchable sidebar.
  > - **Live Streaming Chat & Rich Rendering:** Stream agent replies, collapsible tool activity groups, Markdown, rendered Mermaid diagrams, LaTeX math, and syntax-highlighted diffs.
  > - **Workspace & Git Inspector:** Browse repository files (with VS Code file nesting and `.gitattributes` awareness), inspect staged/unstaged diffs, stage/unstage, commit, switch branches, stash, sync, and view visual multi-branch commit history.
  > - **Hands-Free OLED Voice Cockpit:** Swipe up or tap for an eyes-free voice loop with on-device-preferred speech recognition, streaming spoken replies, and spoken tool-permission prompts.
  > - **End-to-End Encrypted Private Shell & Sandboxed Virtual Browser:** Open a live terminal or observe and take over an agent's sandboxed browser session directly from your device.
  > - **Host Health, Agent Hub, Usage & Schedules:** Monitor host telemetry, manage active agents and approval prompts in the Needs Attention inbox, inspect account quotas, and edit recurring cron schedules.
  > - **Privacy & Local-First Design:** Open-source (MIT), zero developer servers, zero analytics, and Keychain-backed host credentials.
  >
  > *Requires a self-hosted `redstart-server` running on your Linux, macOS, or Windows workstation (setup instructions at https://redstart.westness.cc).*
- **Keywords (100 chars max):** `acp,tailscale,coding,agent,git,diff,terminal,developer,ssh,ai,claude,codex,gemini,self-hosted`
- **Support URL:** `https://github.com/bradwestness/redstart/issues`
- **Marketing URL:** `https://redstart.westness.cc`
- **Privacy Policy URL:** `https://redstart.westness.cc/privacy.html`

---

## 5. App Privacy, Privacy Manifest & Export Compliance

### App Privacy ("Nutrition Label")
- Select **No, we do not collect data from this app**.
- Both `ios/Redstart/Resources/PrivacyInfo.xcprivacy` (declaring `NSPrivacyTracking = false`, empty `NSPrivacyCollectedDataTypes`, and `NSPrivacyAccessedAPICategoryUserDefaults` reason `CA92.1`) and `ios/Packages/RedstartCore/Sources/RedstartCore/PrivacyInfo.xcprivacy` are bundled automatically and verified in `AppStoreReadinessTests.swift`.

### Export Compliance (Encryption)
Redstart uses:
- Standard HTTPS / WSS (`rustls`) for transport to your self-hosted `redstart-server`.
- Standard open-source P-256 ECDH + AES-256-GCM (`p256` / `aes-gcm` crates) for end-to-end encrypted Private Shell and Virtual Browser streams.

Because Redstart bundles open-source application-layer encryption (rather than relying exclusively on Apple's `URLSession` TLS), `ITSAppUsesNonExemptEncryption` is intentionally not hardcoded to `false`. On your first TestFlight upload, answer App Store Connect's export compliance prompts accurately:
1. Does your app use encryption? **Yes** (standard algorithms / HTTPS + AES-GCM).
2. Review whether your use qualifies under the publicly available open-source encryption / mass-market self-classification rules (see Apple's [Complying with Encryption Export Regulations](https://developer.apple.com/documentation/security/complying-with-encryption-export-regulations) and U.S. BIS open-source notification guidance).

---

## 6. App Review Notes Template (Guideline 2.1)

Because Redstart is a self-hosted Tailscale/LAN client (similar to SSH, Home Assistant, or Tailscale clients), include clear **App Review Notes** when submitting:

> Redstart is a free, open-source (MIT) client for the self-hosted `redstart-server` Agent Client Protocol (ACP) bridge (https://github.com/bradwestness/redstart). Users connect to their own Linux, macOS, or Windows workstation over their private Tailscale tailnet or LAN—Redstart does not provide hosted accounts, subscriptions, or third-party cloud relays.
>
> - **Permissions:** Camera (optional QR pairing), Microphone & Speech Recognition (optional push-to-talk / hands-free voice), Photos (optional prompt attachments), Local Network (connecting to LAN/Tailnet hosts), and Local Notifications (optional turn completion alerts) are all strictly opt-in and requested only when the user taps the corresponding control.
> - **Demo / Evaluation:** [Insert temporary sandbox `wss://...` URL + read-only bearer token OR link to a screen recording demonstrating live connection, chat streaming, workspace diff inspection, and hands-free mode.]

---

## 7. Release Checklist

1. Run `CI/ios-sim` (passes all XCTests including `AppStoreReadinessTests`).
2. Archive and upload to **TestFlight** (`./scripts/archive-ios.sh --team <TEAM_ID> --build-number <N> --open`).
3. Verify the uploaded build finishes processing in App Store Connect with zero ITMS warnings (no missing privacy manifest, no alpha-channel icons, valid iPad orientations).
4. Complete the Export Compliance questionnaire and test on a physical iPhone/iPad via TestFlight.
5. Attach screenshots from `assets/app-store/`, fill in metadata & App Review Notes, and click **Add for Review**.
