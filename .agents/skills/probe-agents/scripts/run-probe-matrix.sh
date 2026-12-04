#!/usr/bin/env bash
# Runs Redstart's deterministic 7-dialect ACP compatibility suite AND live host CLI probes,
# then prints a concise Markdown support matrix (including usage telemetry, unhandled updates,
# and discovered provider-specific _meta keys).
set -euo pipefail

ROOT_DIR="$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../../.." && pwd)"
RUN_PROMPT=0
AGENT_FILTER=""
TIMEOUT_SECS=20
SKIP_SIMULATED=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --prompt)
      RUN_PROMPT=1
      shift
      ;;
    --agent)
      AGENT_FILTER="${2:-}"
      shift 2
      ;;
    --timeout-secs)
      TIMEOUT_SECS="${2:-20}"
      shift 2
      ;;
    --skip-simulated)
      SKIP_SIMULATED=1
      shift
      ;;
    -h|--help)
      cat <<'EOF'
Usage: run-probe-matrix.sh [--prompt] [--agent <id>] [--timeout-secs <n>] [--skip-simulated]
EOF
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

cd "${ROOT_DIR}"

SIM_STATUS="SKIPPED"
if [[ "${SKIP_SIMULATED}" -eq 0 ]]; then
  echo "==> 1/2 Running simulated 7-dialect ACP compatibility suite (cargo test -p redstart-core --test agent_compat)..."
  if cargo test -p redstart-core --test agent_compat -- --nocapture >/tmp/redstart-agent-compat.log 2>&1; then
    SIM_STATUS="PASS"
    echo "    Simulated dialect suite: PASS (agy, qwen, claude, codex, gemini, opencode, goose)"
  else
    SIM_STATUS="FAIL"
    echo "    Simulated dialect suite: FAIL (see /tmp/redstart-agent-compat.log)" >&2
    cat /tmp/redstart-agent-compat.log >&2
  fi
fi

echo "==> 2/2 Building redstart-server (debug) & probing live installed ACP CLIs..."
cargo build -p redstart-server --quiet

TMP_PROBE_CWD="$(mktemp -d "${TMPDIR:-/tmp}/redstart-probe.XXXXXX")"
TMP_JSON="$(mktemp "${TMPDIR:-/tmp}/redstart-probe-out.XXXXXX.json")"
trap 'rm -rf -- "${TMP_PROBE_CWD}" "${TMP_JSON}"' EXIT

PROBE_CMD=(./target/debug/redstart-server --cwd "${TMP_PROBE_CWD}" probe --json --timeout-secs "${TIMEOUT_SECS}")
if [[ "${RUN_PROMPT}" -eq 1 ]]; then
  PROBE_CMD+=(--prompt)
fi
if [[ -n "${AGENT_FILTER}" ]]; then
  PROBE_CMD+=(--agent "${AGENT_FILTER}")
fi

LIVE_EXIT=0
"${PROBE_CMD[@]}" > "${TMP_JSON}" || LIVE_EXIT=$?

python3 - "${TMP_JSON}" "${SIM_STATUS}" "${AGENT_FILTER}" <<'PY'
import json, sys

json_path, sim_status, agent_filter = sys.argv[1], sys.argv[2], sys.argv[3]
KNOWN = [
    ("agy", "Antigravity", "agy acp"),
    ("qwen", "Qwen Code", "qwen --acp"),
    ("claude", "Claude Code", "claude-code-acp"),
    ("codex", "Codex", "codex-acp"),
    ("gemini", "Gemini CLI", "gemini --experimental-acp"),
    ("opencode", "OpenCode", "opencode acp"),
    ("goose", "Goose", "goose acp"),
]

try:
    with open(json_path, "r", encoding="utf-8") as fh:
        reports = json.load(fh)
except Exception as exc:
    print(f"Failed to parse probe JSON output: {exc}", file=sys.stderr)
    sys.exit(1)

by_id = {r["agent_id"]: r for r in reports}

print("\n### ACP Agent Compatibility Matrix\n")
print("| Agent | CLI | Simulated | Live Probe | Info | Caps (load / list / cfg / cmds) | Usage | Unhandled Updates | `_meta` Keys |")
print("|---|---|---|---|---|---|---|---|---|")

for aid, label, cli in KNOWN:
    if agent_filter and aid != agent_filter:
        continue
    r = by_id.get(aid)
    if not r:
        print(f"| `{aid}` ({label}) | `{cli}` | {sim_status} | *not installed* | — | — | — | — | — |")
        continue
    live = "PASS" if r.get("passed") else "FAIL"
    info = r.get("agent_info") or "—"
    caps = f"load={r.get('load_session')} · list={r.get('list_sessions_ok')} · cfg={r.get('config_option_count')} · cmds={r.get('commands_count')}"
    usage = r.get("usage")
    if usage:
        cost = ""
        if usage.get("cost_amount") is not None:
            cost = f" ({usage['cost_amount']:.4f} {usage.get('cost_currency') or 'USD'})"
        usage_str = f"{usage['used_tokens']}/{usage['max_tokens']}{cost}"
    else:
        usage_str = "none"
    unk = ", ".join(r.get("unknown_updates") or []) or "none"
    meta = ", ".join(r.get("meta_keys") or []) or "none"
    print(f"| `{aid}` ({label}) | `{cli}` | {sim_status} | **{live}** | {info} | {caps} | {usage_str} | {unk} | {meta} |")
    for err in r.get("errors") or []:
        print(f"  - **{aid} error:** {err}")
PY

if [[ "${SIM_STATUS}" == "FAIL" || "${LIVE_EXIT}" -ne 0 ]]; then
  exit 1
fi
