use maud::{DOCTYPE, Markup, PreEscaped, html};

use crate::web_assets;
use crate::web_attention_partial::ICON_BELL;
use crate::web_schedules::render_schedules_dialog;

/// Renders a crisp inline Lucide SVG icon (24x24 viewBox, stroke-width 2).
pub(crate) fn lucide(path: &str, size: u8) -> Markup {
    html! {
        svg xmlns="http://www.w3.org/2000/svg"
            width=(size)
            height=(size)
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
            style="display:block;flex-shrink:0;" {
            (PreEscaped(path))
        }
    }
}

const ICON_PLUS: &str = r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#;
const ICON_MENU: &str = r#"<line x1="4" x2="20" y1="12" y2="12"/><line x1="4" x2="20" y1="6" y2="6"/><line x1="4" x2="20" y1="18" y2="18"/>"#;
const ICON_QR: &str = r#"<rect width="5" height="5" x="3" y="3" rx="1"/><rect width="5" height="5" x="16" y="3" rx="1"/><rect width="5" height="5" x="3" y="16" rx="1"/><path d="M21 16h-3a2 2 0 0 0-2 2v3"/><path d="M21 21v.01"/><path d="M12 7v3a2 2 0 0 1-2 2H7"/><path d="M3 12h.01"/><path d="M12 3h.01"/><path d="M12 16v.01"/><path d="M16 12h1"/><path d="M21 12v.01"/><path d="M12 21v-1"/>"#;
const ICON_DOWNLOAD: &str = r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" x2="12" y1="15" y2="3"/>"#;
const ICON_PANEL_RIGHT_CLOSE: &str = r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M15 3v18"/><path d="m8 9 3 3-3 3"/>"#;
pub(crate) const ICON_REFRESH: &str = r#"<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>"#;
const ICON_IMAGE_PLUS: &str = r#"<path d="M16 5h6"/><path d="M19 2v6"/><path d="M21 11.5V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7.5"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/><circle cx="9" cy="9" r="2"/>"#;
const ICON_SEND: &str = r#"<path d="M3.714 3.048a.498.498 0 0 0-.683.627l2.843 7.627a2 2 0 0 1 0 1.396l-2.842 7.627a.498.498 0 0 0 .682.627l18-8.5a.5.5 0 0 0 0-.904z"/><path d="M6 12h16"/>"#;
const ICON_SQUARE: &str = r#"<rect width="14" height="14" x="5" y="5" rx="2"/>"#;
const ICON_X: &str = r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#;
const ICON_CLOCK: &str = r#"<circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/>"#;
const ICON_INFO: &str =
    r#"<circle cx="12" cy="12" r="10"/><path d="M12 16v-4"/><path d="M12 8h.01"/>"#;
pub(crate) const ICON_FOLDER: &str = r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#;
pub(crate) const ICON_ARROW_UP: &str = r#"<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>"#;
pub(crate) const ICON_ARROW_DOWN: &str = r#"<path d="M12 5v14"/><path d="m19 12-7 7-7-7"/>"#;
const ICON_VOLUME_X: &str = r#"<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><line x1="22" x2="16" y1="9" y2="15"/><line x1="16" x2="22" y1="9" y2="15"/>"#;
const ICON_SLIDERS: &str = r#"<line x1="21" x2="14" y1="4" y2="4"/><line x1="10" x2="3" y1="4" y2="4"/><line x1="21" x2="12" y1="12" y2="12"/><line x1="8" x2="3" y1="12" y2="12"/><line x1="21" x2="16" y1="20" y2="20"/><line x1="12" x2="3" y1="20" y2="20"/><line x1="14" x2="14" y1="2" y2="6"/><line x1="8" x2="8" y1="10" y2="14"/><line x1="16" x2="16" y1="18" y2="22"/>"#;
const ICON_CHEVRONS_UP_DOWN: &str = r#"<path d="m7 15 5 5 5-5"/><path d="m7 9 5-5 5 5"/>"#;

