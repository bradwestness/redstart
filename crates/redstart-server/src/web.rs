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
pub(crate) const ICON_QR: &str = r#"<rect width="5" height="5" x="3" y="3" rx="1"/><rect width="5" height="5" x="16" y="3" rx="1"/><rect width="5" height="5" x="3" y="16" rx="1"/><path d="M21 16h-3a2 2 0 0 0-2 2v3"/><path d="M21 21v.01"/><path d="M12 7v3a2 2 0 0 1-2 2H7"/><path d="M3 12h.01"/><path d="M12 3h.01"/><path d="M12 16v.01"/><path d="M16 12h1"/><path d="M21 12v.01"/><path d="M12 21v-1"/>"#;
const ICON_PANEL_RIGHT_CLOSE: &str = r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M15 3v18"/><path d="m8 9 3 3-3 3"/>"#;
pub(crate) const ICON_REFRESH: &str = r#"<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>"#;
const ICON_IMAGE_PLUS: &str = r#"<path d="M16 5h6"/><path d="M19 2v6"/><path d="M21 11.5V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7.5"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/><circle cx="9" cy="9" r="2"/>"#;
const ICON_SEND: &str = r#"<path d="M3.714 3.048a.498.498 0 0 0-.683.627l2.843 7.627a2 2 0 0 1 0 1.396l-2.842 7.627a.498.498 0 0 0 .682.627l18-8.5a.5.5 0 0 0 0-.904z"/><path d="M6 12h16"/>"#;
const ICON_SQUARE: &str = r#"<rect width="14" height="14" x="5" y="5" rx="2"/>"#;
pub(crate) const ICON_X: &str = r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#;
const ICON_CLOCK: &str = r#"<circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/>"#;
pub(crate) const ICON_INFO: &str =
    r#"<circle cx="12" cy="12" r="10"/><path d="M12 16v-4"/><path d="M12 8h.01"/>"#;
pub(crate) const ICON_FOLDER: &str = r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#;
pub(crate) const ICON_ARROW_UP: &str = r#"<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>"#;
pub(crate) const ICON_ARROW_DOWN: &str = r#"<path d="M12 5v14"/><path d="m19 12-7 7-7-7"/>"#;
const ICON_CHEVRON_LEFT: &str = r#"<path d="m15 18-6-6 6-6"/>"#;
const ICON_CHEVRON_RIGHT: &str = r#"<path d="m9 18 6-6-6-6"/>"#;
const ICON_VOLUME_X: &str = r#"<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><line x1="22" x2="16" y1="9" y2="15"/><line x1="16" x2="22" y1="9" y2="15"/>"#;
pub(crate) const ICON_SLIDERS: &str = r#"<line x1="21" x2="14" y1="4" y2="4"/><line x1="10" x2="3" y1="4" y2="4"/><line x1="21" x2="12" y1="12" y2="12"/><line x1="8" x2="3" y1="12" y2="12"/><line x1="21" x2="16" y1="20" y2="20"/><line x1="12" x2="3" y1="20" y2="20"/><line x1="14" x2="14" y1="2" y2="6"/><line x1="8" x2="8" y1="10" y2="14"/><line x1="16" x2="16" y1="18" y2="22"/>"#;
const ICON_SERVER: &str = r#"<rect width="20" height="8" x="2" y="2" rx="2" ry="2"/><rect width="20" height="8" x="2" y="14" rx="2" ry="2"/><line x1="6" x2="6.01" y1="6" y2="6"/><line x1="6" x2="6.01" y1="18" y2="18"/>"#;
const ICON_PLUG: &str = r#"<path d="M12 22v-5"/><path d="M9 8V2"/><path d="M15 8V2"/><path d="M18 8v5a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V8Z"/>"#;
const ICON_LAYERS: &str = r#"<path d="m12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83Z"/><path d="m22 17.65-9.17 4.16a2 2 0 0 1-1.66 0L2 17.65"/><path d="m22 12.65-9.17 4.16a2 2 0 0 1-1.66 0L2 12.65"/>"#;
const ICON_FILTER: &str = r#"<polygon points="22 3 2 3 10 12.46 10 19 14 21 14 12.46 22 3"/>"#;
const ICON_BOT: &str = r#"<path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2"/><path d="M20 14h2"/><path d="M15 13v2"/><path d="M9 13v2"/>"#;
const ICON_MONITOR_UP: &str = r#"<path d="m9 10 3-3 3 3"/><path d="M12 13V7"/><rect width="20" height="14" x="2" y="3" rx="2"/><path d="M12 17v4"/><path d="M8 21h8"/>"#;

