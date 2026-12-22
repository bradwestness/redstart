//! Maud HTML markup for Redstart's Sandboxed Virtual Browser bottom-docked / full-screen pane
//! (`#rs-vdisplay-pane`) and its Workspace action trigger button (`#rs-vdisplay-btn`).

use maud::{Markup, html};

use crate::web::{ICON_REFRESH, ICON_X, lucide};

const ICON_MONITOR: &str = r#"<rect width="20" height="14" x="2" y="3" rx="2"/><line x1="8" x2="16" y1="21" y2="21"/><line x1="12" x2="12" y1="17" y2="21"/>"#;
const ICON_ARROW_LEFT: &str = r#"<path d="m12 19-7-7 7-7"/><path d="M19 12H5"/>"#;
const ICON_ARROW_RIGHT: &str = r#"<path d="M5 12h14"/><path d="m12 5 7 7-7 7"/>"#;
const ICON_HAND: &str = r#"<path d="M18 11V6a2 2 0 0 0-2-2a2 2 0 0 0-2 2"/><path d="M14 10V4a2 2 0 0 0-2-2a2 2 0 0 0-2 2v2"/><path d="M10 10.5V6a2 2 0 0 0-2-2a2 2 0 0 0-2 2v8"/><path d="M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.86-5.99-2.34l-3.6-3.6a2 2 0 0 1 2.83-2.82L7 15"/>"#;
const ICON_PAUSE: &str = r#"<rect x="14" y="4" width="4" height="16" rx="1"/><rect x="6" y="4" width="4" height="16" rx="1"/>"#;
const ICON_PLAY: &str = r#"<polygon points="6 3 20 12 6 21 6 3"/>"#;
const ICON_PLUS: &str = r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#;
const ICON_CHEVRON_DOWN: &str = r#"<path d="m6 9 6 6 6-6"/>"#;
const ICON_MAXIMIZE: &str = r#"<polyline points="15 3 21 3 21 9"/><polyline points="9 21 3 21 3 15"/><line x1="21" x2="14" y1="3" y2="10"/><line x1="3" x2="10" y1="21" y2="14"/>"#;
const ICON_MINIMIZE: &str = r#"<polyline points="4 14 10 14 10 20"/><polyline points="20 10 14 10 14 4"/><line x1="14" x2="21" y1="10" y2="3"/><line x1="3" x2="10" y1="21" y2="14"/>"#;
const ICON_TRASH: &str = r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>"#;

/// Renders the `Virtual Browser` workspace toolbar button next to `Private Shell`.
#[must_use]
pub(crate) fn render_vdisplay_action_btn() -> Markup {
    html! {
        button type="button" class="rs-inspector-action-btn" id="rs-vdisplay-btn"
            title="Open isolated sandboxed Virtual Browser pane (Alt+B)" {
            (lucide(ICON_MONITOR, 13))
            span { "Virtual Browser" }
        }
    }
}

