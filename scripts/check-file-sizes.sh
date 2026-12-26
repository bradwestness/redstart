#!/usr/bin/env bash
# Ratcheting source file line-count gate.
# - Any NEW source file under crates/*/src/, crates/*/assets/ts/, or
#   android/app/src/main/java/cc/westness/redstart/ must be <= MAX_LINES (default 500).
# - Existing oversized files recorded in scripts/file-size-baseline.txt may NEVER grow
#   past their recorded baseline cap (and should be ratcheted downward as we refactor).
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BASELINE_FILE="$ROOT_DIR/scripts/file-size-baseline.txt"
MAX_LINES="${MAX_LINES:-500}"

declare -A BASELINE=()
if [[ -f "$BASELINE_FILE" ]]; then
  while IFS=$' \t' read -r limit relpath; do
    [[ -z "${limit:-}" || "$limit" == \#* ]] && continue
    BASELINE["$relpath"]="$limit"
  done < "$BASELINE_FILE"
fi

mapfile -t FILES < <(
  cd "$ROOT_DIR" && find \
    crates/*/src \
    crates/*/assets/ts \
    android/app/src/main/java/cc/westness/redstart \
    ios/Redstart/Sources \
    ios/RedstartTests \
    -type f \( -name '*.rs' -o -name '*.kt' -o -name '*.ts' -o -name '*.swift' \) 2>/dev/null | sort
)

failures=0
ratchet_notes=0

for rel in "${FILES[@]}"; do
  lines=$(wc -l < "$ROOT_DIR/$rel")
  cap="${BASELINE[$rel]:-$MAX_LINES}"
  if (( lines > cap )); then
    printf 'FAIL  %5d > %5d  %s\n' "$lines" "$cap" "$rel"
    failures=$((failures + 1))
  elif [[ -n "${BASELINE[$rel]:-}" ]] && (( lines + 25 <= cap )); then
    printf 'TIP   %5d <= %5d  %s (can ratchet baseline down!)\n' "$lines" "$cap" "$rel"
    ratchet_notes=$((ratchet_notes + 1))
  fi
done

if (( failures > 0 )); then
  echo ""
  echo "File-size gate failed: $failures file(s) exceeded their line limit (default $MAX_LINES)."
  echo "Split large modules into cohesive files instead of growing god classes."
  exit 1
fi

echo "File-size gate passed (${#FILES[@]} source files checked; default ceiling ${MAX_LINES} lines)."
