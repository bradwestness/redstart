#!/usr/bin/env bash
# Interactive Redstart server bootstrap script for Linux and macOS (user-level, no sudo required).
# - Offers to install Rust into user space via rustup.rs if `cargo` is not installed
# - Builds & installs `redstart-server` into ~/.cargo/bin if missing, outdated, or with `--rebuild`
# - Runs `redstart-server setup` (agent discovery, 256-bit token, Tailscale HTTPS,
#   user-level systemd/launchd background service, and QR pairing)
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: ./scripts/setup-server.sh [OPTIONS] [SETUP_ARGS...]

Installs everything at the user level (~/.cargo, ~/.config/redstart, systemd --user /
~/Library/LaunchAgents) — no sudo or root privileges required.

Bootstrap options:
  --rebuild           Force rebuilding and reinstalling `redstart-server` from this repo
  --non-interactive   Accept recommended defaults without interactive prompts
  -h, --help          Show this help message

Any additional flags (e.g. --port, --https-port, --cwd, --no-tailscale, --no-service,
--tailscale-mode, --rotate-token, --no-auth, --print-token) are forwarded to
`redstart-server setup`.
EOF
}

REBUILD=0
NON_INTERACTIVE=0
SHOW_HELP=0
PASS_ARGS=()
for arg in "$@"; do
  case "$arg" in
    -h|--help)
      SHOW_HELP=1
      ;;
    --rebuild)
      REBUILD=1
      ;;
    --non-interactive)
      NON_INTERACTIVE=1
      PASS_ARGS+=("$arg")
      ;;
    *)
      PASS_ARGS+=("$arg")
      ;;
  esac
done

if [[ "$SHOW_HELP" -eq 1 ]]; then
  usage
  exit 0
fi

if [[ "${EUID:-$(id -u)}" -eq 0 ]]; then
  echo "Note: Redstart installs at the user level and does not need sudo/root." >&2
  echo "Re-run as your normal user (without sudo) so user services and ~/.cargo stay user-owned." >&2
  exit 1
fi

ROOT_DIR="$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
export CARGO_HOME="${CARGO_HOME:-${HOME}/.cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-${HOME}/.rustup}"
CARGO_BIN="${CARGO_HOME}/bin"
CARGO_ENV="${CARGO_HOME}/env"

source_cargo_env() {
  if [[ -f "${CARGO_ENV}" ]]; then
    set +u
    # shellcheck disable=SC1090
    source "${CARGO_ENV}"
    set -u
  fi
  export PATH="${CARGO_BIN}:${PATH:-}"
}

if [[ "$(uname -s)" == "Darwin" ]]; then
  for brew_bin in /opt/homebrew/bin /usr/local/bin; do
    if [[ -d "$brew_bin" ]] && [[ ":${PATH:-}:" != *":${brew_bin}:"* ]]; then
      export PATH="${brew_bin}:${PATH:-}"
    fi
  done
fi
source_cargo_env

ensure_rust() {
  if command -v cargo >/dev/null 2>&1; then
    return 0
  fi
  echo "Rust toolchain (cargo) was not found on PATH."
  if [[ "$NON_INTERACTIVE" -eq 0 ]]; then
    local ans=""
    read -r -p "Install Rust (user-level into ${CARGO_HOME}, no sudo) via https://rustup.rs now? [Y/n]: " ans || ans=""
    case "${ans:-Y}" in
      [Nn]*)
        echo "Please install Rust (https://rustup.rs) and re-run this script."
        exit 1
        ;;
    esac
  fi
  local tmp_installer=""
  tmp_installer="$(mktemp "${TMPDIR:-/tmp}/rustup-init.XXXXXX.sh")"
  trap 'rm -f -- "${tmp_installer:-}"' EXIT
  if command -v curl >/dev/null 2>&1; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs -o "${tmp_installer}"
  elif command -v wget >/dev/null 2>&1; then
    wget --https-only --secure-protocol=TLSv1_2 -qO "${tmp_installer}" https://sh.rustup.rs
  else
    echo "Error: curl or wget is required to install rustup." >&2
    exit 1
  fi
  sh "${tmp_installer}" -y
  rm -f -- "${tmp_installer}"
  trap - EXIT
  source_cargo_env
}

workspace_version() {
  awk -F'"' '/^version = "/ { print $2; exit }' "${ROOT_DIR}/Cargo.toml" 2>/dev/null || true
}

resolve_server_bin() {
  if [[ -x "${CARGO_BIN}/redstart-server" ]]; then
    printf '%s\n' "${CARGO_BIN}/redstart-server"
    return 0
  fi
  command -v redstart-server 2>/dev/null || true
}

needs_build() {
  if [[ "$REBUILD" -eq 1 ]]; then
    return 0
  fi
  local bin
  bin="$(resolve_server_bin)"
  if [[ -z "$bin" ]]; then
    return 0
  fi
  if ! "$bin" setup --help >/dev/null 2>&1; then
    echo "Installed redstart-server at ${bin} predates the setup wizard; rebuilding..."
    return 0
  fi
  local repo_ver installed_ver
  repo_ver="$(workspace_version)"
  installed_ver="$("$bin" --version 2>/dev/null | awk '{ print $2 }' || true)"
  if [[ -n "$repo_ver" && -n "$installed_ver" && "$repo_ver" != "$installed_ver" ]]; then
    echo "Installed redstart-server (${installed_ver}) differs from repo (${repo_ver}); rebuilding..."
    return 0
  fi
  return 1
}

if needs_build; then
  ensure_rust
  if [[ "$(uname -s)" == "Darwin" ]] && ! xcode-select -p >/dev/null 2>&1; then
    echo "macOS requires Xcode Command Line Tools to compile Rust crates."
    if [[ "$NON_INTERACTIVE" -eq 0 ]]; then
      ans=""
      read -r -p "Launch Xcode Command Line Tools installer now? [Y/n]: " ans || ans=""
      case "${ans:-Y}" in
        [Nn]*) ;;
        *) xcode-select --install || true ;;
      esac
    fi
    echo "Finish installing Xcode Command Line Tools, then re-run this script."
    exit 1
  fi
  echo "Building and installing redstart-server (user-level into ${CARGO_BIN})..."
  cargo install --root "${CARGO_HOME}" --path "${ROOT_DIR}/crates/redstart-server" --locked --force
  source_cargo_env
fi

SERVER_BIN="$(resolve_server_bin)"
if [[ -z "${SERVER_BIN}" ]]; then
  echo "Error: redstart-server was not found on PATH after installation." >&2
  exit 1
fi

if [[ ${#PASS_ARGS[@]} -gt 0 ]]; then
  exec "${SERVER_BIN}" setup "${PASS_ARGS[@]}"
else
  exec "${SERVER_BIN}" setup
fi
