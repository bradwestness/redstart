#!/usr/bin/env bash
# Interactive Redstart server bootstrap script for Linux and macOS.
# - Offers to install Rust via rustup.rs if `cargo` is not installed
# - Builds & installs `redstart-server` if missing, outdated, or when `--rebuild` is passed
# - Runs `redstart-server setup` (agent discovery, 256-bit token, Tailscale HTTPS,
#   systemd/launchd background service, and QR pairing)
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: ./scripts/setup-server.sh [OPTIONS] [SETUP_ARGS...]

Bootstrap options:
  --rebuild           Force rebuilding and reinstalling `redstart-server` from this repo
  --non-interactive   Accept recommended defaults without interactive prompts
  -h, --help          Show this help message (or pass after building to see setup flags)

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

ROOT_DIR="$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
CARGO_HOME_DIR="${CARGO_HOME:-${HOME}/.cargo}"
CARGO_BIN="${CARGO_HOME_DIR}/bin"
CARGO_ENV="${CARGO_HOME_DIR}/env"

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
    read -r -p "Install Rust via https://rustup.rs now? [Y/n]: " ans || ans=""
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
  local tmp_installer=""
  tmp_installer="$(mktemp "${TMPDIR:-/tmp}/rustup-init.XXXXXX.sh")"
  trap 'rm -f -- "${tmp_installer:-}"' EXIT
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs -o "${tmp_installer}"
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
  echo "Building and installing redstart-server from ${ROOT_DIR}/crates/redstart-server..."
  cargo install --path "${ROOT_DIR}/crates/redstart-server" --locked --force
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
