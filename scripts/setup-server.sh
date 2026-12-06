#!/usr/bin/env bash
# Interactive Redstart server bootstrap script for Linux and macOS (user-level, no sudo required).
# Works both standalone AND inside a local git clone:
#   curl -fsSL https://raw.githubusercontent.com/bradwestness/redstart/main/scripts/setup-server.sh | bash
#
# - By default on standalone installs, downloads the latest tagged prebuilt `redstart-server`
#   binary from GitHub Releases, verifies SHA-256 against `SHA256SUMS.txt`, and installs into
#   ~/.local/bin (zero Rust toolchain required).
# - Inside a local git checkout (or with --from-source / --branch / --repo), builds & installs
#   into ~/.cargo/bin via Cargo (offering user-level rustup.rs if cargo is missing).
# - Runs `redstart-server setup` (agent discovery, 256-bit token, Tailscale HTTPS,
#   user-level systemd/launchd background service, and QR pairing).
set -euo pipefail

main() {
  local REPO_URL="${REDSTART_REPO_URL:-https://github.com/bradwestness/redstart.git}"
  local REPO_BRANCH="${REDSTART_REPO_BRANCH:-main}"
  local RELEASE_REPO="${REDSTART_RELEASE_REPO:-bradwestness/redstart}"
  local INSTALL_DIR="${REDSTART_INSTALL_DIR:-${XDG_BIN_HOME:-${HOME}/.local/bin}}"
  local TARGET_VERSION=""
  local CHANNEL="stable"
  local CHANNEL_EXPLICIT=0
  local FROM_SOURCE=0
  local EXPLICIT_GIT_SOURCE=0
  local REBUILD=0
  local NON_INTERACTIVE=0
  local SHOW_HELP=0
  local PASS_ARGS=()

  usage() {
    cat <<'EOF'
Usage:
  curl -fsSL https://raw.githubusercontent.com/bradwestness/redstart/main/scripts/setup-server.sh | bash
  ./scripts/setup-server.sh [OPTIONS] [SETUP_ARGS...]

Installs everything at the user level (~/.local/bin or ~/.cargo/bin, ~/.config/redstart,
systemd --user / ~/Library/LaunchAgents) — no sudo or root privileges required.

By default when run standalone, downloads the latest tagged GitHub Release binary and
verifies its SHA-256 checksum (no Rust toolchain required). Inside a local git clone, or
when --from-source / --branch / --repo is passed, builds from source via Cargo.

Bootstrap options:
  --version <TAG>     Install a specific tagged release (e.g. v0.2.0 or v0.2.0-beta.1)
  --channel <NAME>    Release channel for prebuilt installs: stable (default) or beta
  --install-dir <DIR> Install directory for prebuilt binary (default: ~/.local/bin)
  --from-source       Compile from source via Cargo instead of downloading a prebuilt binary
  --rebuild           Force reinstalling/rebuilding `redstart-server` even if already installed
  --repo <URL>        Git repository URL for source installs (default: bradwestness/redstart)
  --branch <NAME>     Git branch/ref for source installs (default: main)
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
      --version)
        if [[ $# -lt 2 ]]; then
          echo "Error: --version requires a release tag (e.g. v0.2.0)." >&2
          exit 1
        fi
        TARGET_VERSION="$2"
        shift 2
        ;;
      --channel)
        if [[ $# -lt 2 ]]; then
          echo "Error: --channel requires 'stable' or 'beta'." >&2
          exit 1
        fi
        case "$2" in
          stable|beta)
            CHANNEL="$2"
            CHANNEL_EXPLICIT=1
            ;;
          *)
            echo "Error: --channel must be 'stable' or 'beta' (got '$2')." >&2
            exit 1
            ;;
        esac
        shift 2
        ;;
      --install-dir)
        if [[ $# -lt 2 ]]; then
          echo "Error: --install-dir requires a directory path." >&2
          exit 1
        fi
        INSTALL_DIR="$2"
        shift 2
        ;;
      --from-source)
        FROM_SOURCE=1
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
        EXPLICIT_GIT_SOURCE=1
        shift 2
        ;;
      --branch)
        if [[ $# -lt 2 ]]; then
          echo "Error: --branch requires a branch/ref argument." >&2
          exit 1
        fi
        REPO_BRANCH="$2"
        EXPLICIT_GIT_SOURCE=1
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
    echo "Re-run as your normal user (without sudo) so user services and binaries stay user-owned." >&2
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

  source_paths() {
    if [[ -f "${CARGO_ENV}" ]]; then
      set +u
      # shellcheck disable=SC1090
      source "${CARGO_ENV}"
      set -u
    fi
    if [[ ":${PATH:-}:" != *":${CARGO_BIN}:"* ]]; then
      export PATH="${CARGO_BIN}:${PATH:-}"
    fi
    if [[ ":${PATH:-}:" != *":${INSTALL_DIR}:"* ]]; then
      export PATH="${INSTALL_DIR}:${PATH:-}"
    fi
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
  source_paths

  is_valid_release_repo() {
    local repo="$1"
    [[ "${repo}" =~ ^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$ ]] || return 1
    local owner="${repo%%/*}"
    local name="${repo#*/}"
    [[ "${owner}" != "." && "${owner}" != ".." && "${owner}" != *".."* ]] || return 1
    [[ "${name}" != "." && "${name}" != ".." && "${name}" != *".."* ]] || return 1
    return 0
  }

  is_valid_release_tag() {
    local tag="$1"
    [[ -n "${tag}" && ${#tag} -le 128 ]] || return 1
    [[ "${tag}" =~ ^[A-Za-z0-9._+-]+$ ]] || return 1
    [[ "${tag}" != "." && "${tag}" != ".." && "${tag}" != *".."* ]] || return 1
    return 0
  }

  is_allowed_download_url() {
    local url="$1"
    [[ -n "${url}" ]] || return 1
    [[ "${url}" != *[[:space:]]* && "${url}" != *$'\r'* && "${url}" != *$'\n'* ]] || return 1
    [[ "${url}" != *"/../"* && "${url}" != *"/.." ]] || return 1
    case "$url" in
      "https://github.com/${RELEASE_REPO}/releases/download/"*|https://objects.githubusercontent.com/*|https://release-assets.githubusercontent.com/*)
        return 0
        ;;
      *)
        return 1
        ;;
    esac
  }

  is_allowed_release_endpoint() {
    local url="$1"
    if is_allowed_download_url "${url}"; then
      return 0
    fi
    case "$url" in
      "https://api.github.com/repos/${RELEASE_REPO}/"*)
        [[ "${url}" != *[[:space:]]* && "${url}" != *"/../"* && "${url}" != *"/.." ]] && return 0
        ;;
    esac
    return 1
  }

  http_get_to_file() {
    local url="$1"
    local dest="$2"
    if ! is_allowed_release_endpoint "${url}"; then
      echo "Error: Refusing untrusted release URL: ${url}" >&2
      return 1
    fi
    if command -v curl >/dev/null 2>&1; then
      local eff_url=""
      eff_url="$(curl --proto '=https' --proto-redir '=https' --tlsv1.2 --max-redirs 5 --path-as-is -fsSL \
        -H "Accept: application/vnd.github+json" \
        -H "User-Agent: redstart-setup-script" \
        -w '%{url_effective}' -o "${dest}" -- "${url}")" || return 1
      if ! is_allowed_release_endpoint "${eff_url}"; then
        rm -f -- "${dest}"
        echo "Error: Refusing redirect to untrusted URL: ${eff_url}" >&2
        return 1
      fi
    elif command -v wget >/dev/null 2>&1; then
      wget --https-only --secure-protocol=TLSv1_2 --max-redirect=5 -qO "${dest}" \
        --header="Accept: application/vnd.github+json" \
        --header="User-Agent: redstart-setup-script" \
        -- "${url}" || return 1
    else
      echo "Error: curl or wget is required to download Redstart." >&2
      return 1
    fi
  }

  detect_target_triple() {
    local os arch
    os="$(uname -s)"
    arch="$(uname -m)"
    case "${os}:${arch}" in
      Linux:x86_64|Linux:amd64)   printf '%s\n' "x86_64-unknown-linux-musl" ;;
      Linux:aarch64|Linux:arm64)  printf '%s\n' "aarch64-unknown-linux-musl" ;;
      Darwin:arm64|Darwin:aarch64) printf '%s\n' "aarch64-apple-darwin" ;;
      Darwin:x86_64)              printf '%s\n' "x86_64-apple-darwin" ;;
      *)                          return 1 ;;
    esac
  }

  sha256_file() {
    local path="$1"
    if command -v sha256sum >/dev/null 2>&1; then
      sha256sum "$path" | awk '{ print tolower($1) }'
    elif command -v shasum >/dev/null 2>&1; then
      shasum -a 256 "$path" | awk '{ print tolower($1) }'
    elif command -v openssl >/dev/null 2>&1; then
      openssl dgst -sha256 "$path" | awk '{ print tolower($NF) }'
    else
      echo "Error: sha256sum, shasum, or openssl is required to verify checksums." >&2
      return 1
    fi
  }

  # Parses GitHub Releases JSON (object or array), sorts eligible matches by SemVer descending,
  # and prints 4 tab-separated fields:
  #   tag <TAB> archive_name <TAB> archive_url <TAB> sums_url
  parse_release_asset_json() {
    local json_file="$1"
    local target="$2"
    local allow_prerelease="$3"
    if command -v python3 >/dev/null 2>&1; then
      python3 - "$json_file" "$target" "$allow_prerelease" <<'PY'
import json, re, sys
from functools import cmp_to_key

path, target, allow_pre = sys.argv[1], sys.argv[2], sys.argv[3] == "1"
tag_re = re.compile(r"^[A-Za-z0-9._+-]{1,128}$")

def parse_semver(raw):
    s = raw.strip()
    if s.startswith("v"):
        s = s[1:]
    s = s.split("+", 1)[0]
    core, pre = (s.split("-", 1) + [""])[:2]
    parts = core.split(".")
    if len(parts) != 3 or not all(p.isdigit() for p in parts):
        return None
    pre_ids = [p for p in pre.split(".") if p] if pre else []
    return (int(parts[0]), int(parts[1]), int(parts[2]), pre_ids)

def cmp_semver(a, b):
    pa, pb = parse_semver(a), parse_semver(b)
    if pa is None and pb is None:
        return (a > b) - (a < b)
    if pa is None:
        return -1
    if pb is None:
        return 1
    if pa[:3] != pb[:3]:
        return (pa[:3] > pb[:3]) - (pa[:3] < pb[:3])
    if not pa[3] and not pb[3]:
        return 0
    if not pa[3]:
        return 1
    if not pb[3]:
        return -1
    for ia, ib in zip(pa[3], pb[3]):
        da, db = ia.isdigit(), ib.isdigit()
        if da and db:
            na, nb = int(ia), int(ib)
            if na != nb:
                return (na > nb) - (na < nb)
        elif da != db:
            return -1 if da else 1
        elif ia != ib:
            return (ia > ib) - (ia < ib)
    return (len(pa[3]) > len(pb[3])) - (len(pa[3]) < len(pb[3]))

with open(path, "r", encoding="utf-8") as f:
    data = json.load(f)
releases = data if isinstance(data, list) else [data]
candidates = []
for rel in releases:
    if not isinstance(rel, dict) or rel.get("draft"):
        continue
    if not allow_pre and rel.get("prerelease"):
        continue
    tag = rel.get("tag_name") or ""
    if not tag_re.match(tag) or tag in (".", "..") or ".." in tag:
        continue
    want_name = f"redstart-server-{tag}-{target}.tar.gz"
    archive_url = ""
    sums_url = ""
    for asset in rel.get("assets") or []:
        name = asset.get("name") or ""
        url = asset.get("browser_download_url") or ""
        if any(c in url for c in ("\t", "\r", "\n")):
            continue
        if name == want_name:
            archive_url = url
        elif name == "SHA256SUMS.txt":
            sums_url = url
    if archive_url and sums_url:
        candidates.append((tag, want_name, archive_url, sums_url))
if not candidates:
    sys.exit(1)
candidates.sort(key=cmp_to_key(lambda x, y: cmp_semver(x[0], y[0])), reverse=True)
tag, want_name, archive_url, sums_url = candidates[0]
print(f"{tag}\t{want_name}\t{archive_url}\t{sums_url}")
PY
      return $?
    elif command -v jq >/dev/null 2>&1; then
      local allow_pre_json="false"
      if [[ "$allow_prerelease" == "1" ]]; then
        allow_pre_json="true"
      fi
      jq -r --arg target "$target" --argjson allow_pre "$allow_pre_json" '
        def semver_key($t):
          ($t | sub("^v"; "") | split("+")[0]) as $s
          | ($s | split("-")) as $hp
          | ($hp[0] | split(".")) as $c
          | if ($c | length) == 3 and ($c | all(test("^[0-9]+$"))) then
              [
                1,
                ($c[0] | tonumber),
                ($c[1] | tonumber),
                ($c[2] | tonumber),
                (if ($hp | length) == 1 then 1 else 0 end),
                (if ($hp | length) > 1 then
                  (($hp[1:] | join("-")) | split(".") | map(if test("^[0-9]+$") then [0, tonumber] else [1, .] end))
                 else [] end)
              ]
            else [0, $t] end;
        (if type == "array" then . else [.] end)
        | map(select(
            (.draft | not)
            and ($allow_pre or (.prerelease | not))
            and ((.tag_name // "") | test("^[A-Za-z0-9._+-]{1,128}$"))
            and ((.tag_name // "") | contains("..") | not)
            and (.tag_name != ".")
          ))
        | map(. as $r | {
            tag: $r.tag_name,
            name: ("redstart-server-" + $r.tag_name + "-" + $target + ".tar.gz"),
            archive: (($r.assets // []) | map(select(.name == ("redstart-server-" + $r.tag_name + "-" + $target + ".tar.gz"))) | .[0].browser_download_url // ""),
            sums: (($r.assets // []) | map(select(.name == "SHA256SUMS.txt")) | .[0].browser_download_url // "")
          })
        | map(select(.archive != "" and .sums != "" and (.archive | test("[\t\r\n]") | not) and (.sums | test("[\t\r\n]") | not)))
        | sort_by(semver_key(.tag)) | reverse
        | .[0] // empty
        | "\(.tag)\t\(.name)\t\(.archive)\t\(.sums)"
      ' "$json_file"
      return 0
    fi
    return 1
  }

  install_prebuilt_binary() {
    if ! is_valid_release_repo "${RELEASE_REPO}"; then
      echo "Error: Invalid REDSTART_RELEASE_REPO '${RELEASE_REPO}' (expected owner/repo)." >&2
      return 1
    fi
    if [[ -n "${TARGET_VERSION}" ]] && ! is_valid_release_tag "${TARGET_VERSION}"; then
      echo "Error: Invalid --version tag '${TARGET_VERSION}'." >&2
      return 1
    fi

    local target
    if ! target="$(detect_target_triple)"; then
      echo "No prebuilt redstart-server binary is published for $(uname -s)/$(uname -m)." >&2
      return 2
    fi

    local tmpdir=""
    tmpdir="$(mktemp -d "${TMPDIR:-/tmp}/redstart-install.XXXXXX")" || {
      echo "Error: Could not create temporary directory for Redstart download." >&2
      return 1
    }
    _REDSTART_SETUP_TMPDIR="${tmpdir}"
    trap 'rm -rf -- "${_REDSTART_SETUP_TMPDIR:-}"' EXIT

    cleanup_prebuilt_tmp() {
      rm -rf -- "${tmpdir}"
      _REDSTART_SETUP_TMPDIR=""
      trap - EXIT
    }

    local api_base="https://api.github.com/repos/${RELEASE_REPO}"
    local release_line=""
    local json_file="${tmpdir}/release.json"

    if [[ -n "${TARGET_VERSION}" ]]; then
      local norm_tag="${TARGET_VERSION}"
      [[ "${norm_tag}" == v* ]] || norm_tag="v${norm_tag}"
      if ! is_valid_release_tag "${norm_tag}"; then
        echo "Error: Invalid release tag '${norm_tag}'." >&2
        cleanup_prebuilt_tmp
        return 1
      fi
      echo "Fetching GitHub Release ${norm_tag} for ${target}..."
      if ! http_get_to_file "${api_base}/releases/tags/${norm_tag}" "${json_file}"; then
        echo "Error: Could not fetch release tag '${norm_tag}' from ${RELEASE_REPO}." >&2
        cleanup_prebuilt_tmp
        return 1
      fi
      release_line="$(parse_release_asset_json "${json_file}" "${target}" "1" || true)"
      if [[ -z "${release_line}" ]]; then
        echo "Error: Release '${norm_tag}' does not contain a prebuilt asset for ${target} + SHA256SUMS.txt." >&2
        cleanup_prebuilt_tmp
        return 1
      fi
    else
      if [[ "${CHANNEL}" == "stable" ]]; then
        if http_get_to_file "${api_base}/releases?per_page=20" "${json_file}" 2>/dev/null; then
          release_line="$(parse_release_asset_json "${json_file}" "${target}" "0" || true)"
        fi
        if [[ -z "${release_line}" ]]; then
          if http_get_to_file "${api_base}/releases/latest" "${json_file}" 2>/dev/null; then
            release_line="$(parse_release_asset_json "${json_file}" "${target}" "0" || true)"
          fi
        fi
        if [[ -z "${release_line}" && "${CHANNEL_EXPLICIT}" -eq 0 ]]; then
          if http_get_to_file "${api_base}/releases?per_page=20" "${json_file}" 2>/dev/null; then
            release_line="$(parse_release_asset_json "${json_file}" "${target}" "1" || true)"
          fi
        fi
      else
        if http_get_to_file "${api_base}/releases?per_page=20" "${json_file}" 2>/dev/null; then
          release_line="$(parse_release_asset_json "${json_file}" "${target}" "1" || true)"
        fi
      fi
      if [[ -z "${release_line}" ]]; then
        echo "No tagged GitHub Release with prebuilt ${target} server binaries found for channel '${CHANNEL}'." >&2
        cleanup_prebuilt_tmp
        return 2
      fi
    fi

    local tag archive_name archive_url sums_url
    IFS=$'\t' read -r tag archive_name archive_url sums_url <<< "${release_line}"
    if ! is_valid_release_tag "${tag}" || [[ "${archive_name}" != "redstart-server-${tag}-${target}.tar.gz" ]]; then
      echo "Error: Refusing invalid release metadata from GitHub Releases." >&2
      cleanup_prebuilt_tmp
      return 1
    fi
    if ! is_allowed_download_url "${archive_url}" || ! is_allowed_download_url "${sums_url}"; then
      echo "Error: Refusing untrusted release asset download URL." >&2
      cleanup_prebuilt_tmp
      return 1
    fi

    echo "Downloading ${archive_name} (${tag}) and SHA256SUMS.txt..."
    local archive_path="${tmpdir}/release-archive.tar.gz"
    local sums_path="${tmpdir}/SHA256SUMS.txt"
    if ! http_get_to_file "${sums_url}" "${sums_path}"; then
      echo "Error: Failed downloading SHA256SUMS.txt." >&2
      cleanup_prebuilt_tmp
      return 1
    fi
    if ! http_get_to_file "${archive_url}" "${archive_path}"; then
      echo "Error: Failed downloading ${archive_name}." >&2
      cleanup_prebuilt_tmp
      return 1
    fi

    local expected_sha actual_sha
    expected_sha="$(awk -v fname="${archive_name}" '
      /^[[:space:]]*#/ || NF != 2 { next }
      {
        f = $2
        sub(/^\*/, "", f)
        sub(/^\.\//, "", f)
        if (f == fname) { print tolower($1); exit }
      }
    ' "${sums_path}")" || {
      echo "Error: Failed parsing SHA256SUMS.txt." >&2
      cleanup_prebuilt_tmp
      return 1
    }
    if [[ ! "${expected_sha}" =~ ^[0-9a-f]{64}$ ]]; then
      echo "Error: ${archive_name} was not found in SHA256SUMS.txt." >&2
      cleanup_prebuilt_tmp
      return 1
    fi
    if ! actual_sha="$(sha256_file "${archive_path}")"; then
      cleanup_prebuilt_tmp
      return 1
    fi
    if [[ "${actual_sha}" != "${expected_sha}" ]]; then
      echo "Error: SHA-256 mismatch for ${archive_name} (expected ${expected_sha}, got ${actual_sha})." >&2
      cleanup_prebuilt_tmp
      return 1
    fi
    echo "Verified SHA-256 checksum (${actual_sha:0:12}...)."

    local extract_dir="${tmpdir}/extract"
    if ! mkdir -p "${extract_dir}" || ! tar -xzf "${archive_path}" -C "${extract_dir}" redstart-server; then
      echo "Error: Failed extracting redstart-server from ${archive_name}." >&2
      cleanup_prebuilt_tmp
      return 1
    fi
    local staged="${extract_dir}/redstart-server"
    if [[ ! -f "${staged}" || -L "${staged}" ]] || ! chmod 0755 "${staged}"; then
      echo "Error: Extracted redstart-server binary is missing or invalid." >&2
      cleanup_prebuilt_tmp
      return 1
    fi
    local ver_out=""
    if ! ver_out="$("${staged}" --version 2>/dev/null)" || [[ "${ver_out}" != "redstart-server "* ]]; then
      echo "Error: Downloaded binary failed --version smoke test." >&2
      cleanup_prebuilt_tmp
      return 1
    fi

    local dest="${INSTALL_DIR}/redstart-server"
    local stage_dest="${INSTALL_DIR}/.redstart-server.stage.$$"
    if ! mkdir -p "${INSTALL_DIR}" || ! cp "${staged}" "${stage_dest}" || ! chmod 0755 "${stage_dest}" || ! mv -f "${stage_dest}" "${dest}"; then
      rm -f -- "${stage_dest}" 2>/dev/null || true
      echo "Error: Failed installing redstart-server into ${INSTALL_DIR}." >&2
      cleanup_prebuilt_tmp
      return 1
    fi
    cleanup_prebuilt_tmp
    echo "Installed ${ver_out} into ${dest}."

    case ":${PATH:-}:" in
      *":${INSTALL_DIR}:"*) ;;
      *)
        export PATH="${INSTALL_DIR}:${PATH:-}"
        echo "Tip: Add ${INSTALL_DIR} to your shell profile (e.g. export PATH=\"${INSTALL_DIR}:\$PATH\")."
        ;;
    esac
    return 0
  }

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
      curl --proto '=https' --proto-redir '=https' --tlsv1.2 -sSf https://sh.rustup.rs -o "${tmp_installer}"
    elif command -v wget >/dev/null 2>&1; then
      wget --https-only --secure-protocol=TLSv1_2 -qO "${tmp_installer}" https://sh.rustup.rs
    else
      echo "Error: curl or wget is required to install rustup." >&2
      exit 1
    fi
    sh "${tmp_installer}" -y
    rm -f -- "${tmp_installer}"
    trap - EXIT
    source_paths
  }

  workspace_version() {
    if [[ -z "${ROOT_DIR}" ]]; then
      return 0
    fi
    awk -F'"' '/^version = "/ { print $2; exit }' "${ROOT_DIR}/Cargo.toml" 2>/dev/null || true
  }

  local USE_SOURCE=0
  if [[ "${FROM_SOURCE}" -eq 1 || "${EXPLICIT_GIT_SOURCE}" -eq 1 ]]; then
    USE_SOURCE=1
  elif [[ -n "${ROOT_DIR}" && -z "${TARGET_VERSION}" && "${CHANNEL_EXPLICIT}" -eq 0 ]]; then
    USE_SOURCE=1
  fi

  resolve_server_bin() {
    if [[ "${USE_SOURCE}" -eq 0 && -x "${INSTALL_DIR}/redstart-server" ]]; then
      printf '%s\n' "${INSTALL_DIR}/redstart-server"
      return 0
    fi
    if [[ -x "${CARGO_BIN}/redstart-server" ]]; then
      printf '%s\n' "${CARGO_BIN}/redstart-server"
      return 0
    fi
    if [[ -x "${INSTALL_DIR}/redstart-server" ]]; then
      printf '%s\n' "${INSTALL_DIR}/redstart-server"
      return 0
    fi
    command -v redstart-server 2>/dev/null || true
  }

  needs_install() {
    if [[ "$REBUILD" -eq 1 || -n "${TARGET_VERSION}" || "${CHANNEL_EXPLICIT}" -eq 1 ]]; then
      return 0
    fi
    local bin
    bin="$(resolve_server_bin)"
    if [[ -z "$bin" ]]; then
      return 0
    fi
    if ! "$bin" setup --help >/dev/null 2>&1; then
      echo "Installed redstart-server at ${bin} predates the setup wizard; upgrading..."
      return 0
    fi
    if [[ "${USE_SOURCE}" -eq 1 ]]; then
      local repo_ver installed_ver
      repo_ver="$(workspace_version)"
      installed_ver="$("$bin" --version 2>/dev/null | awk '{ print $2 }' || true)"
      if [[ -n "$repo_ver" && -n "$installed_ver" && "$repo_ver" != "$installed_ver" ]]; then
        echo "Installed redstart-server (${installed_ver}) differs from repo (${repo_ver}); rebuilding..."
        return 0
      fi
    fi
    return 1
  }

  build_from_source() {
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
    source_paths
  }

  if needs_install; then
    if [[ "${USE_SOURCE}" -eq 0 ]]; then
      local rc=0
      install_prebuilt_binary || rc=$?
      if [[ "$rc" -eq 2 ]]; then
        echo "Falling back to building from source via Cargo..."
        USE_SOURCE=1
        build_from_source
      elif [[ "$rc" -ne 0 ]]; then
        exit "$rc"
      fi
    else
      build_from_source
    fi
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
