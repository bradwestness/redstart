#!/usr/bin/env bash
# Verify that Android native shared libraries (.so) have >= 16 KB (0x4000) ELF LOAD
# segment alignment, as required by Google Play for Android 15+ (API 35+).
set -euo pipefail

if [[ $# -eq 0 ]]; then
  echo "Usage: $0 <path/to/lib.so> [more.so ...]" >&2
  exit 2
fi

READELF_BIN="${READELF_BIN:-}"
if [[ -z "$READELF_BIN" ]]; then
  if command -v readelf >/dev/null 2>&1; then
    READELF_BIN="readelf"
  elif command -v llvm-readelf >/dev/null 2>&1; then
    READELF_BIN="llvm-readelf"
  else
    echo "ERROR: neither 'readelf' nor 'llvm-readelf' was found on PATH." >&2
    exit 1
  fi
fi

MIN_ALIGN=16384
failures=0

for so_path in "$@"; do
  if [[ ! -f "$so_path" ]]; then
    echo "FAIL: native library not found: $so_path" >&2
    failures=$((failures + 1))
    continue
  fi

  load_lines="$("$READELF_BIN" -lW "$so_path" | awk '$1 == "LOAD" { print $0 }')"
  if [[ -z "$load_lines" ]]; then
    echo "FAIL: no ELF LOAD segments found in $so_path" >&2
    failures=$((failures + 1))
    continue
  fi

  bad_segments=0
  while IFS= read -r line; do
    align_token="$(awk '{ print $NF }' <<<"$line")"
    align_val=$((align_token))
    if (( align_val < MIN_ALIGN )); then
      echo "FAIL: $so_path has LOAD segment alignment $align_token ($align_val < $MIN_ALIGN):" >&2
      echo "      $line" >&2
      bad_segments=$((bad_segments + 1))
    fi
  done <<<"$load_lines"

  if (( bad_segments > 0 )); then
    failures=$((failures + 1))
  else
    echo "OK: $so_path (all LOAD segments >= 16 KB aligned)"
  fi
done

if (( failures > 0 )); then
  echo "16 KB ELF alignment check failed for $failures library(ies)." >&2
  exit 1
fi
