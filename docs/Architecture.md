# Architecture

## Workspace Layout

```text
redstart/
├── crates/
│   ├── redstart-protocol/   # Pure ACP JSON-RPC 2.0 builders, parsers, handshake, E2EE PTY crypto, PairingUri
│   ├── redstart-server/     # Axum + Tokio ACP host server, MASH Web UI, SQLite FTS5 store, LSP, MCP Hub, Cast speakers & QR pairing
│   └── redstart-core/       # Async rustls WebSocket + ACP client core exported via Mozilla UniFFI (Kotlin + Swift)
├── android/                 # Native Jetpack Compose Material 3 Android client (cc.westness.redstart)
├── ios/                     # Native SwiftUI iOS & iPadOS 18+ client (XcodeGen + RedstartCoreFFI.xcframework)
├── assets/                  # Brand icons, QR emblem, store assets, and README screenshots
├── deploy/                  # systemd --user service unit template
├── docs/                    # Wiki documentation (auto-synced to GitHub Wiki)
├── site/                    # Static landing site + API docs published to redstart.westness.cc
└── scripts/                 # Cross-platform installers, iOS/Android build scripts, and CI gates
```

## Wire Flow

```text
Web UI (Maud + Pico CSS + HTMX + oxc-compiled TypeScript)
Android (Jetpack Compose)  ──► Mozilla UniFFI (.so, 16 KB ELF aligned)
iOS / iPadOS (SwiftUI 18+) ──► Mozilla UniFFI (RedstartCoreFFI.xcframework)
                                        │
                                        ▼
                       redstart-core (Rust rustls WS + ACP client)
                                        │
              wss://<host>.<tailnet>.ts.net:8444/acp  (Tailscale Serve TLS)
                                        │
                                        ▼
      redstart-server (Axum + Tokio supervisor, Web UI, SQLite FTS5,
                       Workspace/Git/LSP, E2EE PTY, Virtual Display,
                       Host Mesh, MCP Hub, Push/Cast Speakers, Init Cache)
                                        │
                              JSON-RPC 2.0 over stdio
                                        │
                                        ▼
        Any ACP Agent (agy acp, claude-code-acp, codex-acp, gemini, opencode, goose, qwen, omp…)
```

## Design Principles

- **Protocol-first (`redstart-protocol`):** All ACP JSON-RPC message construction, response parsing, streaming Markdown healing, unified diff parsing, E2EE PTY framing (`P-256` ECDH + `HKDF-SHA256` + `AES-256-GCM`), and version handshake evaluation live in pure Rust with unit tests and zero platform dependencies.
- **Single source of truth for mobile networking (`redstart-core`):** Both the Android and iOS apps share the exact same Rust `rustls` WebSocket client, request/response correlation, reconnect backoff, domain-slot cancellation, and Markdown/diff helpers via Mozilla UniFFI—keeping the Kotlin and Swift layers focused on native UI.
- **Monotonic API handshake & mixed-version compatibility:** Mobile store releases (App Store & Google Play) can lag server upgrades by days. `redstart-protocol` negotiates compatibility using monotonic integer `apiVersion` / `minClientApiVersion` fields plus additive `SERVER_CAPABILITIES` strings in `initialize._meta.redstart` and `/healthz`—decoupled from SemVer release numbers so `0.12.x` and `1.x` clients and servers interoperate gracefully.
- **Strict agent compatibility:** `redstart-server` intercepts and serves cached `initialize` responses per child process lifetime and handles `$/ping` locally, keeping reconnecting and concurrent clients fast and compatible with single-init ACP servers.
- **Zero-cloud privacy by default:** `redstart-server` binds to `127.0.0.1` by default, authenticates via Tailscale MagicDNS identity or bearer token, sandboxes virtual browser sessions away from physical desktops, and streams LAN smart speaker audio directly to the target RFC1918 speaker IP over an ephemeral, token-locked listener.