/// Renders the MASH-stack + Pico CSS Redstart Web UI shell with fingerprinted static assets.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn render_web_ui(host_name: &str, default_cwd: &str, base_prefix: &str) -> Markup {
    let assets = web_assets::urls(base_prefix);
    let favicon_href = format!("{base_prefix}/favicon.ico");
    let schedules_post_url = format!("{base_prefix}/partials/schedules");

    html! {
        (DOCTYPE)
        html lang="en" data-theme="dark" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1, interactive-widget=resizes-content";
                title { "Redstart — " (host_name) }
                link id="rs-favicon" rel="icon" type="image/png" href=(favicon_href);
                link rel="stylesheet" href=(assets.pico_css);
                link rel="stylesheet" href=(assets.web_css);
                script type="importmap" { (PreEscaped(&assets.import_map_json)) }
                script src=(assets.htmx_js) {}
            }
            body {
                div class="rs-shell"
                    data-base-prefix=(base_prefix)
                    data-default-cwd=(default_cwd)
                    data-server-version=(crate::SERVER_VERSION)
                    data-api-version=(redstart_protocol::CURRENT_SERVER_API_VERSION) {
                    // Left Sidebar: Agents, Search, Filters, Sessions
                    aside class="rs-sidebar" {
                        div class="rs-brand" {
                            button type="button" class="rs-brand-trigger" id="rs-host-switcher-btn" title="Switch Redstart host" aria-label="Switch Redstart host" {
                                img src=(favicon_href) alt="Redstart" class="rs-logo";
                                div style="min-width:0;text-align:left;flex:1;" {
                                    strong { "Redstart" }
                                    div class="rs-muted rs-mono rs-brand-host-row" id="rs-host-label" {
                                        span class="rs-host-label-text" { (host_name) }
                                        (lucide(ICON_CHEVRONS_UP_DOWN, 12))
                                    }
                                }
                            }
                            button type="button" class="outline secondary rs-icon-btn" id="rs-new-session-btn" title="New session" aria-label="New session" { (lucide(ICON_PLUS, 18)) }
                        }

                        div class="rs-section" style="padding:0.45rem 0.75rem;" {
                            div class="rs-chips" id="rs-agent-chips" {}
                        }

                        div class="rs-section" {
                            input type="search" id="rs-search-input" placeholder="Search sessions & messages…" autocomplete="off";
                            div class="rs-chips" id="rs-filter-chips" {
                                button type="button" class="rs-chip active" data-filter="recent" { "Recent" }
                                button type="button" class="rs-chip" data-filter="pinned" { "Pinned" }
                                button type="button" class="rs-chip" data-filter="archived" { "Archived" }
                                button type="button" class="rs-chip" data-filter="all" { "All" }
                            }
                        }

                        div class="rs-session-list" id="rs-session-list" {
                            div class="rs-muted" { "Connecting…" }
                        }

                        div class="rs-sidebar-footer rs-sidebar-dock" {
                            button type="button" class="rs-dock-btn" id="rs-side-schedules-btn" title="Scheduled Tasks" aria-label="Scheduled Tasks" {
                                (lucide(ICON_CLOCK, 16))
                                span { "Tasks" }
                            }
                            button type="button" class="rs-dock-btn" id="rs-side-prefs-btn" title="Preferences & Appearance" aria-label="Preferences" {
                                (lucide(ICON_SLIDERS, 16))
                                span { "Prefs" }
                            }
                            button type="button" class="rs-dock-btn" id="rs-side-pair-btn" title="Show Pairing QR" aria-label="Show Pairing QR" {
                                (lucide(ICON_QR, 16))
                                span { "Pair QR" }
                            }
                            button type="button" class="rs-dock-btn" id="rs-about-btn" title=(format!("About Redstart v{}", crate::SERVER_VERSION)) aria-label="About Redstart" {
                                (lucide(ICON_INFO, 16))
                                span { "About" }
                            }
                        }
                    }

                    // Center Main Conversation Pane
                    main class="rs-main" {
                        header class="rs-topbar" {
                            button type="button" class="outline secondary rs-icon-btn rs-mobile-only" id="rs-menu-btn" title="Sessions & Agents" aria-label="Open sidebar" { (lucide(ICON_MENU, 18)) }
                            div class="rs-title-block" {
                                strong id="rs-session-title" { "Redstart" }
                                div class="rs-title-meta" {
                                    button type="button" class="rs-topbar-cwd rs-mono" id="rs-topbar-cwd" title=(default_cwd) aria-label="Toggle workspace panel" {
                                        (lucide(ICON_FOLDER, 12))
                                        span id="rs-topbar-cwd-text" { (default_cwd) }
                                    }
                                    span class="rs-title-sep" id="rs-topbar-cwd-sep" { "·" }
                                    span class="rs-muted rs-mono" id="rs-conn-status" { "Connecting…" }
                                }
                            }
                            div class="rs-topbar-actions" {
                                (crate::web_fleet_partial::render_fleet_topbar_button())
                                button type="button" class="outline secondary rs-icon-btn rs-inbox-btn" id="rs-inbox-btn" title="Needs attention inbox" aria-label="Needs attention inbox" aria-expanded="false" {
                                    (lucide(ICON_BELL, 18))
                                    span id="rs-inbox-badge" class="rs-inbox-badge" hidden {}
                                }
                                button type="button" class="outline secondary rs-icon-btn rs-usage-ring-btn" id="rs-usage-pill" title="Inspect context usage & account quota" aria-label="Inspect context usage and account quota" aria-expanded="false" hidden {}
                                button type="button" class="outline secondary rs-icon-btn" id="rs-tts-btn" title="Spoken Replies (Off)" aria-label="Toggle spoken replies" { (lucide(ICON_VOLUME_X, 18)) }
                                button type="button" class="outline secondary rs-icon-btn" id="rs-ws-toggle-btn" title="Hide workspace panel" aria-label="Toggle workspace panel" { (lucide(ICON_PANEL_RIGHT_CLOSE, 18)) }
                            }
                        }

                        div class="rs-usage-popover" id="rs-usage-popover" role="region" aria-label="Context and usage inspector" hidden {}
                        div class="rs-attention-popover" id="rs-attention-popover" role="region" aria-label="Needs attention inbox" hidden { div id="rs-attention-popover-body" {} }
                        div id="rs-attention-host" hx-sync="this:queue all" {}

                        div class="rs-continue-banner" id="rs-continue-banner" hidden {
                            span id="rs-continue-msg" { "Connection paused." }
                            button type="button" class="rs-sm-btn" id="rs-continue-btn" { "Continue here" }
                        }

                        div class="rs-continue-banner" id="rs-compat-banner" role="status" hidden {
                            span id="rs-compat-msg" {}
                            div style="display:flex;align-items:center;gap:0.4rem;flex-shrink:0;" {
                                button type="button" class="rs-sm-btn" id="rs-compat-reload-btn" style="display:inline-flex;align-items:center;gap:0.3rem;" {
                                    (lucide(ICON_REFRESH, 14))
                                    span { "Reload" }
                                }
                                button type="button" class="outline secondary rs-icon-btn" id="rs-compat-dismiss-btn" title="Dismiss notice" aria-label="Dismiss compatibility notice" {
                                    (lucide(ICON_X, 14))
                                }
                            }
                        }

                        div class="rs-timeline-wrap" {
                            div class="rs-timeline" id="rs-timeline" {}
                            button type="button" class="rs-jump-latest-btn" id="rs-jump-latest-btn" aria-hidden="true" tabindex="-1" disabled {
                                (lucide(ICON_ARROW_DOWN, 14))
                                span { "Jump to latest" }
                            }
                        }

                        div class="rs-plan-bar" id="rs-plan-bar" hidden {}

                        footer class="rs-composer-dock" {
                            div class="rs-live-progress" id="rs-live-progress" hidden {}
                            div class="rs-slash-popup" id="rs-slash-popup" hidden {}
                            div class="rs-config-popover" id="rs-config-popover" role="listbox" aria-label="Session configuration options" hidden {}
                            div class="rs-status-strip" id="rs-status-strip" {
                                span class="rs-activity-pill" id="rs-activity-pill" hidden {}
                                button type="button" class="rs-plan-chip rs-mono" id="rs-plan-chip" hidden {}
                                span class="rs-branch-pill rs-mono" id="rs-branch-pill" hidden {}
                                div class="rs-config-chips" id="rs-config-chips" {}
                            }
                            div class="rs-queue-tray" id="rs-queue-tray" hidden {}
                            div class="rs-pending-row" id="rs-pending-row" hidden {}
                            form class="rs-composer-row" id="rs-composer-form" {
                                label class="rs-attach-btn" title="Attach image or file (or drop anywhere)" aria-label="Attach image or file" {
                                    input type="file" id="rs-image-input" multiple hidden;
                                    (lucide(ICON_IMAGE_PLUS, 18))
                                }
                                textarea id="rs-prompt-input" rows="2" enterkeyhint="send" placeholder="Message, /command, or @file…" {}
                                button type="button" id="rs-send-btn" class="rs-primary-btn" data-mode="send" title="Send" aria-label="Send" { (lucide(ICON_SEND, 20)) }
                                button type="button" id="rs-stop-btn" class="secondary rs-stop-btn" title="Stop turn" aria-label="Stop turn" aria-hidden="true" tabindex="-1" disabled { (lucide(ICON_SQUARE, 18)) }
                            }
                        }
                    }

                    // Right Workspace Inspector Pane (Changes, History & Host rendered as HTMX Maud partials)
                    aside class="rs-inspector" id="rs-inspector" {
                        div class="rs-inspector-resizer" id="rs-inspector-resizer" role="separator" aria-orientation="vertical" aria-label="Resize workspace panel" aria-valuemin="260" aria-valuemax="680" aria-valuenow="340" tabindex="0" title="Drag to resize workspace panel (double-click to reset)" {}
                        div class="rs-inspector-header" {
                            div style="min-width:0;flex:1;" {
                                strong { "Workspace" }
                                div class="rs-muted rs-mono" id="rs-ws-cwd" style="white-space:nowrap;overflow:hidden;text-overflow:ellipsis;" { (default_cwd) }
                            }
                            button type="button" class="outline secondary rs-icon-btn" id="rs-ws-refresh-btn" title="Refresh workspace" aria-label="Refresh workspace" { (lucide(ICON_REFRESH, 16)) }
                        }
                        div class="rs-chips rs-inspector-tabs" id="rs-inspector-tabs" {
                            button type="button" class="rs-chip active" data-tab="changes" { "Changes" }
                            button type="button" class="rs-chip" data-tab="files" { "Files" }
                            button type="button" class="rs-chip" data-tab="history" { "History" }
                            button type="button" class="rs-chip" data-tab="host" { "Host" }
                        }
                        div class="rs-inspector-body" id="rs-inspector-body" {
                            div class="rs-inspector-panel" id="rs-inspector-panel-changes" data-panel="changes" hx-sync="this:replace" {
                                div class="rs-muted" { "Loading workspace…" }
                            }
                            div class="rs-inspector-panel" id="rs-inspector-panel-files" data-panel="files" hidden {}
                            div class="rs-inspector-panel" id="rs-inspector-panel-history" data-panel="history" hx-sync="this:replace" hidden {
                                div class="rs-muted" { "Loading git history…" }
                            }
                            div class="rs-inspector-panel" id="rs-inspector-panel-host" data-panel="host" hx-sync="this:replace" hidden {
                                div class="rs-muted" { "Loading host stats…" }
                            }
                        }
                    }
                    div class="rs-drawer-backdrop" id="rs-drawer-backdrop" {}
                    div class="rs-drop-overlay" id="rs-drop-overlay" hidden {
                        div class="rs-drop-card" {
                            div style="color:var(--rs-accent);margin-bottom:0.35rem;" { (lucide(ICON_IMAGE_PLUS, 34)) }
                            strong { "Drop files to attach" }
                            div class="rs-muted" { "Images, videos, audio, PDFs, or text/code files will attach to this session’s composer" }
                        }
                    }
                }
                (render_dialogs(&favicon_href, &schedules_post_url, base_prefix))
                script type="module" src=(assets.entry_module_js) {}
            }
        }
    }
}

