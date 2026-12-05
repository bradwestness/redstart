# Google Play Store Release Guide

This guide covers building a signed release Android App Bundle (`.aab`) for **Redstart** (`cc.westness.redstart`), keeping sideloaded dev builds side-by-side (`cc.westness.redstart.debug`), and completing Google Play Console declarations.

---

## 1. Side-by-Side Dev vs. Production Installs

`android/app/build.gradle.kts` automatically separates sideloaded development builds from Play Store production builds so both can stay installed on the same phone simultaneously:

| Variant | Application ID | Launcher Label | Launcher Icon | In-App Indicator |
|---|---|---|---|---|
| **Debug (sideloaded)** | `cc.westness.redstart.debug` | `Redstart Dev` | Teal background + amber `DEV` badge | `DEV` pill in drawer & About (`0.1.0-dev`) |
| **Release (Play Store)** | `cc.westness.redstart` | `Redstart` | Midnight-navy Redstart icon | Clean production UI (`0.1.0`) |

---

## 2. One-Time Upload Keystore Setup

Generate a private upload keystore outside the repository (or in an untracked local path — `*.keystore`, `*.jks`, and `android/keystore.properties` are gitignored):

```bash
mkdir -p ~/.config/redstart
keytool -genkeypair -v \
  -keystore ~/.config/redstart/redstart-upload.jks \
  -keyalg RSA -keysize 2048 -validity 10000 \
  -alias redstart-upload
```

Back up `~/.config/redstart/redstart-upload.jks` and its passwords securely (e.g., in your password manager). Google Play App Signing will manage the final distribution key; this upload key signs the `.aab` you upload to Play Console.

Create `android/keystore.properties` (gitignored):

```properties
storeFile=/home/brad/.config/redstart/redstart-upload.jks
storePassword=YOUR_STORE_PASSWORD
keyAlias=redstart-upload
keyPassword=YOUR_KEY_PASSWORD
```

*(Alternatively, export `REDSTART_KEYSTORE_PATH`, `REDSTART_KEYSTORE_PASSWORD`, `REDSTART_KEY_ALIAS`, and `REDSTART_KEY_PASSWORD` in your shell or CI secrets.)*

---

## 3. Build a 16 KB-Aligned Signed Release `.aab`

Google Play requires 16 KB ELF page-size alignment for native shared libraries on Android 15+:

```bash
# 1. Build 16 KB-aligned Rust UniFFI libraries for arm64-v8a (and x86_64)
export ANDROID_NDK_HOME="$(ls -d "$HOME/Android/Sdk/ndk"/* | sort -V | tail -n 1)"
RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384" \
  cargo ndk -t arm64-v8a -t x86_64 -o android/app/src/main/jniLibs build -p redstart-core --release

# 2. Verify 0x4000 (16 KB) LOAD alignment
readelf -lW android/app/src/main/jniLibs/arm64-v8a/libredstart_core.so | grep LOAD

# 3. Regenerate UniFFI Kotlin bindings if redstart-core API changed
cargo build -p redstart-core --release
cargo run -p redstart-core --bin uniffi-bindgen -- generate \
  --library target/release/libredstart_core.so \
  --language kotlin \
  --out-dir android/app/src/main/java

# 4. Build the R8-minified, signed Android App Bundle
JAVA_HOME=/home/linuxbrew/.linuxbrew/opt/openjdk@17 \
  ./android/gradlew -p android detekt testDebugUnitTest bundleRelease
```

Output `.aab` path:
`android/app/build/outputs/bundle/release/app-release.aab`

Bump `versionCode` (integer) and `versionName` in `android/app/build.gradle.kts` before every new Play Console upload.

---

## 4. Play Store Listing Assets (Ready to Upload)

- **App Icon (512×512 PNG):** `assets/play-store/icon-512.png`
- **Feature Graphic (1024×500 PNG):** `assets/play-store/feature-graphic-1024x500.png`
- **Phone Screenshots (3×):**
  - `assets/screenshots/android-chat.png`
  - `assets/screenshots/android-drawer.png`
  - `assets/screenshots/android-history.png`
- **7-inch & 10-inch Tablet Screenshots (2×, 1920×1200 landscape):**
  - `assets/screenshots/android-tablet-chat.png`
  - `assets/screenshots/android-tablet-history.png`
- **Privacy Policy URL:** `https://redstart.westness.cc/privacy.html`

---

## 5. Play Console Declarations Reference

