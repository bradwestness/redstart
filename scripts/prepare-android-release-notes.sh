#!/usr/bin/env bash
# Generate Google Play "What's new" notes (<= 500 chars in whatsnew/whatsnew-en-US)
# and GitHub Release Markdown notes (release-notes.md) from CHANGELOG.md / git log.
set -euo pipefail

VERSION_NAME=""
VERSION_CODE=""
RELEASE_TAG=""
PLAY_TRACK="alpha"
OUT_DIR=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --version-name) VERSION_NAME="$2"; shift 2 ;;
    --version-code) VERSION_CODE="$2"; shift 2 ;;
    --tag)          RELEASE_TAG="$2";  shift 2 ;;
    --track)        PLAY_TRACK="$2";   shift 2 ;;
    --out-dir)      OUT_DIR="$2";      shift 2 ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

if [[ -z "$VERSION_NAME" || -z "$VERSION_CODE" || -z "$RELEASE_TAG" || -z "$OUT_DIR" ]]; then
  echo "Usage: $0 --version-name <ver> --version-code <int> --tag <tag> --out-dir <dir> [--track <track>]" >&2
  exit 2
fi

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CHANGELOG_FILE="$ROOT_DIR/CHANGELOG.md"

mkdir -p "$OUT_DIR/whatsnew"

python3 - "$CHANGELOG_FILE" "$VERSION_NAME" "$VERSION_CODE" "$RELEASE_TAG" "$PLAY_TRACK" "$OUT_DIR" "$ROOT_DIR" <<'PY'
import os
import re
import subprocess
import sys

changelog_path, version_name, version_code, release_tag, play_track, out_dir, root_dir = sys.argv[1:8]

def extract_changelog_highlights(path: str, version: str) -> list[str]:
    if not os.path.isfile(path):
        return []
    with open(path, "r", encoding="utf-8") as f:
        lines = f.readlines()

    base_ver = version.split("-", 1)[0]
    target_headers = [
        f"## [{version}]",
        f"## [{base_ver}]",
        "## [Unreleased]",
    ]

    section_lines: list[str] = []
    for target in target_headers:
        in_section = False
        collected: list[str] = []
        for line in lines:
            if line.startswith("## ["):
                if in_section:
                    break
                if line.startswith(target):
                    in_section = True
                    continue
            elif in_section:
                collected.append(line)
        if any(l.strip().startswith("- ") for l in collected):
            section_lines = collected
            break

    highlights: list[str] = []
    for raw in section_lines:
        # Top-level bullet entries in CHANGELOG.md: `- **Title (`scope`):** ...`
        if not raw.startswith("- "):
            continue
        item = raw[2:].strip()
        # Extract bold title if present for concise highlights
        m = re.match(r"\*\*([^*]+)\*\*", item)
        if m:
            title = m.group(1).strip().rstrip(":")
            # Remove parenthetical crate/module lists like (`redstart-server`, `android/`)
            title = re.sub(r"\s*\([^)]*`[^)]*\)\s*", " ", title).strip().rstrip(":")
            title = re.sub(r"\s{2,}", " ", title)
            # Remove inline backticks for clean Play Store plain text
            title = title.replace("`", "")
            if title:
                highlights.append(title)
        else:
            clean = re.sub(r"\[([^\]]+)\]\([^)]+\)", r"\1", item).replace("`", "").strip()
            if clean:
                highlights.append(clean[:120])
    return highlights

def recent_git_subjects(repo: str, limit: int = 8) -> list[str]:
    try:
        out = subprocess.check_output(
            ["git", "-C", repo, "log", f"-n{limit}", "--pretty=format:%s"],
            text=True,
            stderr=subprocess.DEVNULL,
        )
        return [line.strip() for line in out.splitlines() if line.strip()]
    except Exception:
        return []

highlights = extract_changelog_highlights(changelog_path, version_name)
commits = recent_git_subjects(root_dir, limit=10)
summary_bullets = highlights[:6] if highlights else commits[:6]

# 1. Google Play "What's new" (plain text, strictly <= 500 Unicode chars)
play_header = f"Redstart {version_name} (build {version_code})\n"
play_lines = [play_header.rstrip("\n")]
for bullet in summary_bullets:
    candidate = f"- {bullet}"
    prospective = "\n".join(play_lines + [candidate])
    if len(prospective) <= 495:
        play_lines.append(candidate)
    else:
        break

if len(play_lines) == 1:
    play_lines.append("- Reliability, protocol, and UI improvements across Android and host sync.")

whatsnew_text = "\n".join(play_lines).strip()
if len(whatsnew_text) > 500:
    whatsnew_text = whatsnew_text[:497].rstrip() + "..."

whatsnew_path = os.path.join(out_dir, "whatsnew", "whatsnew-en-US")
with open(whatsnew_path, "w", encoding="utf-8") as f:
    f.write(whatsnew_text + "\n")

# 2. GitHub Release Markdown notes
md_lines = [
    f"## Redstart `{version_name}` (Android build `{version_code}`)",
    "",
    f"- **Release tag:** `{release_tag}`",
    f"- **Google Play track:** `{play_track}`",
    "- **Android ABIs:** `arm64-v8a`, `x86_64` (16 KB ELF page-size aligned, API 36 target)",
    "- **Prebuilt `redstart-server` targets:** Linux (`x86_64`/`aarch64` static musl), macOS (`aarch64`/`x86_64`), Windows (`x86_64`/`aarch64`)",
    "",
    "### Highlights",
    "",
]
for bullet in (highlights[:10] if highlights else commits[:10]):
    md_lines.append(f"- {bullet}")

if commits:
    md_lines.extend([
        "",
        "### Recent Commits",
        "",
    ])
    for subject in commits[:8]:
        md_lines.append(f"- {subject}")

md_lines.extend([
    "",
    "### Quick Install / Update (`redstart-server`)",
    "",
    "```bash",
    "# Linux / macOS (downloads prebuilt binary, verifies SHA-256 — no Rust required)",
    "curl -fsSL https://raw.githubusercontent.com/bradwestness/redstart/main/scripts/setup-server.sh | bash",
    "",
    "# Or update an existing user-space install in place",
    "redstart-server update",
    "```",
    "",
    "### Attached Artifacts",
    "",
    f"- `redstart-{version_name}.apk` — Signed Android APK for direct sideloading (`cc.westness.redstart`)",
    f"- `redstart-{version_name}.aab` — Signed Android App Bundle uploaded to Google Play Console",
    f"- `redstart-server-{release_tag}-*.tar.gz` / `.zip` — Prebuilt `redstart-server` binaries for Linux, macOS, and Windows",
    "- `SHA256SUMS.txt` — Unified SHA-256 checksums for all Android and server release artifacts",
    "",
    "Verify checksums locally with:",
    "```bash",
    "sha256sum -c SHA256SUMS.txt",
    "```",
])

notes_path = os.path.join(out_dir, "release-notes.md")
with open(notes_path, "w", encoding="utf-8") as f:
    f.write("\n".join(md_lines) + "\n")

print(f"Generated {whatsnew_path} ({len(whatsnew_text)} chars) and {notes_path}")
PY
