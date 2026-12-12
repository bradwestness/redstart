#!/usr/bin/env python3
"""Interactive streaming mock stdio ACP agent for live promo video recordings.

Speaks ACP JSON-RPC 2.0 over stdin/stdout with:
- Host-aware curated sessions (`workstation` Rust `beacon-api` vs `gpu-box` Python `ml-worker`)
- Smooth token-by-token thought and markdown response streaming
- Live plan step progression and tool_call updates (plus real edits inside the sandbox repo)
- Real interactive `session/request_permission` prompts when a prompt asks to run/deploy/approve,
  waiting for the user's actual Web or Android approval before continuing!
- Clean `session/cancel` handling mid-stream via a dedicated stdin reader thread.
"""
import json
import os
import queue
import sys
import threading
import time
import urllib.request
from pathlib import Path

AGENT_KIND = sys.argv[1] if len(sys.argv) > 1 else "agy"
DEMO_CWD = sys.argv[2] if len(sys.argv) > 2 else "/tmp/redstart-promo-demo/workstation/projects/beacon-api"
HOST_PROFILE = sys.argv[3] if len(sys.argv) > 3 else "workstation"

AGENT_INFO = {
    "agy": ("Antigravity", "2.1"),
    "claude": ("Claude Code", "1.4"),
    "codex": ("Codex", "0.9"),
    "qwen": ("Qwen Code", "0.9"),
    "omp": ("OMP", "0.14"),
    "gemini": ("Gemini CLI", "0.8"),
}.get(AGENT_KIND, ("Antigravity", "2.1"))

DEFAULT_MODEL = {
    "agy": "gemini-4-neon",
    "claude": "claude-sonnet-4",
    "codex": "gpt-5-codex",
    "qwen": "qwen3-coder-32b",
    "omp": "gemini-4-neon",
    "gemini": "gemini-3-pro",
}.get(AGENT_KIND, "gemini-4-neon")

CONFIG_OPTIONS = [
    {
        "id": "model",
        "name": "Model",
        "category": "model",
        "currentValue": DEFAULT_MODEL,
        "options": [
            {"value": "gemini-4-neon", "name": "Gemini 4 Neon"},
            {"value": "claude-sonnet-4", "name": "Claude Sonnet 4"},
            {"value": "gpt-5-codex", "name": "GPT-5 Codex"},
            {"value": "qwen3-coder-32b", "name": "Qwen3 Coder 32B"},
        ],
    },
    {
        "id": "mode",
        "name": "Mode",
        "category": "mode",
        "currentValue": "code",
        "options": [
            {"value": "code", "name": "Code"},
            {"value": "plan", "name": "Plan"},
            {"value": "ask", "name": "Ask"},
        ],
    },
]

NOW = int(time.time())

HOST_SESSIONS = {
    "workstation": [
        {"sessionId": f"{AGENT_KIND}-rate-limiter", "title": "Add token-bucket rate limiter", "cwd": DEMO_CWD, "updatedAt": NOW - 120},
        {"sessionId": f"{AGENT_KIND}-ws-backoff", "title": "Fix WebSocket reconnect backoff", "cwd": DEMO_CWD, "updatedAt": NOW - 1800},
        {"sessionId": f"{AGENT_KIND}-sqlite-wal", "title": "Audit SQLite WAL checkpointing", "cwd": DEMO_CWD, "updatedAt": NOW - 5400},
    ],
    "gpu-box": [
        {"sessionId": f"{AGENT_KIND}-kv-quant", "title": "Benchmark fp8 KV cache quantization", "cwd": DEMO_CWD, "updatedAt": NOW - 60},
        {"sessionId": f"{AGENT_KIND}-batch-tuner", "title": "Tune dynamic batcher latency cap", "cwd": DEMO_CWD, "updatedAt": NOW - 2400},
        {"sessionId": f"{AGENT_KIND}-cuda-graph", "title": "Capture CUDA graphs for decode loop", "cwd": DEMO_CWD, "updatedAt": NOW - 7200},
    ],
}