- **Data Safety:** Select **No** for collecting or sharing user data. Redstart is a self-hosted client with zero developer servers, analytics, or cloud relays.
- **App Access:** Explain that Redstart connects to a user's self-hosted `redstart-server` over Tailscale or LAN (open-source setup instructions at `https://redstart.westness.cc`).
- **Foreground Service (`FOREGROUND_SERVICE_DATA_SYNC`):** Explain that the foreground service runs only while an AI coding agent turn is actively streaming, keeping the WebSocket session alive while backgrounded and displaying a live notification with completion and tool-approval alerts.
- **Closed Testing (Personal Accounts):** Upload the signed `.aab` to **Closed testing**, add a Google Group with **12+ testers** (15–18 recommended as a buffer), and keep at least 12 testers opted in continuously for **14 consecutive days** before applying for Production access.

---

## 6. Automated Beta & Play Releases (GitHub Actions)

[`.github/workflows/android-beta-release.yml`](../.github/workflows/android-beta-release.yml) builds, verifies, signs, and deploys release `.aab` + `.apk` artifacts to both **Google Play Console** (Closed Testing `alpha` by default) and **GitHub Pre-releases**.

### One-Time GitHub Secrets Setup

Add these five repository secrets under **Settings → Secrets and variables → Actions** (or via `gh secret set`):

| Secret Name | Purpose |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | Base64-encoded upload keystore (`base64 -w0 ~/.config/redstart/redstart-upload.jks`) |
| `ANDROID_KEYSTORE_PASSWORD` | Upload keystore password |
| `ANDROID_KEY_ALIAS` | Upload key alias (e.g. `redstart-upload`) |
| `ANDROID_KEY_PASSWORD` | Upload key password |
| `GOOGLE_PLAY_SERVICE_ACCOUNT_JSON` | Raw JSON key for a Google Cloud service account granted **Release Manager** (or **Release to testing tracks**) permission in Play Console |

Quick CLI upload from your workstation:

```bash
base64 -w0 ~/.config/redstart/redstart-upload.jks | gh secret set ANDROID_KEYSTORE_BASE64
gh secret set ANDROID_KEYSTORE_PASSWORD
gh secret set ANDROID_KEY_ALIAS --body "redstart-upload"
gh secret set ANDROID_KEY_PASSWORD
gh secret set GOOGLE_PLAY_SERVICE_ACCOUNT_JSON < /path/to/play-service-account.json
```

> **Google Play Service Account Setup:**
> 1. In Google Cloud Console, create a project (or use your existing one), enable the **Google Play Android Developer API**, and create a Service Account + JSON key.
> 2. In **Google Play Console → Users and permissions → Invite new users** (at the top-level **All apps** account view, or directly at `https://play.google.com/console/u/0/developers/<DEVELOPER_ID>/users-and-permissions`), add the service account email (`...@...iam.gserviceaccount.com`) with **View app information and download bulk reports (read-only)** and **Release to testing tracks** (plus **Release apps to production** if you also want to promote via workflow) on `cc.westness.redstart`.
> 3. Note: Google Play requires the very first `.aab` to be uploaded manually through the Play Console UI before the Play Developer API can upload subsequent releases.

### Triggering a Beta or Release Deploy

1. **Tag push (`v*`):**
   ```bash
   git tag v0.2.0-beta.1
   git push origin v0.2.0-beta.1
   ```
   - Builds `arm64-v8a` + `x86_64` 16 KB-aligned `.so` libraries and verifies ELF alignment (`scripts/verify-16kb-alignment.sh`).
   - Runs Rust client tests (`redstart-protocol`, `redstart-core`) and Android `detekt` + `testDebugUnitTest`.
   - Builds and verifies signed `app-release.aab` (`jarsigner -verify`) and `app-release.apk` (`apksigner verify`).
   - Uploads `redstart-<version>.aab` (with R8 `mapping.txt` and Play Store `whatsnew-en-US`) to Play Console track **`alpha`** (Closed Testing).
   - Creates/updates the GitHub Release (marked **Pre-release** for `-beta`/`-rc`/`-alpha` tags) with `redstart-<version>.apk`, `redstart-<version>.aab`, and `SHA256SUMS.txt`.

2. **Manual dispatch (`Actions → Android Beta & Play Release → Run workflow`):**
   - Choose `track` (`alpha`, `internal`, `beta`, or `production`), `play_status` (`completed` or `draft`), optional `changes_not_sent_for_review`, optional `version_name` / `version_code` overrides, and independent toggles for `upload_to_play` and `publish_github_release`.
   - When `version_name` / `version_code` are left blank, the workflow derives `<base>-beta.<run_number>` and a strictly monotonic `versionCode` (`base_version_code + run_number + 10`, overridden cleanly via `-PredstartVersionCode` / `REDSTART_VERSION_CODE` in `android/app/build.gradle.kts`).
