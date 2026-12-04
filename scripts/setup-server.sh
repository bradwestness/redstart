#!/usr/bin/env bash
# Interactive Redstart server bootstrap script for Linux and macOS (user-level, no sudo required).
# Works both inside a local git clone AND standalone via:
#   curl -fsSL https://raw.githubusercontent.com/bradwestness/redstart/main/scripts/setup-server.sh | bash
#
# - Offers to install Rust into user space via rustup.rs if `cargo` is not installed
# - Builds & installs `redstart-server` into ~/.cargo/bin (from this clone if present, or directly
#   via `cargo install --git ...` with zero leftover clone on disk)
# - Runs `redstart-server setup` (agent discovery, 256-bit token, Tailscale HTTPS,
#   user-level systemd/launchd background service, and QR pairing)
set -euo pipefail

main() {
  local REPO_URL="${REDSTART_REPO_URL:-https://github.com/bradwestness/redstart.git}"
  local REPO_BRANCH="${REDSTART_REPO_BRANCH:-main}"
  local REBUILD=0
  local NON_INTERACTIVE=0
  local SHOW_HELP=0
  local PASS_ARGS=()

  usage() {
    cat <<'EOF'
Usage:
  curl -fsSL https://raw.githubusercontent.com/bradwestness/redstart/main/scripts/setup-server.sh | bash
  ./scripts/setup-server.sh [OPTIONS] [SETUP_ARGS...]

Installs everything at the user level (~/.cargo, ~/.config/redstart, systemd --user /
~/Library/LaunchAgents) — no sudo or root privileges required. When run outside a
Redstart git clone, installs directly from GitHub via `cargo install --git` and leaves
no temporary repository checkout behind.

Bootstrap options:
  --rebuild           Force rebuilding and reinstalling `redstart-server`
  --repo <URL>        Git repository URL for standalone installs (default: bradwestness/redstart)
  --branch <NAME>     Git branch/ref for standalone installs (default: main)
  --non-interactive   Accept recommended defaults without interactive prompts
  -h, --help          Show this help message

Any additional flags (e.g. --port, --https-port, --cwd, --no-tailscale, --no-service,
--tailscale-mode, --rotate-token, --no-auth, --print-token) are forwarded to
`redstart-server setup`.
EOF
  }

  while [[ $# -gt 0 ]]; do
    case "$1" in
      -h|--help)
        SHOW_HELP=1
        shift
        ;;
      --rebuild)
        REBUILD=1
        shift
        ;;
      --repo)
        if [[ $# -lt 2 ]]; then
          echo "Error: --repo requires a URL argument." >&2
          exit 1
        fi
        REPO_URL="$2"
        shift 2
        ;;
      --branch)
        if [[ $# -lt 2 ]]; then
          echo "Error: --branch requires a branch/ref argument." >&2
          exit 1
        fi
        REPO_BRANCH="$2"
        shift 2
        ;;
      --non-interactive)
        NON_INTERACTIVE=1
        PASS_ARGS+=("$1")
        shift
        ;;
      *)
        PASS_ARGS+=("$1")
        shift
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

  # Detect whether we are executing from inside a local Redstart repo checkout.
  local ROOT_DIR=""
  local SCRIPT_SRC="${BASH_SOURCE[0]:-}"
  if [[ -n "${SCRIPT_SRC}" && -f "${SCRIPT_SRC}" ]]; then
    local CANDIDATE_ROOT
    CANDIDATE_ROOT="$(CDPATH='' cd -- "$(dirname -- "${SCRIPT_SRC}")/.." && pwd)"
    if [[ -f "${CANDIDATE_ROOT}/crates/redstart-server/Cargo.toml" ]]; then
      ROOT_DIR="${CANDIDATE_ROOT}"
    fi
  fi
  if [[ -z "${ROOT_DIR}" && -f "./crates/redstart-server/Cargo.toml" ]]; then
    ROOT_DIR="$(pwd)"
  fi

  export CARGO_HOME="${CARGO_HOME:-${HOME}/.cargo}"
  export RUSTUP_HOME="${RUSTUP_HOME:-${HOME}/.rustup}"
  local CARGO_BIN="${CARGO_HOME}/bin"
  local CARGO_ENV="${CARGO_HOME}/env"

  source_cargo_env() {
    if [[ -f "${CARGO_ENV}" ]]; then
      set +u
      # shellcheck disable=SC1090
      source "${CARGO_ENV}"
      set -u
    fi
    export PATH="${CARGO_BIN}:${PATH:-}"
  }

  prompt_yes_no() {
    local prompt_text="$1"
    local ans=""
    if [[ -t 0 ]]; then
      read -r -p "${prompt_text}" ans || ans=""
    elif [[ -r /dev/tty ]]; then
      read -r -p "${prompt_text}" ans </dev/tty || ans=""
    else
      ans="Y"
    fi
    case "${ans:-Y}" in
      [Nn]*) return 1 ;;
      *) return 0 ;;
    esac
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
      if ! prompt_yes_no "Install Rust (user-level into ${CARGO_HOME}, no sudo) via https://rustup.rs now? [Y/n]: "; then
        echo "Please install Rust (https://rustup.rs) and re-run this script."
        exit 1
      fi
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
    if [[ -z "${ROOT_DIR}" ]]; then
      return 0
    fi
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
        if prompt_yes_no "Launch Xcode Command Line Tools installer now? [Y/n]: "; then
          xcode-select --install || true
        fi
      fi
      echo "Finish installing Xcode Command Line Tools, then re-run this script."
      exit 1
    fi
    if [[ -n "${ROOT_DIR}" ]]; then
      echo "Building and installing redstart-server from local checkout (${ROOT_DIR}) into ${CARGO_BIN}..."
      cargo install --root "${CARGO_HOME}" --path "${ROOT_DIR}/crates/redstart-server" --locked --force
    else
      echo "Building and installing redstart-server from ${REPO_URL} (${REPO_BRANCH}) into ${CARGO_BIN}..."
      echo "(Cargo manages a temporary build checkout automatically — no local repo clone will be left behind.)"
      cargo install --root "${CARGO_HOME}" --git "${REPO_URL}" --branch "${REPO_BRANCH}" --locked --force redstart-server
    fi
    source_cargo_env
  fi

  local SERVER_BIN
  SERVER_BIN="$(resolve_server_bin)"
  if [[ -z "${SERVER_BIN}" ]]; then
    echo "Error: redstart-server was not found on PATH after installation." >&2
    exit 1
  fi

  # When piped via `curl ... | bash`, reattach stdin to /dev/tty so interactive setup prompts work.
  if [[ "$NON_INTERACTIVE" -eq 0 && ! -t 0 && -r /dev/tty ]]; then
    if [[ ${#PASS_ARGS[@]} -gt 0 ]]; then
      exec "${SERVER_BIN}" setup "${PASS_ARGS[@]}" </dev/tty
    else
      exec "${SERVER_BIN}" setup </dev/tty
    fi
  else
    if [[ ${#PASS_ARGS[@]} -gt 0 ]]; then
      exec "${SERVER_BIN}" setup "${PASS_ARGS[@]}"
    else
      exec "${SERVER_BIN}" setup
    fi
  fi
}

main "$@"
