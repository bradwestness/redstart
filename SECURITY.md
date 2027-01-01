# Security Policy

## Security Model

Redstart is designed to run strictly inside a private zero-trust network (such as a Tailscale tailnet via `tailscale serve`).

- **Loopback-first server:** `redstart-server` binds to `127.0.0.1` by default and should never be exposed directly to the public internet without strong authentication (`REDSTART_TOKEN` / Tailscale identity) and TLS.
- **Workspace read containment:** File preview, raw media, and download endpoints enforce both lexical and canonical path checks, permitting only the active session `cwd`, linked Git worktrees, safe nested project sibling directories, and explicit `--allow-read-root` overrides while blocking symlink escapes and sensitive credential stores (`.ssh`, `.aws`, `.gnupg`, `.kube`, `.config/redstart`, `.local/share/redstart`, `.system_generated`).
- **End-to-end encrypted shells & sandboxed displays:** Private Shell PTY sessions and Virtual Browser streams establish ephemeral `P-256` ECDH + `HKDF-SHA256` + `AES-256-GCM` keys; Virtual Browser sessions run in isolated sandbox contexts and never attach to a physical desktop display.
- **Zero-cloud LAN speakers & opt-in webhooks:** Google Cast announcements stream only to validated RFC1918 LAN targets over an ephemeral, target-IP-locked listener with a 128-bit random one-time clip token. The optional Alexa webhook (`POST /api/voice/alexa`) is disabled (`404`) by default unless `REDSTART_ALEXA_SKILL_ID` is configured, and enforces constant-time `applicationId` verification on top of standard Redstart authentication.

## Supported Versions

Security fixes are provided for the latest release line of Redstart.

| Version | Supported |
| :--- | :--- |
| `1.x` (planned GA) | Active security support |
| `0.12.x` (current release) | Active security fixes until `1.0.0` |
| `< 0.12` | Unsupported |

## Reporting a Vulnerability

**Please do not report security vulnerabilities through public GitHub issues.**

Please report suspected vulnerabilities privately using **[GitHub Security Advisories](https://github.com/bradwestness/redstart/security/advisories/new)**.

When reporting, please include:
- Affected component (`redstart-server`, `redstart-core`, `redstart-protocol`, `android/`, or `ios/`) and version/commit
- A concise reproduction
- Impact assessment

We will acknowledge receipt promptly and coordinate a fix and disclosure timeline with you.
