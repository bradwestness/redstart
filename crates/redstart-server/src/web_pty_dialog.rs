//! Maud HTML markup for the Private Shell (`#rs-pty-pane`) bottom-docked / full-screen pane.

use maud::{Markup, html};

use crate::web::{ICON_X, lucide};

pub(crate) const ICON_TERMINAL: &str =
    r#"<polyline points="4 17 10 11 4 5"/><line x1="12" x2="20" y1="19" y2="19"/>"#;
const ICON_SHIELD_LOCK: &str = r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><rect width="8" height="5" x="8" y="11" rx="1"/><path d="M10 11V9a2 2 0 1 1 4 0v2"/>"#;
const ICON_ERASER: &str = r#"<path d="m7 21-4.3-4.3c-1-1-1-2.5 0-3.4l9.6-9.6c1-1 2.5-1 3.4 0l5.6 5.6c1 1 1 2.5 0 3.4L13 21"/><path d="M22 21H7"/><path d="m5 11 9 9"/>"#;
const ICON_PLUG_ZAP: &str = r#"<path d="M6.3 20.3a2.4 2.4 0 0 0 3.4 0L12 18l-6-6-2.3 2.3a2.4 2.4 0 0 0 0 3.4Z"/><path d="m2 22 3-3"/><path d="M7.5 13.5 10 11"/><path d="M10.5 16.5 13 14"/><path d="m18 3-4 4h6l-4 4"/>"#;
const ICON_MAXIMIZE: &str = r#"<polyline points="15 3 21 3 21 9"/><polyline points="9 21 3 21 3 15"/><line x1="21" x2="14" y1="3" y2="10"/><line x1="3" x2="10" y1="21" y2="14"/>"#;
const ICON_MINIMIZE: &str = r#"<polyline points="4 14 10 14 10 20"/><polyline points="20 10 14 10 14 4"/><line x1="14" x2="21" y1="10" y2="3"/><line x1="3" x2="10" y1="21" y2="14"/>"#;
const ICON_CHEVRON_DOWN: &str = r#"<path d="m6 9 6 6 6-6"/>"#;

/// Renders the Private Shell `<section id="rs-pty-pane">` docked at the bottom of `.rs-main`
/// (resizable via top splitter, toggleable to full-screen) with fingerprinted vendored `xterm.js`
/// asset URLs stored on data attributes for lazy loading on first open.
#[must_use]
pub(crate) fn render_pty_pane(xterm_css: &str, xterm_js: &str, xterm_fit_js: &str) -> Markup {
    html! {
        section id="rs-pty-pane"
            class="rs-pty-pane"
            role="region"
            aria-label="Private Shell"
            data-xterm-css=(xterm_css)
            data-xterm-js=(xterm_js)
            data-xterm-fit-js=(xterm_fit_js)
            hidden {
            div class="rs-pty-resizer"
                id="rs-pty-resizer"
                role="separator"
                aria-orientation="horizontal"
                aria-label="Resize Private Shell pane"
                aria-valuemin="180"
                aria-valuemax="900"
                aria-valuenow="320"
                tabindex="0"
                title="Drag to resize terminal (double-click to reset)" {}
            header class="rs-pty-hdr" {
                div class="rs-pty-title-wrap" {
                    div class="rs-pty-title-row" {
                        span class="rs-pty-shield" { (lucide(ICON_SHIELD_LOCK, 15)) }
                        strong { "Private Shell" }
                        span class="rs-pty-badge" id="rs-pty-fp" title="Ephemeral ECDH P-256 + AES-256-GCM verification fingerprint" { "E2EE" }
                        span class="rs-pty-status" id="rs-pty-status" { "Disconnected" }
                        span class="rs-pty-prog-pill" id="rs-pty-prog-status" hidden {}
                    }
                    div class="rs-pty-subtitle rs-muted rs-mono" id="rs-pty-cwd" {
                        "Agent-blind · E2EE · No history · Never logged or persisted"
                    }
                }
                div class="rs-pty-actions" {
                    button type="button" class="rs-icon-btn" id="rs-pty-clear-btn" title="Clear terminal screen" aria-label="Clear terminal screen" {
                        (lucide(ICON_ERASER, 14))
                    }
                    button type="button" class="rs-icon-btn" id="rs-pty-reconnect-btn" title="Restart shell (new E2EE session)" aria-label="Restart shell" {
                        (lucide(ICON_PLUG_ZAP, 14))
                    }
                    button type="button" class="rs-icon-btn" id="rs-pty-hide-btn" title="Hide pane (keep shell running)" aria-label="Hide Private Shell pane" {
                        (lucide(ICON_CHEVRON_DOWN, 15))
                    }
                    button type="button" class="rs-icon-btn" id="rs-pty-max-btn" title="Maximize to full screen" aria-label="Maximize Private Shell" aria-pressed="false" {
                        span class="rs-pty-icon-max" { (lucide(ICON_MAXIMIZE, 14)) }
                        span class="rs-pty-icon-min" hidden { (lucide(ICON_MINIMIZE, 14)) }
                    }
                    button type="button" class="rs-icon-btn" id="rs-pty-close-btn" title="Close Private Shell (Ctrl+Shift+Q)" aria-label="Close Private Shell" {
                        (lucide(ICON_X, 15))
                    }
                }
            }
            div class="rs-pty-tabbar" id="rs-pty-tabbar" role="tablist" aria-label="Private Shell tabs" {}
            div class="rs-pty-close-confirm" id="rs-pty-close-confirm" role="alertdialog" aria-label="Confirm closing active Private Shell" hidden {
                span class="rs-pty-close-confirm-msg" id="rs-pty-close-confirm-msg" {
                    "A process is still running in this shell. Closing will terminate it."
                }
                div class="rs-pty-close-confirm-btns" {
                    button type="button" class="outline secondary rs-sm-btn" id="rs-pty-close-keep-btn" { "Keep running" }
                    button type="button" class="rs-sm-btn rs-pty-danger-btn" id="rs-pty-close-force-btn" { "Terminate & Close" }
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
            (render_pty_insecure_card())
            div class="rs-pty-stage" id="rs-pty-stage" {}
            footer class="rs-pty-footer" {
                span class="rs-muted" { "Agent-blind interactive PTY · Esc passes through · Type exit or Ctrl+D to close" }
                span class="rs-muted rs-mono" id="rs-pty-dims" {}
            }
        }
    }
}

fn render_pty_insecure_card() -> Markup {
    html! {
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
    }
}
