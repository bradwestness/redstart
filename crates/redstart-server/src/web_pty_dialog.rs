//! Maud HTML markup for the Private Shell (`#rs-pty-dialog`) modal.

use maud::{Markup, html};

use crate::web::{ICON_REFRESH, ICON_X, lucide};

pub(crate) const ICON_TERMINAL: &str =
    r#"<polyline points="4 17 10 11 4 5"/><line x1="12" x2="20" y1="19" y2="19"/>"#;
const ICON_SHIELD_LOCK: &str = r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><rect width="8" height="5" x="8" y="11" rx="1"/><path d="M10 11V9a2 2 0 1 1 4 0v2"/>"#;
const ICON_TRASH: &str = r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>"#;

/// Renders the Private Shell `<dialog id="rs-pty-dialog">` with fingerprinted vendored `xterm.js`
/// asset URLs stored on data attributes for lazy loading on first open.
#[must_use]
pub(crate) fn render_pty_dialog(xterm_css: &str, xterm_js: &str, xterm_fit_js: &str) -> Markup {
    html! {
        dialog id="rs-pty-dialog"
            class="rs-pty-dialog"
            data-xterm-css=(xterm_css)
            data-xterm-js=(xterm_js)
            data-xterm-fit-js=(xterm_fit_js) {
            article class="rs-pty-article" {
                header class="rs-pty-hdr" {
                    div class="rs-pty-title-wrap" {
                        div class="rs-pty-title-row" {
                            span class="rs-pty-shield" { (lucide(ICON_SHIELD_LOCK, 16)) }
                            strong { "Private Shell" }
                            span class="rs-pty-badge" id="rs-pty-fp" title="Ephemeral ECDH P-256 + AES-256-GCM verification fingerprint" { "E2EE" }
                            span class="rs-pty-status" id="rs-pty-status" { "Disconnected" }
                        }
                        div class="rs-pty-subtitle rs-muted rs-mono" id="rs-pty-cwd" {
                            "Agent-blind · E2EE · No history · Never logged or persisted"
                        }
                    }
                    div class="rs-pty-actions" {
                        button type="button" class="rs-icon-btn" id="rs-pty-clear-btn" title="Clear terminal screen" aria-label="Clear terminal screen" {
                            (lucide(ICON_TRASH, 14))
                        }
                        button type="button" class="rs-icon-btn" id="rs-pty-reconnect-btn" title="Reconnect shell" aria-label="Reconnect shell" {
                            (lucide(ICON_REFRESH, 14))
                        }
                        button type="button" class="rs-icon-btn" id="rs-pty-close-btn" title="Close Private Shell (Ctrl+Shift+Q)" aria-label="Close Private Shell" {
                            (lucide(ICON_X, 15))
                        }
                    }
                }
                div class="rs-pty-suggest-bar" id="rs-pty-suggest-bar" hidden {
                    div class="rs-pty-suggest-info" {
                        div class="rs-pty-suggest-label" {
                            "Suggested command (review carefully — never auto-executed)"
                        }
                        div class="rs-pty-suggest-reason rs-muted" id="rs-pty-suggest-reason" hidden {}
                        code class="rs-pty-suggest-cmd rs-mono" id="rs-pty-suggest-cmd" {}
                    }
                    div class="rs-pty-suggest-btns" {
                        button type="button" class="outline secondary rs-sm-btn" id="rs-pty-suggest-insert-btn" title="Paste into shell without pressing Enter" { "Insert" }
                        button type="button" class="rs-sm-btn rs-pty-run-btn" id="rs-pty-suggest-run-btn" title="Confirm and execute command now" { "Run" }
                        button type="button" class="rs-icon-btn" id="rs-pty-suggest-dismiss-btn" title="Dismiss suggestion" aria-label="Dismiss suggestion" { (lucide(ICON_X, 14)) }
                    }
                }
                div class="rs-pty-insecure" id="rs-pty-insecure" hidden {
                    div class="rs-pty-insecure-card" {
                        span class="rs-pty-shield" { (lucide(ICON_SHIELD_LOCK, 28)) }
                        strong { "Secure Context Required for Private Shell" }
                        p class="rs-muted" {
                            "End-to-end encrypted PTY requires HTTPS/WSS (Tailscale HTTPS) or local loopback ("
                            code { "localhost" }
                            " / "
                            code { "127.0.0.1" }
                            ") so browser WebCrypto is available and transport cannot be intercepted on LAN."
                        }
                        pre class="rs-mono rs-pty-setup-cmd" { "tailscale serve --bg https / http://127.0.0.1:9123" }
                        p class="rs-muted" style="font-size:0.78rem;margin:0;" {
                            "Then reopen Redstart using your host’s "
                            code { "https://<host>.<tailnet>.ts.net" }
                            " URL."
                        }
                    }
                }
                div class="rs-pty-stage" id="rs-pty-stage" {}
                footer class="rs-pty-footer" {
                    span class="rs-muted" { "Agent-blind interactive PTY · Esc passes through to shell · Close via × or Ctrl+Shift+Q" }
                    span class="rs-muted rs-mono" id="rs-pty-dims" {}
                }
            }
        }
    }
}
