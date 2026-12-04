#!/usr/bin/env bash
# Interactive Redstart server bootstrap script for Linux and macOS.
# - Offers to install Rust via rustup.rs if `cargo` is not installed
# - Builds & installs `redstart-server` if missing (or when `--rebuild` is passed)
# - Runs `redstart-server setup` (agent discovery, 256-bit token, Tailscale HTTPS,
#   systemd/launchd background service, and QR pairing)
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CARGO_BIN="${HOME}/.cargo/bin"
[[ -f "${HOME}/.cargo/env" ]] && source "${HOME}/.cargo/env"
export PATH="${CARGO_BIN}:${PATH}"

REBUILD=0
NON_INTERACTIVE=0
PASS_ARGS=()
for arg in "$@"; do
  case "$arg" in
    --rebuild) REBUILD=1 ;;
    --non-interactive)
      NON_INTERACTIVE=1
      PASS_ARGS+=("$arg")
      ;;
    *) PASS_ARGS+=("$arg") ;;
  esac
done

ensure_rust() {
  if command -v cargo >/dev/null 2>&1; then
    return 0
  fi
  echo "Rust toolchain (cargo) was not found on PATH."
  if [[ "$NON_INTERACTIVE" -eq 0 ]]; then
    read -r -p "Install Rust via https://rustup.rs now? [Y/n]: " ans
    case "${ans:-Y}" in
      [Nn]*)
        echo "Please install Rust (https://rustup.rs) and re-run this script."
        exit 1
        ;;
    esac
  fi
  if ! command -v curl >/dev/null 2>&1; then
    echo "Error: curl is required to install rustup. Please install curl first." >&2
    exit 1
  fi
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
  # shellcheck disable=SC1091
  [[ -f "${HOME}/.cargo/env" ]] && source "${HOME}/.cargo/env"
  export PATH="${CARGO_BIN}:${PATH}"
}

if [[ "$REBUILD" -eq 1 ]] || ! command -v redstart-server >/dev/null 2>&1; then
  ensure_rust
  if [[ "$(uname -s)" == "Darwin" ]] && ! xcode-select -p >/dev/null 2>&1; then
    echo "Tip: macOS requires Xcode Command Line Tools to compile Rust crates."
    echo "Run: xcode-select --install"
  fi
  echo "Building and installing redstart-server from ${ROOT_DIR}/crates/redstart-server..."
  cargo install --path "${ROOT_DIR}/crates/redstart-server" --force
fi

exec redstart-server setup "${PASS_ARGS[@]}"