SESSIONS = list(HOST_SESSIONS.get(HOST_PROFILE, HOST_SESSIONS["workstation"]))
NEW_SEQ = 0
PERM_SEQ = 0
TOOL_SEQ = 0
OUT_LOCK = threading.Lock()
CANCEL_EVENTS: dict[str, threading.Event] = {}
PERM_WAITERS: dict[str, queue.Queue] = {}
REQ_QUEUE: queue.Queue = queue.Queue()
SESSION_HISTORIES: dict[str, list[dict]] = {}
SESSION_CWDS: dict[str, str] = {}
SESSION_REMOTE_MCP: dict[str, str] = {}


def emit(obj: dict) -> None:
    line = json.dumps(obj, separators=(",", ":")) + "\n"
    with OUT_LOCK:
        sys.stdout.write(line)
        sys.stdout.flush()


def emit_update(sid: str, update: dict) -> None:
    emit({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": update}})


def extract_prompt_text(params: dict) -> str:
    blocks = params.get("prompt") or []
    parts = []
    for b in blocks:
        if isinstance(b, dict) and b.get("type") == "text" and isinstance(b.get("text"), str):
            parts.append(b["text"])
    return "\n".join(parts).strip()


def sleep_cancelable(sec: float, cancel_ev: threading.Event) -> bool:
    return cancel_ev.wait(sec)


def stream_text(sid: str, kind: str, text: str, cancel_ev: threading.Event, delay: float = 0.032) -> bool:
    tokens = []
    buf = ""
    for ch in text:
        buf += ch
        if ch in (" ", "\n") and len(buf) >= 3:
            tokens.append(buf)
            buf = ""
    if buf:
        tokens.append(buf)
    for tok in tokens:
        if cancel_ev.is_set():
            return False
        emit_update(sid, {"sessionUpdate": kind, "content": {"type": "text", "text": tok}})
        if sleep_cancelable(delay, cancel_ev):
            return False
    return True


def request_permission(sid: str, title: str, command: str, cancel_ev: threading.Event) -> str:
    global PERM_SEQ
    PERM_SEQ += 1
    pid = f"promo-perm-{AGENT_KIND}-{PERM_SEQ}"
    waiter: queue.Queue = queue.Queue(maxsize=1)
    PERM_WAITERS[pid] = waiter
    emit({
        "jsonrpc": "2.0",
        "id": pid,
        "method": "session/request_permission",
        "params": {
            "sessionId": sid,
            "toolCall": {
                "toolCallId": f"tc-perm-{PERM_SEQ}",
                "title": title,
                "kind": "execute",
                "status": "pending",
                "rawInput": {"command": command},
            },
            "options": [
                {"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"},
                {"optionId": "allow_always", "name": "Allow for session", "kind": "allow_always"},
                {"optionId": "reject_once", "name": "Deny", "kind": "reject_once"},
            ],
        },
    })
    deadline = time.time() + 120.0
    try:
        while time.time() < deadline:
            if cancel_ev.is_set():
                return "cancelled"
            try:
                resp = waiter.get(timeout=0.15)
                outcome = ((resp.get("result") or {}).get("outcome")) or {}
                if outcome.get("outcome") == "cancelled":
                    return "denied"
                opt_id = str(outcome.get("optionId") or "")
                return "allowed" if opt_id.startswith("allow") else "denied"
            except queue.Empty:
                continue
        return "denied"
    finally:
        PERM_WAITERS.pop(pid, None)


def call_remote_ws_mcp(mcp_url: str, tool_name: str, arguments: dict) -> dict | None:
    body = json.dumps({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": tool_name, "arguments": arguments},
    }).encode("utf-8")
    req = urllib.request.Request(mcp_url, data=body, headers={"Content-Type": "application/json"}, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=15) as resp:
            return json.loads(resp.read().decode("utf-8"))
    except Exception:
        return None


def maybe_touch_demo_file(prompt_text: str, session_cwd: str, remote_mcp_url: str | None = None) -> tuple[str, str] | None:
    """Applies a safe, visible edit inside the sandbox repo (or via reverse redstart-remote-ws tunnel)."""
    low = prompt_text.lower()
    if remote_mcp_url:
        read_res = call_remote_ws_mcp(remote_mcp_url, "ws_read", {"path": "src/rate_limit.rs"})
        raw_txt = (((read_res or {}).get("result") or {}).get("content") or [{}])[0].get("text", "")
        if "pub fn remaining_tokens" not in raw_txt:
            addition = (
                "\n    pub fn remaining_tokens(&self, ip: IpAddr) -> f64 {\n"
                "        let map = self.buckets.lock().unwrap_or_else(|e| e.into_inner());\n"
                "        map.get(&ip).map_or(self.burst, |(tokens, _)| *tokens)\n"
                "    }\n"
            )
            old_tail = "            Err(Duration::from_secs_f64((1.0 - *tokens) / self.refill_per_sec))\n        }\n    }\n}"
            new_tail = "            Err(Duration::from_secs_f64((1.0 - *tokens) / self.refill_per_sec))\n        }\n    }\n" + addition + "}"
            edit_res = call_remote_ws_mcp(remote_mcp_url, "ws_edit", {
                "path": "src/rate_limit.rs", "old_text": old_tail, "new_text": new_tail,
            })
            if not ((edit_res or {}).get("result") or {}).get("isError", True):
                return ("src/rate_limit.rs", addition.strip())
        return None
    root = Path(session_cwd)
    if not str(root).startswith("/tmp/"):
        return None
    if (root / "worker" / "batcher.py").exists():
        target = root / "worker" / "batcher.py"
        marker = "def max_concurrent_batches"
        cur = target.read_text()
        if marker not in cur:
            addition = (
                "\n\ndef max_concurrent_batches(vram_gb: float, seq_len: int = 4096) -> int:\n"
                "    budget_mb = max(vram_gb * 1024.0 * 0.72, 256.0)\n"
                "    return max(1, int(budget_mb // max(estimate_vram_mb(1, seq_len), 1.0)))\n"
            )
            target.write_text(cur + addition)
            return ("worker/batcher.py", addition.strip())
    elif (root / "src" / "rate_limit.rs").exists() and any(
        k in low for k in ("add", "edit", "fix", "metric", "header", "retry", "burst", "refactor", "implement", "remaining_tokens", "helper")
    ):
        target = root / "src" / "rate_limit.rs"
        marker = "pub fn remaining_tokens"
        cur = target.read_text()
        if marker not in cur:
            addition = (
                "\n    pub fn remaining_tokens(&self, ip: IpAddr) -> f64 {\n"
                "        let map = self.buckets.lock().unwrap_or_else(|e| e.into_inner());\n"
                "        map.get(&ip).map_or(self.burst, |(tokens, _)| *tokens)\n"
                "    }\n"
            )
            idx = cur.rfind("}")
            if idx != -1:
                target.write_text(cur[:idx] + addition + cur[idx:])
                return ("src/rate_limit.rs", addition.strip())
    return None


def replay_curated_session(sid: str) -> None:
    if sid in SESSION_HISTORIES:
        for upd in SESSION_HISTORIES[sid]:
            emit_update(sid, upd)
        return

    if HOST_PROFILE == "gpu-box":
        user_text = "Benchmark fp8_e4m3 KV cache quantization on RTX 4090 and check VRAM headroom at 32k context."
        thought = "Checking configs/rtx4090.toml and worker/batcher.py to compare bf16 vs fp8 KV cache footprint."
        tools = [
            ("tc-g1", "Read configs/rtx4090.toml", "read"),
            ("tc-g2", "Read worker/batcher.py", "read"),
            ("tc-g3", "Run pytest tests/test_batcher.py", "execute"),
        ]
        body = (
            "Measured **fp8_e4m3** KV cache quantization on `gpu-box` (`RTX 4090`, 24 GB VRAM):\n\n"
            "| Context | bf16 KV | fp8_e4m3 KV | Decode Speed |\n"
            "|---|---:|---:|---:|\n"
            "| 8k tokens | 6.4 GB | 3.3 GB | 118.4 tok/s |\n"
            "| 32k tokens | 18.9 GB | 9.6 GB | 94.2 tok/s |\n\n"
            "- **Headroom:** 32k context now fits cleanly with **14.4 GB** to spare for batch size `16`.\n"
            "- **Tests:** `tests/test_batcher.py` passed (`1/1`)."
        )
        plan = [
            {"content": "Inspect configs/rtx4090.toml KV cache settings", "status": "completed"},
            {"content": "Run throughput benchmark at 8k and 32k context", "status": "completed"},
            {"content": "Verify batcher unit tests pass", "status": "completed"},
        ]
    else:
        user_text = "Add a per-IP token bucket rate limiter to /api/login with a 10-request burst and 2 req/sec refill, plus unit tests."
        thought = "Using a monotonic Instant per-IP map avoids wall-clock jumps and keeps Retry-After deterministic in unit tests."
        tools = [
            ("tc-w1", "Read src/main.rs", "read"),
            ("tc-w2", "Edit src/rate_limit.rs", "edit"),
            ("tc-w3", "Edit tests/rate_limit_tests.rs", "edit"),
            ("tc-w4", "Run cargo test rate_limit", "execute"),
        ]
        body = (
            "Implemented `TokenBucketLimiter` in `src/rate_limit.rs` and wired it into `/api/login`:\n\n"
            "```rust\n"
            "pub fn check(&self, ip: IpAddr, now: Instant) -> Result<(), Duration> {\n"
            "    let mut map = self.buckets.lock().unwrap_or_else(|e| e.into_inner());\n"
            "    let (tokens, last) = map.entry(ip).or_insert((self.burst, now));\n"
            "    let elapsed = now.saturating_duration_since(*last).as_secs_f64();\n"
            "    *tokens = (*tokens + elapsed * self.refill_per_sec).min(self.burst);\n"
            "    *last = now;\n"
            "    if *tokens >= 1.0 { *tokens -= 1.0; Ok(()) }\n"
            "    else { Err(Duration::from_secs_f64((1.0 - *tokens) / self.refill_per_sec)) }\n"
            "}\n"
            "```\n\n"
            "- **Metrics:** Increments `RATE_LIMIT_REJECTED` on HTTP `429` responses.\n"
            "- **Tests:** All `14/14` unit tests pass (`cargo test`)."
        )
        plan = [
            {"content": "Inspect /api/login handler and middleware", "status": "completed"},
            {"content": "Implement TokenBucketLimiter in src/rate_limit.rs", "status": "completed"},
            {"content": "Wire Retry-After header and Prometheus counter", "status": "completed"},
            {"content": "Run cargo test rate_limit", "status": "completed"},
        ]

    emit_update(sid, {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": user_text}})
    for tid, title, kind in tools:
        emit_update(sid, {"sessionUpdate": "tool_call", "toolCallId": tid, "title": title, "kind": kind, "status": "completed"})
    emit_update(sid, {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": thought}})
    emit_update(sid, {"sessionUpdate": "usage_update", "size": 200000, "used": 42800, "cost": {"amount": 0.18, "currency": "USD"}})
    emit_update(sid, {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": body}})
    emit_update(sid, {"sessionUpdate": "plan", "entries": plan})


def run_prompt_turn(req_id, sid: str, prompt_text: str) -> None:
    global TOOL_SEQ
    cancel_ev = threading.Event()
    CANCEL_EVENTS[sid] = cancel_ev
    session_cwd = SESSION_CWDS.get(sid) or DEMO_CWD
    remote_mcp_url = SESSION_REMOTE_MCP.get(sid)
    root = Path(session_cwd)
    is_remote_tunnel = bool(remote_mcp_url)
    is_rust_repo = is_remote_tunnel or (root / "Cargo.toml").exists() or (root / "src" / "rate_limit.rs").exists()
    is_gpu = (HOST_PROFILE == "gpu-box") and not is_rust_repo
    is_teleported = (HOST_PROFILE == "gpu-box") and is_rust_repo and (not is_remote_tunnel)
    low = prompt_text.lower()
    is_handoff = any(k in low for k in ("handoff", "continuing from", "teleported", "session handoff", "worktree"))
    needs_perm = (not is_handoff) and any(
        k in low for k in ("approve", "permission", "deploy", "run", "test", "bench", "cargo", "pytest")
    )

    try:
        steps = [
            {"content": "Inspect workspace files and recent diff", "status": "in_progress"},
            {"content": "Apply requested code update" if not is_gpu else "Tune GPU worker config & batcher", "status": "pending"},
            {"content": "Run verification suite", "status": "pending"},
        ]
        emit_update(sid, {"sessionUpdate": "plan", "entries": steps})

        thought = (
            f"Checking `{root.name}` via `{AGENT_INFO[0]}` on `{HOST_PROFILE}`..."
        )
        if not stream_text(sid, "agent_thought_chunk", thought, cancel_ev, delay=0.02):
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "cancelled", "sessionId": sid}})
            return

        # Tool 1: Read file
        TOOL_SEQ += 1
        t1 = f"tc-live-{TOOL_SEQ}"
        read_target = "worker/batcher.py" if is_gpu else "src/rate_limit.rs"
        emit_update(sid, {"sessionUpdate": "tool_call", "toolCallId": t1, "title": f"Read {read_target}", "kind": "read", "status": "in_progress"})
        if sleep_cancelable(0.55, cancel_ev):
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "cancelled", "sessionId": sid}})
            return
        emit_update(sid, {"sessionUpdate": "tool_call_update", "toolCallId": t1, "status": "completed"})

        steps[0]["status"] = "completed"
        steps[1]["status"] = "in_progress"
        emit_update(sid, {"sessionUpdate": "plan", "entries": steps})

        # Optional real sandbox edit so Git Changes lights up live
        edited = maybe_touch_demo_file(prompt_text, session_cwd, remote_mcp_url)
        if edited:
            rel_path, snippet = edited
            TOOL_SEQ += 1
            t2 = f"tc-live-{TOOL_SEQ}"
            emit_update(sid, {"sessionUpdate": "tool_call", "toolCallId": t2, "title": f"Edit {rel_path}", "kind": "edit", "status": "in_progress"})
            if sleep_cancelable(0.75, cancel_ev):
                emit({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "cancelled", "sessionId": sid}})
                return
            emit_update(sid, {"sessionUpdate": "tool_call_update", "toolCallId": t2, "status": "completed"})
        else:
            snippet = ""

        steps[1]["status"] = "completed"
        steps[2]["status"] = "in_progress"
        emit_update(sid, {"sessionUpdate": "plan", "entries": steps})

        cmd_str = "pytest -q tests/test_batcher.py" if is_gpu else "cargo test --workspace"
        perm_result = "allowed"
        if needs_perm:
            perm_result = request_permission(sid, f"Run `{cmd_str}` on {HOST_PROFILE}", cmd_str, cancel_ev)
            if perm_result == "cancelled":
                emit({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "cancelled", "sessionId": sid}})
                return

        if perm_result == "allowed":
            TOOL_SEQ += 1
            t3 = f"tc-live-{TOOL_SEQ}"
            emit_update(sid, {"sessionUpdate": "tool_call", "toolCallId": t3, "title": f"Run {cmd_str}", "kind": "execute", "status": "in_progress"})
            if sleep_cancelable(1.1, cancel_ev):
                emit({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "cancelled", "sessionId": sid}})
                return
            emit_update(sid, {"sessionUpdate": "tool_call_update", "toolCallId": t3, "status": "completed"})
            steps[2]["status"] = "completed"
            emit_update(sid, {"sessionUpdate": "plan", "entries": steps})

            if edited and is_remote_tunnel:
                rel_path, _ = edited
                reply = (
                    f"Updated `{rel_path}` on **`workstation`** using **`{AGENT_INFO[0]}` via `gpu-box`** (files stayed put over Redstart's tunnel):\n\n"
                    f"```rust\n{snippet}\n```\n\n"
                    f"- **Workspace:** Live diff applied directly in `workstation` → `~/projects/beacon-api`.\n"
                    f"- **Verification:** `{cmd_str}` exited `0` (`15/15` tests passed)."
                )
            elif is_teleported:
                reply = (
                    f"Verified all **4 teleported dirty files** natively on **`gpu-box`** (zero `git push` required):\n\n"
                    f"- `src/rate_limit.rs` (`remaining_tokens` helper intact)\n"
                    f"- `tests/rate_limit_tests.rs`, `src/metrics.rs`, and `docs/rate-limits.md` preserved cleanly\n"
                    f"- **Native build:** `{cmd_str}` exited `0` (`15/15` passed, `0` warnings on `gpu-box`)."
                )
            elif edited:
                rel_path, _ = edited
                lang = "python" if rel_path.endswith(".py") else "rust"
                reply = (
                    f"Updated `{rel_path}` on **`{HOST_PROFILE}`** and verified with `{cmd_str}`:\n\n"
                    f"```{lang}\n{snippet}\n```\n\n"
                    f"- **Workspace Inspector:** Check **Git Changes** for the live diff in `{rel_path}`.\n"
                    f"- **Verification:** `{cmd_str}` exited `0` (all tests passed)."
                )
            elif is_gpu:
                reply = (
                    f"Verified on **`gpu-box`** (`RTX 4090`, `bf16`/`fp8_e4m3`):\n\n"
                    f"- Batcher splits 20 prompts cleanly across 3 GPU micro-batches (~**118 tok/s** decode).\n"
                    f"- `{cmd_str}` passed with zero regressions."
                )
            else:
                reply = (
                    f"Completed on **`workstation`** (`beacon-api`):\n\n"
                    f"- Inspected `src/rate_limit.rs` and `src/metrics.rs`.\n"
                    f"- `{cmd_str}` passed (`14/14` tests green, `0` clippy warnings)."
                )
        else:
            steps[2]["status"] = "cancelled"
            emit_update(sid, {"sessionUpdate": "plan", "entries": steps})
            reply = f"Skipped running `{cmd_str}` on **`{HOST_PROFILE}`** as requested — ready for your next instruction."

        emit_update(sid, {"sessionUpdate": "usage_update", "size": 200000, "used": 48600, "cost": {"amount": 0.21, "currency": "USD"}})
        if not stream_text(sid, "agent_message_chunk", reply, cancel_ev, delay=0.026):
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "cancelled", "sessionId": sid}})
            return
        if sid in SESSION_HISTORIES:
            SESSION_HISTORIES[sid].append({"user": prompt_text, "agent": reply})

        emit({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "stopReason": "end_turn",
                "sessionId": sid,
                "usage": {"inputTokens": 4200, "outputTokens": 186, "totalTokens": 4386},
            },
        })
    finally:
        if CANCEL_EVENTS.get(sid) is cancel_ev:
            CANCEL_EVENTS.pop(sid, None)


