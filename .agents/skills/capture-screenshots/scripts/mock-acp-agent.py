#!/usr/bin/env python3
"""Deterministic mock stdio ACP agent for Redstart showcase screenshots.

Speaks ACP JSON-RPC 2.0 over stdin/stdout with curated multi-agent sessions,
grouped completed tool calls, syntax-highlighted Rust code, and a completed plan
so screenshots never depend on live LLM output or personal conversations.
"""
import json
import os
import sys
import time

AGENT_KIND = sys.argv[1] if len(sys.argv) > 1 else "agy"
DEMO_CWD = sys.argv[2] if len(sys.argv) > 2 else "/tmp/redstart-demo/projects/beacon-api"

AGENT_INFO = {
    "agy": ("Antigravity", "2.1"),
    "claude": ("Claude Code", "1.4"),
    "qwen": ("Qwen Code", "0.9"),
}.get(AGENT_KIND, ("Antigravity", "2.1"))

CONFIG_OPTIONS = [
    {
        "id": "model",
        "name": "Model",
        "category": "model",
        "currentValue": "gemini-3-pro" if AGENT_KIND == "agy" else "claude-sonnet-4",
        "options": [
            {"value": "gemini-3-pro", "name": "Gemini 3 Pro"},
            {"value": "claude-sonnet-4", "name": "Claude Sonnet 4"},
            {"value": "qwen3-coder", "name": "Qwen3 Coder"},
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

SESSIONS = [
    {
        "sessionId": "demo-rate-limiter",
        "title": "Add token-bucket rate limiter",
        "cwd": DEMO_CWD,
        "updatedAt": 1796390000,
    },
    {
        "sessionId": "demo-ws-backoff",
        "title": "Fix WebSocket reconnect backoff",
        "cwd": DEMO_CWD,
        "updatedAt": 1796380000,
    },
    {
        "sessionId": "demo-sqlite-wal",
        "title": "Audit SQLite WAL checkpointing",
        "cwd": DEMO_CWD,
        "updatedAt": 1796370000,
    },
    {
        "sessionId": "demo-axum-layers",
        "title": "Upgrade Axum middleware tower layers",
        "cwd": DEMO_CWD,
        "updatedAt": 1796360000,
    },
    {
        "sessionId": "demo-git-rails",
        "title": "Refactor Git rail lane assignment",
        "cwd": DEMO_CWD,
        "updatedAt": 1796350000,
    },
]

PLAN_STEPS = [
    {"title": "Inspect /api/login handler and middleware", "status": "completed"},
    {"title": "Implement TokenBucketLimiter in src/rate_limit.rs", "status": "completed"},
    {"title": "Wire Retry-After header and Prometheus counter", "status": "completed"},
    {"title": "Run cargo clippy and rate-limit unit tests", "status": "completed"},
]


def emit(obj):
    sys.stdout.write(json.dumps(obj, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def emit_update(sid, update):
    emit({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": update}})


def replay_demo_session(sid):
    emit_update(sid, {
        "sessionUpdate": "user_message_chunk",
        "content": {
            "type": "text",
            "text": "Add a per-IP token bucket rate limiter to /api/login with a 10-request burst and 2 req/sec refill, plus unit tests.",
        },
    })
    tools_turn_1 = [
        ("tc-1", "Read src/main.rs", "read", "completed"),
        ("tc-2", "Read src/rate_limit.rs", "read", "completed"),
        ("tc-3", "Edit src/rate_limit.rs", "edit", "completed"),
        ("tc-4", "Edit tests/rate_limit_tests.rs", "edit", "completed"),
        ("tc-5", "Run cargo test rate_limit", "execute", "completed"),
    ]
    for tid, title, kind, status in tools_turn_1:
        emit_update(sid, {
            "sessionUpdate": "tool_call",
            "toolCallId": tid,
            "title": title,
            "kind": kind,
            "status": status,
        })
    emit_update(sid, {
        "sessionUpdate": "agent_thought_chunk",
        "content": {
            "type": "text",
            "text": "Using a monotonic Instant per-IP map avoids wall-clock jumps and keeps Retry-After deterministic in unit tests.",
        },
    })
    emit_update(sid, {
        "sessionUpdate": "usage_update",
        "size": 1000000,
        "used": 184200,
        "cost": {"amount": 0.42, "currency": "USD"},
    })
    emit_update(sid, {
        "sessionUpdate": "agent_message_chunk",
        "content": {
            "type": "text",
            "text": (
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
                "- **Burst & refill:** Allows a `10`-request burst with `2.0 req/s` refill and returns `Retry-After` on `429`.\n"
                "- **Tests:** All `14/14` unit and integration tests pass (`cargo test`)."
            ),
        },
    })
    emit_update(sid, {
        "sessionUpdate": "user_message_chunk",
        "content": {
            "type": "text",
            "text": "Nice! Can we also expose the rejected count on /metrics?",
        },
    })
    tools_turn_2 = [
        ("tc-6", "Read src/metrics.rs", "read", "completed"),
        ("tc-7", "Edit src/metrics.rs", "edit", "completed"),
        ("tc-8", "Edit src/main.rs", "edit", "completed"),
        ("tc-9", "Run cargo clippy --all-targets -- -D warnings && cargo test", "execute", "completed"),
    ]
    for tid, title, kind, status in tools_turn_2:
        emit_update(sid, {
            "sessionUpdate": "tool_call",
            "toolCallId": tid,
            "title": title,
            "kind": kind,
            "status": status,
        })
    emit_update(sid, {
        "sessionUpdate": "plan",
        "entries": [{"content": s["title"], "status": s["status"]} for s in PLAN_STEPS],
    })
    emit_update(sid, {
        "sessionUpdate": "usage_update",
        "size": 1000000,
        "used": 184200,
        "cost": {"amount": 0.42, "currency": "USD"},
    })
    emit_update(sid, {
        "sessionUpdate": "agent_message_chunk",
        "content": {
            "type": "text",
            "text": (
                "Added `beacon_rate_limit_rejected_total` in `src/metrics.rs` and wired "
                "`record_rejected_rate_limit()` on every `429` response:\n\n"
                "```mermaid\n"
                "flowchart LR\n"
                "  Req[POST /api/login] --> Bucket{TokenBucket}\n"
                "  Bucket -->|allow| OK([200 Auth])\n"
                "  Bucket -->|429| Metrics[(/metrics +1)]\n"
                "```\n\n"
                "> [!TIP]\n"
                "> Refill rate $r = 2\\text{ req/s}$ with burst $B = 10$ verified (`16/16` tests passing, `clippy -D warnings` clean)."
            ),
        },
    })


def main():
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        try:
            msg = json.loads(raw)
        except Exception:
            continue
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
                        "sessionCapabilities": {
                            "list": {},
                            "resume": {},
                            "fork": {},
                            "close": {},
                        },
                        "promptCapabilities": {
                            "image": True,
                            "audio": True,
                            "embeddedContext": True,
                        },
                    },
                },
            })
        elif method == "session/list":
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"sessions": SESSIONS}})
        elif method == "session/load":
            sid = params.get("sessionId") or SESSIONS[0]["sessionId"]
            replay_demo_session(sid)
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"configOptions": CONFIG_OPTIONS}})
        elif method == "session/resume":
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"configOptions": CONFIG_OPTIONS}})
        elif method == "session/new":
            emit({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {"sessionId": "demo-new-session", "configOptions": CONFIG_OPTIONS},
            })
        elif method == "session/set_config_option":
            cid = params.get("configId")
            val = params.get("value")
            for opt in CONFIG_OPTIONS:
                if opt["id"] == cid and val:
                    opt["currentValue"] = val
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"configOptions": CONFIG_OPTIONS}})
        elif method == "session/prompt":
            sid = params.get("sessionId") or SESSIONS[0]["sessionId"]
            if os.environ.get("MOCK_SLOW_PROMPT") == "1":
                emit_update(sid, {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-live-1",
                    "title": "Run cargo test --workspace",
                    "kind": "execute",
                    "status": "in_progress",
                })
                time.sleep(6.0)
                emit_update(sid, {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "tc-live-1",
                    "status": "completed",
                })
                emit_update(sid, {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "All 16 workspace tests passed cleanly (`cargo test` exit 0)."},
                })
                time.sleep(1.0)
            else:
                emit_update(sid, {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "Demo mock agent reply: changes verified and ready."},
                })
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn", "sessionId": sid}})
        elif req_id is not None:
            emit({"jsonrpc": "2.0", "id": req_id, "result": {}})


if __name__ == "__main__":
    main()
