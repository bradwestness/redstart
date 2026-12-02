# Security Policy

## Security Model

Redstart is designed to run strictly inside a private zero-trust network (such as a Tailscale tailnet via `tailscale serve`). `redstart-bridge` binds to `127.0.0.1` by default and should never be exposed directly to the public internet without strong authentication (`--token` and TLS).

## Supported Versions

Security fixes are provided for the latest release line of Redstart.

| Version | Supported |
| :--- | :--- |
| `0.x` (pre-release) | Best effort on `main` |

## Reporting a Vulnerability

**Please do not report security vulnerabilities through public GitHub issues.**

Please report suspected vulnerabilities privately using **[GitHub Security Advisories](https://github.com/bradwestness/redstart/security/advisories/new)**.

When reporting, please include:
- Affected component (`redstart-bridge`, `redstart-core`, `redstart-protocol`, or `android/`) and version/commit
- A concise reproduction
- Impact assessment

We will acknowledge receipt promptly and coordinate a fix and disclosure timeline with you.
