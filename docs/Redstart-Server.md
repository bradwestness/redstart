# Redstart Server (`redstart-server`)

`redstart-server` is a lightweight, single-binary Rust (Axum + Tokio) server that supervises persistent stdio ACP agent processes, serves the built-in MASH + Pico CSS Web UI, owns the shared SQLite + FTS5 session/message database, exposes workspace/Git/LSP/host inspection, E2EE private shells, sandboxed virtual displays, MCP Hub, and LAN smart speaker APIs, and accepts WebSocket connections from browsers, iOS/iPadOS, and Android clients.

## Endpoints

| Path | Description |
| --- | --- |
| `/`, `/ws`, `/acp` | Web UI (HTTP) and default ACP JSON-RPC 2.0 WebSocket endpoint (echoes requested `Sec-WebSocket-Protocol` subprotocols). |
| `/acp/{agent}`, `/{agent}` | Named ACP agent WebSocket endpoint (lazily spawns the agent on first connection). |
| `/agents`, `/acp/agents` | JSON catalog of all configured and live-discovered ACP agents on this host. |
| `/workspace/*` | Authenticated workspace file tree, file preview/raw/download (with safe worktree/sibling containment), Git status/diff/stage/commit/branch/history/worktrees, and LSP diagnostics. |
| `/api/pty/*`, `/api/vdisplay/*` | End-to-end encrypted interactive terminal (`P-256` + `AES-256-GCM`) and sandboxed virtual browser streams. |
| `/api/mcp-hub/*`, `/mcp` | Tailnet-shared MCP Hub manager and built-in host MCP Streamable HTTP endpoint. |
| `/api/speakers/*`, `/api/voice/*` | LAN Google Cast speaker discovery/announcements, authenticated two-way voice command bridge, and opt-in Alexa webhook. |
| `/api/fleet/*` | Multi-host mesh discovery, unified cross-host sessions/search/inbox/schedules, synced preferences, Worktree Teleport, and Cross-OS Matrix Verify. |
| `/pair`, `/pair.svg` | Branded QR code pairing page and standalone SVG displaying the host's `redstart://connect?...` URI. |
| `/healthz` | Health & version-handshake probe (`status`, `serverVersion`, `apiVersion`, `capabilities`, active agents, connected clients). |

## Subcommands

| Subcommand | Description |
| --- | --- |
| *(none)* | Run `redstart-server` persistently. |
| `redstart-server setup` | Interactive user-level setup wizard (token generation, Tailscale HTTPS, `systemd` / `launchd` / Task Scheduler service, and pairing QR code). |
| `redstart-server pair` | Print a terminal QR code (and optional `--svg` file) for pairing iOS & Android apps. |
| `redstart-server discover` | Scan the local machine for installed ACP-capable CLIs and print their launch specs. |
| `redstart-server probe` | Probe installed ACP agents end-to-end (`--agent`, `--prompt`, `--json`) to verify protocol compatibility. |
| `redstart-server mcp-stdio` | Stdio-to-HTTP bridge forwarding MCP JSON-RPC to local `redstart-server /mcp`. |
| `redstart-server update` | Download, SHA-256-verify, and atomically install the latest tagged `redstart-server` release in place. |

## CLI Options & Environment Variables

| Flag | Env Var | Default | Description |
| --- | --- | --- | --- |
| `--env-file` | `REDSTART_ENV_FILE` | `~/.config/redstart/server.env` | Environment file (`KEY=VALUE`) loaded as fallback defaults. |
| `--bind` | `REDSTART_BIND` | `127.0.0.1:9123` | Local bind address. |
| `--command` | `REDSTART_CMD` | *(auto-discovered)* | Primary ACP agent binary to spawn. |
| `--cwd` | `REDSTART_CWD` | *(inherited)* | Default working directory for spawned agent processes. |
| `--token` | `REDSTART_TOKEN` | *(none)* | Optional shared bearer token (prefer `REDSTART_TOKEN` or `server.env` over CLI flags). |
| `--host-name` | `REDSTART_HOST_NAME` | *(Tailscale/OS hostname)* | Friendly display name shown in multi-host menus and pairing QR codes. |
| `--public-url` | `REDSTART_PUBLIC_URL` | *(auto-detected)* | Explicit public WebSocket URL for `/pair` QR generation (e.g. `wss://host.ts.net:8444/acp`). |
| `--public-path` | `REDSTART_PUBLIC_PATH` | `/acp` | Public Tailscale Serve path for pairing URI generation. |
| `--agent` | — | *(none)* | Add extra named agents (`id=cmd args...` or `id:Label=cmd args...`); repeatable. |
| `--no-auto-discover` | `REDSTART_NO_AUTO_DISCOVER` | `false` | Disable live auto-discovery of installed ACP CLIs on `$PATH`. |
| `--no-mdns` | `REDSTART_NO_MDNS` | `false` | Disable LAN mDNS (`_redstart._tcp.local.`) advertisement. |
| `--tailscale-auth` | `REDSTART_TAILSCALE_AUTH` | `auto` | Zero-token Tailscale identity authentication mode (`auto`, `on`, `off`). |
| `--tailscale-peer-tags` | `REDSTART_TAILSCALE_PEER_TAGS` | *(none)* | Comma-separated Tailscale node tags automatically trusted as mesh peers. |
| `--tailscale-owners` | `REDSTART_TAILSCALE_OWNERS` | *(none)* | Optional comma-separated Tailscale user logins granted full owner access. |
| `--allow-read-root` | `REDSTART_ALLOW_READ_ROOTS` | *(none)* | Additional trusted directories permitted for read-only file preview/download (`:` on Unix, `;` on Windows; repeatable). |
| `--enable-computer-use` | `REDSTART_ENABLE_COMPUTER_USE` | `false` | Opt-in: enable guarded `desktop_*` MCP tools inside the isolated sandboxed virtual browser. |
| `--tts-url` | `REDSTART_TTS_URL` | *(OS TTS fallback)* | Optional self-hosted OpenAI-compatible TTS endpoint (`POST /v1/audio/speech`) for LAN smart speakers. |
| `--tts-voice` | `REDSTART_TTS_VOICE` | `af_heart` | Neural TTS voice name when `REDSTART_TTS_URL` is configured. |
| `--tts-model` | `REDSTART_TTS_MODEL` | `kokoro` | Neural TTS model name when `REDSTART_TTS_URL` is configured. |
| `--tts-api-key` | `REDSTART_TTS_API_KEY` | *(none)* | Optional Bearer API key for `REDSTART_TTS_URL`. |
| `--alexa-skill-id` | `REDSTART_ALEXA_SKILL_ID` | *(disabled)* | Opt-in Alexa Custom Skill ID (`amzn1.ask.skill.*`) enabling `POST /api/voice/alexa`. |
| `-- <args...>` | — | *(agent default)* | Trailing arguments forwarded to the primary agent command. |