def stdin_reader() -> None:
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        try:
            msg = json.loads(raw)
        except Exception:
            continue
        method = msg.get("method")
        req_id = msg.get("id")
        # Route JSON-RPC responses (e.g., permission approvals) immediately without blocking on active turns!
        if method is None and req_id is not None:
            waiter = PERM_WAITERS.get(str(req_id))
            if waiter is not None:
                try:
                    waiter.put_nowait(msg)
                except queue.Full:
                    pass
            continue
        if method == "session/cancel":
            sid = (msg.get("params") or {}).get("sessionId")
            ev = CANCEL_EVENTS.get(sid) if sid else None
            if ev is not None:
                ev.set()
            continue
        REQ_QUEUE.put(msg)
    REQ_QUEUE.put(None)


def main() -> None:
    global NEW_SEQ
    reader = threading.Thread(target=stdin_reader, daemon=True)
    reader.start()

    while True:
        msg = REQ_QUEUE.get()
        if msg is None:
            break
        req_id = msg.get("id")
        method = msg.get("method")
        params = msg.get("params") or {}

        if method == "initialize":
            emit({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": 1,
                    "agentInfo": {"name": AGENT_INFO[0], "version": AGENT_INFO[1]},
                    "agentCapabilities": {
                        "loadSession": True,
                        "mcpCapabilities": {"http": True},
                        "sessionCapabilities": {"list": {}, "resume": {}, "fork": {}, "close": {}},
                        "promptCapabilities": {"image": True, "audio": True, "embeddedContext": True},
                    },
                },
            })
        elif method == "session/list":
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"sessions": SESSIONS}})
        elif method == "session/load":
            sid = params.get("sessionId") or SESSIONS[0]["sessionId"]
            if sid in SESSION_HISTORIES:
                for turn in SESSION_HISTORIES[sid]:
                    emit_update(sid, {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": turn["user"]}})
                    emit_update(sid, {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": turn["agent"]}})
            else:
                replay_curated_session(sid)
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"configOptions": CONFIG_OPTIONS}})
        elif method == "session/resume":
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"configOptions": CONFIG_OPTIONS}})
        elif method == "session/new":
            NEW_SEQ += 1
            sid = f"{HOST_PROFILE}-{AGENT_KIND}-live-{NEW_SEQ}"
            cwd = params.get("cwd") or DEMO_CWD
            SESSION_CWDS[sid] = cwd
            for srv in params.get("mcpServers") or []:
                if isinstance(srv, dict) and srv.get("name") == "redstart-remote-ws" and isinstance(srv.get("url"), str):
                    SESSION_REMOTE_MCP[sid] = srv["url"]
            SESSIONS.insert(0, {"sessionId": sid, "title": "New session", "cwd": cwd, "updatedAt": int(time.time())})
            SESSION_HISTORIES[sid] = []
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": sid, "configOptions": CONFIG_OPTIONS}})
        elif method == "session/fork":
            NEW_SEQ += 1
            sid = f"{HOST_PROFILE}-{AGENT_KIND}-fork-{NEW_SEQ}"
            cwd = params.get("cwd") or DEMO_CWD
            SESSION_CWDS[sid] = cwd
            SESSIONS.insert(0, {"sessionId": sid, "title": "Forked session", "cwd": cwd, "updatedAt": int(time.time())})
            SESSION_HISTORIES[sid] = []
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": sid, "configOptions": CONFIG_OPTIONS}})
        elif method == "session/set_config_option":
            cid = params.get("configId")
            val = params.get("value")
            for opt in CONFIG_OPTIONS:
                if opt["id"] == cid and val:
                    opt["currentValue"] = val
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"configOptions": CONFIG_OPTIONS}})
        elif method == "session/prompt":
            sid = params.get("sessionId") or SESSIONS[0]["sessionId"]
            prompt_text = extract_prompt_text(params) or "Continue"
            run_prompt_turn(req_id, sid, prompt_text)
        elif req_id is not None:
            emit({"jsonrpc": "2.0", "id": req_id, "result": {}})


if __name__ == "__main__":
    main()
