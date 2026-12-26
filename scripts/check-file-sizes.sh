#!/usr/bin/env bash
# Ratcheting source file line-count gate (compatible with macOS bash 3.2+ and Linux bash 4/5).
# - Any NEW source file under crates/*/src/, crates/*/assets/ts/,
#   android/app/src/main/java/cc/westness/redstart/, ios/Redstart/Sources/, or
#   ios/RedstartTests/ must be <= MAX_LINES (default 500).
# - Existing oversized files recorded in scripts/file-size-baseline.txt may NEVER grow
#   past their recorded baseline cap (and should be ratcheted downward as we refactor).
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BASELINE_FILE="$ROOT_DIR/scripts/file-size-baseline.txt"
MAX_LINES="${MAX_LINES:-500}"

lookup_baseline() {
  local target="$1"
  if [[ ! -f "$BASELINE_FILE" ]]; then
    return 1
  fi
  awk -v t="$target" '
    /^[[:space:]]*#/ || /^[[:space:]]*$/ { next }
    $2 == t { print $1; found = 1; exit }
    END { exit (found ? 0 : 1) }
  ' "$BASELINE_FILE"
}

failures=0
checked=0

while IFS= read -r rel; do
  [[ -z "$rel" ]] && continue
  checked=$((checked + 1))
  lines=$(wc -l < "$ROOT_DIR/$rel" | tr -d '[:space:]')
  base_cap=""
  if base_cap="$(lookup_baseline "$rel")"; then
    cap="$base_cap"
  else
    cap="$MAX_LINES"
  fi
  if (( lines > cap )); then
    printf 'FAIL  %5d > %5d  %s\n' "$lines" "$cap" "$rel"
    failures=$((failures + 1))
  elif [[ -n "$base_cap" ]] && (( lines + 25 <= cap )); then
    printf 'TIP   %5d <= %5d  %s (can ratchet baseline down!)\n' "$lines" "$cap" "$rel"
  fi
done < <(
  cd "$ROOT_DIR" && find \
    crates/*/src \
    crates/*/assets/ts \
    android/app/src/main/java/cc/westness/redstart \
    ios/Redstart/Sources \
    ios/RedstartTests \
    -type f \( -name '*.rs' -o -name '*.kt' -o -name '*.ts' -o -name '*.swift' \) 2>/dev/null | sort
)

if (( failures > 0 )); then
  echo ""
  echo "File-size gate failed: $failures file(s) exceeded their line limit (default $MAX_LINES)."
  echo "Split large modules into cohesive files instead of growing god classes."
  exit 1
fi

echo "File-size gate passed ($checked source files checked; default ceiling ${MAX_LINES} lines)."