/// Renders the Sandboxed Virtual Browser `<section id="rs-vdisplay-pane">` docked at the bottom
/// of `.rs-main` beneath the composer (resizable via top splitter, hideable while running, and
/// toggleable to full-screen — matching Private Shell `#rs-pty-pane`).
#[must_use]
pub(crate) fn render_vdisplay_pane() -> Markup {
    html! {
        section id="rs-vdisplay-pane"
            class="rs-vdisplay-pane"
            role="region"
            aria-label="Sandboxed Virtual Browser"
            hidden {
            div class="rs-vdisplay-resizer"
                id="rs-vdisplay-resizer"
                role="separator"
                aria-orientation="horizontal"
                aria-label="Resize Virtual Browser pane"
                aria-valuemin="220"
                aria-valuemax="960"
                aria-valuenow="420"
                tabindex="0"
                title="Drag to resize Virtual Browser (double-click to reset)" {}
            header class="rs-vdisplay-hdr" {
                div class="rs-vdisplay-title-wrap" {
                    span class="rs-vdisplay-icon" { (lucide(ICON_MONITOR, 15)) }
                    strong { "Virtual Browser" }
                    span class="rs-vdisplay-badge" id="rs-vdisplay-fp" title="E2EE P-256 ECDH + AES-256-GCM verification fingerprint" { "E2EE" }
                    span class="rs-vdisplay-mode-pill" id="rs-vdisplay-mode-pill" data-mode="disconnected" { "Disconnected" }
                }
                div class="rs-vdisplay-hdr-actions" {
                    select id="rs-vdisplay-select" class="rs-vdisplay-select" aria-label="Active virtual browsers" hidden {}
                    button type="button" class="outline secondary rs-sm-btn" id="rs-vdisplay-new-btn" title="Launch a fresh isolated sandboxed browser" {
                        (lucide(ICON_PLUS, 13))
                        span { "New" }
                    }
                    button type="button" class="rs-icon-btn" id="rs-vdisplay-hide-btn" title="Hide pane (keep browser running)" aria-label="Hide Virtual Browser pane" {
                        (lucide(ICON_CHEVRON_DOWN, 15))
                    }
                    button type="button" class="rs-icon-btn" id="rs-vdisplay-max-btn" title="Maximize to full screen" aria-label="Maximize Virtual Browser" aria-pressed="false" {
                        span class="rs-vdisplay-icon-max" { (lucide(ICON_MAXIMIZE, 14)) }
                        span class="rs-vdisplay-icon-min" hidden { (lucide(ICON_MINIMIZE, 14)) }
                    }
                    button type="button" class="rs-icon-btn" id="rs-vdisplay-close-btn" title="Close Virtual Browser pane" aria-label="Close Virtual Browser" {
                        (lucide(ICON_X, 15))
                    }
                }
            }
            div class="rs-vdisplay-toolbar" {
                div class="rs-vdisplay-nav-btns" {
                    button type="button" class="rs-icon-btn" id="rs-vdisplay-back" title="Back" aria-label="Back" { (lucide(ICON_ARROW_LEFT, 14)) }
                    button type="button" class="rs-icon-btn" id="rs-vdisplay-fwd" title="Forward" aria-label="Forward" { (lucide(ICON_ARROW_RIGHT, 14)) }
                    button type="button" class="rs-icon-btn" id="rs-vdisplay-reload" title="Reload" aria-label="Reload" { (lucide(ICON_REFRESH, 14)) }
                }
                form class="rs-vdisplay-url-form" id="rs-vdisplay-url-form" {
                    input type="text" id="rs-vdisplay-url" class="rs-mono" placeholder="https://example.com or http://127.0.0.1:3000" autocomplete="off" spellcheck="false";
                    button type="submit" class="outline secondary rs-sm-btn rs-vdisplay-go-btn" id="rs-vdisplay-go-btn" { "Go" }
                }
                div class="rs-vdisplay-ctrl-btns" {
                    button type="button" class="rs-sm-btn rs-vdisplay-take-btn" id="rs-vdisplay-take-btn" title="Take interactive control (blocks agent actions)" {
                        (lucide(ICON_HAND, 13))
                        span { "Take Control" }
                    }
                    button type="button" class="outline secondary rs-sm-btn" id="rs-vdisplay-pause-btn" title="Pause agent and user input" {
                        (lucide(ICON_PAUSE, 13))
                        span { "Pause" }
                    }
                    button type="button" class="outline secondary rs-sm-btn" id="rs-vdisplay-handback-btn" title="Hand control back to agent" hidden {
                        (lucide(ICON_PLAY, 13))
                        span { "Hand Back" }
                    }
                    button type="button" class="rs-icon-btn rs-vdisplay-kill-btn" id="rs-vdisplay-kill-btn" title="Close & destroy sandboxed browser" aria-label="Destroy sandboxed browser" {
                        (lucide(ICON_TRASH, 14))
                    }
                }
            }
            div class="rs-vdisplay-banner" id="rs-vdisplay-takeover-banner" role="status" hidden {}
            div class="rs-vdisplay-stage" id="rs-vdisplay-stage" {
                canvas id="rs-vdisplay-canvas" class="rs-vdisplay-canvas" width="1280" height="800" tabindex="0" {}
                div id="rs-vdisplay-reticle" class="rs-vdisplay-reticle" hidden {
                    span class="rs-vdisplay-reticle-ring" {}
                    span class="rs-vdisplay-reticle-label" id="rs-vdisplay-reticle-label" {}
                }
                div id="rs-vdisplay-empty" class="rs-vdisplay-empty" {
                    span class="rs-vdisplay-empty-icon" { (lucide(ICON_MONITOR, 32)) }
                    strong id="rs-vdisplay-empty-title" { "Sandboxed Virtual Browser" }
                    p class="rs-muted" id="rs-vdisplay-empty-msg" {
                        "Isolated headless browser with its own temporary profile. Never touches your physical desktop, cookies, or mouse/keyboard."
                    }
                    button type="button" class="rs-sm-btn rs-btn-accent" id="rs-vdisplay-launch-cta" {
                        (lucide(ICON_PLUS, 14))
                        span { "Launch Sandboxed Browser" }
                    }
                }
            }
            footer class="rs-vdisplay-footer" {
                span class="rs-muted" id="rs-vdisplay-status-hint" { "Isolated sandbox · E2EE live feed · Never touches your real display" }
                span class="rs-muted rs-mono" id="rs-vdisplay-dims" {}
            }
        }
    }
}