## Workspace Read Containment (`file://` Links & Worktrees)

Read-only workspace preview/media/download endpoints automatically allow:
- The active session `cwd`, linked Git worktrees (and main checkout), and other active/known Redstart session CWDs.
- Sibling project directories inside nested `$HOME` project containers (for example `~/source/repos/<sibling>` when working in `~/source/repos/<repo>`).
- Safe agent artifact folders (such as `~/.gemini/antigravity-cli/brain`, `~/.claude/plans`, `~/.codex/plans`), excluding `.system_generated`.
- Explicit directories configured via `--allow-read-root` / `REDSTART_ALLOW_READ_ROOTS`.

Symlink escapes, `$HOME`/system/depth-1 personal folder expansion (`~/Documents`, `~/Desktop`, etc.), and sensitive credential stores (`.ssh`, `.aws`, `.gnupg`, `.kube`, `.config/redstart`, `.local/share/redstart`) are always blocked outside `cwd`.

## Live Multi-Agent Auto-Discovery

By default, `redstart-server` scans your system `$PATH` (plus standard user, Homebrew, and npm binary directories across Linux, macOS, and Windows) whenever `/agents` is queried—so installing a new ACP CLI makes it appear automatically across Web, iOS, and Android without restarting the server.

```bash
redstart-server discover
```

## Using Other ACP Agents

`redstart-server` is agent-agnostic and caches the ACP `initialize` result per child process lifetime. Reconnecting or concurrent clients receive the cached `initialize` response with their own request ID without re-sending `initialize` to stricter single-init agents.

```bash
# Antigravity (default)
redstart-server --cwd ~/source/repos

# Claude Code ACP adapter
redstart-server --command claude-code-acp --cwd ~/source/repos

# Codex ACP adapter
redstart-server --command codex-acp --cwd ~/source/repos

# Gemini CLI
redstart-server --command gemini --cwd ~/source/repos -- --experimental-acp

# OpenCode
redstart-server --command opencode --cwd ~/source/repos -- acp

# Oh My Pi (omp)
redstart-server --command omp --cwd ~/source/repos
```

## Persistent Agent Environment Variables (`agent.env`)

Background services (`launchd` on macOS, `systemd --user` on Linux, Task Scheduler on Windows) do not source interactive shell profiles (`~/.zshrc`, `~/.bashrc`). To pass cloud/LLM provider settings (e.g. Vertex AI, Bedrock, proxies, custom CA certs) to spawned ACP agents without editing OS service files:

- Put shared variables in `~/.config/redstart/agent.env` (Windows: `%APPDATA%\redstart\agent.env`, owner-only `0600`).
- Put per-agent overrides in `~/.config/redstart/agent.<id>.env` (for example `agent.omp.env` or `agent.opencode.env`).
- `redstart-server setup` automatically captures common exported provider variables into `agent.env` (without overwriting existing entries) and warns if a discovered agent is wrapped by a shell function or alias in your rc file.
- `redstart-server` reloads `agent.env` / `agent.<id>.env` on every agent spawn and exposes `POST /api/agents/{id}/restart` to respawn a single agent subprocess immediately without restarting the server. `REDSTART_*` server secrets (such as `REDSTART_TOKEN`) are never forwarded to child processes.

## Pairing Subcommand

```bash
redstart-server pair \
  --cwd ~/source/repos \
  --path /acp \
  --svg ./redstart-pair.svg
```

If `--url` is omitted, `redstart-server pair` auto-detects your Tailscale MagicDNS hostname via `tailscale status --self --json`.
