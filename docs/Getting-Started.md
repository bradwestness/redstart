# Getting Started

This walkthrough takes you from a fresh workstation to a private, HTTPS-secured **Redstart** setup reachable from any browser or Android device on your Tailscale tailnet—with zero public ports or third-party relays.

## What You Need

1. **A workstation (Linux, macOS, or Windows)** where your coding repositories and ACP agent CLI live.
2. **A free [Tailscale](https://tailscale.com/) account** (used to give your workstation a private `*.ts.net` HTTPS hostname reachable only by your own devices).
3. **At least one ACP-capable coding agent CLI** (`agy`, `claude-code-acp`, `codex-acp`, `gemini`, `opencode`, `qwen`, `goose`, or `omp`).

*(No Rust toolchain or git clone required beforehand—the one-command setup script below installs Rust into user space automatically if missing and leaves no temporary repo checkout behind.)*

---

## Fast Path: One-Command Interactive Setup (Recommended)

Run the standalone bootstrap script on your workstation—**100% user-level** (no `sudo` or Administrator elevation required):

- **Linux / macOS:**
  ```bash
  curl -fsSL https://raw.githubusercontent.com/bradwestness/redstart/main/scripts/setup-server.sh | bash
  ```
- **Windows (PowerShell):**
  ```powershell
  irm https://raw.githubusercontent.com/bradwestness/redstart/main/scripts/setup-server.ps1 | iex
  ```

### What the setup script does automatically

1. **Checks for a local repo clone:** If run standalone from GitHub, installs `redstart-server` directly into `~/.cargo/bin` (or `%USERPROFILE%\.cargo\bin`) via `cargo install --git ... --locked --force` and leaves **no repository clone behind** on disk. If run from inside an existing clone (`./scripts/setup-server.sh` or `.\scripts\setup-server.ps1`), builds from your local checkout instead.
2. **Installs Rust if needed (user-level):** Offers to install Rust into `~/.cargo` / `%USERPROFILE%\.cargo` via `rustup` (no `sudo` or UAC prompt).
3. **Runs `redstart-server setup`:**
   - Discovers all installed ACP coding agents on your host.
   - Generates a strong 256-bit `REDSTART_TOKEN` and saves it to an owner-only (`0600` / user-ACL) `server.env` file (`~/.config/redstart/server.env` on Linux/macOS, `%APPDATA%\redstart\server.env` on Windows).
   - Optionally configures private **Tailscale HTTPS** (`:8444` or `:443/acp`) with automatic Let's Encrypt TLS certificates.
   - Registers and starts a persistent user-level background service (`systemd --user` + linger on Linux, `launchd` LaunchAgent on macOS, or a least-privilege Task Scheduler logon task / Startup folder fallback on Windows).
   - Verifies `/healthz` and prints both your **Android pairing QR code** and your **Web UI unlock link** (which exchanges your token for an `HttpOnly`, HMAC-signed session cookie).

### Handy re-run & upgrade commands

- **Re-configure Tailscale, port, token, or service anytime:**
  ```bash
  redstart-server setup
  ```
- **Upgrade to the latest version from GitHub:**
  ```bash
  # Linux / macOS
  curl -fsSL https://raw.githubusercontent.com/bradwestness/redstart/main/scripts/setup-server.sh | bash -s -- --rebuild

  # Windows (PowerShell)
  & ([scriptblock]::Create((irm https://raw.githubusercontent.com/bradwestness/redstart/main/scripts/setup-server.ps1))) -Rebuild
  ```
- **Accept defaults non-interactively (e.g., scripted provisioning):** pass `--non-interactive` (all flags such as `--port`, `--https-port`, `--cwd`, `--tailscale-mode`, `--rotate-token`, `--no-tailscale`, and `--no-service` forward directly to `redstart-server setup`).

> **First time using Tailscale Serve?** Make sure **MagicDNS** and **HTTPS Certificates** are enabled once in [Tailscale Admin → DNS](https://login.tailscale.com/admin/dns) (see Step 1 below). If you prefer manual step-by-step installation instead of the wizard, continue below.

---

## Step 1: Set Up Your Tailscale Tailnet

Redstart deliberately binds `redstart-server` to `127.0.0.1` (loopback only) and relies on **Tailscale Serve** for automatic Let's Encrypt TLS certificates and tailnet-only identity access.

### 1.1 Install Tailscale on your workstation and phone

- **Linux:**
  ```bash
  curl -fsSL https://tailscale.com/install.sh | sh
  sudo tailscale up
  ```
  *(Optional but handy on Linux so you can run `tailscale serve` without `sudo`:)*
  ```bash
  sudo tailscale set --operator="$USER"
  ```
- **macOS:** Install from [tailscale.com/download/mac](https://tailscale.com/download/mac) (Standalone or App Store) and sign in.
- **Windows:** Install from [tailscale.com/download/windows](https://tailscale.com/download/windows) (or `winget install Tailscale.Tailscale`) and sign in.
- **Android:** Install **Tailscale** from Google Play, sign in to the **same** Tailscale account, and toggle the VPN connection **On**.

Verify your workstation is connected and note its MagicDNS hostname:

```bash
tailscale status --self
```

You should see a hostname like `my-workstation.tail12345.ts.net`.

### 1.2 Enable MagicDNS and HTTPS Certificates in Tailscale Admin

Tailscale Serve requires HTTPS certificates to be enabled once for your tailnet:

1. Open the [Tailscale Admin Console → DNS](https://login.tailscale.com/admin/dns).
2. Under **MagicDNS**, ensure **Enable MagicDNS** is turned **On**.
3. Scroll down to **HTTPS Certificates** and click **Enable HTTPS**.

That's a one-time tailnet toggle—Tailscale will now automatically provision and renew valid TLS certs for `https://<your-host>.<your-tailnet>.ts.net`.

---

## Step 2: Manual Installation of Rust & `redstart-server`

### 2.1 Install Rust (if you don't have it yet)

- **Linux / macOS:**
  ```bash
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
  source "$HOME/.cargo/env"
  ```
- **Windows (PowerShell):**
  ```powershell
  winget install Rustlang.Rustup
  ```
  *(Restart your terminal afterwards so `cargo` is on `PATH`.)*

### 2.2 Install `redstart-server`

Install directly from GitHub:

```bash
cargo install --git https://github.com/bradwestness/redstart redstart-server --force
```

Or install from a local clone:

```bash
git clone https://github.com/bradwestness/redstart.git
cd redstart
cargo install --path crates/redstart-server --locked --force
```

Make sure `~/.cargo/bin` (or `%USERPROFILE%\.cargo\bin` on Windows) is in your `PATH`, then verify:

```bash
redstart-server --help
```

### 2.3 Verify your ACP agent CLI is discovered

`redstart-server` automatically scans your `PATH` (plus standard user, Homebrew, and npm directories) for installed ACP coding agents. Check what it sees on your host:

```bash
redstart-server discover
```

You can also run an end-to-end handshake check (and optional live prompt test) against every discovered agent:

```bash
redstart-server probe
# Include a tiny live test prompt ("Reply with the single word OK."):
redstart-server probe --prompt
```

---

## Step 3: Start `redstart-server` & Expose It via Tailscale Serve

### 3.1 Test interactively first

Start `redstart-server` bound to localhost (defaults to `127.0.0.1:9123` and auto-discovers all installed ACP CLIs on `PATH`):

```bash
redstart-server --bind 127.0.0.1:9123 --cwd ~/source/repos
```

*(Prefer guided setup? Run `redstart-server setup` — or `./scripts/setup-server.sh` on Linux/macOS / `.\scripts\setup-server.ps1` on Windows — to auto-generate a 256-bit `REDSTART_TOKEN`, configure Tailscale Serve, register a persistent `systemd` / `launchd` / Task Scheduler service, and print your QR code.)*

Check that it's healthy locally:

```bash
curl http://127.0.0.1:9123/healthz
```

### 3.2 Expose privately over Tailscale Serve

In a second terminal, proxy your local server over private Tailscale HTTPS:

```bash
tailscale serve --bg --https=8444 http://127.0.0.1:9123
```

> **Why port `8444`?** Serving on a dedicated HTTPS port avoids conflicts with any existing root-scoped web apps or PWA Service Workers you may already run on port `443`. If you prefer port `443` under a sub-path, you can instead run:
> ```bash
> tailscale serve --bg --set-path /acp http://127.0.0.1:9123
> ```

Confirm your Serve config is active:

```bash
tailscale serve status
```

You should see `https://<your-host>.<your-tailnet>.ts.net:8444` proxying to `http://127.0.0.1:9123`.

---

## Step 4: Run `redstart-server` Persistently in the Background

So your coding sessions stay alive across reboots and disconnects, run `redstart-server` as a background service.

### Linux (`systemd --user`)

Copy the included unit file [`deploy/redstart-server.service`](https://github.com/bradwestness/redstart/blob/main/deploy/redstart-server.service) to `~/.config/systemd/user/`:

```bash
mkdir -p ~/.config/systemd/user
cp deploy/redstart-server.service ~/.config/systemd/user/redstart-server.service
```

Edit `~/.config/systemd/user/redstart-server.service` if you want to change your default `--cwd`, `--command`, or add `--token` / `REDSTART_TOKEN`:

```ini
[Unit]
Description=Redstart ACP host server and Web UI

[Service]
Type=simple
WorkingDirectory=%h
Environment=RUST_LOG=info
EnvironmentFile=-%h/.config/redstart/server.env
ExecStart="%h/.cargo/bin/redstart-server" --bind 127.0.0.1:9123
Restart=always
RestartSec=3

[Install]
WantedBy=default.target
```

Enable, start, and allow the user service to stay running when you're logged out:

```bash
systemctl --user daemon-reload
systemctl --user enable --now redstart-server.service
loginctl enable-linger "$USER"
```

Check status and logs anytime:

```bash
systemctl --user status redstart-server.service
journalctl --user -u redstart-server.service -f
```

> **Note:** `tailscale serve --bg ...` persists its proxy configuration automatically across reboots—you don't need a separate service for it.

### macOS (`launchd`) & Windows (Task Scheduler)

`redstart-server setup` automatically installs and starts the native background service on all three platforms:

- **macOS:** Writes an owner-only `~/Library/LaunchAgents/cc.westness.redstart.plist` (`KeepAlive`, loading secrets from `0600` `~/.config/redstart/server.env` via `--env-file`) and loads it with `launchctl bootstrap`.
- **Windows:** Registers a user-scoped Task Scheduler logon task (`RedstartServer`, no Administrator rights required, no 72-hour timeout, allowed on battery) launching `redstart-server.exe --env-file %APPDATA%\redstart\server.env` invisibly.

---

## Step 5: Open the Web UI & Pair Your Mobile App

### Open the built-in Web UI

From any browser on your Tailnet (laptop, tablet, or phone), visit:

```text
https://<your-host>.<your-tailnet>.ts.net:8444/
```

*(Or `http://127.0.0.1:9123/` directly on the workstation.)*

On first visit, the Web UI shows a **Pair Mobile App** QR modal—you can scan it right away or click **Continue to Web UI** to jump straight into chat, the workspace file/git inspector, scheduled tasks, and drag-and-drop attachments.

### Pair the mobile app (iOS or Android)

1. Make sure **Tailscale** is connected on your phone or tablet.
2. Print a QR code in your terminal (automatically reads your saved `server.env` token, workspace, and Tailscale URL):
   ```bash
   redstart-server pair
   ```
   *(Or open **Preferences → Pair QR** in the Web UI / visit `https://<your-host>.<your-tailnet>.ts.net:8444/pair`.)*
3. In the Redstart app (or with the system iOS Camera app), tap **Scan QR** to import your `wss://` URL, default working directory, and optional bearer token in one tap.

---

## Step 6: Build and Install the Android App (Optional)

If you want the native Android Jetpack Compose app (Push-to-Talk, streaming TTS, ML Kit document scanner, notifications, and home-screen widget):

1. Run the one-time user-space Android toolchain bootstrap script:
   ```bash
   ./scripts/setup-android-dev.sh
   ```
2. Cross-compile `redstart-core`, generate Kotlin UniFFI bindings, build the debug APK, and install it to an ADB-connected device or emulator:
   ```bash
   ./scripts/dev-android.sh
   ```

---

## Troubleshooting

- **`tailscale serve` says HTTPS is not enabled:** Open [login.tailscale.com/admin/dns](https://login.tailscale.com/admin/dns) and turn on **MagicDNS** and **HTTPS Certificates**, then re-run `tailscale serve --bg --https=8444 http://127.0.0.1:9123`.
- **Permission denied running `tailscale serve` on Linux:** Run `sudo tailscale set --operator="$USER"` once (or prefix `tailscale serve` with `sudo`).
- **Phone can't reach `*.ts.net`:** Confirm the Tailscale VPN toggle is active on your phone and both devices appear under the same tailnet in `tailscale status`.
- **Server doesn't see my ACP CLI under `systemd`:** `systemd --user` starts with a minimal `PATH`. Either pass an absolute path to `--command` (e.g. `%h/.local/bin/agy`) or add `Environment=PATH=%h/.local/bin:%h/.cargo/bin:/usr/local/bin:/usr/bin` to your service file.
- **Want an extra auth layer in addition to Tailscale?** Pass `--token <secret>` (or `Environment=REDSTART_TOKEN=<secret>` in your systemd unit). The QR pairing flow embeds the token automatically for your phone.
