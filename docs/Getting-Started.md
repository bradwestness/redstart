# Getting Started

## Prerequisites

- **Rust & Cargo (1.85+):** Required to install `redstart-server` from source.
  - **Linux / macOS:**
    ```bash
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
    ```
  - **Windows (PowerShell):**
    ```powershell
    winget install Rustlang.Rustup
    ```
    *(Or download the installer from [rustup.rs](https://rustup.rs/) and restart your terminal.)*
- **Tailscale:** Installed and signed in on both your workstation and your Android phone ([tailscale.com/download](https://tailscale.com/download)).
- **At least one ACP-capable coding agent CLI:** `redstart-server` automatically discovers installed CLIs across Linux, macOS, and Windows—including `agy`, `qwen`, `claude-code-acp`, `codex-acp`, `gemini`, `opencode`, and `goose`.

## 1. Install `redstart-server` on your workstation

```bash
cargo install --git https://github.com/bradwestness/redstart redstart-server
```

Or from a local clone:

```bash
git clone https://github.com/bradwestness/redstart.git
cd redstart
cargo install --path crates/redstart-server
```

## 2. Run the server and expose it over Tailscale Serve

Start the server bound to localhost (defaults to `127.0.0.1:9123` supervising `agy acp`):

```bash
redstart-server --cwd ~/source/repos
```

Expose it privately on your Tailnet with automatic Tailscale TLS:

```bash
tailscale serve --bg --https=8444 http://127.0.0.1:9123
```

> **Tip:** Serving on a dedicated HTTPS port (like `:8444`) avoids conflicts with any existing root-scoped PWA Service Workers you may already run on port `:443`.

### Persistent `systemd --user` service

Copy `deploy/redstart-server.service` to `~/.config/systemd/user/redstart-server.service`, adjust your workspace directory if needed, and enable it:

```bash
mkdir -p ~/.config/systemd/user
cp deploy/redstart-server.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now redstart-server.service
loginctl enable-linger "$USER"
```

## 3. Pair the Android app

Print a QR code directly in your terminal:

```bash
redstart-server pair --cwd ~/source/repos
```

Or open `https://<your-host>.<your-tailnet>.ts.net:8444/pair` in a browser on your workstation and scan the branded QR code from the Redstart Android app (**Scan QR**).

## 4. Build and install the Android app

Run the one-time user-space Android toolchain bootstrap script:

```bash
./scripts/setup-android-dev.sh
```

Then build the Rust UniFFI `.so` libraries, generate Kotlin bindings, build the debug APK, and install it to a connected device or emulator:

```bash
./scripts/dev-android.sh
```