#[allow(clippy::too_many_lines)]
fn render_dialogs(favicon_href: &str, schedules_post_url: &str, base_prefix: &str) -> Markup {
    html! {
        dialog id="rs-new-session-dialog" {
            article style="max-width: 560px; width: 92vw;" {
                header {
                    button type="button" aria-label="Close" rel="prev" id="rs-new-session-close" {}
                    strong { "New Session" }
                }
                form id="rs-new-session-form" style="margin:0;display:flex;flex-direction:column;gap:0.7rem;" {
                    label style="margin:0;" {
                        "Working directory"
                        input type="text" id="rs-new-cwd-input" class="rs-mono" placeholder="/path/to/repo (Tab to autocomplete)" autocomplete="off" style="margin-top:0.3rem;margin-bottom:0;font-size:0.85rem;";
                    }
                    div class="rs-dir-browser" id="rs-dir-browser" {
                        div class="rs-dir-bar" {
                            span id="rs-dir-current" class="rs-mono rs-muted" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;flex:1;min-width:0;" { "/" }
                            div style="display:flex;gap:0.3rem;flex-shrink:0;" {
                                button type="button" class="outline secondary rs-mini-btn" id="rs-dir-up-btn" title="Parent directory" {
                                    (lucide(ICON_ARROW_UP, 13))
                                    span { "Up" }
                                }
                                button type="button" class="outline secondary rs-mini-btn" id="rs-dir-home-btn" title="Home directory" { "~" }
                            }
                        }
                        div class="rs-dir-list" id="rs-dir-list" {}
                    }
                    div id="rs-recent-cwds-wrap" {
                        div class="rs-section-label" { "Recent Directories" }
                        div class="rs-chips" id="rs-recent-cwds" {}
                    }
                    footer style="display:flex;justify-content:flex-end;gap:0.5rem;margin-top:0.25rem;" {
                        button type="button" class="outline secondary rs-sm-btn" id="rs-new-session-cancel" { "Cancel" }
                        button type="submit" class="rs-sm-btn" style="background:var(--rs-accent);border-color:var(--rs-accent);color:#fff;" { "Start Session" }
                    }
                }
            }
        }
        dialog id="rs-pair-dialog" {
            article style="max-width: 400px; text-align: center;" {
                header {
                    button type="button" aria-label="Close" rel="prev" id="rs-pair-close" {}
                    strong { "Pair Android Phone" }
                }
                p class="rs-muted" { "Scan with the Redstart Android app to connect your phone, or continue straight into the Web UI." }
                img id="rs-pair-qr-img" alt="Redstart Pairing QR" style="width: 260px; height: 260px; border-radius: 0.75rem; background: #fff; padding: 0.5rem;";
                footer style="display: flex; justify-content: center; margin-top: 0.75rem;" {
                    button type="button" class="rs-primary-btn" style="flex: 0 0 auto; width: auto; min-width: 220px; padding: 0.55rem 1.4rem; white-space: nowrap; font-weight: 600;" id="rs-pair-done" { "Continue to Web UI" }
                }
            }
        }
        dialog id="rs-about-dialog" {
            article class="rs-about-article" {
                header {
                    button type="button" aria-label="Close" rel="prev" id="rs-about-close" {}
                    strong { "About Redstart" }
                }
                div class="rs-about-hero" {
                    img src=(favicon_href) alt="Redstart logo" class="rs-about-logo";
                    h3 style="margin:0.35rem 0 0.1rem;font-size:1.25rem;" { "Redstart" }
                    div class="rs-muted rs-mono" style="font-size:0.8rem;" { "Version " (crate::SERVER_VERSION) }
                    p class="rs-muted" style="margin:0.45rem 0 0;font-size:0.86rem;max-width:360px;" {
                        "Tailscale-native ACP host server, Web UI, and Android client."
                    }
                }
                div class="rs-about-etymology" id="rs-server-update-box" hidden {
                    div class="rs-section-label" style="margin-bottom:0.25rem;color:var(--rs-accent);" { "Host Server Updates" }
                    div id="rs-server-update-status" class="rs-muted" style="font-size:0.82rem;margin-bottom:0.5rem;" {
                        "In-place updates are enabled on this host."
                    }
                    div style="display:flex;gap:0.45rem;flex-wrap:wrap;" {
                        button type="button" class="outline secondary rs-sm-btn" id="rs-server-update-check-btn" style="display:inline-flex;align-items:center;gap:0.35rem;" {
                            (lucide(ICON_REFRESH, 14))
                            span { "Check for update" }
                        }
                        button type="button" class="rs-sm-btn" id="rs-server-update-apply-btn" style="display:inline-flex;align-items:center;gap:0.35rem;" hidden {
                            (lucide(ICON_DOWNLOAD, 14))
                            span { "Update server" }
                        }
                    }
                }
                div class="rs-about-etymology" {
                    div class="rs-section-label" style="margin-bottom:0.25rem;color:var(--rs-accent);" { "Why Redstart?" }
                    p style="margin:0;font-size:0.84rem;line-height:1.45;" {
                        "Named after the redstart—a songbird known for its bright flame-orange tail. "
                        "The name comes from Old English "
                        em { "rēadsteort" }
                        " ("
                        strong { "steort" }
                        " = “tail”), a nod to staying privately connected over your Tailscale "
                        strong { "tailnet" }
                        " with zero cloud relays."
                    }
                }
                div class="rs-about-links" {
                    a class="rs-about-link" href="https://redstart.westness.cc" target="_blank" rel="noopener noreferrer" {
                        span class="rs-about-link-title" { "Project Website" }
                        span class="rs-about-link-url rs-mono" { "redstart.westness.cc" }
                    }
                    a class="rs-about-link" href="https://github.com/bradwestness/redstart/wiki" target="_blank" rel="noopener noreferrer" {
                        span class="rs-about-link-title" { "Documentation & Wiki" }
                        span class="rs-about-link-url rs-mono" { "github.com/bradwestness/redstart/wiki" }
                    }
                    a class="rs-about-link" href="https://github.com/bradwestness/redstart" target="_blank" rel="noopener noreferrer" {
                        span class="rs-about-link-title" { "GitHub Repository" }
                        span class="rs-about-link-url rs-mono" { "github.com/bradwestness/redstart" }
                    }
                    a class="rs-about-link" href="https://github.com/bradwestness/redstart/blob/main/LICENSE" target="_blank" rel="noopener noreferrer" {
                        span class="rs-about-link-title" { "MIT License" }
                        span class="rs-about-link-url rs-mono" { "github.com/bradwestness/redstart/blob/main/LICENSE" }
                    }
                }
                p class="rs-muted" style="text-align:center;font-size:0.76rem;margin:0.85rem 0 0;" {
                    "MIT Licensed · Built with Rust, Axum, Maud, HTMX, Pico CSS & UniFFI"
                }
                footer style="display:flex;justify-content:center;margin-top:0.75rem;" {
                    button type="button" class="outline secondary rs-sm-btn" style="min-width:120px;" id="rs-about-done" { "Close" }
                }
            }
        }
        dialog id="rs-prefs-dialog" {
            article class="rs-prefs-article" {
                header {
                    button type="button" aria-label="Close" rel="prev" id="rs-prefs-close" {}
                    strong { "Preferences" }
                }
                div class="rs-prefs-list" {
                    div class="rs-pref-row rs-pref-row-stack" {
                        div class="rs-pref-copy" {
                            strong { "Appearance" }
                            span class="rs-muted" { "Theme for this browser." }
                        }
                        div class="rs-theme-seg" id="rs-theme-chips" style="min-width:190px;" {
                            button type="button" class="rs-chip" data-theme-pref="system" { "System" }
                            button type="button" class="rs-chip" data-theme-pref="light" { "Light" }
                            button type="button" class="rs-chip" data-theme-pref="dark" { "Dark" }
                        }
                    }
                    div class="rs-pref-row rs-pref-row-stack" {
                        div class="rs-pref-copy" {
                            div style="display:flex;align-items:center;gap:0.45rem;flex-wrap:wrap;" {
                                strong { "Sending While Busy" }
                                span class="rs-pref-sync-badge" title="Synced across Web and Android via redstart-server" { "Synced" }
                            }
                            span class="rs-muted" { "Choose whether sending during an active turn queues your message or interrupts immediately." }
                        }
                        div class="rs-pref-seg" id="rs-pref-busy-mode" role="radiogroup" aria-label="Sending while busy" {
                            button type="button" class="rs-pref-seg-btn active" data-busy-mode="queue" aria-pressed="true" { "Queue" }
                            button type="button" class="rs-pref-seg-btn" data-busy-mode="interrupt" aria-pressed="false" { "Interrupt" }
                        }
                    }
                    label class="rs-pref-row" {
                        div class="rs-pref-copy" {
                            div style="display:flex;align-items:center;gap:0.45rem;flex-wrap:wrap;" {
                                strong { "Browser Notifications" }
                                span class="rs-pref-sync-badge" id="rs-pref-notif-badge" { "Off" }
                            }
                            span class="rs-muted" id="rs-pref-notif-desc" { "Notify when an agent finishes a turn or needs your input while this tab is in the background." }
                        }
                        input type="checkbox" role="switch" id="rs-pref-notifications" checked;
                    }
                    div class="rs-pref-sub" id="rs-pref-notif-actions" hidden {
                        div style="display:flex;align-items:center;gap:0.5rem;flex-wrap:wrap;" {
                            button type="button" class="rs-sm-btn" id="rs-pref-notif-enable" hidden { "Enable browser notifications" }
                            button type="button" class="outline secondary rs-sm-btn" id="rs-pref-notif-test" hidden { "Send test notification" }
                        }
                    }
                    label class="rs-pref-row" {
                        div class="rs-pref-copy" {
                            strong { "Send on Enter" }
                            span class="rs-muted" { "Press Enter to send (Shift+Enter for newline). When off, use Ctrl/Cmd+Enter." }
                        }
                        input type="checkbox" role="switch" id="rs-pref-enter-send" checked;
                    }
                    label class="rs-pref-row" {
                        div class="rs-pref-copy" {
                            strong { "Auto-send Push-to-Talk" }
                            span class="rs-muted" { "Send automatically when voice dictation finishes; turn off to edit before sending." }
                        }
                        input type="checkbox" role="switch" id="rs-pref-ptt-autosend" checked;
                    }
                    label class="rs-pref-row" {
                        div class="rs-pref-copy" {
                            strong { "Spoken Replies (Text-to-Speech)" }
                            span class="rs-muted" { "Read agent replies aloud sentence-by-sentence via your browser’s speech synthesis (skips code blocks)." }
                        }
                        input type="checkbox" role="switch" id="rs-pref-voice-replies";
                    }
                    label class="rs-pref-row" {
                        div class="rs-pref-copy" {
                            strong { "Voice / Mobile Concise Mode" }
                            span class="rs-muted" { "Append a concise, speakable style instruction to new sessions via the Redstart system_prompt extension." }
                        }
                        input type="checkbox" role="switch" id="rs-pref-concise-mode";
                    }
                    div class="rs-pref-sub" id="rs-pref-tts-controls" {
                        label style="margin:0;font-size:0.82rem;" {
                            "Voice"
                            select id="rs-pref-tts-voice" style="margin:0.25rem 0 0;font-size:0.82rem;padding:0.35rem 0.5rem;" {
                                option value="" { "System default" }
                            }
                        }
                        label style="margin:0;font-size:0.82rem;" {
                            div style="display:flex;justify-content:space-between;align-items:center;" {
                                span { "Speech rate" }
                                span class="rs-mono rs-muted" id="rs-pref-tts-rate-val" { "1.00×" }
                            }
                            input type="range" id="rs-pref-tts-rate" min="0.8" max="1.5" step="0.05" value="1.0" style="margin:0.25rem 0 0;";
                        }
                    }
                    label class="rs-pref-row" {
                        div class="rs-pref-copy" {
                            strong { "Direct Audio Clip Mode" }
                            span class="rs-muted" id="rs-pref-ptt-raw-desc" { "Record and attach local audio clips via MediaRecorder instead of browser speech recognition." }
                        }
                        input type="checkbox" role="switch" id="rs-pref-ptt-raw";
                    }
                    div class="rs-pref-sub" id="rs-pref-auth-section" hidden {}
                }
                footer style="display:flex;justify-content:space-between;align-items:center;margin-top:0.85rem;gap:0.5rem;" {
                    button type="button" class="outline secondary rs-sm-btn" id="rs-pref-tts-stop" hidden { "Stop speaking" }
                    button type="button" class="outline secondary rs-sm-btn" style="margin-left:auto;min-width:100px;" id="rs-prefs-done" { "Done" }
                }
            }
        }
        (render_schedules_dialog(schedules_post_url))
        (crate::web_hosts_partial::render_hosts_dialog(base_prefix))
        (crate::web_fleet_partial::render_fleet_dialog(base_prefix))
        dialog id="rs-viewer-dialog" class="rs-viewer-dialog" {
            article class="rs-viewer-article" {
                header class="rs-viewer-hdr" {
                    div class="rs-viewer-title-wrap" {
                        strong id="rs-viewer-title" class="rs-mono" { "Preview" }
                        div id="rs-viewer-subtitle" class="rs-muted" style="font-size:0.76rem;" {}
                    }
                    div class="rs-viewer-actions" {
                        div id="rs-viewer-extra-actions" style="display:flex;gap:0.35rem;align-items:center;" {}
                        button type="button" class="outline secondary rs-icon-btn" id="rs-viewer-close" aria-label="Close" title="Close (Esc)" { (lucide(ICON_X, 16)) }
                    }
                }
                div id="rs-viewer-body" class="rs-viewer-body" {}
            }
        }
    }
}
