---
name: probe-agents
description: >-
  Use this skill when the user asks to probe, audit, or verify ACP compatibility across
  all supported coding agents (agy, qwen, claude, codex, gemini, opencode, goose), check
  protocol/update/usage/config conformance, or inspect provider-specific _meta fields and
  live CLI behavior on this workstation.
---

# Probe Supported ACP Agents

Verifies Redstart's end-to-end compatibility across all supported ACP coding agent dialects (`agy`, `qwen`, `claude`, `codex`, `gemini`, `opencode`, `goose`) using two complementary layers:

1. **Deterministic dialect conformance suite (`agent_compat`):** runs Redstart's real `redstart-server` + `RedstartClient` against simulated ACP agents covering every known dialect's quirks (initialize caching, grouped `configOptions`, `available_commands_update`, `usage_update` + `result.usage`, `plan` updates, `agent_thought_chunk`, `AskUserQuestion` permissions, tool diffs, etc.).
2. **Live host CLI probes (`redstart-server probe --json`):** discovers every ACP-capable CLI actually installed on this machine and runs a real `initialize` → `session/list` → `session/new` → (optional `session/prompt`) handshake in an isolated temp workspace, reporting:
   - Pass/fail status and agent name/version
   - Capabilities (`load_session`, `session/list`, `configOptions` count, slash `commands` count)
   - Context usage / cost telemetry (`usage_update` or `result.usage`)
   - Any **unhandled `sessionUpdate` types** (protocol drift!)
   - Any **provider-specific `_meta` keys** (useful for spotting custom quota/usage or extension hooks)

## Quick Run

Run the bundled probe matrix script from the repository root:

```bash
# Fast protocol handshake + full simulated dialect suite (zero LLM tokens spent):
.agents/skills/probe-agents/scripts/run-probe-matrix.sh

# Include a tiny live streaming prompt ("Reply with the single word OK.") against each installed CLI:
.agents/skills/probe-agents/scripts/run-probe-matrix.sh --prompt

# Probe a single installed agent with a longer timeout:
.agents/skills/probe-agents/scripts/run-probe-matrix.sh --agent qwen --prompt --timeout-secs 30
```

## Interpreting Results & Follow-Up Actions

1. **Any `agent_compat` failure:** fix the protocol parser in [crates/redstart-protocol/src/lib.rs](../../../crates/redstart-protocol/src/lib.rs) or WebSocket/event routing in [crates/redstart-core/src/inbound.rs](../../../crates/redstart-core/src/inbound.rs) immediately before shipping.
2. **Any live `[FAIL]`:** inspect `errors` in the probe report. Check if the CLI's ACP subcommand flags changed in [crates/redstart-server/src/agent_discovery.rs](../../../crates/redstart-server/src/agent_discovery.rs) or if its JSON-RPC framing drifted.
3. **Non-empty `unknown_updates`:** inspect the raw notification payload from that CLI to decide whether Redstart should add a parser in `redstart-protocol` and handle it in both the Web UI (`assets/js/ws.js`) and Android (`RedstartViewModel.kt`).
4. **Interesting `_meta` keys:** note provider-specific extensions (such as usage/quota, rate-limit, or model metadata) before designing optional host-side provider adapters.
5. **Cleanup:** the script runs live probes inside an auto-cleaned `mktemp -d` directory so no throwaway sessions or files are left in the workspace.
