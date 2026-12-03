# Architecture

## Workspace Layout

```text
redstart/
├── crates/
│   ├── redstart-protocol/   # Pure ACP JSON-RPC 2.0 builders, parsers, PairingUri
│   ├── redstart-server/     # Axum + Tokio ACP server, Web UI, SQLite FTS5 store, MCP & QR pairing
│   └── redstart-core/       # Async rustls WebSocket + ACP client exported via Mozilla UniFFI
├── android/                 # Jetpack Compose Material 3 Android client (cc.westness.redstart)
├── assets/                  # Circular navy Redstart brand icons and QR emblem
├── deploy/                  # systemd --user service unit template
├── docs/                    # Wiki documentation (auto-synced to GitHub Wiki)
├── site/                    # Static project site published to redstart.westness.cc
└── scripts/                 # Local Android SDK bootstrap and build/install scripts
```

## Wire Flow

```text
Android Compose UI (PTT + Streaming TTS + Mobile TUI)
        │  Mozilla UniFFI (16 KB aligned .so)
        ▼
redstart-core (Rust async rustls WebSocket + ACP client)
        │  wss://<host>.<tailnet>.ts.net:8444/acp  (Tailscale Serve TLS)
        ▼
redstart-server (Axum + Tokio supervisor, Web UI, SQLite FTS5, MCP, init cache)
        │  JSON-RPC 2.0 over stdio
        ▼
Any ACP Agent (agy acp, claude-code-acp, codex-acp, gemini, opencode…)
```

## Design Principles

- **Protocol-first:** All ACP JSON-RPC message construction and parsing (`initialize`, `session/new`, `session/load`, `session/list`, `session/prompt`, `session/cancel`, `session/set_config_option`, `session/update`, `session/request_permission`, `$/ping`) lives in `redstart-protocol` with unit tests.
- **Single source of truth for client networking:** `redstart-core` owns WebSocket framing, `rustls` TLS (`ring` crypto provider), request/response correlation, and event dispatch so the Android UI stays a thin reactive Compose layer.
- **Strict agent compatibility:** `redstart-server` intercepts and serves cached `initialize` responses per child process lifetime and handles `$/ping` locally, keeping reconnecting clients fast and compatible with single-init ACP servers.