/// Returns the concise repo/directory basename for the compact top bar subtitle, falling back to
/// the original path for root/home-only values.
fn compact_topbar_cwd(raw: &str) -> &str {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return raw.trim();
    }
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|seg| !seg.is_empty())
        .unwrap_or(trimmed)
}

/// Renders the MASH-stack + Pico CSS Redstart Web UI shell with fingerprinted static assets.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn render_web_ui(host_name: &str, default_cwd: &str, base_prefix: &str) -> Markup {
    let assets = web_assets::urls(base_prefix);
    let favicon_href = format!("{base_prefix}/favicon.ico");
    let manifest_href = format!("{base_prefix}/manifest.webmanifest");
    let apple_icon_href = format!("{base_prefix}/pwa/icon-192.png");
    let schedules_post_url = format!("{base_prefix}/partials/schedules");
    let initial_topbar_cwd = compact_topbar_cwd(default_cwd);
    html! {
        (DOCTYPE)
        html lang="en" data-theme="dark" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1, interactive-widget=resizes-content";
                meta name="theme-color" id="rs-theme-color" content="#14171d";
                meta name="mobile-web-app-capable" content="yes";
                meta name="apple-mobile-web-app-capable" content="yes";
                meta name="apple-mobile-web-app-status-bar-style" content="black-translucent";
                meta name="apple-mobile-web-app-title" content="Redstart";
                title { "Redstart — " (host_name) }
                link id="rs-favicon" rel="icon" type="image/png" href=(favicon_href);
                link rel="apple-touch-icon" href=(apple_icon_href);
                link rel="manifest" href=(manifest_href);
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
                        div class="rs-sidebar-resizer" id="rs-sidebar-resizer" role="separator" aria-orientation="vertical" aria-label="Resize sidebar" aria-valuemin="220" aria-valuemax="520" aria-valuenow="280" tabindex="0" title="Drag to resize sidebar (double-click to reset)" {}
                        div class="rs-brand" {
                            button type="button" class="rs-brand-trigger rs-brand-identity" id="rs-sidebar-collapse-btn" title="Collapse sidebar" aria-label="Collapse sidebar" aria-expanded="true" {
                                img src=(favicon_href) alt="" class="rs-logo";
                                strong { "Redstart" }
                            }
                            button type="button" class="rs-sm-btn rs-btn-accent rs-new-pill-btn" id="rs-new-session-btn" title="New session" aria-label="New session" {
                                (lucide(ICON_PLUS, 15))
                                span { "New" }
                            }
                        }

                        div class="rs-section" {
                            div class="rs-search-row" {
                                input type="search" id="rs-search-input" placeholder="Search sessions, repos, hosts…" autocomplete="off";
                            }
                            div class="rs-chips rs-menu-filter-bar" id="rs-filter-chips" {
                                button type="button" class="rs-chip active" data-filter="recent" { "Recent" }
                                button type="button" class="rs-chip" data-filter="all" { "All" }
                                button type="button" class="rs-chip" data-filter="pinned" { "Pinned" }
                                button type="button" class="rs-chip rs-filter-trigger" id="rs-menu-filter-btn" aria-expanded="false" aria-controls="rs-menu-filter-popover" title="Filter by host, agent, or archived" {
                                    (lucide(ICON_FILTER, 12))
                                    span { "Filter" }
                                    span id="rs-menu-filter-badge" class="rs-filter-badge" hidden {}
                                }
                            }
                            div class="rs-filter-popover" id="rs-menu-filter-popover" hidden {
                                div id="rs-filter-hosts-wrap" hidden {
                                    div class="rs-section-label" { "Host" }
                                    div class="rs-chips" id="rs-filter-host-chips" {}
                                }
                                div id="rs-filter-agents-wrap" hidden {
                                    div class="rs-section-label" { "Agent" }
                                    div class="rs-chips" id="rs-filter-agent-chips" {}
                                }
                                div class="rs-filter-popover-foot" {
                                    label class="rs-filter-archived-lbl" {
                                        input type="checkbox" id="rs-filter-archived-cb";
                                        span { "Show archived" }
                                    }
                                    button type="button" class="rs-mini-btn outline secondary" id="rs-filter-reset-btn" hidden { "Reset" }
                                }
                            }
                        }

                        div class="rs-session-scroll" {
                            div class="rs-session-list" id="rs-session-list" {
                                div class="rs-muted" { "Connecting…" }
                            }
                            div class="rs-remote-search-list" id="rs-remote-search-list" hidden {}
                        }

                        div class="rs-sidebar-footer rs-sidebar-dock" {
                            button type="button" class="rs-dock-btn" id="rs-host-switcher-btn" title="Hosts & Tailnet Mesh" aria-label="Hosts and Tailnet Mesh" {
                                (lucide(ICON_SERVER, 16))
                                span { "Hosts" }
                            }
                            button type="button" class="rs-dock-btn" id="rs-mcp-hub-btn" title="MCP OAuth Hub & Catalog" aria-label="MCP OAuth Hub" {
                                (lucide(ICON_PLUG, 16))
                                span { "MCP" }
                            }
                            button type="button" class="rs-dock-btn" id="rs-side-schedules-btn" title="Scheduled Tasks" aria-label="Scheduled Tasks" {
                                (lucide(ICON_CLOCK, 16))
                                span { "Tasks" }
                            }
                            button type="button" class="rs-dock-btn" id="rs-side-prefs-btn" title="Preferences, Pair QR & About" aria-label="Preferences" {
                                (lucide(ICON_SLIDERS, 16))
                                span { "Prefs" }
                            }
                        }
                    }

                    // Center Main Conversation Pane
                    main class="rs-main" {
                        header class="rs-topbar" {
                            button type="button" class="rs-icon-btn rs-mobile-only" id="rs-menu-btn" title="Sessions & Agents" aria-label="Open sidebar" { (lucide(ICON_MENU, 18)) }
                            button type="button" class="rs-icon-btn rs-sidebar-expand-btn" id="rs-sidebar-expand-btn" title="Show sidebar" aria-label="Show sidebar" aria-expanded="false" {
                                img src=(favicon_href) alt="" class="rs-logo rs-topbar-logo";
                            }
                            div class="rs-title-block" {
                                strong id="rs-session-title" { "Redstart" }
                                div class="rs-title-meta" {
                                    span class="rs-topbar-host-agent rs-mono" id="rs-topbar-host-agent" data-host-name=(host_name) { (host_name) }
                                    span class="rs-title-sep" { "·" }
                                    button type="button" class="rs-topbar-cwd rs-mono" id="rs-topbar-cwd" title=(default_cwd) aria-label="Toggle workspace panel" {
                                        (lucide(ICON_FOLDER, 12))
                                        span id="rs-topbar-cwd-text" { (initial_topbar_cwd) }
                                    }
                                    span class="rs-title-sep" id="rs-topbar-cwd-sep" { "·" }
                                    span class="rs-muted rs-mono" id="rs-conn-status" { "Connecting…" }
                                }
                            }
                            div class="rs-topbar-actions" {
                                button type="button" class="rs-icon-btn rs-inbox-btn" id="rs-inbox-btn" title="Needs attention inbox" aria-label="Needs attention inbox" aria-expanded="false" {
                                    (lucide(ICON_BELL, 17))
                                    span id="rs-inbox-badge" class="rs-inbox-badge" hidden {}
                                }
                                button type="button" class="rs-icon-btn rs-usage-ring-btn" id="rs-usage-pill" title="Inspect context usage & account quota" aria-label="Inspect context usage and account quota" aria-expanded="false" hidden {}
                                button type="button" class="rs-icon-btn" id="rs-tts-btn" title="Spoken Replies (Off)" aria-label="Toggle spoken replies" { (lucide(ICON_VOLUME_X, 17)) }
                                (crate::web_agent_hub_partial::render_agent_hub_topbar_btn())
                                button type="button" class="rs-icon-btn" id="rs-ws-toggle-btn" title="Hide workspace panel" aria-label="Toggle workspace panel" { (lucide(ICON_PANEL_RIGHT_CLOSE, 17)) }
                            }
                        }

                        div class="rs-usage-popover" id="rs-usage-popover" role="region" aria-label="Context and usage inspector" hidden {}
                        div class="rs-attention-popover" id="rs-attention-popover" role="region" aria-label="Needs attention inbox" hidden {
                            div class="rs-scope-bar" id="rs-attention-scope-bar" role="tablist" aria-label="Notification scope" {
                                button type="button" class="rs-scope-tab active" role="tab" data-attention-scope="local" aria-selected="true" { "This host" }
                                button type="button" class="rs-scope-tab" role="tab" data-attention-scope="all" hx-sync="#rs-attention-all-hosts-body:abort" aria-selected="false" { "All hosts" }
                            }
                            div id="rs-attention-popover-body" {}
                            div id="rs-attention-all-hosts-body" class="rs-multi-host-body" hx-sync="this:queue all" hidden {
                                div class="rs-muted" { "Loading cross-host notifications…" }
                            }
                        }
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
                                button type="button" class="rs-icon-btn" id="rs-compat-dismiss-btn" title="Dismiss notice" aria-label="Dismiss compatibility notice" {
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
                        div class="rs-panels-strip" id="rs-panels-strip" hidden {}

                        footer class="rs-composer-dock" {
                            div class="rs-live-progress" id="rs-live-progress" hidden {}
                            div class="rs-slash-popup" id="rs-slash-popup" hidden {}
                            div class="rs-config-popover" id="rs-config-popover" role="listbox" aria-label="Session configuration options" hidden {}
                            div class="rs-queue-tray" id="rs-queue-tray" hidden {}
                            div class="rs-pending-row" id="rs-pending-row" hidden {}
                            form class="rs-composer-row" id="rs-composer-form" {
                                textarea id="rs-prompt-input" rows="2" enterkeyhint="send" placeholder="Message, /command, or @file…" {}
                                div class="rs-composer-rail" {
                                    label class="rs-attach-btn" title="Attach image or file (or drop anywhere)" aria-label="Attach image or file" {
                                        input type="file" id="rs-image-input" multiple hidden;
                                        (lucide(ICON_IMAGE_PLUS, 17))
                                    }
                                    div class="rs-status-strip" id="rs-status-strip" {
                                        span class="rs-activity-pill" id="rs-activity-pill" hidden {}
                                        button type="button" class="rs-plan-chip rs-mono" id="rs-plan-chip" hidden {}
                                        span class="rs-branch-pill rs-mono" id="rs-branch-pill" hidden {}
                                        div class="rs-config-chips" id="rs-config-chips" {}
                                    }
                                    div class="rs-composer-actions" {
                                        button type="button" id="rs-stop-btn" class="secondary rs-stop-btn" title="Stop turn" aria-label="Stop turn" aria-hidden="true" tabindex="-1" disabled { (lucide(ICON_SQUARE, 15)) }
                                        button type="button" id="rs-send-btn" class="rs-primary-btn" data-mode="send" title="Send" aria-label="Send" { (lucide(ICON_SEND, 17)) }
                                    }
                                }
                            }
                        }
                        (crate::web_pty_dialog::render_pty_pane(&assets.xterm_css, &assets.xterm_js, &assets.xterm_fit_js))
                    }

                    // Right Workspace Inspector Pane (Changes, History & Host rendered as HTMX Maud partials)
                    aside class="rs-inspector" id="rs-inspector" {
                        div class="rs-inspector-resizer" id="rs-inspector-resizer" role="separator" aria-orientation="vertical" aria-label="Resize workspace panel" aria-valuemin="260" aria-valuemax="680" aria-valuenow="340" tabindex="0" title="Drag to resize workspace panel (double-click to reset)" {}
                        div class="rs-inspector-header" {
                            div style="min-width:0;flex:1;" {
                                strong { "Workspace" }
                                div class="rs-muted rs-mono" id="rs-ws-cwd" style="white-space:nowrap;overflow:hidden;text-overflow:ellipsis;" { (default_cwd) }
                            }
                            div style="display:flex;align-items:center;gap:0.25rem;flex-shrink:0;" {
                                button type="button" class="rs-icon-btn" id="rs-ws-refresh-btn" title="Refresh workspace" aria-label="Refresh workspace" { (lucide(ICON_REFRESH, 15)) }
                            }
                        }
                        div class="rs-inspector-actions" role="toolbar" aria-label="Workspace actions" {
                            button type="button" class="rs-inspector-action-btn" id="rs-handoff-btn" title="Continue this session with another agent in this workspace" {
                                (lucide(ICON_BOT, 13))
                                span { "Switch agent" }
                            }
                            button type="button" class="rs-inspector-action-btn" id="rs-teleport-btn" title="Copy worktree and continue on another host" {
                                (lucide(ICON_MONITOR_UP, 13))
                                span { "Move to host" }
                            }
                            button type="button" class="rs-inspector-action-btn" id="rs-matrix-btn" title="Run build and test checks across hosts" {
                                (lucide(ICON_LAYERS, 13))
                                span { "Cross-OS verify" }
                            }
                            button type="button" class="rs-inspector-action-btn" id="rs-pty-btn" title="Open end-to-end encrypted, agent-blind Private Shell" {
                                (lucide(crate::web_pty_dialog::ICON_TERMINAL, 13))
                                span { "Private Shell" }
                            }
                            (crate::web_vdisplay_dialog::render_vdisplay_action_btn())
                        }
                        div class="rs-chips rs-inspector-tabs" id="rs-inspector-tabs" {
                            button type="button" class="rs-chip active" data-tab="changes" { "Changes" }
                            button type="button" class="rs-chip" data-tab="files" { "Files" }
                            button type="button" class="rs-chip" data-tab="history" { "History" }
                            button type="button" class="rs-chip" data-tab="host" { "Host" }
                            (crate::web_panels_partial::render_panels_inspector_tab())
                        }
                        div class="rs-inspector-body" id="rs-inspector-body" {
                            div class="rs-inspector-panel" id="rs-inspector-panel-changes" data-panel="changes" hx-sync="this:replace" { div class="rs-muted" { "Loading workspace…" } }
                            div class="rs-inspector-panel" id="rs-inspector-panel-files" data-panel="files" hidden {}
                            div class="rs-inspector-panel" id="rs-inspector-panel-history" data-panel="history" hx-sync="this:replace" hidden { div class="rs-muted" { "Loading git history…" } }
                            div class="rs-inspector-panel" id="rs-inspector-panel-host" data-panel="host" hx-sync="this:replace" hidden { div class="rs-muted" { "Loading host stats…" } }
                            (crate::web_panels_partial::render_panels_inspector_body())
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

fn render_chip_rail(list_id: &str) -> Markup {
    html! {
        div class="rs-chips-rail" {
            button type="button" class="rs-chips-scroll-btn is-prev" data-chip-scroll="prev" aria-label="Scroll left" tabindex="-1" hidden { (lucide(ICON_CHEVRON_LEFT, 14)) }
            div class="rs-chips" id=(list_id) {}
            button type="button" class="rs-chips-scroll-btn is-next" data-chip-scroll="next" aria-label="Scroll right" tabindex="-1" hidden { (lucide(ICON_CHEVRON_RIGHT, 14)) }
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
                    div id="rs-smart-repos-wrap" hidden {
                        div class="rs-section-label" { "Projects" }
                        (render_chip_rail("rs-smart-repos"))
                    }
                    div id="rs-smart-agents-wrap" hidden {
                        div class="rs-section-label" { "Agent" }
                        (render_chip_rail("rs-smart-agents"))
                    }
                    div id="rs-smart-hosts-wrap" hidden {
                        div class="rs-section-label" { "Host" }
                        (render_chip_rail("rs-smart-hosts"))
                    }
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
                        (render_chip_rail("rs-recent-cwds"))
                    }
                    footer style="display:flex;justify-content:flex-end;gap:0.5rem;margin-top:0.25rem;" {
                        button type="button" class="outline secondary rs-sm-btn" id="rs-new-session-cancel" { "Cancel" }
                        button type="submit" class="rs-sm-btn rs-btn-accent" { "Start Session" }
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
                div class="rs-about-etymology" style="display:flex;align-items:center;justify-content:space-between;gap:0.6rem;flex-wrap:wrap;" {
                    div {
                        div class="rs-section-label" style="margin-bottom:0.15rem;color:var(--rs-accent);" { "Host Server Updates" }
                        div class="rs-muted" style="font-size:0.8rem;" {
                            "Check versions and run host or rolling updates from Hosts."
                        }
                    }
                    button type="button" class="outline secondary rs-sm-btn" id="rs-about-open-hosts-btn" { "Open Hosts" }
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
        (crate::web_prefs::render_prefs_dialog())
        (render_schedules_dialog(schedules_post_url))
        (crate::web_hosts_partial::render_hosts_dialog(base_prefix))
        (crate::web_fleet_partial::render_fleet_dialog(base_prefix))
        (crate::web_teleport_dialogs::render_teleport_and_matrix_dialogs())
        (crate::web_agent_hub_partial::render_agent_hub_dialog())
        (crate::web_vdisplay_dialog::render_vdisplay_dialog())
        dialog id="rs-viewer-dialog" class="rs-viewer-dialog" {
            article class="rs-viewer-article" {
                header class="rs-viewer-hdr" {
                    div class="rs-viewer-title-wrap" {
                        strong id="rs-viewer-title" class="rs-mono" { "Preview" }
                        div id="rs-viewer-subtitle" class="rs-muted" style="font-size:0.76rem;" {}
                    }
                    div class="rs-viewer-actions" {
                        div id="rs-viewer-extra-actions" style="display:flex;gap:0.35rem;align-items:center;" {}
                        button type="button" class="rs-icon-btn" id="rs-viewer-close" aria-label="Close" title="Close (Esc)" { (lucide(ICON_X, 15)) }
                    }
                }
                div id="rs-viewer-body" class="rs-viewer-body" {}
            }
        }
    }
}
