#!/usr/bin/env bash
# Interactive Redstart server bootstrap script.
# Builds/installs `redstart-server` if missing, then launches `redstart-server setup`.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${HOME}/.cargo/bin/redstart-server"

if ! command -v redstart-server >/dev/null 2>&1 && [[ ! -x "$BIN" ]]; then
  echo "Installing redstart-server from source..."
  cargo install --path "$ROOT_DIR/crates/redstart-server"
fi

if command -v redstart-server >/dev/null 2>&1; then
  exec redstart-server setup "$@"
else
  exec "$BIN" setup "$@"
fi
