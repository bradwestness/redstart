use maud::{DOCTYPE, Markup, PreEscaped, html};

pub const PICO_CSS: &str = include_str!("../assets/pico.min.css");
pub const HTMX_JS: &str = include_str!("../assets/htmx.min.js");

/// Renders a crisp inline Lucide SVG icon (24x24 viewBox, stroke-width 2).
fn lucide(path: &str, size: u8) -> Markup {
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
const ICON_SUN_MOON: &str = r#"<path d="M12 8a2.83 2.83 0 0 0 4 4 4 4 0 1 1-4-4"/><path d="M12 2v2"/><path d="M12 20v2"/><path d="m4.9 4.9 1.4 1.4"/><path d="m17.7 17.7 1.4 1.4"/><path d="M2 12h2"/><path d="M20 12h2"/><path d="m6.3 17.7-1.4 1.4"/><path d="m19.1 4.9-1.4 1.4"/>"#;
const ICON_FOLDER_OPEN: &str = r#"<path d="m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2"/>"#;
const ICON_REFRESH: &str = r#"<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>"#;
const ICON_IMAGE_PLUS: &str = r#"<path d="M16 5h6"/><path d="M19 2v6"/><path d="M21 11.5V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7.5"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/><circle cx="9" cy="9" r="2"/>"#;
const ICON_SEND: &str = r#"<path d="M3.714 3.048a.498.498 0 0 0-.683.627l2.843 7.627a2 2 0 0 1 0 1.396l-2.842 7.627a.498.498 0 0 0 .682.627l18-8.5a.5.5 0 0 0 0-.904z"/><path d="M6 12h16"/>"#;
const ICON_SQUARE: &str = r#"<rect width="14" height="14" x="5" y="5" rx="2"/>"#;
const ICON_X: &str = r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#;

/// Renders the MASH-stack + Pico CSS Redstart Web UI shell.
#[must_use]
pub fn render_web_ui(host_name: &str, default_cwd: &str, base_prefix: &str) -> Markup {
    let pico_href = format!("{base_prefix}/assets/pico.min.css");
    let htmx_src = format!("{base_prefix}/assets/htmx.min.js");
    let favicon_href = format!("{base_prefix}/favicon.ico");

    html! {
        (DOCTYPE)
        html lang="en" data-theme="dark" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1, interactive-widget=resizes-content";
                title { "Redstart — " (host_name) }
                link rel="icon" type="image/png" href=(favicon_href);
                link rel="stylesheet" href=(pico_href);
                script src=(htmx_src) {}
                style { (PreEscaped(WEB_UI_CSS)) }
            }
            body {
                div class="rs-shell" data-base-prefix=(base_prefix) data-default-cwd=(default_cwd) {
                    // Left Sidebar: Agents, Search, Filters, Sessions
                    aside class="rs-sidebar" {
                        div class="rs-brand" {
                            div style="display:flex;align-items:center;gap:0.6rem;min-width:0;" {
                                img src=(favicon_href) alt="Redstart" class="rs-logo";
                                div style="min-width:0;" {
                                    strong { "Redstart" }
                                    div class="rs-muted rs-mono" id="rs-host-label" { (host_name) }
                                }
                            }
                            button type="button" class="outline secondary rs-icon-btn" id="rs-new-session-btn" title="New session" aria-label="New session" { (lucide(ICON_PLUS, 18)) }
                        }

                        div class="rs-section" {
                            div class="rs-section-label" { "Agents" }
                            div class="rs-chips" id="rs-agent-chips" {}
                        }

                        div class="rs-section" {
                            input type="search" id="rs-search-input" placeholder="Search sessions & messages…" autocomplete="off";
                            div class="rs-chips" id="rs-filter-chips" {
                                button type="button" class="rs-chip active" data-filter="active" { "Active" }
                                button type="button" class="rs-chip" data-filter="pinned" { "Pinned" }
                                button type="button" class="rs-chip" data-filter="archived" { "Archived" }
                                button type="button" class="rs-chip" data-filter="all" { "All" }
                            }
                        }

                        div class="rs-session-list" id="rs-session-list" {
                            div class="rs-muted" { "Connecting…" }
                        }
                    }

                    // Center Main Conversation Pane
                    main class="rs-main" {
                        header class="rs-topbar" {
                            button type="button" class="outline secondary rs-icon-btn rs-mobile-only" id="rs-menu-btn" title="Sessions & Agents" aria-label="Open sidebar" { (lucide(ICON_MENU, 18)) }
                            div class="rs-title-block" {
                                strong id="rs-session-title" { "Redstart" }
                                div class="rs-muted rs-mono" id="rs-conn-status" { "Connecting…" }
                            }
                            div class="rs-topbar-actions" {
                                button type="button" class="outline secondary rs-icon-btn" id="rs-ws-toggle-btn" title="Workspace Inspector" aria-label="Workspace Inspector" { (lucide(ICON_FOLDER_OPEN, 18)) }
                                button type="button" class="outline secondary rs-icon-btn" id="rs-export-btn" title="Download Markdown transcript" aria-label="Download Markdown transcript" { (lucide(ICON_DOWNLOAD, 18)) }
                                button type="button" class="outline secondary rs-icon-btn" id="rs-pair-btn" title="Pair Android Phone (QR)" aria-label="Pair Android Phone" { (lucide(ICON_QR, 18)) }
                                button type="button" class="outline secondary rs-icon-btn" id="rs-theme-btn" title="Toggle Light/Dark theme" aria-label="Toggle theme" { (lucide(ICON_SUN_MOON, 18)) }
                            }
                        }

                        div class="rs-continue-banner" id="rs-continue-banner" hidden {
                            span id="rs-continue-msg" { "Connection paused." }
                            button type="button" class="rs-sm-btn" id="rs-continue-btn" { "Continue here" }
                        }

                        div class="rs-timeline" id="rs-timeline" {}

                        footer class="rs-composer-dock" {
                            div class="rs-slash-popup" id="rs-slash-popup" hidden {}
                            div class="rs-status-strip" id="rs-status-strip" {
                                span class="rs-activity-pill" id="rs-activity-pill" hidden {}
                                span class="rs-branch-pill rs-mono" id="rs-branch-pill" hidden {}
                                div class="rs-config-chips" id="rs-config-chips" {}
                                span class="rs-usage-pill rs-mono" id="rs-usage-pill" hidden {}
                            }
                            div class="rs-pending-row" id="rs-pending-row" hidden {}
                            form class="rs-composer-row" id="rs-composer-form" {
                                label class="rs-attach-btn" title="Attach image" aria-label="Attach image" {
                                    input type="file" id="rs-image-input" accept="image/*" hidden;
                                    (lucide(ICON_IMAGE_PLUS, 18))
                                }
                                textarea id="rs-prompt-input" rows="2" placeholder="Message or /command…" {}
                                button type="submit" id="rs-send-btn" class="rs-primary-btn" title="Send" aria-label="Send" { (lucide(ICON_SEND, 20)) }
                                button type="button" id="rs-stop-btn" class="secondary rs-stop-btn" title="Stop turn" aria-label="Stop turn" hidden { (lucide(ICON_SQUARE, 18)) }
                            }
                        }
                    }

                    // Right Workspace Inspector Pane
                    aside class="rs-inspector" id="rs-inspector" {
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
                            div class="rs-muted" { "Loading workspace…" }
                        }
                    }
                    div class="rs-drawer-backdrop" id="rs-drawer-backdrop" {}
                }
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
                                        button type="button" class="outline secondary rs-mini-btn" id="rs-dir-up-btn" title="Parent directory" { "↑ Up" }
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
                            button type="button" class="rs-primary-btn" style="width: auto; padding: 0.45rem 1.2rem;" id="rs-pair-done" { "Continue to Web UI" }
                        }
                    }
                }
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
                script { (PreEscaped(WEB_UI_JS)) }
            }
        }
    }
}

const WEB_UI_CSS: &str = r#"
:root {
  --pico-font-size: 14px;
  --pico-line-height: 1.5;
  --rs-font-sans: -apple-system, BlinkMacSystemFont, "Inter", "Segoe UI", system-ui, sans-serif;
  --rs-font-mono: ui-monospace, SFMono-Regular, "JetBrains Mono", Menlo, Consolas, monospace;
  --rs-accent: #f05a28;
  --rs-bg: #0b1220;
  --rs-surface: #111b2e;
  --rs-border: #1e293b;
  --rs-muted: #94a3b8;
  --hl-kw: #ff7b72;
  --hl-str: #a5d6ff;
  --hl-num: #79c0ff;
  --hl-cmt: #8b949e;
  --hl-type: #ffa657;
  --hl-fn: #d2a8ff;
}
[data-theme="light"] {
  --rs-bg: #f8fafc;
  --rs-surface: #ffffff;
  --rs-border: #e2e8f0;
  --rs-muted: #64748b;
  --hl-kw: #cf222e;
  --hl-str: #0a3069;
  --hl-num: #0550ae;
  --hl-cmt: #6e7781;
  --hl-type: #953800;
  --hl-fn: #8250df;
}
* { box-sizing: border-box; }
[hidden] { display: none !important; }
html { font-size: 14px !important; }
html, body {
  height: 100%; height: 100dvh; margin: 0; padding: 0; background: var(--rs-bg); overflow: hidden;
  font-family: var(--rs-font-sans); font-size: 14px; line-height: 1.5;
  -webkit-font-smoothing: antialiased; font-variant-numeric: tabular-nums;
}
.rs-shell { display: grid; grid-template-columns: 280px 1fr 340px; height: 100vh; height: 100dvh; }
.rs-shell.hide-inspector { grid-template-columns: 280px 1fr; }
.rs-shell.hide-inspector .rs-inspector { display: none; }
.rs-mobile-only { display: none !important; }
.rs-drawer-backdrop { display: none; position: fixed; inset: 0; background: rgba(0, 0, 0, 0.55); z-index: 25; }
.rs-title-block { min-width: 0; flex: 1; }
.rs-title-block strong, .rs-title-block div { display: block; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
@media (max-width: 1024px) {
  .rs-shell { grid-template-columns: 240px 1fr; }
  .rs-inspector { display: none; }
  .rs-shell.show-mobile-inspector .rs-inspector { display: flex; position: fixed; right: 0; top: 0; bottom: 0; width: 90vw; max-width: 380px; z-index: 30; }
  .rs-shell.show-mobile-inspector .rs-drawer-backdrop { display: block; }
}
@media (max-width: 768px) {
  .rs-shell, .rs-shell.hide-inspector { grid-template-columns: 1fr; }
  .rs-mobile-only { display: inline-flex !important; }
  .rs-sidebar { display: none; }
  .rs-shell.show-mobile-sidebar .rs-sidebar { display: flex; position: fixed; left: 0; top: 0; bottom: 0; width: 85vw; max-width: 320px; z-index: 30; }
  .rs-shell.show-mobile-sidebar .rs-drawer-backdrop { display: block; }
  .rs-topbar { padding: 0.55rem 0.65rem; gap: 0.45rem; }
  .rs-topbar-actions { gap: 0.3rem; }
  .rs-timeline { padding: 0.75rem; }
  .rs-composer-dock { margin: 0 0.55rem calc(0.55rem + env(safe-area-inset-bottom, 0px)); padding: 0.5rem; flex-shrink: 0; }
  .rs-composer-row textarea { min-height: 40px; padding: 0.45rem 0.6rem; font-size: 16px; }
}
.rs-sidebar, .rs-inspector {
  display: flex; flex-direction: column; background: var(--rs-surface);
  border-right: 1px solid var(--rs-border); overflow: hidden;
}
.rs-inspector { border-right: none; border-left: 1px solid var(--rs-border); }
.rs-brand, .rs-topbar, .rs-inspector-header {
  display: flex; align-items: center; justify-content: space-between; gap: 0.6rem;
  padding: 0.65rem 0.9rem; border-bottom: 1px solid var(--rs-border);
}
.rs-brand strong, .rs-topbar strong, .rs-inspector-header strong { font-size: 0.96rem; font-weight: 600; letter-spacing: -0.01em; line-height: 1.25; }
.rs-logo { width: 32px; height: 32px; border-radius: 50%; flex-shrink: 0; }
.rs-muted { color: var(--rs-muted); font-size: 0.82rem; line-height: 1.35; }
.rs-mono { font-family: var(--rs-font-mono); font-size: 0.88em; }
.rs-section { padding: 0.6rem 0.8rem; border-bottom: 1px solid var(--rs-border); }
.rs-section-label { font-size: 0.72rem; font-weight: 600; text-transform: uppercase; letter-spacing: 0.06em; color: var(--rs-muted); margin-bottom: 0.4rem; }
.rs-section input[type="search"] { margin-bottom: 0.5rem; padding: 0.42rem 0.75rem 0.42rem 2.25rem; font-size: 0.86rem; height: auto; }
.rs-chips { display: flex; flex-wrap: wrap; gap: 0.35rem; }
.rs-chip {
  padding: 0.22rem 0.58rem; font-size: 0.8rem; font-weight: 500; border-radius: 999px; margin: 0; width: auto;
  background: transparent; border: 1px solid var(--rs-border); color: var(--rs-muted); cursor: pointer;
}
.rs-chip.active { background: rgba(240, 90, 40, 0.16); border-color: var(--rs-accent); color: var(--rs-accent); }
.rs-session-list { flex: 1; overflow-y: auto; padding: 0.45rem; display: flex; flex-direction: column; gap: 0.2rem; }
.rs-session-row {
  display: flex; align-items: center; gap: 0.4rem; padding: 0.48rem 0.65rem; border-radius: 0.55rem;
  cursor: pointer; border: 1px solid transparent;
}
.rs-session-row:hover { background: rgba(148, 163, 184, 0.08); }
.rs-session-row.active { background: rgba(240, 90, 40, 0.14); border-color: rgba(240, 90, 40, 0.4); }
.rs-session-meta { flex: 1; min-width: 0; }
.rs-session-title { font-size: 0.9rem; font-weight: 500; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; line-height: 1.35; }
.rs-session-snippet { font-size: 0.78rem; color: var(--rs-muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.rs-row-actions { display: flex; gap: 0.2rem; }
.rs-mini-btn { padding: 0.18rem 0.45rem; font-size: 0.76rem; font-weight: 500; margin: 0; width: auto; border-radius: 0.35rem; background: transparent; border: 1px solid var(--rs-border); color: var(--rs-muted); cursor: pointer; flex-shrink: 0; }
.rs-mini-btn:hover { border-color: var(--rs-accent); color: var(--rs-accent); }
.rs-main { display: flex; flex-direction: column; min-width: 0; min-height: 0; height: 100vh; height: 100dvh; overflow: hidden; }
.rs-topbar-actions { display: flex; gap: 0.4rem; }
.rs-sm-btn, .rs-icon-btn { padding: 0.32rem 0.65rem; font-size: 0.82rem; font-weight: 500; margin: 0; width: auto; }
.rs-continue-banner {
  display: flex; align-items: center; justify-content: space-between; gap: 0.75rem;
  padding: 0.55rem 0.9rem; background: rgba(240, 90, 40, 0.14);
  border-bottom: 1px solid rgba(240, 90, 40, 0.45); font-size: 0.88rem;
}
.rs-continue-banner button { background: var(--rs-accent); border-color: var(--rs-accent); color: #fff; }
.rs-timeline { flex: 1; overflow-y: auto; padding: 1rem 1.35rem; display: flex; flex-direction: column; gap: 0.85rem; }
.rs-user-msg {
  padding: 0.6rem 0.9rem; border-radius: 0.6rem; background: var(--rs-surface);
  border: 1px solid var(--rs-border); border-left: 3px solid var(--rs-accent);
  white-space: pre-wrap; font-size: 0.96rem; line-height: 1.5;
}
.rs-agent-msg { display: flex; flex-direction: column; gap: 0.45rem; }
.rs-thought { font-size: 0.86rem; background: rgba(148, 163, 184, 0.07); border: 1px solid rgba(148, 163, 184, 0.12); border-radius: 0.5rem; padding: 0.42rem 0.75rem; }
.rs-thought summary { cursor: pointer; color: var(--rs-muted); font-size: 0.82rem; font-weight: 500; }
.rs-thought > div { margin-top: 0.45rem; color: var(--rs-muted); white-space: pre-wrap; line-height: 1.45; }
.rs-tool-card {
  font-size: 0.84rem; border: 1px solid var(--rs-border); border-radius: 0.55rem; padding: 0.45rem 0.75rem;
  background: var(--rs-surface);
}
.rs-tool-card summary { cursor: pointer; font-weight: 500; line-height: 1.4; }
.rs-tool-card pre {
  margin: 0.45rem 0 0; padding: 0.5rem 0.65rem; border-radius: 0.4rem;
  background: #09101d; color: #cbd5e1; font-family: var(--rs-font-mono); font-size: 0.78rem;
  line-height: 1.45; overflow: auto; max-height: 260px; white-space: pre-wrap; word-break: break-word;
}
[data-theme="light"] .rs-tool-card pre { background: #f6f8fa; color: #24292f; }
.rs-perm-card {
  border: 1px solid var(--rs-accent); border-radius: 0.65rem; padding: 0.75rem;
  background: rgba(240, 90, 40, 0.08); display: flex; flex-direction: column; gap: 0.5rem;
}
.rs-agent-body { font-size: 0.96rem; line-height: 1.6; }
.rs-agent-body pre { overflow-x: auto; padding: 0.75rem; border-radius: 0.5rem; background: #09101d; color: #e2e8f0; border: 1px solid var(--rs-border); margin: 0.45rem 0; }
[data-theme="light"] .rs-agent-body pre { background: #f6f8fa; color: #24292f; }
.rs-code-card { border: 1px solid var(--rs-border); border-radius: 0.55rem; overflow: hidden; margin: 0.5rem 0; background: #09101d; color: #e2e8f0; }
[data-theme="light"] .rs-code-card { background: #f6f8fa; color: #24292f; }
.rs-code-hdr { display: flex; align-items: center; justify-content: space-between; padding: 0.25rem 0.65rem; background: rgba(148, 163, 184, 0.1); border-bottom: 1px solid var(--rs-border); font-size: 0.74rem; color: var(--rs-muted); font-family: ui-monospace, monospace; }
.rs-code-card pre { margin: 0; border: 0; border-radius: 0; padding: 0.65rem 0.75rem; background: transparent; font-size: 0.82rem; line-height: 1.45; }
.hl-kw { color: var(--hl-kw); font-weight: 500; }
.hl-str { color: var(--hl-str); }
.hl-num { color: var(--hl-num); }
.hl-cmt { color: var(--hl-cmt); font-style: italic; }
.hl-type { color: var(--hl-type); }
.hl-fn { color: var(--hl-fn); }
.rs-diff-line { display: block; padding: 0 0.75rem; white-space: pre; }
.rs-diff-line.add { background: rgba(34, 197, 94, 0.16); color: #86efac; }
.rs-diff-line.del { background: rgba(239, 68, 68, 0.16); color: #fca5a5; }
.rs-diff-line.hunk { background: rgba(59, 130, 246, 0.16); color: #93c5fd; }
[data-theme="light"] .rs-diff-line.add { background: #e6ffec; color: #1a7f37; }
[data-theme="light"] .rs-diff-line.del { background: #ffebe9; color: #cf222e; }
[data-theme="light"] .rs-diff-line.hunk { background: #ddf4ff; color: #0969da; }
.rs-agent-body table { width: 100%; border-collapse: collapse; margin: 0.5rem 0; font-size: 0.85rem; }
.rs-agent-body th, .rs-agent-body td { border: 1px solid var(--rs-border); padding: 0.35rem 0.6rem; }
.rs-agent-body th { background: rgba(148, 163, 184, 0.12); font-weight: 600; }
.rs-agent-body blockquote { border-left: 3px solid var(--rs-accent); margin: 0.5rem 0; padding: 0.25rem 0.75rem; color: var(--rs-muted); background: rgba(148, 163, 184, 0.06); border-radius: 0 0.4rem 0.4rem 0; }
.rs-agent-body img { max-width: 100%; max-height: 360px; border-radius: 0.5rem; margin: 0.4rem 0; display: block; }
.rs-agent-body ul.rs-tasks { list-style: none; padding-left: 0.2rem; }
.rs-agent-body hr { border: 0; border-top: 1px solid var(--rs-border); margin: 0.6rem 0; }
.rs-agent-footer { display: flex; align-items: center; justify-content: space-between; font-size: 0.74rem; color: var(--rs-muted); }
.rs-composer-dock {
  margin: 0 1rem 0.9rem; padding: 0.6rem 0.75rem; border-radius: 1rem;
  background: var(--rs-surface); border: 1px solid var(--rs-border); display: flex; flex-direction: column; gap: 0.45rem;
}
.rs-status-strip { display: flex; align-items: center; gap: 0.4rem; flex-wrap: nowrap; overflow-x: auto; scrollbar-width: none; }
.rs-status-strip::-webkit-scrollbar { display: none; }
.rs-activity-pill { font-size: 0.75rem; padding: 0.15rem 0.5rem; border-radius: 999px; background: rgba(240, 90, 40, 0.2); color: var(--rs-accent); flex-shrink: 0; white-space: nowrap; }
.rs-branch-pill, .rs-usage-pill { font-size: 0.74rem; padding: 0.15rem 0.45rem; border-radius: 0.4rem; border: 1px solid var(--rs-border); color: var(--rs-muted); flex-shrink: 0; white-space: nowrap; }
.rs-config-chips { display: flex; gap: 0.35rem; flex-wrap: nowrap; flex-shrink: 0; }
.rs-config-chips select { margin: 0; padding: 0.2rem 1.8rem 0.2rem 0.5rem; font-size: 0.76rem; height: auto; width: auto; flex-shrink: 0; }
.rs-composer-row { display: flex; align-items: stretch; gap: 0.5rem; margin: 0; }
.rs-composer-row textarea { flex: 1 1 auto; min-width: 0; width: auto; margin: 0; resize: none; min-height: 46px; max-height: 140px; padding: 0.55rem 0.7rem; font-size: 0.92rem; }
.rs-attach-btn {
  display: inline-flex; align-items: center; justify-content: center; width: 44px; flex: 0 0 44px; padding: 0; margin: 0;
  border: 1px solid var(--rs-border); border-radius: 0.65rem; cursor: pointer; color: var(--rs-muted);
}
.rs-attach-btn:hover { border-color: var(--rs-accent); color: var(--rs-accent); }
button.rs-icon-btn {
  display: inline-flex; align-items: center; justify-content: center;
  width: 34px; height: 34px; flex: 0 0 34px; padding: 0; margin: 0; border-radius: 0.55rem;
}
button.rs-primary-btn, button.rs-stop-btn {
  display: inline-flex; align-items: center; justify-content: center;
  margin: 0; width: 54px; flex: 0 0 54px; border-radius: 0.85rem; padding: 0;
}
button.rs-primary-btn { background: var(--rs-accent); border-color: var(--rs-accent); color: #fff; }
button.rs-stop-btn { background: #7f1d1d; border-color: #991b1b; color: #fecaca; }
.rs-user-msg {
  display: flex; align-items: flex-start; gap: 0.45rem;
}
.rs-user-chev { color: var(--rs-accent); margin-top: 0.2rem; flex-shrink: 0; }
.rs-mini-icon-btn {
  display: inline-flex; align-items: center; justify-content: center;
  width: 26px; height: 26px; padding: 0; margin: 0; border-radius: 0.4rem;
  background: transparent; border: 1px solid transparent; color: var(--rs-muted); cursor: pointer;
}
.rs-mini-icon-btn:hover { color: inherit; border-color: var(--rs-border); background: rgba(148, 163, 184, 0.1); }
.rs-mini-icon-btn.active { color: var(--rs-accent); }
.rs-inspector-tabs { padding: 0.5rem 0.8rem; border-bottom: 1px solid var(--rs-border); }
.rs-inspector-body { flex: 1; overflow-y: auto; padding: 0.75rem; display: flex; flex-direction: column; gap: 0.5rem; font-size: 0.82rem; }
.rs-file-row { display: flex; align-items: center; justify-content: space-between; gap: 0.4rem; padding: 0.35rem 0.45rem; border-radius: 0.4rem; cursor: pointer; font-family: ui-monospace, monospace; font-size: 0.76rem; }
.rs-file-row:hover { background: rgba(148, 163, 184, 0.1); }
.rs-stat-card { border: 1px solid var(--rs-border); border-radius: 0.6rem; padding: 0.65rem; display: flex; flex-direction: column; gap: 0.35rem; }
.rs-graph-row { display: flex; align-items: stretch; gap: 0.45rem; cursor: pointer; border-radius: 0.4rem; padding-right: 0.4rem; min-height: 46px; }
.rs-graph-row:hover { background: rgba(148, 163, 184, 0.09); }
.rs-rail-wrap { position: relative; flex-shrink: 0; align-self: stretch; }
.rs-rail-svg { position: absolute; inset: 0; width: 100%; height: 100%; display: block; overflow: visible; }
.rs-rail-dot { position: absolute; top: 50%; transform: translate(-50%, -50%); width: 9px; height: 9px; border-radius: 50%; pointer-events: none; }
.rs-rail-dot.merge { width: 10px; height: 10px; background: var(--rs-surface) !important; border: 2.5px solid; }
.rs-graph-meta { flex: 1; min-width: 0; padding: 0.3rem 0; display: flex; flex-direction: column; gap: 0.15rem; }
.rs-graph-subj { font-size: 0.8rem; font-weight: 500; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.rs-graph-sub { font-size: 0.7rem; color: var(--rs-muted); display: flex; gap: 0.4rem; flex-wrap: wrap; align-items: center; }
.rs-ref-pill { font-size: 0.66rem; padding: 0.05rem 0.35rem; border-radius: 0.3rem; background: rgba(240, 90, 40, 0.2); border: 1px solid rgba(240, 90, 40, 0.5); color: var(--rs-accent); font-family: ui-monospace, monospace; }
.rs-diff-add { color: #4ade80; }
.rs-diff-del { color: #f87171; }
dialog.rs-viewer-dialog { padding: 1rem; background: rgba(2, 6, 23, 0.72); }
dialog.rs-viewer-dialog::backdrop { background: rgba(2, 6, 23, 0.72); backdrop-filter: blur(2px); }
.rs-viewer-article {
  width: min(1060px, 94vw); max-width: 1060px; max-height: 88vh; margin: 0; padding: 0;
  display: flex; flex-direction: column; overflow: hidden;
  background: var(--rs-surface); border: 1px solid var(--rs-border); border-radius: 0.85rem;
}
.rs-viewer-hdr {
  display: flex; align-items: center; justify-content: space-between; gap: 0.75rem;
  padding: 0.7rem 1rem; margin: 0; border-bottom: 1px solid var(--rs-border);
  background: var(--rs-surface); flex-shrink: 0;
}
.rs-viewer-title-wrap { min-width: 0; flex: 1; display: flex; flex-direction: column; gap: 0.1rem; }
.rs-viewer-title-wrap strong { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; font-size: 0.92rem; }
.rs-viewer-actions { display: flex; align-items: center; gap: 0.4rem; flex-shrink: 0; }
.rs-viewer-body {
  flex: 1; overflow-y: auto; padding: 1rem; display: flex; flex-direction: column; gap: 0.85rem; min-height: 0;
}
.rs-commit-card {
  border: 1px solid var(--rs-border); border-radius: 0.65rem; padding: 0.9rem 1rem;
  background: rgba(148, 163, 184, 0.05); display: flex; flex-direction: column; gap: 0.65rem;
}
.rs-commit-subject { margin: 0; font-size: 1.05rem; font-weight: 650; line-height: 1.35; }
.rs-commit-body {
  margin: 0; padding: 0.6rem 0.75rem; border-radius: 0.45rem;
  background: rgba(148, 163, 184, 0.08); border: 1px solid var(--rs-border);
  font-size: 0.82rem; white-space: pre-wrap; word-break: break-word; font-family: inherit; line-height: 1.45;
}
.rs-commit-meta {
  display: flex; flex-wrap: wrap; align-items: center; gap: 0.55rem 1.1rem;
  font-size: 0.8rem; color: var(--rs-muted);
}
.rs-commit-author { display: inline-flex; align-items: center; gap: 0.45rem; color: inherit; }
.rs-avatar {
  width: 24px; height: 24px; border-radius: 50%; display: inline-flex; align-items: center; justify-content: center;
  background: rgba(240, 90, 40, 0.2); border: 1px solid rgba(240, 90, 40, 0.45);
  color: var(--rs-accent); font-size: 0.68rem; font-weight: 700; flex-shrink: 0;
}
.rs-hash-btn {
  display: inline-flex; align-items: center; gap: 0.3rem; padding: 0.12rem 0.45rem; margin: 0; width: auto;
  font-size: 0.74rem; font-family: ui-monospace, monospace; border-radius: 0.35rem;
  border: 1px solid var(--rs-border); background: transparent; color: inherit; cursor: pointer;
}
.rs-hash-btn:hover { border-color: var(--rs-accent); color: var(--rs-accent); }
.rs-commit-files { display: flex; flex-wrap: wrap; gap: 0.35rem; padding-top: 0.35rem; border-top: 1px solid var(--rs-border); }
.rs-file-pill {
  display: inline-flex; align-items: center; gap: 0.35rem; padding: 0.16rem 0.5rem; margin: 0; width: auto;
  border-radius: 0.4rem; border: 1px solid var(--rs-border); background: var(--rs-surface);
  font-size: 0.74rem; font-family: ui-monospace, monospace; color: inherit; cursor: pointer;
}
.rs-file-pill:hover { border-color: var(--rs-accent); }
.rs-diff-file {
  border: 1px solid var(--rs-border); border-radius: 0.6rem; overflow: hidden;
  background: #09101d; color: #e2e8f0;
}
[data-theme="light"] .rs-diff-file { background: #ffffff; color: #24292f; }
.rs-diff-file-hdr {
  display: flex; align-items: center; justify-content: space-between; gap: 0.5rem;
  padding: 0.45rem 0.75rem; background: rgba(148, 163, 184, 0.1);
  border-bottom: 1px solid var(--rs-border); cursor: pointer; list-style: none;
  font-size: 0.8rem; font-family: ui-monospace, monospace;
}
.rs-diff-file-hdr::-webkit-details-marker { display: none; }
.rs-diff-file-hdr-left { display: flex; align-items: center; gap: 0.45rem; min-width: 0; }
.rs-diff-file-path { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 600; }
.rs-diff-badge {
  font-size: 0.66rem; padding: 0.05rem 0.35rem; border-radius: 0.3rem;
  border: 1px solid var(--rs-border); color: var(--rs-muted); text-transform: uppercase;
}
.rs-diff-table-wrap { overflow-x: auto; }
.rs-diff-table {
  width: 100%; border-collapse: collapse; font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  font-size: 0.78rem; line-height: 1.48; margin: 0;
}
.rs-diff-table td { padding: 0 0.5rem; border: 0; vertical-align: top; }
.rs-diff-ln {
  width: 1%; min-width: 3.1ch; text-align: right; user-select: none; color: var(--rs-muted);
  opacity: 0.65; border-right: 1px solid rgba(148, 163, 184, 0.14) !important; white-space: nowrap;
}
.rs-diff-sign { width: 1%; user-select: none; padding-right: 0.2rem !important; opacity: 0.85; }
.rs-diff-code { white-space: pre; width: 98%; }
.rs-diff-tr.add { background: rgba(34, 197, 94, 0.15); color: #86efac; }
.rs-diff-tr.del { background: rgba(239, 68, 68, 0.15); color: #fca5a5; }
.rs-diff-tr.hunk { background: rgba(59, 130, 246, 0.14); color: #93c5fd; }
.rs-diff-tr.hunk td { padding-top: 0.2rem; padding-bottom: 0.2rem; font-size: 0.74rem; }
[data-theme="light"] .rs-diff-tr.add { background: #e6ffec; color: #1a7f37; }
[data-theme="light"] .rs-diff-tr.del { background: #ffebe9; color: #cf222e; }
[data-theme="light"] .rs-diff-tr.hunk { background: #ddf4ff; color: #0969da; }
@media (max-width: 768px) {
  dialog.rs-viewer-dialog { padding: 0.4rem; }
  .rs-viewer-article { width: 96vw; max-height: 92vh; }
  .rs-viewer-body { padding: 0.7rem; }
}
.rs-dir-browser {
  border: 1px solid var(--rs-border); border-radius: 0.55rem; overflow: hidden;
  background: rgba(148, 163, 184, 0.04); display: flex; flex-direction: column;
}
.rs-dir-bar {
  display: flex; align-items: center; justify-content: space-between; gap: 0.5rem;
  padding: 0.35rem 0.6rem; border-bottom: 1px solid var(--rs-border);
  background: rgba(148, 163, 184, 0.08); font-size: 0.74rem;
}
.rs-dir-list { max-height: 210px; overflow-y: auto; display: flex; flex-direction: column; }
.rs-dir-row {
  display: flex; align-items: center; justify-content: space-between; gap: 0.5rem;
  padding: 0.38rem 0.65rem; border: 0; border-bottom: 1px solid rgba(148, 163, 184, 0.08);
  background: transparent; color: inherit; cursor: pointer; text-align: left; width: 100%; margin: 0;
  font-size: 0.8rem; font-family: ui-monospace, monospace;
}
.rs-dir-row:last-child { border-bottom: 0; }
.rs-dir-row:hover { background: rgba(148, 163, 184, 0.12); }
.rs-git-badge {
  font-size: 0.64rem; padding: 0.05rem 0.35rem; border-radius: 0.3rem;
  background: rgba(240, 90, 40, 0.18); border: 1px solid rgba(240, 90, 40, 0.45);
  color: var(--rs-accent); flex-shrink: 0;
}
.rs-slash-popup {
  border: 1px solid var(--rs-border); border-radius: 0.55rem; background: var(--rs-bg);
  max-height: 180px; overflow-y: auto; display: flex; flex-direction: column;
}
.rs-slash-item {
  display: flex; align-items: center; gap: 0.6rem; padding: 0.4rem 0.65rem;
  background: transparent; border: 0; color: inherit; cursor: pointer; text-align: left; width: 100%; margin: 0;
  font-size: 0.8rem;
}
.rs-slash-item:hover { background: rgba(148, 163, 184, 0.12); }
"#;

const WEB_UI_JS: &str = r#"
(() => {
  const shell = document.querySelector('.rs-shell');
  const basePrefix = (shell.dataset.basePrefix || '').replace(/\/$/, '');
  const token = new URLSearchParams(window.location.search).get('token') || '';
  const state = {
    cwd: shell.dataset.defaultCwd || '.',
    agents: [],
    activeAgentId: null,
    sessions: [],
    meta: {},
    searchSnippets: {},
    filter: 'active',
    searchQuery: '',
    sessionId: null,
    configOptions: [],
    items: [],
    isGenerating: false,
    pendingImages: [],
    inspectorTab: 'changes',
    gitStatus: null,
    wsFiles: [],
    wsFileQuery: '',
    gitHistory: null,
    historyPath: null,
    hostStats: null,
    slashCommands: [],
    dirListing: null,
    ws: null,
    rpcId: Math.floor(Math.random() * 1_000_000_000) + 1,
    pendingRpc: new Map(),
    isReplaying: false,
    renderRaf: null,
    loadSeq: 0,
    savedState: { active_agent_id: null, active_session_id: null, active_cwd: null, last_sessions_by_agent: {} },
  };

  function persistClientState(patch) {
    state.savedState = {
      ...state.savedState,
      ...patch,
      last_sessions_by_agent: {
        ...(state.savedState.last_sessions_by_agent || {}),
        ...(patch.active_agent_id && patch.active_session_id ? { [patch.active_agent_id]: patch.active_session_id } : {}),
      },
    };
    apiPost('/api/state', patch).catch(() => {});
  }

  function scheduleRenderTimeline() {
    if (state.isReplaying || state.renderRaf != null) return;
    state.renderRaf = requestAnimationFrame(() => {
      state.renderRaf = null;
      renderTimeline();
    });
  }

  const $ = (id) => document.getElementById(id);
  const authHeaders = () => token ? { 'Authorization': `Bearer ${token}` } : {};
  const withToken = (url) => {
    if (!token) return url;
    return url + (url.includes('?') ? '&' : '?') + 'token=' + encodeURIComponent(token);
  };

  async function apiGet(path) {
    const res = await fetch(basePrefix + path, { headers: authHeaders() });
    if (!res.ok) throw new Error(`${res.status}`);
    return res.json();
  }
  async function apiPost(path, body) {
    const res = await fetch(basePrefix + path, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', ...authHeaders() },
      body: JSON.stringify(body),
    });
    if (!res.ok) throw new Error(`${res.status}`);
    return res.json();
  }
  async function loadAuthImageInto(imgEl, path) {
    try {
      const res = await fetch(basePrefix + path, { headers: authHeaders() });
      if (!res.ok) return;
      const blob = await res.blob();
      const objUrl = URL.createObjectURL(blob);
      if (imgEl.dataset.blobUrl) {
        try { URL.revokeObjectURL(imgEl.dataset.blobUrl); } catch {}
      }
      imgEl.dataset.blobUrl = objUrl;
      imgEl.src = objUrl;
    } catch {}
  }

  function wsUrlForAgent(agentId) {
    const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
    const path = agentId ? `${basePrefix}/acp/${encodeURIComponent(agentId)}` : `${basePrefix}/acp`;
    return withToken(`${proto}//${window.location.host}${path}`);
  }

  function rpcCall(method, params) {
    return new Promise((resolve, reject) => {
      if (!state.ws || state.ws.readyState !== WebSocket.OPEN) return reject(new Error('Not connected'));
      const id = state.rpcId++;
      state.pendingRpc.set(id, { resolve, reject });
      state.ws.send(JSON.stringify({ jsonrpc: '2.0', id, method, params }));
    });
  }

  function escapeHtml(s) {
    return String(s).replace(/[&<>"']/g, (c) => ({ '&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;' }[c]));
  }

  const LUCIDE = {
    chevronRight: '<path d="m9 18 6-6-6-6"/>',
    checkCircle: '<circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/>',
    copy: '<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>',
    check: '<path d="M20 6 9 17l-5-5"/>',
    x: '<path d="M18 6 6 18"/><path d="m6 6 12 12"/>',
    pin: '<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>',
    archive: '<rect width="20" height="5" x="2" y="3" rx="1"/><path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8"/><path d="M10 12h4"/>',
    archiveRestore: '<rect width="20" height="5" x="2" y="3" rx="1"/><path d="M4 8v11a2 2 0 0 0 2 2h2"/><path d="M20 8v11a2 2 0 0 1-2 2h-2"/><path d="m9 15 3-3 3 3"/><path d="M12 12v9"/>',
  };
  function lucideSvg(name, size = 15) {
    return `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" style="display:inline-block;vertical-align:middle;flex-shrink:0;">${LUCIDE[name] || ''}</svg>`;
  }

  function safeUrl(raw) {
    const u = String(raw || '').trim();
    if (!u || /[\x00-\x1f\s]/.test(u)) return '';
    if (/^(https?:|mailto:|data:image\/(png|jpeg|jpg|gif|webp);base64,|\/(?!\/))/i.test(u)) return u;
    return '';
  }

  function renderInlineMd(s) {
    const tokens = [];
    const stash = (html) => {
      const idx = tokens.length;
      tokens.push(html);
      return `\u0000T${idx}\u0000`;
    };
    let raw = String(s || '').replace(/\u0000/g, '');
    // Extract code spans, images, and links into inert placeholders BEFORE emphasis formatting
    // so link/image/emphasis passes can never nest into or break HTML attributes.
    raw = raw.replace(/`([^`]+)`/g, (_, code) => stash(`<code>${escapeHtml(code)}</code>`));
    raw = raw.replace(/!\[([^\]]*)\]\(([^)\s]+)\)/g, (_, alt, url) => {
      const safe = safeUrl(url);
      return safe
        ? stash(`<img src="${escapeHtml(safe)}" alt="${escapeHtml(alt)}" loading="lazy">`)
        : escapeHtml(alt);
    });
    raw = raw.replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, (_, label, url) => {
      const safe = safeUrl(url);
      return safe
        ? stash(`<a href="${escapeHtml(safe)}" target="_blank" rel="noopener noreferrer">${escapeHtml(label)}</a>`)
        : escapeHtml(label);
    });
    let out = escapeHtml(raw);
    out = out.replace(/\*\*\*([^*]+)\*\*\*/g, '<strong><em>$1</em></strong>');
    out = out.replace(/\*\*([^*]+)\*\*\*/g, '<strong>$1</strong>*');
    out = out.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
    out = out.replace(/__([^_]+)__/g, '<strong>$1</strong>');
    out = out.replace(/~~([^~]+)~~/g, '<del>$1</del>');
    out = out.replace(/\*([^*]+)\*/g, '<em>$1</em>');
    return out.replace(/\u0000T(\d+)\u0000/g, (_, i) => tokens[Number(i)] || '');
  }

  function splitTableCells(line) {
    let s = line.trim();
    if (s.startsWith('|')) s = s.slice(1);
    if (s.endsWith('|')) s = s.slice(0, -1);
    return s.split('|').map((c) => c.trim());
  }

  const HL_KEYWORDS = new Set([
    'fn','let','mut','pub','struct','enum','impl','trait','for','in','while','loop','if','else','match','return','use','mod','crate','async','await','const','static','type','where','ref','move','unsafe','self','Self','true','false','None','Some','Ok','Err',
    'fun','val','var','class','object','interface','data','sealed','override','private','protected','internal','package','import','when','try','catch','finally','throw','null','this','super','suspend','companion',
    'function','export','default','from','extends','new','typeof','instanceof','void','yield','switch','case','break','continue','undefined','boolean','number','string','any',
    'def','lambda','with','as','pass','raise','except','elif','None','True','False','and','or','not','is','global','nonlocal',
    'SELECT','FROM','WHERE','INSERT','INTO','VALUES','UPDATE','SET','DELETE','CREATE','TABLE','IF','NOT','EXISTS','ORDER','BY','LIMIT','JOIN','ON','PRIMARY','KEY','TEXT','INTEGER','DEFAULT',
  ]);

  function highlightLine(line) {
    let out = '';
    let i = 0;
    const n = line.length;
    while (i < n) {
      const ch = line[i];
      if ((ch === '/' && line[i + 1] === '/') || (ch === '#' && (i === 0 || /\s/.test(line[i - 1])))) {
        out += `<span class="hl-cmt">${escapeHtml(line.slice(i))}</span>`;
        break;
      }
      if (ch === '"' || ch === "'" || ch === '`') {
        let j = i + 1;
        while (j < n && line[j] !== ch) { if (line[j] === '\\') j++; j++; }
        if (j < n) j++;
        out += `<span class="hl-str">${escapeHtml(line.slice(i, j))}</span>`;
        i = j;
        continue;
      }
      if (/[0-9]/.test(ch) && (i === 0 || !/[A-Za-z0-9_]/.test(line[i - 1]))) {
        let j = i;
        while (j < n && /[0-9a-fA-FxXbBoO._]/.test(line[j])) j++;
        out += `<span class="hl-num">${escapeHtml(line.slice(i, j))}</span>`;
        i = j;
        continue;
      }
      if (/[A-Za-z_]/.test(ch)) {
        let j = i;
        while (j < n && /[A-Za-z0-9_]/.test(line[j])) j++;
        const word = line.slice(i, j);
        if (HL_KEYWORDS.has(word)) out += `<span class="hl-kw">${escapeHtml(word)}</span>`;
        else if (/^[A-Z][A-Za-z0-9_]*$/.test(word)) out += `<span class="hl-type">${escapeHtml(word)}</span>`;
        else if (line[j] === '(') out += `<span class="hl-fn">${escapeHtml(word)}</span>`;
        else out += escapeHtml(word);
        i = j;
        continue;
      }
      out += escapeHtml(ch);
      i++;
    }
    return out;
  }

  function highlightDiffHtml(diff) {
    return String(diff || '').split('\n').map((line) => {
      let cls = '';
      if (line.startsWith('+') && !line.startsWith('+++')) cls = 'add';
      else if (line.startsWith('-') && !line.startsWith('---')) cls = 'del';
      else if (line.startsWith('@@')) cls = 'hunk';
      return `<span class="rs-diff-line ${cls}">${escapeHtml(line || ' ')}</span>`;
    }).join('');
  }

  function renderCodeCard(lang, code) {
    const cleanLang = (lang || '').trim().toLowerCase();
    const isDiff = cleanLang === 'diff' || cleanLang === 'patch' || (/^---\s/m.test(code) && /^\+\+\+\s/m.test(code)) || /^@@\s/m.test(code);
    const bodyHtml = isDiff
      ? `<pre style="padding:0.45rem 0;">${highlightDiffHtml(code)}</pre>`
      : `<pre><code>${code.split('\n').map(highlightLine).join('\n')}</code></pre>`;
    const encoded = encodeURIComponent(code);
    return `<div class="rs-code-card"><div class="rs-code-hdr"><span>${escapeHtml(cleanLang || (isDiff ? 'diff' : 'code'))}</span><button type="button" class="rs-mini-icon-btn rs-copy-code" data-code="${encoded}" title="Copy code">${lucideSvg('copy', 13)}</button></div>${bodyHtml}</div>`;
  }

  function isTableSep(line) {
    return /^\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)*\|?$/.test((line || '').trim());
  }

  function renderMarkdown(md) {
    const lines = String(md || '').split('\n');
    let html = '';
    let i = 0;
    while (i < lines.length) {
      const line = lines[i];
      const trimmed = line.trim();
      if (trimmed.startsWith('```') || trimmed.startsWith('~~~')) {
        const fence = trimmed.startsWith('```') ? '```' : '~~~';
        const lang = trimmed.slice(3).trim();
        const code = [];
        i++;
        while (i < lines.length && !lines[i].trimStart().startsWith(fence)) {
          code.push(lines[i]);
          i++;
        }
        if (i < lines.length) i++;
        html += renderCodeCard(lang, code.join('\n'));
        continue;
      }
      if (line.includes('|') && i + 1 < lines.length && isTableSep(lines[i + 1])) {
        const headers = splitTableCells(line);
        const aligns = splitTableCells(lines[i + 1]).map((c) => (c.startsWith(':') && c.endsWith(':') ? 'center' : (c.endsWith(':') ? 'right' : 'left')));
        i += 2;
        const rows = [];
        while (i < lines.length && lines[i].trim() && lines[i].includes('|')) {
          rows.push(splitTableCells(lines[i]));
          i++;
        }
        html += '<div style="overflow-x:auto"><table><thead><tr>' +
          headers.map((h, c) => `<th style="text-align:${aligns[c] || 'left'}">${renderInlineMd(h)}</th>`).join('') +
          '</tr></thead><tbody>' +
          rows.map((r) => '<tr>' + headers.map((_, c) => `<td style="text-align:${aligns[c] || 'left'}">${renderInlineMd(r[c] || '')}</td>`).join('') + '</tr>').join('') +
          '</tbody></table></div>';
        continue;
      }
      if (/^(?:[-*_]\s*){3,}$/.test(trimmed)) {
        html += '<hr>';
        i++;
        continue;
      }
      if (trimmed.startsWith('>')) {
        const q = [];
        while (i < lines.length && lines[i].trimStart().startsWith('>')) {
          q.push(renderInlineMd(lines[i].trimStart().replace(/^>\s?/, '')));
          i++;
        }
        html += `<blockquote>${q.join('<br>')}</blockquote>`;
        continue;
      }
      if (/^\s*[-*+]\s+\[[ xX]\]\s+/.test(line)) {
        const items = [];
        while (i < lines.length && /^\s*[-*+]\s+\[[ xX]\]\s+/.test(lines[i])) {
          const m = lines[i].match(/^\s*[-*+]\s+\[([ xX])\]\s+(.*)$/);
          const checked = m[1].toLowerCase() === 'x';
          items.push(`<li><input type="checkbox" disabled ${checked ? 'checked' : ''}> ${checked ? `<del>${renderInlineMd(m[2])}</del>` : renderInlineMd(m[2])}</li>`);
          i++;
        }
        html += `<ul class="rs-tasks">${items.join('')}</ul>`;
        continue;
      }
      const hm = trimmed.match(/^(#{1,6})\s+(.*)$/);
      if (hm) {
        const lvl = hm[1].length;
        html += `<h${lvl} style="margin:0.4rem 0">${renderInlineMd(hm[2])}</h${lvl}>`;
        i++;
        continue;
      }
      if (/^\s*[-*+]\s+/.test(line)) {
        const items = [];
        while (i < lines.length && /^\s*[-*+]\s+/.test(lines[i])) {
          items.push(`<li>${renderInlineMd(lines[i].replace(/^\s*[-*+]\s+/, ''))}</li>`);
          i++;
        }
        html += `<ul>${items.join('')}</ul>`;
        continue;
      }
      if (/^\s*\d+\.\s+/.test(line)) {
        const items = [];
        while (i < lines.length && /^\s*\d+\.\s+/.test(lines[i])) {
          items.push(`<li>${renderInlineMd(lines[i].replace(/^\s*\d+\.\s+/, ''))}</li>`);
          i++;
        }
        html += `<ol>${items.join('')}</ol>`;
        continue;
      }
      if (!trimmed) {
        i++;
        continue;
      }
      const para = [];
      while (
        i < lines.length &&
        lines[i].trim() &&
        !lines[i].trim().startsWith('```') &&
        !lines[i].trim().startsWith('~~~') &&
        !lines[i].trim().startsWith('>') &&
        !/^#{1,6}\s+/.test(lines[i].trim()) &&
        !/^\s*[-*+]\s+/.test(lines[i]) &&
        !/^\s*\d+\.\s+/.test(lines[i]) &&
        !/^(?:[-*_]\s*){3,}$/.test(lines[i].trim()) &&
        !(lines[i].includes('|') && i + 1 < lines.length && isTableSep(lines[i + 1]))
      ) {
        para.push(renderInlineMd(lines[i]));
        i++;
      }
      if (para.length) {
        html += `<p style="margin:0.25rem 0">${para.join('<br>')}</p>`;
      }
    }
    return html;
  }

  function renderTimeline() {
    const el = $('rs-timeline');
    el.innerHTML = '';
    let lastUserIdx = -1;
    state.items.forEach((it, idx) => { if (it.type === 'user') lastUserIdx = idx; });
    state.items.forEach((item, idx) => {
      if (item.type === 'user') {
        const div = document.createElement('div');
        div.className = 'rs-user-msg';
        div.innerHTML = `<span class="rs-user-chev">${lucideSvg('chevronRight', 15)}</span><span>${escapeHtml(item.body)}</span>`;
        el.appendChild(div);
      } else if (item.type === 'tool') {
        const qList = parseAskQuestionTool(item.title, item.rawObj);
        const qAnswered = qList && (idx < lastUserIdx || item.status === 'completed');
        if (qList && !qAnswered) {
          const div = document.createElement('div');
          div.className = 'rs-perm-card';
          div.innerHTML = `<strong>${qList.length === 1 ? 'Question' : `Questions (${qList.length})`}</strong>`;
          const form = document.createElement('form');
          form.style.cssText = 'display:flex;flex-direction:column;gap:0.65rem;margin:0;';
          qList.forEach((q, qIdx) => {
            const fs = document.createElement('div');
            fs.style.cssText = 'display:flex;flex-direction:column;gap:0.35rem;';
            const headerHtml = q.header ? `<span class="rs-branch-pill rs-mono" style="align-self:flex-start">${escapeHtml(q.header)}</span>` : '';
            fs.innerHTML = `${headerHtml}<div><strong>${escapeHtml(q.question)}</strong></div>`;
            const inputType = q.multiSelect ? 'checkbox' : 'radio';
            const groupName = `rs-tq-${idx}-${qIdx}`;
            (q.options || []).forEach((opt, oIdx) => {
              const lbl = document.createElement('label');
              lbl.style.cssText = 'display:flex;align-items:flex-start;gap:0.45rem;padding:0.4rem 0.55rem;border:1px solid var(--rs-border);border-radius:8px;cursor:pointer;margin:0;';
              const inp = document.createElement('input');
              inp.type = inputType;
              inp.name = groupName;
              inp.value = opt.label;
              inp.style.margin = '0.2rem 0 0 0';
              if (!q.multiSelect && oIdx === 0) inp.checked = true;
              const txt = document.createElement('span');
              txt.innerHTML = `<span>${escapeHtml(opt.label)}</span>${opt.description ? `<div class="rs-muted" style="font-size:0.78rem">${escapeHtml(opt.description)}</div>` : ''}`;
              lbl.appendChild(inp);
              lbl.appendChild(txt);
              fs.appendChild(lbl);
            });
            const otherLbl = document.createElement('label');
            otherLbl.style.cssText = 'display:flex;align-items:center;gap:0.45rem;padding:0.4rem 0.55rem;border:1px solid var(--rs-border);border-radius:8px;cursor:pointer;margin:0;';
            const otherInp = document.createElement('input');
            otherInp.type = inputType;
            otherInp.name = groupName;
            otherInp.value = '__other__';
            otherInp.style.margin = '0';
            const otherText = document.createElement('input');
            otherText.type = 'text';
            otherText.placeholder = 'Other…';
            otherText.style.cssText = 'margin:0;padding:0.2rem 0.45rem;font-size:0.84rem;height:auto;flex:1;';
            otherText.onfocus = () => { otherInp.checked = true; };
            otherLbl.appendChild(otherInp);
            otherLbl.appendChild(otherText);
            fs.appendChild(otherLbl);
            form.appendChild(fs);
          });
          const actions = document.createElement('div');
          actions.style.cssText = 'display:flex;gap:0.5rem;';
          const submitBtn = document.createElement('button');
          submitBtn.type = 'submit';
          submitBtn.textContent = 'Send Answer';
          actions.appendChild(submitBtn);
          form.appendChild(actions);
          form.onsubmit = (e) => {
            e.preventDefault();
            const parts = [];
            qList.forEach((q, qIdx) => {
              const groupName = `rs-tq-${idx}-${qIdx}`;
              const checked = [...form.querySelectorAll(`input[name="${groupName}"]:checked`)];
              const vals = [];
              for (const c of checked) {
                if (c.value === '__other__') {
                  const custom = c.parentElement.querySelector('input[type="text"]').value.trim();
                  if (custom) vals.push(custom);
                } else {
                  vals.push(c.value);
                }
              }
              if (vals.length) {
                const ans = q.multiSelect ? vals.join(', ') : vals[vals.length - 1];
                parts.push(qList.length === 1 ? ans : `${qIdx + 1}. ${ans}`);
              }
            });
            const reply = parts.join('\n').trim();
            if (!reply) return;
            $('rs-prompt-input').value = reply;
            $('rs-composer-form').requestSubmit();
          };
          div.appendChild(form);
          el.appendChild(div);
          return;
        }
        const d = document.createElement('details');
        d.className = 'rs-tool-card';
        const effectiveDone = item.status === 'completed' || Boolean(qAnswered);
        const icon = effectiveDone
          ? `<span style="color:#4ade80">${lucideSvg('checkCircle', 14)}</span>`
          : `<span style="color:var(--rs-accent)">${lucideSvg('chevronRight', 14)}</span>`;
        const mediaTarget = resolveToolMediaTarget(item.title, item.kind, item.detail, state.cwd);
        if (mediaTarget) {
          const badgeHtml = `<span class="rs-mono" style="font-size:0.72rem;color:var(--rs-accent);">${escapeHtml(mediaTarget.badgeLabel)}</span>`;
          d.innerHTML = `<summary style="display:flex;align-items:center;gap:0.4rem;" title="${escapeHtml(item.title)}">${icon}<span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(`File ${mediaTarget.fileName}`)}</span>${badgeHtml}</summary><div class="rs-tool-media-slot" style="padding:0.45rem 0.65rem;font-size:0.82rem;"><span class="rs-muted">Expand to load preview…</span></div>`;
          let loaded = false;
          d.addEventListener('toggle', () => {
            if (!d.open || loaded) return;
            loaded = true;
            const slot = d.querySelector('.rs-tool-media-slot');
            if (slot) loadToolMediaPreview(slot, mediaTarget, item.detail || '');
          });
        } else if (qList) {
          const badgeHtml = `<span class="rs-mono" style="font-size:0.72rem;color:#4ade80;">Answered</span>`;
          const summaryTitle = qList[0].question || item.title;
          const bodyHtml = `<div style="padding:0.45rem 0.65rem;font-size:0.82rem;">${qList.map((q) => `<div><strong>${escapeHtml(q.question)}</strong></div>${(q.options || []).map((o) => `<div class="rs-muted">• ${escapeHtml(o.label)}</div>`).join('')}`).join('')}</div>`;
          d.innerHTML = `<summary style="display:flex;align-items:center;gap:0.4rem;">${icon}<span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(summaryTitle)}</span>${badgeHtml}</summary>${bodyHtml}`;
        } else {
          const { badgeHtml, bodyHtml } = renderWellKnownOrDetail(item.title, item.detail, item.rawObj);
          d.innerHTML = `<summary style="display:flex;align-items:center;gap:0.4rem;">${icon}<span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(item.title)}</span>${badgeHtml}</summary>${bodyHtml}`;
        }
        el.appendChild(d);
      } else if (item.type === 'permission') {
        const div = document.createElement('div');
        div.className = 'rs-perm-card';
        const qs = Array.isArray(item.questions) ? item.questions : [];
        if (qs.length > 0) {
          div.innerHTML = `<strong>${qs.length === 1 ? 'Question' : `Questions (${qs.length})`}</strong>`;
          if (item.resolved) {
            div.innerHTML += `<div class="rs-muted">Answered: ${escapeHtml(item.resolved)}</div>`;
          } else {
            const form = document.createElement('form');
            form.style.cssText = 'display:flex;flex-direction:column;gap:0.65rem;margin:0;';
            qs.forEach((q, qIdx) => {
              const fs = document.createElement('div');
              fs.style.cssText = 'display:flex;flex-direction:column;gap:0.35rem;';
              const headerHtml = q.header ? `<span class="rs-branch-pill rs-mono" style="align-self:flex-start">${escapeHtml(q.header)}</span>` : '';
              fs.innerHTML = `${headerHtml}<div><strong>${escapeHtml(q.question)}</strong></div>`;
              const inputType = q.multiSelect ? 'checkbox' : 'radio';
              const fieldName = `q_${qIdx}`;
              (q.options || []).forEach((opt, oIdx) => {
                const lbl = document.createElement('label');
                lbl.style.cssText = 'display:flex;align-items:flex-start;gap:0.5rem;padding:0.4rem 0.55rem;border:1px solid var(--rs-border);border-radius:0.5rem;cursor:pointer;margin:0;';
                lbl.innerHTML = `<input type="${inputType}" name="${fieldName}" value="${escapeHtml(opt.label)}" ${!q.multiSelect && oIdx === 0 ? 'checked' : ''} style="margin-top:0.2rem"><span><strong>${escapeHtml(opt.label)}</strong>${opt.description ? `<br><small class="rs-muted">${escapeHtml(opt.description)}</small>` : ''}</span>`;
                fs.appendChild(lbl);
              });
              const otherWrap = document.createElement('div');
              otherWrap.style.cssText = 'display:flex;align-items:center;gap:0.5rem;';
              otherWrap.innerHTML = `<input type="${inputType}" name="${fieldName}" value="__other__" style="margin:0"><input type="text" data-other="${qIdx}" placeholder="Other (type custom answer)…" style="margin:0;padding:0.3rem 0.5rem;font-size:0.85rem;">`;
              const otherInput = otherWrap.querySelector('input[type="text"]');
              const otherToggle = otherWrap.querySelector(`input[type="${inputType}"]`);
              otherInput.onfocus = () => { otherToggle.checked = true; };
              fs.appendChild(otherWrap);
              form.appendChild(fs);
            });
            const row = document.createElement('div');
            row.className = 'rs-chips';
            const submitOpt = (item.options || []).find((o) => String(o.kind || '').includes('allow')) || (item.options || [])[0];
            const cancelOpt = (item.options || []).find((o) => String(o.kind || '').includes('reject') || o.optionId === 'cancel') || null;
            const submitBtn = document.createElement('button');
            submitBtn.type = 'submit'; submitBtn.className = 'rs-sm-btn'; submitBtn.textContent = (submitOpt && submitOpt.name) || 'Submit';
            const cancelBtn = document.createElement('button');
            cancelBtn.type = 'button'; cancelBtn.className = 'outline secondary rs-sm-btn'; cancelBtn.textContent = (cancelOpt && cancelOpt.name) || 'Cancel';
            cancelBtn.onclick = () => respondPermission(item, cancelOpt);
            row.appendChild(submitBtn);
            row.appendChild(cancelBtn);
            form.appendChild(row);
            form.onsubmit = (ev) => {
              ev.preventDefault();
              const answers = {};
              qs.forEach((q, qIdx) => {
                const fieldName = `q_${qIdx}`;
                const checked = Array.from(form.querySelectorAll(`input[name="${fieldName}"]:checked`)).map((el) => {
                  if (el.value === '__other__') {
                    return (form.querySelector(`input[data-other="${qIdx}"]`).value || '').trim();
                  }
                  return el.value;
                }).filter(Boolean);
                if (checked.length) answers[String(qIdx)] = q.multiSelect ? checked.join(', ') : checked[checked.length - 1];
              });
              respondPermission(item, submitOpt, answers);
            };
            div.appendChild(form);
          }
        } else {
          div.innerHTML = `<strong>Permission Requested</strong><div class="rs-mono">${escapeHtml(item.title)}</div>`;
          if (item.resolved) {
            div.innerHTML += `<div class="rs-muted">Decision: ${escapeHtml(item.resolved)}</div>`;
          } else {
            const row = document.createElement('div');
            row.className = 'rs-chips';
            const hasReject = (item.options || []).some((o) => String(o.kind || '').includes('reject') || o.optionId === 'cancel');
            for (const opt of item.options || []) {
              const b = document.createElement('button');
              const isReject = String(opt.kind || '').includes('reject') || opt.optionId === 'cancel';
              b.type = 'button'; b.className = isReject ? 'outline secondary rs-sm-btn' : 'rs-sm-btn'; b.textContent = opt.name;
              b.onclick = () => respondPermission(item, opt);
              row.appendChild(b);
            }
            if (!hasReject) {
              const deny = document.createElement('button');
              deny.type = 'button'; deny.className = 'outline secondary rs-sm-btn'; deny.textContent = 'Deny';
              deny.onclick = () => respondPermission(item, null);
              row.appendChild(deny);
            }
            div.appendChild(row);
          }
        }
        el.appendChild(div);
      } else {
        const div = document.createElement('div');
        div.className = 'rs-agent-msg';
        if (item.thought) {
          div.innerHTML += `<details class="rs-thought"><summary>Thought</summary><div>${escapeHtml(item.thought)}</div></details>`;
        }
        if (item.body) {
          const body = document.createElement('div');
          body.className = 'rs-agent-body';
          body.innerHTML = renderMarkdown(item.body);
          body.querySelectorAll('.rs-copy-code').forEach((btn) => {
            btn.onclick = () => {
              navigator.clipboard.writeText(decodeURIComponent(btn.dataset.code || ''));
              btn.innerHTML = lucideSvg('check', 13);
              setTimeout(() => { btn.innerHTML = lucideSvg('copy', 13); }, 1200);
            };
          });
          div.appendChild(body);
          const footer = document.createElement('div');
          footer.className = 'rs-agent-footer';
          const tok = Math.max(1, Math.floor(item.body.length / 4));
          footer.innerHTML = `<span class="rs-mono">~${tok} out</span>`;
          const copyBtn = document.createElement('button');
          copyBtn.type = 'button'; copyBtn.className = 'rs-mini-icon-btn'; copyBtn.title = 'Copy reply'; copyBtn.innerHTML = lucideSvg('copy', 14);
          copyBtn.onclick = () => { navigator.clipboard.writeText(item.body); copyBtn.innerHTML = lucideSvg('check', 14); setTimeout(() => { copyBtn.innerHTML = lucideSvg('copy', 14); }, 1200); };
          footer.appendChild(copyBtn);
          div.appendChild(footer);
        }
        el.appendChild(div);
      }
    });
    el.scrollTop = el.scrollHeight;
  }

  function respondPermission(item, opt, answers) {
    if (!state.ws || state.ws.readyState !== WebSocket.OPEN) return;
    const outcome = opt ? { outcome: 'selected', optionId: opt.optionId } : { outcome: 'cancelled' };
    const result = answers && Object.keys(answers).length ? { outcome, answers } : { outcome };
    state.ws.send(JSON.stringify({ jsonrpc: '2.0', id: item.requestId, result }));
    item.resolved = answers && Object.keys(answers).length
      ? Object.values(answers).join(' · ')
      : (opt ? opt.name : 'Denied');
    renderTimeline();
  }

  function renderSessions() {
    const list = $('rs-session-list');
    const q = state.searchQuery.trim().toLowerCase();
    const filtered = state.sessions.filter((s) => {
      const m = state.meta[s.sessionId] || {};
      if (q) {
        return (s.title || '').toLowerCase().includes(q)
          || (s.cwd || '').toLowerCase().includes(q)
          || Boolean(state.searchSnippets[s.sessionId]);
      }
      if (state.filter === 'active') return !m.archived;
      if (state.filter === 'pinned') return Boolean(m.pinned) && !m.archived;
      if (state.filter === 'archived') return Boolean(m.archived);
      return true;
    }).sort((a, b) => Number(Boolean((state.meta[b.sessionId] || {}).pinned)) - Number(Boolean((state.meta[a.sessionId] || {}).pinned)));

    list.innerHTML = '';
    if (!filtered.length) {
      list.innerHTML = '<div class="rs-muted" style="padding:0.5rem">No sessions match.</div>';
      return;
    }
    for (const s of filtered) {
      const m = state.meta[s.sessionId] || {};
      const row = document.createElement('div');
      row.className = 'rs-session-row' + (s.sessionId === state.sessionId ? ' active' : '');
      const metaDiv = document.createElement('div');
      metaDiv.className = 'rs-session-meta';
      const title = s.title || s.sessionId.slice(0, 12);
      const pinPrefix = m.pinned ? `<span style="color:var(--rs-accent);margin-right:0.25rem">${lucideSvg('pin', 12)}</span>` : '';
      metaDiv.innerHTML = `<div class="rs-session-title">${pinPrefix}${escapeHtml(title)}</div>`
        + (state.searchSnippets[s.sessionId] ? `<div class="rs-session-snippet">${escapeHtml(state.searchSnippets[s.sessionId])}</div>` : '');
      metaDiv.onclick = () => {
        shell.classList.remove('show-mobile-sidebar');
        selectSession(s);
      };
      const actions = document.createElement('div');
      actions.className = 'rs-row-actions';
      const pinBtn = document.createElement('button');
      pinBtn.type = 'button'; pinBtn.className = 'rs-mini-icon-btn' + (m.pinned ? ' active' : ''); pinBtn.title = m.pinned ? 'Unpin session' : 'Pin session'; pinBtn.innerHTML = lucideSvg('pin', 14);
      pinBtn.onclick = async (e) => { e.stopPropagation(); await updateMeta(s.sessionId, { pinned: !m.pinned }); };
      const archBtn = document.createElement('button');
      archBtn.type = 'button'; archBtn.className = 'rs-mini-icon-btn'; archBtn.title = m.archived ? 'Restore session' : 'Archive session'; archBtn.innerHTML = lucideSvg(m.archived ? 'archiveRestore' : 'archive', 14);
      archBtn.onclick = async (e) => { e.stopPropagation(); await updateMeta(s.sessionId, { archived: !m.archived }); };
      actions.append(pinBtn, archBtn);
      row.append(metaDiv, actions);
      list.appendChild(row);
    }
  }

  async function updateMeta(sessionId, patch) {
    const res = await apiPost('/api/meta', { session_id: sessionId, ...patch });
    state.meta[sessionId] = res;
    renderSessions();
  }

  function renderConfigOptions() {
    const wrap = $('rs-config-chips');
    wrap.innerHTML = '';
    for (const opt of state.configOptions) {
      if (!opt.options || !opt.options.length) continue;
      const sel = document.createElement('select');
      sel.title = opt.name;
      for (const ch of opt.options) {
        const o = document.createElement('option');
        o.value = ch.value; o.textContent = `${opt.name}: ${ch.name}`;
        o.selected = ch.value === opt.currentValue;
        sel.appendChild(o);
      }
      sel.onchange = async () => {
        if (!state.sessionId) return;
        const r = await rpcCall('session/set_config_option', { sessionId: state.sessionId, configId: opt.id, value: sel.value });
        if (r && r.configOptions) { state.configOptions = r.configOptions; renderConfigOptions(); }
      };
      wrap.appendChild(sel);
    }
  }

  const RAIL_COLORS = ['#f05a28', '#38bdf8', '#4ade80', '#c084fc', '#fbbf24', '#f472b6', '#2dd4bf', '#a3e635'];

  async function loadHistory(pathFilter) {
    state.historyPath = pathFilter || null;
    const cwdParam = encodeURIComponent(state.cwd);
    const pathParam = state.historyPath ? `&path=${encodeURIComponent(state.historyPath)}` : '';
    try {
      state.gitHistory = await apiGet(`/workspace/history?cwd=${cwdParam}${pathParam}`);
    } catch {
      state.gitHistory = { is_repo: false, max_lanes: 0, commits: [] };
    }
    if (state.inspectorTab === 'history') renderInspectorBody();
  }

  function openFileHistory(path) {
    state.inspectorTab = 'history';
    $('rs-inspector-tabs').querySelectorAll('.rs-chip').forEach((c) => {
      c.classList.toggle('active', c.dataset.tab === 'history');
    });
    $('rs-inspector-body').innerHTML = '<div class="rs-muted">Loading git history…</div>';
    loadHistory(path);
  }

  function renderCommitRailSvg(c, maxLanes) {
    const laneW = 14;
    const h = 100;
    const cy = 50;
    const w = Math.max(24, Math.min(maxLanes || 1, 10) * laneW + 10);
    const xOf = (col) => 10 + col * laneW;
    let paths = '';
    for (const col of (c.pass_through || [])) {
      const x = xOf(col);
      const colr = RAIL_COLORS[col % RAIL_COLORS.length];
      paths += `<line x1="${x}" y1="0" x2="${x}" y2="${h}" stroke="${colr}" stroke-width="2" stroke-opacity="0.78" vector-effect="non-scaling-stroke"/>`;
    }
    for (const e of (c.in_edges || [])) {
      const x1 = xOf(e.from_col), x2 = xOf(e.to_col);
      const colr = RAIL_COLORS[e.color_idx % RAIL_COLORS.length];
      paths += x1 === x2
        ? `<line x1="${x1}" y1="0" x2="${x2}" y2="${cy}" stroke="${colr}" stroke-width="2" vector-effect="non-scaling-stroke"/>`
        : `<path d="M ${x1} 0 C ${x1} ${cy * 0.65}, ${x2} ${cy * 0.35}, ${x2} ${cy}" fill="none" stroke="${colr}" stroke-width="2" vector-effect="non-scaling-stroke"/>`;
    }
    for (const e of (c.out_edges || [])) {
      const x1 = xOf(e.from_col), x2 = xOf(e.to_col);
      const colr = RAIL_COLORS[e.color_idx % RAIL_COLORS.length];
      paths += x1 === x2
        ? `<line x1="${x1}" y1="${cy}" x2="${x2}" y2="${h}" stroke="${colr}" stroke-width="2" vector-effect="non-scaling-stroke"/>`
        : `<path d="M ${x1} ${cy} C ${x1} ${cy + (h - cy) * 0.65}, ${x2} ${cy + (h - cy) * 0.35}, ${x2} ${h}" fill="none" stroke="${colr}" stroke-width="2" vector-effect="non-scaling-stroke"/>`;
    }
    const cx = xOf(c.col);
    const nodeColor = RAIL_COLORS[c.color_idx % RAIL_COLORS.length];
    const isMerge = (c.parents || []).length > 1;
    const dotStyle = isMerge
      ? `left:${cx}px;border-color:${nodeColor};`
      : `left:${cx}px;background:${nodeColor};`;
    return `<div class="rs-rail-wrap" style="width:${w}px;"><svg class="rs-rail-svg" viewBox="0 0 ${w} ${h}" preserveAspectRatio="none">${paths}</svg><span class="rs-rail-dot${isMerge ? ' merge' : ''}" style="${dotStyle}"></span></div>`;
  }

  function openViewerDialog({ title, subtitle = '', actionsHtml = '', bodyHtml = '' }) {
    const dlg = $('rs-viewer-dialog');
    $('rs-viewer-title').textContent = title || 'Preview';
    $('rs-viewer-title').title = title || '';
    const subEl = $('rs-viewer-subtitle');
    subEl.textContent = subtitle || '';
    subEl.hidden = !subtitle;
    $('rs-viewer-extra-actions').innerHTML = actionsHtml;
    const body = $('rs-viewer-body');
    body.innerHTML = bodyHtml;
    body.scrollTop = 0;
    body.querySelectorAll('.rs-copy-code').forEach((btn) => {
      btn.onclick = () => {
        navigator.clipboard.writeText(decodeURIComponent(btn.dataset.code || '')).catch(() => {});
        btn.innerHTML = lucideSvg('check', 13);
        setTimeout(() => { btn.innerHTML = lucideSvg('copy', 13); }, 1200);
      };
    });
    if (!dlg.open) dlg.showModal();
    return body;
  }

  function closeViewerDialog() {
    const dlg = $('rs-viewer-dialog');
    if (dlg && dlg.open) dlg.close();
  }

  function authorInitials(name) {
    const parts = String(name || '?').trim().split(/\s+/).filter(Boolean);
    if (!parts.length) return '?';
    if (parts.length === 1) return parts[0].slice(0, 2).toUpperCase();
    return (parts[0][0] + parts[parts.length - 1][0]).toUpperCase();
  }

  function parseUnifiedDiffFiles(rawDiff) {
    const text = String(rawDiff || '').trim();
    if (!text) return [];
    const lines = text.split('\n');
    const files = [];
    let current = null;
    for (const line of lines) {
      if (line.startsWith('diff --git ')) {
        if (current) files.push(current);
        const match = /^diff --git a\/(.+?) b\/(.+)$/.exec(line);
        current = {
          path: match ? match[2] : line.replace(/^diff --git\s+/, ''),
          oldPath: match ? match[1] : null,
          badge: '',
          lines: [],
          added: 0,
          removed: 0,
        };
        continue;
      }
      if (!current) {
        current = { path: 'diff', oldPath: null, badge: '', lines: [], added: 0, removed: 0 };
      }
      if (line.startsWith('new file mode ')) { current.badge = 'added'; continue; }
      if (line.startsWith('deleted file mode ')) { current.badge = 'deleted'; continue; }
      if (line.startsWith('rename from ') || line.startsWith('rename to ')) { current.badge = 'renamed'; continue; }
      if (line.startsWith('Binary files ') || line.startsWith('GIT binary patch')) { current.badge = 'binary'; current.lines.push(line); continue; }
      if (
        line.startsWith('index ') ||
        line.startsWith('--- ') ||
        line.startsWith('+++ ') ||
        line.startsWith('old mode ') ||
        line.startsWith('new mode ') ||
        line.startsWith('similarity index ')
      ) {
        continue;
      }
      if (line.startsWith('+')) current.added++;
      else if (line.startsWith('-')) current.removed++;
      current.lines.push(line);
    }
    if (current) files.push(current);
    return files;
  }

  function renderStructuredDiffTable(patchLines) {
    const lines = Array.isArray(patchLines) ? patchLines : String(patchLines || '').split('\n');
    const hasHunk = lines.some((l) => l.startsWith('@@ '));
    if (!hasHunk) {
      return `<pre style="padding:0.55rem 0;margin:0;overflow:auto;font-size:0.78rem;">${highlightDiffHtml(lines.join('\n') || '(no text changes)')}</pre>`;
    }
    let oldLn = 0;
    let newLn = 0;
    const rows = [];
    for (const line of lines) {
      if (line.startsWith('@@')) {
        const m = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@(.*)$/.exec(line);
        if (m) {
          oldLn = parseInt(m[1], 10);
          newLn = parseInt(m[2], 10);
          const ctx = (m[3] || '').trim();
          const label = ctx ? `Lines ${oldLn} → ${newLn} · ${ctx}` : `Lines ${oldLn} → ${newLn}`;
          rows.push(`<tr class="rs-diff-tr hunk"><td class="rs-diff-ln">…</td><td class="rs-diff-ln">…</td><td class="rs-diff-sign"></td><td class="rs-diff-code">${escapeHtml(label)}</td></tr>`);
        } else {
          rows.push(`<tr class="rs-diff-tr hunk"><td class="rs-diff-ln">…</td><td class="rs-diff-ln">…</td><td class="rs-diff-sign"></td><td class="rs-diff-code">${escapeHtml(line)}</td></tr>`);
        }
        continue;
      }
      if (line.startsWith('\\ No newline')) {
        rows.push(`<tr class="rs-diff-tr"><td class="rs-diff-ln"></td><td class="rs-diff-ln"></td><td class="rs-diff-sign"></td><td class="rs-diff-code rs-muted">${escapeHtml(line)}</td></tr>`);
        continue;
      }
      if (line.startsWith('+')) {
        rows.push(`<tr class="rs-diff-tr add"><td class="rs-diff-ln"></td><td class="rs-diff-ln">${newLn++}</td><td class="rs-diff-sign">+</td><td class="rs-diff-code">${highlightLine(line.slice(1) || ' ')}</td></tr>`);
      } else if (line.startsWith('-')) {
        rows.push(`<tr class="rs-diff-tr del"><td class="rs-diff-ln">${oldLn++}</td><td class="rs-diff-ln"></td><td class="rs-diff-sign">-</td><td class="rs-diff-code">${highlightLine(line.slice(1) || ' ')}</td></tr>`);
      } else {
        const content = line.startsWith(' ') ? line.slice(1) : line;
        rows.push(`<tr class="rs-diff-tr"><td class="rs-diff-ln">${oldLn++}</td><td class="rs-diff-ln">${newLn++}</td><td class="rs-diff-sign"> </td><td class="rs-diff-code">${highlightLine(content || ' ')}</td></tr>`);
      }
    }
    return `<div class="rs-diff-table-wrap"><table class="rs-diff-table"><tbody>${rows.join('')}</tbody></table></div>`;
  }

  async function previewCommit(hash) {
    openViewerDialog({
      title: `Commit ${hash.slice(0, 7)}`,
      subtitle: 'Loading commit details…',
      bodyHtml: '<div class="rs-muted">Loading commit…</div>',
    });
    const pathParam = state.historyPath ? `&path=${encodeURIComponent(state.historyPath)}` : '';
    let data;
    try {
      data = await apiGet(`/workspace/commit?cwd=${encodeURIComponent(state.cwd)}&hash=${encodeURIComponent(hash)}${pathParam}`);
    } catch (err) {
      openViewerDialog({
        title: `Commit ${hash.slice(0, 7)}`,
        subtitle: 'Error',
        bodyHtml: `<div class="rs-muted">Failed to load commit (${escapeHtml(err.message || 'error')}).</div>`,
      });
      return;
    }
    const shortHash = data.short_hash || (data.hash || hash).slice(0, 7);
    const fullHash = data.hash || hash;
    const when = data.timestamp ? new Date(data.timestamp * 1000).toLocaleString() : '';
    const statsList = Array.isArray(data.files) ? data.files : [];
    const totalAdded = statsList.reduce((acc, f) => acc + (f.added || 0), 0);
    const totalRemoved = statsList.reduce((acc, f) => acc + (f.removed || 0), 0);
    const statByPath = new Map(statsList.map((f) => [f.path, f]));

    const parentsHtml = (data.parents || []).length
      ? `<span>Parents: ${(data.parents || []).map((p) => `<button type="button" class="rs-hash-btn rs-parent-commit" data-hash="${escapeHtml(p)}" title="Open parent commit ${escapeHtml(p)}">${escapeHtml(p.slice(0, 7))}</button>`).join(' ')}</span>`
      : '';

    const filesSummaryHtml = statsList.length
      ? `<div class="rs-commit-files">${statsList.map((f, idx) => `<button type="button" class="rs-file-pill" data-file-idx="${idx}" title="${escapeHtml(f.path)}"><span>${escapeHtml(f.path)}</span>${f.binary ? '<span class="rs-muted">bin</span>' : `<span class="rs-diff-add">+${f.added}</span><span class="rs-diff-del">-${f.removed}</span>`}</button>`).join('')}</div>`
      : '';

    const headerCard = `<div class="rs-commit-card">
      <h4 class="rs-commit-subject">${escapeHtml(data.subject || shortHash)}</h4>
      ${data.body ? `<pre class="rs-commit-body">${escapeHtml(data.body)}</pre>` : ''}
      <div class="rs-commit-meta">
        <span class="rs-commit-author"><span class="rs-avatar">${escapeHtml(authorInitials(data.author))}</span><strong>${escapeHtml(data.author || 'Unknown')}</strong>${data.author_email ? `<span class="rs-muted">&lt;${escapeHtml(data.author_email)}&gt;</span>` : ''}</span>
        ${when ? `<span>${escapeHtml(when)}</span>` : ''}
        <button type="button" class="rs-hash-btn" id="rs-copy-commit-hash" title="Copy full commit hash">${escapeHtml(shortHash)} ${lucideSvg('copy', 12)}</button>
        ${parentsHtml}
        ${statsList.length ? `<span>${statsList.length} file${statsList.length === 1 ? '' : 's'} · <span class="rs-diff-add">+${totalAdded}</span> <span class="rs-diff-del">-${totalRemoved}</span></span>` : ''}
      </div>
      ${filesSummaryHtml}
    </div>`;

    const parsedFiles = parseUnifiedDiffFiles(data.diff || '');
    const diffsHtml = parsedFiles.length
      ? parsedFiles.map((f, idx) => {
          const st = statByPath.get(f.path);
          const added = st ? st.added : f.added;
          const removed = st ? st.removed : f.removed;
          const badge = f.badge || (st && st.binary ? 'binary' : '');
          const badgeHtml = badge ? `<span class="rs-diff-badge">${escapeHtml(badge)}</span>` : '';
          const countsHtml = badge === 'binary'
            ? '<span class="rs-muted">binary</span>'
            : `<span class="rs-diff-add">+${added}</span> <span class="rs-diff-del">-${removed}</span>`;
          return `<details open class="rs-diff-file" id="rs-diff-file-${idx}">
            <summary class="rs-diff-file-hdr">
              <span class="rs-diff-file-hdr-left"><span class="rs-diff-file-path" title="${escapeHtml(f.path)}">${escapeHtml(f.path)}</span>${badgeHtml}</span>
              <span style="display:flex;align-items:center;gap:0.5rem;flex-shrink:0;">
                <span>${countsHtml}</span>
                <button type="button" class="outline secondary rs-mini-btn rs-diff-file-hist" data-path="${escapeHtml(f.path)}">History</button>
              </span>
            </summary>
            ${renderStructuredDiffTable(f.lines)}
          </details>`;
        }).join('')
      : '<div class="rs-muted">No diff hunks in this commit.</div>';

    const truncNote = data.truncated ? '<div class="rs-muted" style="font-size:0.76rem;">Diff output was truncated at 128 KB.</div>' : '';
    const body = openViewerDialog({
      title: data.subject || `Commit ${shortHash}`,
      subtitle: `${shortHash}${state.historyPath ? ` · filtered to ${state.historyPath}` : ''}`,
      bodyHtml: headerCard + diffsHtml + truncNote,
    });

    const copyBtn = body.querySelector('#rs-copy-commit-hash');
    if (copyBtn) {
      copyBtn.onclick = () => {
        navigator.clipboard.writeText(fullHash).catch(() => {});
        const orig = copyBtn.innerHTML;
        copyBtn.textContent = 'Copied!';
        setTimeout(() => { copyBtn.innerHTML = orig; }, 1200);
      };
    }
    body.querySelectorAll('.rs-parent-commit').forEach((btn) => {
      btn.onclick = () => previewCommit(btn.dataset.hash);
    });
    body.querySelectorAll('.rs-file-pill').forEach((btn) => {
      btn.onclick = () => {
        const target = body.querySelector(`#rs-diff-file-${btn.dataset.fileIdx}`);
        if (target) {
          target.open = true;
          target.scrollIntoView({ behavior: 'smooth', block: 'start' });
        }
      };
    });
    body.querySelectorAll('.rs-diff-file-hist').forEach((btn) => {
      btn.onclick = (ev) => {
        ev.preventDefault();
        ev.stopPropagation();
        closeViewerDialog();
        openFileHistory(btn.dataset.path);
      };
    });
  }

  async function refreshInspector() {
    const cwdEl = $('rs-ws-cwd');
    if (cwdEl) { cwdEl.textContent = state.cwd; cwdEl.title = state.cwd; }
    const cwdParam = encodeURIComponent(state.cwd);
    const histPath = state.historyPath ? `&path=${encodeURIComponent(state.historyPath)}` : '';
    try {
      const [git, files, host, hist] = await Promise.all([
        apiGet(`/workspace/git?cwd=${cwdParam}`).catch(() => null),
        apiGet(`/workspace/files?cwd=${cwdParam}`).catch(() => ({ files: [] })),
        apiGet(`/host/stats?cwd=${cwdParam}`).catch(() => null),
        apiGet(`/workspace/history?cwd=${cwdParam}${histPath}`).catch(() => null),
      ]);
      state.gitStatus = git;
      state.wsFiles = (files && files.files) || [];
      state.hostStats = host;
      state.gitHistory = hist;
      const bp = $('rs-branch-pill');
      if (git && git.is_repo && git.branch) {
        bp.hidden = false;
        bp.textContent = git.files.length ? `${git.branch}* ${git.files.length}` : git.branch;
      } else {
        bp.hidden = true;
      }
      renderInspectorBody();
    } catch (_) {}
  }

  function renderInspectorBody() {
    const body = $('rs-inspector-body');
    body.innerHTML = '';
    if (state.inspectorTab === 'changes') {
      const g = state.gitStatus;
      if (!g || !g.is_repo) { body.innerHTML = '<div class="rs-muted">Not a git repository.</div>'; return; }
      body.innerHTML = `<div class="rs-mono"><strong>${escapeHtml(g.branch || 'HEAD')}</strong> ${g.ahead ? `↑${g.ahead}` : ''} ${g.behind ? `↓${g.behind}` : ''}</div>`;
      if (!g.files.length) { body.innerHTML += '<div class="rs-muted">Working tree clean.</div>'; return; }
      for (const f of g.files) {
        const r = document.createElement('div');
        r.className = 'rs-file-row';
        r.innerHTML = `<span>${escapeHtml(f.status)} ${escapeHtml(f.path)}</span><span><span class="rs-diff-add">+${f.added}</span> <span class="rs-diff-del">-${f.removed}</span></span>`;
        r.onclick = () => previewDiff(f.path);
        body.appendChild(r);
      }
    } else if (state.inspectorTab === 'files') {
      const searchInp = document.createElement('input');
      searchInp.type = 'search';
      searchInp.placeholder = 'Filter workspace files…';
      searchInp.value = state.wsFileQuery || '';
      searchInp.style.cssText = 'margin:0 0 0.35rem 0;padding:0.3rem 0.6rem;font-size:0.78rem;height:auto;';
      const listWrap = document.createElement('div');
      listWrap.style.cssText = 'display:flex;flex-direction:column;';
      const renderFileRows = (files) => {
        listWrap.innerHTML = '';
        if (!files.length) {
          listWrap.innerHTML = '<div class="rs-muted">No matching files.</div>';
          return;
        }
        for (const f of files.slice(0, 150)) {
          const r = document.createElement('div');
          r.className = 'rs-file-row';
          r.textContent = f;
          r.onclick = () => previewFile(f);
          listWrap.appendChild(r);
        }
      };
      let fileSearchTimer = null;
      searchInp.oninput = (ev) => {
        state.wsFileQuery = ev.target.value;
        const q = state.wsFileQuery.trim().toLowerCase();
        renderFileRows(q ? state.wsFiles.filter((f) => f.toLowerCase().includes(q)) : state.wsFiles);
        clearTimeout(fileSearchTimer);
        fileSearchTimer = setTimeout(async () => {
          try {
            const res = await apiGet(`/workspace/files?cwd=${encodeURIComponent(state.cwd)}${q ? `&q=${encodeURIComponent(state.wsFileQuery.trim())}` : ''}`);
            if (res && Array.isArray(res.files)) renderFileRows(res.files);
          } catch {}
        }, 160);
      };
      body.appendChild(searchInp);
      body.appendChild(listWrap);
      const q0 = (state.wsFileQuery || '').trim().toLowerCase();
      renderFileRows(q0 ? state.wsFiles.filter((f) => f.toLowerCase().includes(q0)) : state.wsFiles);
    } else if (state.inspectorTab === 'history') {
      if (state.historyPath) {
        const pill = document.createElement('div');
        pill.style.cssText = 'display:flex;align-items:center;justify-content:space-between;gap:0.4rem;margin-bottom:0.25rem;min-width:0;';
        pill.innerHTML = `<span class="rs-branch-pill rs-mono" title="${escapeHtml(state.historyPath)}" style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">File: ${escapeHtml(state.historyPath)}</span><button type="button" class="outline secondary rs-mini-btn" id="rs-clear-hist-path">All repo</button>`;
        body.appendChild(pill);
        pill.querySelector('#rs-clear-hist-path').onclick = () => loadHistory(null);
      }
      const hist = state.gitHistory;
      if (!hist || !hist.is_repo) {
        body.innerHTML += '<div class="rs-muted">Not a git repository.</div>';
        return;
      }
      if (!hist.commits || !hist.commits.length) {
        body.innerHTML += '<div class="rs-muted">No commits found.</div>';
        return;
      }
      const list = document.createElement('div');
      list.style.cssText = 'display:flex;flex-direction:column;';
      for (const c of hist.commits) {
        const row = document.createElement('div');
        row.className = 'rs-graph-row';
        const refsHtml = (c.refs || []).slice(0, 2).map((rf) => `<span class="rs-ref-pill">${escapeHtml(rf)}</span>`).join('');
        const dt = c.timestamp ? new Date(c.timestamp * 1000).toLocaleDateString() : '';
        row.innerHTML = `${renderCommitRailSvg(c, hist.max_lanes)}<div class="rs-graph-meta"><div class="rs-graph-subj" title="${escapeHtml(c.subject)}">${escapeHtml(c.subject)}</div><div class="rs-graph-sub"><span class="rs-mono">${escapeHtml(c.short_hash)}</span><span>${escapeHtml(c.author)}</span><span>${escapeHtml(dt)}</span>${refsHtml}</div></div>`;
        row.onclick = () => previewCommit(c.hash);
        list.appendChild(row);
      }
      body.appendChild(list);
    } else {
      const h = state.hostStats;
      if (!h) { body.innerHTML = '<div class="rs-muted">Loading host stats…</div>'; return; }
      const cards = [
        `<div class="rs-stat-card"><strong>${escapeHtml(h.hostname)}</strong><div class="rs-muted rs-mono">${escapeHtml(h.os)}/${escapeHtml(h.arch)} · ${h.cpu_cores} cores</div>${h.load_avg ? `<div class="rs-mono">Load: ${h.load_avg.map((v) => v.toFixed(2)).join('  ')}</div>` : ''}</div>`,
      ];
      if (h.mem_used_mb != null && h.mem_total_mb) {
        cards.push(`<div class="rs-stat-card"><strong>Memory</strong><div class="rs-mono">${(h.mem_used_mb/1024).toFixed(1)} / ${(h.mem_total_mb/1024).toFixed(1)} GB</div><progress value="${h.mem_used_mb}" max="${h.mem_total_mb}"></progress></div>`);
      }
      if (h.disk_used_gb != null && h.disk_total_gb) {
        cards.push(`<div class="rs-stat-card"><strong>Disk</strong><div class="rs-mono">${h.disk_used_gb.toFixed(0)} / ${h.disk_total_gb.toFixed(0)} GB</div><progress value="${h.disk_used_gb}" max="${h.disk_total_gb}"></progress></div>`);
      }
      const gpus = Array.isArray(h.gpus) && h.gpus.length ? h.gpus : (h.gpu ? [h.gpu] : []);
      for (const g of gpus) {
        const parts = [];
        if (g.temp_c != null) parts.push(`${g.temp_c}°C`);
        if (g.util_pct != null) parts.push(`${g.util_pct}%`);
        if (g.mem_used_mb != null && g.mem_total_mb) {
          parts.push(`${(g.mem_used_mb/1024).toFixed(1)} / ${(g.mem_total_mb/1024).toFixed(1)} GB`);
        }
        const bar = g.mem_used_mb != null && g.mem_total_mb
          ? `<progress value="${g.mem_used_mb}" max="${g.mem_total_mb}"></progress>`
          : (g.util_pct != null ? `<progress value="${g.util_pct}" max="100"></progress>` : '');
        cards.push(`<div class="rs-stat-card"><strong>${escapeHtml(g.name)}</strong><div class="rs-mono">${parts.join(' · ') || 'Active'}</div>${bar}</div>`);
      }
      body.innerHTML = cards.join('');
    }
  }

  async function previewDiff(path) {
    openViewerDialog({
      title: path,
      subtitle: 'Working tree diff',
      bodyHtml: '<div class="rs-muted">Loading diff…</div>',
    });
    let data;
    try {
      data = await apiGet(`/workspace/diff?cwd=${encodeURIComponent(state.cwd)}&path=${encodeURIComponent(path)}`);
    } catch (err) {
      openViewerDialog({
        title: path,
        subtitle: 'Error',
        bodyHtml: `<div class="rs-muted">Failed to load diff (${escapeHtml(err.message || 'error')}).</div>`,
      });
      return;
    }
    const parsedFiles = parseUnifiedDiffFiles(data.diff || '');
    const diffHtml = parsedFiles.length
      ? parsedFiles.map((f) => `<div class="rs-diff-file"><div class="rs-diff-file-hdr"><span class="rs-diff-file-hdr-left"><span class="rs-diff-file-path">${escapeHtml(f.path)}</span>${f.badge ? `<span class="rs-diff-badge">${escapeHtml(f.badge)}</span>` : ''}</span><span><span class="rs-diff-add">+${f.added}</span> <span class="rs-diff-del">-${f.removed}</span></span></div>${renderStructuredDiffTable(f.lines)}</div>`).join('')
      : '<div class="rs-muted">No uncommitted diff for this file.</div>';
    openViewerDialog({
      title: path,
      subtitle: 'Working tree diff',
      actionsHtml: '<button type="button" class="outline secondary rs-sm-btn" id="rs-viewer-open-file">View File</button><button type="button" class="outline secondary rs-sm-btn" id="rs-viewer-hist-btn">History</button>',
      bodyHtml: diffHtml + (data.truncated ? '<div class="rs-muted" style="font-size:0.76rem;">Diff output was truncated.</div>' : ''),
    });
    $('rs-viewer-open-file').onclick = () => previewFile(path);
    $('rs-viewer-hist-btn').onclick = () => { closeViewerDialog(); openFileHistory(path); };
  }

  function attachWorkspaceFileToPrompt(path) {
    closeViewerDialog();
    const inp = $('rs-prompt-input');
    const prefix = inp.value && !inp.value.endsWith(' ') ? ' ' : '';
    inp.value = `${inp.value}${prefix}@${path} `;
    inp.focus();
  }

  async function previewFile(path) {
    openViewerDialog({
      title: path,
      subtitle: 'Loading file…',
      bodyHtml: '<div class="rs-muted">Loading file…</div>',
    });
    let data;
    try {
      data = await apiGet(`/workspace/file?cwd=${encodeURIComponent(state.cwd)}&path=${encodeURIComponent(path)}`);
    } catch (err) {
      openViewerDialog({
        title: path,
        subtitle: 'Error',
        bodyHtml: `<div class="rs-muted">Failed to load file (${escapeHtml(err.message || 'error')}).</div>`,
      });
      return;
    }
    const sizeLabel = data.size_bytes >= 1024 ? `${(data.size_bytes / 1024).toFixed(1)} KB` : `${data.size_bytes} B`;
    const metaSub = data.is_binary
      ? `${data.mime_type} · ${sizeLabel}`
      : `${data.line_count} lines · ${sizeLabel}${data.truncated ? ' · truncated' : ''}`;
    const askBtn = '<button type="button" class="rs-sm-btn" id="rs-viewer-ask-btn" style="background:var(--rs-accent);border-color:var(--rs-accent);color:#fff;">Ask</button>';
    const wireCommon = () => {
      $('rs-viewer-hist-btn').onclick = () => { closeViewerDialog(); openFileHistory(path); };
      $('rs-viewer-ask-btn').onclick = () => attachWorkspaceFileToPrompt(path);
    };

    if (data.is_binary && data.mime_type.startsWith('image/')) {
      const rawPath = `/workspace/raw?cwd=${encodeURIComponent(state.cwd)}&path=${encodeURIComponent(path)}`;
      openViewerDialog({
        title: path,
        subtitle: metaSub,
        actionsHtml: `<button type="button" class="outline secondary rs-sm-btn" id="rs-viewer-hist-btn">History</button>${askBtn}`,
        bodyHtml: '<div style="display:flex;justify-content:center;"><img id="rs-viewer-raw-img" alt="Preview" style="max-width:100%;max-height:72vh;border-radius:0.5rem;"></div>',
      });
      const rawImg = $('rs-viewer-raw-img');
      if (rawImg) loadAuthImageInto(rawImg, rawPath);
      wireCommon();
    } else if (data.is_binary) {
      openViewerDialog({
        title: path,
        subtitle: metaSub,
        actionsHtml: `<button type="button" class="outline secondary rs-sm-btn" id="rs-viewer-hist-btn">History</button>${askBtn}`,
        bodyHtml: `<div class="rs-muted">Binary file (${escapeHtml(data.mime_type)}, ${escapeHtml(sizeLabel)})</div>`,
      });
      wireCommon();
    } else if (/\.(md|markdown|mdx)$/i.test(path)) {
      let rendered = true;
      const drawMd = () => {
        openViewerDialog({
          title: path,
          subtitle: metaSub,
          actionsHtml: `<button type="button" class="outline secondary rs-sm-btn" id="rs-viewer-hist-btn">History</button><button type="button" class="outline secondary rs-sm-btn" id="rs-md-mode-btn">${rendered ? 'Source' : 'Rendered'}</button>${askBtn}`,
          bodyHtml: rendered ? `<div class="rs-agent-body">${renderMarkdown(data.content || '')}</div>` : renderCodeCard('markdown', data.content || ''),
        });
        wireCommon();
        $('rs-md-mode-btn').onclick = () => { rendered = !rendered; drawMd(); };
      };
      drawMd();
    } else {
      const ext = (path.split('.').pop() || '').toLowerCase();
      openViewerDialog({
        title: path,
        subtitle: metaSub,
        actionsHtml: `<button type="button" class="outline secondary rs-sm-btn" id="rs-viewer-hist-btn">History</button>${askBtn}`,
        bodyHtml: renderCodeCard(ext, data.content || ''),
      });
      wireCommon();
    }
  }

  function extractConfigOptions(res) {
    if (!res) return [];
    if (Array.isArray(res.configOptions) && res.configOptions.length) return res.configOptions;
    const out = [];
    if (res.modes && Array.isArray(res.modes.availableModes) && res.modes.availableModes.length) {
      out.push({
        id: 'mode',
        name: 'Mode',
        currentValue: res.modes.currentModeId || res.modes.availableModes[0].id,
        options: res.modes.availableModes.map((m) => ({ value: m.id, name: m.name || m.id })),
      });
    }
    if (res.models && Array.isArray(res.models.availableModels) && res.models.availableModels.length) {
      out.push({
        id: 'model',
        name: 'Model',
        currentValue: res.models.currentModelId || res.models.availableModels[0].modelId,
        options: res.models.availableModels.map((m) => ({ value: m.modelId || m.id, name: m.name || m.modelId || m.id })),
      });
    }
    return out;
  }

  const LOCAL_MCP_URL = (window.location.hostname === '127.0.0.1' || window.location.hostname === 'localhost')
    ? `${window.location.origin}${basePrefix}/mcp`
    : 'http://127.0.0.1:9123/mcp';
  const DEFAULT_MCP = [{ type: 'http', name: 'redstart-server', url: LOCAL_MCP_URL, headers: [] }];

  async function selectSession(s, persist = true) {
    const seq = ++state.loadSeq;
    state.sessionId = s.sessionId;
    if (s.cwd) state.cwd = s.cwd;
    if (persist) {
      persistClientState({ active_agent_id: state.activeAgentId, active_session_id: s.sessionId, active_cwd: state.cwd });
    }
    state.items = [];
    state.isReplaying = true;
    $('rs-session-title').textContent = s.title || s.sessionId.slice(0, 12);
    $('rs-timeline').innerHTML = '<div class="rs-muted" style="padding:1rem;">Loading session…</div>';
    renderSessions();
    try {
      const res = await rpcCall('session/load', { sessionId: s.sessionId, cwd: state.cwd, mcpServers: DEFAULT_MCP });
      if (seq !== state.loadSeq) return;
      state.configOptions = extractConfigOptions(res);
      renderConfigOptions();
    } finally {
      if (seq === state.loadSeq) {
        state.isReplaying = false;
        renderTimeline();
        refreshInspector();
      }
    }
  }

  async function startNewSession(targetCwd) {
    const nextCwd = (typeof targetCwd === 'string' && targetCwd.trim()) ? targetCwd.trim() : state.cwd;
    state.cwd = nextCwd;
    const res = await rpcCall('session/new', { cwd: state.cwd, mcpServers: DEFAULT_MCP });
    state.sessionId = res.sessionId;
    state.items = [];
    state.configOptions = extractConfigOptions(res);
    renderConfigOptions();
    $('rs-session-title').textContent = 'New session';
    persistClientState({ active_agent_id: state.activeAgentId, active_session_id: res.sessionId, active_cwd: state.cwd });
    await refreshSessions();
    renderTimeline();
    refreshInspector();
  }

  let dirFetchSeq = 0;
  async function loadDirSuggestions(rawPath) {
    const seq = ++dirFetchSeq;
    const listEl = $('rs-dir-list');
    try {
      const res = await apiGet(`/workspace/dirs?cwd=${encodeURIComponent(state.cwd)}&path=${encodeURIComponent(rawPath || '')}`);
      if (seq !== dirFetchSeq) return;
      state.dirListing = res;
      const curEl = $('rs-dir-current');
      curEl.textContent = res.current_dir || '/';
      curEl.title = res.current_dir || '/';
      const upBtn = $('rs-dir-up-btn');
      upBtn.disabled = !res.parent_dir;
      upBtn.onclick = () => {
        if (!res.parent_dir) return;
        $('rs-new-cwd-input').value = res.parent_dir;
        loadDirSuggestions(res.parent_dir);
      };
      listEl.innerHTML = '';
      const entries = (res && res.entries) || [];
      if (!entries.length) {
        listEl.innerHTML = `<div class="rs-muted" style="padding:0.55rem 0.65rem;font-size:0.78rem;">${res.filter ? `No folders matching "${escapeHtml(res.filter)}"` : 'No subdirectories'}</div>`;
        return;
      }
      for (const e of entries) {
        const row = document.createElement('button');
        row.type = 'button';
        row.className = 'rs-dir-row';
        row.title = e.path;
        row.innerHTML = `<span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">📁 ${escapeHtml(e.name)}</span>${e.is_git_repo ? '<span class="rs-git-badge">git</span>' : ''}`;
        row.onclick = () => {
          $('rs-new-cwd-input').value = e.path;
          loadDirSuggestions(e.path);
        };
        row.ondblclick = () => {
          $('rs-new-cwd-input').value = e.path;
          $('rs-new-session-form').requestSubmit();
        };
        listEl.appendChild(row);
      }
    } catch {
      if (seq === dirFetchSeq) {
        listEl.innerHTML = '<div class="rs-muted" style="padding:0.55rem 0.65rem;font-size:0.78rem;">Unable to list directories</div>';
      }
    }
  }

  function openNewSessionDialog() {
    const dlg = $('rs-new-session-dialog');
    const inp = $('rs-new-cwd-input');
    inp.value = state.cwd || '';
    const seen = new Set();
    const candidates = [state.cwd, shell.dataset.defaultCwd, ...(state.sessions || []).map((s) => s.cwd)]
      .map((c) => (c || '').trim())
      .filter((c) => c && !seen.has(c) && (seen.add(c), true));
    const chips = $('rs-recent-cwds');
    chips.innerHTML = '';
    for (const dir of candidates.slice(0, 10)) {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'rs-chip rs-mono' + (dir === state.cwd ? ' active' : '');
      b.textContent = dir.split('/').filter(Boolean).slice(-2).join('/') || dir;
      b.title = dir;
      b.onclick = () => {
        inp.value = dir;
        loadDirSuggestions(dir);
      };
      chips.appendChild(b);
    }
    $('rs-recent-cwds-wrap').hidden = candidates.length === 0;
    dlg.showModal();
    loadDirSuggestions(inp.value);
  }

  async function refreshSessions() {
    const [listRes, metaRes] = await Promise.all([
      rpcCall('session/list', {}).catch(() => ({ sessions: [] })),
      apiGet('/api/meta').catch(() => []),
    ]);
    state.sessions = (listRes && listRes.sessions) || [];
    state.meta = {};
    for (const m of metaRes || []) state.meta[m.session_id] = m;
    renderSessions();
  }

  function formatJsonAsKv(val, indent = 0) {
    if (indent > 6) return String(val);
    const pad = '  '.repeat(indent);
    if (Array.isArray(val)) {
      if (!val.length) return `${pad}[]`;
      return val.slice(0, 24).map((item) => {
        if (item && typeof item === 'object' && !Array.isArray(item)) {
          const entries = Object.entries(item);
          if (!entries.length) return `${pad}- {}`;
          return entries.map(([k, v], idx) => {
            const pfx = idx === 0 ? `${pad}- ` : `${pad}  `;
            if (v && typeof v === 'object') return `${pfx}${k}:\n${formatJsonAsKv(v, indent + 2)}`;
            return `${pfx}${k}: ${v == null ? 'null' : String(v)}`;
          }).join('\n');
        }
        return `${pad}- ${item == null ? 'null' : String(item)}`;
      }).join('\n');
    }
    if (val && typeof val === 'object') {
      const entries = Object.entries(val);
      if (!entries.length) return `${pad}{}`;
      return entries.map(([k, v]) => {
        if (v && typeof v === 'object') {
          if (Array.isArray(v) && !v.length) return `${pad}${k}: []`;
          if (!Array.isArray(v) && !Object.keys(v).length) return `${pad}${k}: {}`;
          return `${pad}${k}:\n${formatJsonAsKv(v, indent + 1)}`;
        }
        const s = v == null ? 'null' : String(v);
        if (s.includes('\n')) {
          const sub = s.split('\n').slice(0, 20).map((l) => `${pad}  ${l}`).join('\n');
          return `${pad}${k}:\n${sub}`;
        }
        return `${pad}${k}: ${s}`;
      }).join('\n');
    }
    return String(val);
  }

  function isAskQuestionTitle(title) {
    const low = String(title || '').trim().toLowerCase();
    return low.includes('ask_question') || low.includes('ask_user_question') || low.includes('askuserquestion') || low.includes('request_user_input') || low === 'question' || low === 'run question';
  }

  function parseAskQuestionTool(title, rawObj) {
    const obj = (rawObj && typeof rawObj === 'object' && !Array.isArray(rawObj)) ? rawObj : null;
    if (!obj || !Array.isArray(obj.questions) || !obj.questions.length) return null;
    if (!isAskQuestionTitle(title) && !obj.questions[0].question) return null;
    const out = obj.questions
      .filter((q) => q && typeof q.question === 'string' && q.question.trim())
      .map((q) => ({
        question: q.question.trim(),
        header: q.header || '',
        multiSelect: Boolean(q.is_multi_select || q.multiSelect || q.multi_select || q.multiple),
        options: (Array.isArray(q.options) ? q.options : []).map((o) => {
          if (typeof o === 'string') return { label: o, description: '' };
          if (o && typeof o === 'object') return { label: String(o.label || o.name || ''), description: String(o.description || '') };
          return null;
        }).filter((o) => o && o.label),
      }));
    return out.length ? out : null;
  }

  function notifyBrowserAttention(title, body) {
    if (document.hidden && !document.title.startsWith('● ')) {
      document.title = `● ${document.title}`;
    }
    if ('Notification' in window && Notification.permission === 'granted' && document.hidden) {
      try {
        new Notification(title, { body: String(body || '').slice(0, 160), icon: `${basePrefix}/favicon.ico` });
      } catch {}
    }
  }

  document.addEventListener('visibilitychange', () => {
    if (!document.hidden && document.title.startsWith('● ')) {
      document.title = document.title.slice(2);
    }
  });

  function renderWellKnownOrDetail(title, detail, rawObj) {
    const low = String(title || '').toLowerCase();
    const obj = (rawObj && typeof rawObj === 'object' && !Array.isArray(rawObj)) ? rawObj : null;
    if (obj && (Array.isArray(obj.steps) || Array.isArray(obj.todos) || Array.isArray(obj.plan))) {
      const steps = (obj.steps || obj.todos || obj.plan).filter((s) => s && (s.title || s.content || s.step || s.description));
      if (steps.length) {
        const done = steps.filter((s) => s.status === 'done' || s.status === 'completed').length;
        const badgeColor = done === steps.length ? '#4ade80' : 'var(--rs-accent)';
        const rows = steps.map((s) => {
          const st = String(s.status || 'pending').toLowerCase();
          const mark = (st === 'done' || st === 'completed')
            ? '<span style="color:#4ade80">✓</span>'
            : (st === 'in_progress' ? '<span style="color:var(--rs-accent)">▸</span>' : (st === 'failed' ? '<span style="color:#f87171">✕</span>' : '<span class="rs-muted">○</span>'));
          return `<div style="display:flex;gap:0.45rem;align-items:flex-start;padding:0.12rem 0;">${mark}<span>${escapeHtml(s.title || s.content || s.step || s.description)}</span></div>`;
        }).join('');
        return {
          badgeHtml: `<span class="rs-mono" style="font-size:0.72rem;color:${badgeColor};">${done}/${steps.length}</span>`,
          bodyHtml: `<div style="padding:0.45rem 0.65rem;font-size:0.82rem;">${rows}</div>`,
        };
      }
    }
    if (obj && (low.includes('invoke_subagent') || low.includes('subagent') || low === 'run agent' || low === 'run task')) {
      const role = obj.Role || obj.role || obj.description || '';
      const kind = obj.TypeName || obj.typeName || obj.subagent_type || '';
      const prompt = obj.Prompt || obj.prompt || '';
      if (role || kind || prompt) {
        const pills = [role, kind].filter(Boolean).map((p) => `<span class="rs-branch-pill rs-mono">${escapeHtml(p)}</span>`).join(' ');
        return {
          badgeHtml: role ? `<span class="rs-mono" style="font-size:0.72rem;color:var(--rs-accent);">${escapeHtml(String(role).slice(0, 22))}</span>` : '',
          bodyHtml: `<div style="padding:0.45rem 0.65rem;display:flex;flex-direction:column;gap:0.35rem;font-size:0.82rem;">${pills ? `<div style="display:flex;gap:0.35rem;flex-wrap:wrap;">${pills}</div>` : ''}${prompt ? `<div class="rs-muted" style="white-space:pre-wrap;">${escapeHtml(prompt)}</div>` : ''}</div>`,
        };
      }
    }
    if (obj && (low.includes('search_web') || low.includes('web_search') || low.includes('websearch')) && obj.query) {
      const pills = ['Web search', obj.domain ? `site:${obj.domain}` : ''].filter(Boolean).map((p) => `<span class="rs-branch-pill rs-mono">${escapeHtml(p)}</span>`).join(' ');
      return {
        badgeHtml: '',
        bodyHtml: `<div style="padding:0.45rem 0.65rem;display:flex;flex-direction:column;gap:0.3rem;font-size:0.82rem;"><div style="display:flex;gap:0.35rem;">${pills}</div><div>${escapeHtml(obj.query)}</div></div>`,
      };
    }
    if (obj && (low.includes('web_fetch') || low.includes('webfetch') || low.includes('fetch_url')) && (obj.url || obj.prompt)) {
      const pills = ['Web fetch', obj.url ? String(obj.url).slice(0, 48) : ''].filter(Boolean).map((p) => `<span class="rs-branch-pill rs-mono">${escapeHtml(p)}</span>`).join(' ');
      return {
        badgeHtml: '',
        bodyHtml: `<div style="padding:0.45rem 0.65rem;display:flex;flex-direction:column;gap:0.3rem;font-size:0.82rem;"><div style="display:flex;gap:0.35rem;flex-wrap:wrap;">${pills}</div><div>${escapeHtml(obj.prompt || obj.url)}</div></div>`,
      };
    }
    if (obj && low.includes('save_memory') && (obj.fact || obj.memory || obj.content)) {
      return {
        badgeHtml: '',
        bodyHtml: `<div style="padding:0.45rem 0.65rem;display:flex;flex-direction:column;gap:0.3rem;font-size:0.82rem;"><div><span class="rs-branch-pill rs-mono">Memory</span></div><div>${escapeHtml(obj.fact || obj.memory || obj.content)}</div></div>`,
      };
    }
    if (obj && (low.includes('exitplanmode') || low.includes('exit_plan_mode')) && (obj.plan || obj.summary)) {
      return {
        badgeHtml: '<span class="rs-mono" style="font-size:0.72rem;color:var(--rs-accent);">Plan ready</span>',
        bodyHtml: `<div style="padding:0.45rem 0.65rem;font-size:0.82rem;white-space:pre-wrap;">${escapeHtml(obj.plan || obj.summary)}</div>`,
      };
    }
    return {
      badgeHtml: '',
      bodyHtml: detail ? renderToolDetailHtml(detail) : '',
    };
  }

  const toolMediaBlobCache = new Map();

  function normalizePosixPath(p) {
    const norm = String(p || '').replace(/\\/g, '/');
    const isAbs = norm.startsWith('/');
    const stack = [];
    for (const seg of norm.split('/')) {
      if (!seg || seg === '.') continue;
      if (seg === '..') {
        if (stack.length && stack[stack.length - 1] !== '..') stack.pop();
        else if (!isAbs) stack.push('..');
      } else {
        stack.push(seg);
      }
    }
    return (isAbs ? '/' : '') + stack.join('/');
  }

  function mediaMimeFromExt(p) {
    const name = String(p || '').split('/').pop() || '';
    const dot = name.lastIndexOf('.');
    if (dot < 0) return null;
    const ext = name.slice(dot + 1).toLowerCase();
    const map = {
      png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', webp: 'image/webp',
      gif: 'image/gif', bmp: 'image/bmp', ico: 'image/x-icon', avif: 'image/avif',
      svg: 'image/svg+xml', mp3: 'audio/mpeg', wav: 'audio/wav', ogg: 'audio/ogg',
      m4a: 'audio/mp4', flac: 'audio/flac', mp4: 'video/mp4', webm: 'video/webm',
      mov: 'video/quicktime', pdf: 'application/pdf',
    };
    return map[ext] || null;
  }

  function resolveToolMediaTarget(title, kind, detail, sessionCwd) {
    const binMatch = /showing binary file of type\s+([a-z0-9.+-]+\/[a-z0-9.+-]+)/i.exec(String(detail || ''));
    const detailMime = binMatch ? binMatch[1].toLowerCase() : null;
    const titlePath = String(title || '').trim()
      .replace(/^(?:file|read|view|write|edit|open)\s+/i, '')
      .replace(/\s*\((?:lines?\s+\d+[^)]*)\)$|:\d+(?:-\d+)?$/i, '')
      .replace(/^["'`]+|["'`]+$/g, '')
      .trim();
    const detailLineMatch = /^\s*(?:path|file|filepath)\s*:\s*(.+?)\s*$/im.exec(String(detail || ''));
    const detailPath = detailLineMatch ? detailLineMatch[1].replace(/^["'`]+|["'`]+$/g, '').trim() : '';

    let rawPath = '';
    if (mediaMimeFromExt(titlePath)) rawPath = titlePath;
    else if (detailPath && mediaMimeFromExt(detailPath)) rawPath = detailPath;
    else if (detailMime && titlePath && !/\s/.test(titlePath)) rawPath = titlePath;
    else if (detailMime && detailPath) rawPath = detailPath;
    else return null;

    const inferred = mediaMimeFromExt(rawPath);
    const isReadLike = String(kind || '').toLowerCase() === 'read' || /^(?:file|read|view|open)\s+/i.test(String(title || '').trim());
    const mimeType = (detailMime && (/^(?:image|audio|video)\//.test(detailMime) || detailMime === 'application/pdf'))
      ? detailMime
      : (isReadLike && inferred ? inferred : null);
    if (!mimeType) return null;

    const cleanRaw = rawPath.replace(/\\/g, '/');
    let fetchCwd = '';
    let fetchPath = '';
    let fileName = '';
    const fallbacks = [];
    if (cleanRaw.startsWith('/')) {
      const norm = normalizePosixPath(cleanRaw);
      const slash = norm.lastIndexOf('/');
      if (slash < 0 || slash === norm.length - 1) return null;
      fetchCwd = slash === 0 ? '/' : norm.slice(0, slash);
      fetchPath = norm.slice(slash + 1);
      fileName = fetchPath;
    } else if (cleanRaw.split('/').includes('..')) {
      const baseCwd = String(sessionCwd || '').trim();
      if (!baseCwd) return null;
      const norm = normalizePosixPath(`${baseCwd}/${cleanRaw}`);
      const slash = norm.lastIndexOf('/');
      if (slash < 0 || slash === norm.length - 1) return null;
      fetchCwd = slash === 0 ? '/' : norm.slice(0, slash);
      fetchPath = norm.slice(slash + 1);
      fileName = fetchPath;
      const parentBase = normalizePosixPath(`${baseCwd}/..`);
      if (parentBase !== baseCwd) {
        const altNorm = normalizePosixPath(`${parentBase}/${cleanRaw}`);
        const altSlash = altNorm.lastIndexOf('/');
        if (altSlash >= 0 && altSlash < altNorm.length - 1) {
          const altDir = altSlash === 0 ? '/' : altNorm.slice(0, altSlash);
          const altName = altNorm.slice(altSlash + 1);
          if (altDir !== fetchCwd || altName !== fetchPath) fallbacks.push([altDir, altName]);
        }
      }
    } else {
      const baseCwd = String(sessionCwd || '').trim().replace(/\/+$/, '');
      if (!baseCwd) return null;
      const rel = normalizePosixPath(cleanRaw).replace(/^\/+/, '');
      if (!rel || rel === '.' || rel.startsWith('..')) return null;
      fetchCwd = baseCwd;
      fetchPath = rel;
      fileName = rel.split('/').pop() || rel;
      const cwdBase = baseCwd.split('/').pop() || '';
      if (cwdBase && rel.startsWith(`${cwdBase}/`)) {
        const stripped = rel.slice(cwdBase.length + 1);
        if (stripped) fallbacks.push([baseCwd, stripped]);
      }
      const parentIdx = baseCwd.lastIndexOf('/');
      if (parentIdx > 0) fallbacks.push([baseCwd.slice(0, parentIdx), rel]);
    }
    const ext = (fileName.split('.').pop() || '').toUpperCase();
    const badgeLabel = ext === 'JPEG' ? 'JPG' : (ext.length >= 2 && ext.length <= 5 ? ext : mimeType.split('/')[0].toUpperCase());
    const isRenderableImage = mimeType.startsWith('image/') && mimeType !== 'image/svg+xml';
    return { fetchCwd, fetchPath, fileName, mimeType, isRenderableImage, badgeLabel, candidates: [[fetchCwd, fetchPath], ...fallbacks] };
  }

  async function loadToolMediaPreview(slotEl, target, fallbackDetail) {
    const cacheKey = `${target.fetchCwd}/${target.fetchPath}`;
    const isMediaStream = target.isRenderableImage || target.mimeType.startsWith('audio/') || target.mimeType.startsWith('video/');
    if (!isMediaStream) {
      slotEl.innerHTML = `<div class="rs-muted rs-mono">${escapeHtml(target.fileName)} · ${escapeHtml(fallbackDetail || target.mimeType)}</div>`;
      return;
    }
    slotEl.innerHTML = `<div class="rs-muted">Loading ${escapeHtml(target.fileName)}…</div>`;
    try {
      let blobUrl = toolMediaBlobCache.get(cacheKey);
      if (!blobUrl) {
        let blob = null;
        for (const [candCwd, candPath] of target.candidates) {
          const res = await fetch(`/workspace/raw?cwd=${encodeURIComponent(candCwd)}&path=${encodeURIComponent(candPath)}`, {
            headers: authHeaders(),
          });
          if (res.ok) {
            blob = await res.blob();
            break;
          }
        }
        if (!blob) throw new Error('Not found');
        blobUrl = URL.createObjectURL(blob);
        if (toolMediaBlobCache.size >= 64) {
          const oldest = toolMediaBlobCache.keys().next().value;
          const oldUrl = toolMediaBlobCache.get(oldest);
          if (oldUrl) URL.revokeObjectURL(oldUrl);
          toolMediaBlobCache.delete(oldest);
        }
        toolMediaBlobCache.set(cacheKey, blobUrl);
      }
      slotEl.innerHTML = '';
      if (target.isRenderableImage) {
        const img = document.createElement('img');
        img.src = blobUrl;
        img.alt = target.fileName;
        img.style.cssText = 'max-width:100%;max-height:320px;border-radius:6px;background:#0b0f17;display:block;cursor:zoom-in;object-fit:contain;';
        const meta = document.createElement('div');
        meta.className = 'rs-muted rs-mono';
        meta.style.cssText = 'font-size:0.74rem;margin-top:0.3rem;display:flex;justify-content:space-between;gap:0.5rem;';
        meta.innerHTML = `<span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(target.fileName)}</span><span>${escapeHtml(target.badgeLabel)}</span>`;
        img.onload = () => {
          const dims = img.naturalWidth && img.naturalHeight ? `${img.naturalWidth}×${img.naturalHeight} · ` : '';
          meta.lastElementChild.textContent = `${dims}${target.badgeLabel}`;
        };
        img.onclick = () => { window.open(blobUrl, '_blank', 'noopener'); };
        slotEl.appendChild(img);
        slotEl.appendChild(meta);
      } else if (target.mimeType.startsWith('audio/')) {
        const audio = document.createElement('audio');
        audio.controls = true;
        audio.src = blobUrl;
        audio.style.width = '100%';
        slotEl.appendChild(audio);
      } else if (target.mimeType.startsWith('video/')) {
        const video = document.createElement('video');
        video.controls = true;
        video.src = blobUrl;
        video.style.cssText = 'max-width:100%;max-height:320px;border-radius:6px;';
        slotEl.appendChild(video);
      }
    } catch {
      slotEl.innerHTML = `<div class="rs-muted">Preview unavailable (${escapeHtml(target.mimeType)})</div>`;
    }
  }

  function renderToolDetailHtml(detail) {
    const trimmed = String(detail || '').trim();
    if (trimmed.startsWith('--- ') || trimmed.startsWith('diff --git ')) {
      return `<pre>${highlightDiffHtml(detail)}</pre>`;
    }
    const htmlLines = String(detail || '').split('\n').map((line) => {
      const lnMatch = /^(\s*\d+:\s?)(.*)$/.exec(line);
      if (lnMatch) {
        return `<span class="hl-cmt">${escapeHtml(lnMatch[1])}</span>${highlightLine(lnMatch[2])}`;
      }
      const kvMatch = /^(\s*(?:-\s+)?[A-Za-z0-9_.-]+)(:)(\s.*)?$/.exec(line);
      if (kvMatch) {
        return `<span class="hl-kw">${escapeHtml(kvMatch[1])}</span><span>${escapeHtml(kvMatch[2])}</span>${escapeHtml(kvMatch[3] || '')}`;
      }
      return highlightLine(line);
    });
    return `<pre>${htmlLines.join('\n')}</pre>`;
  }

  function formatToolOutput(raw) {
    if (raw == null) return '';
    if (typeof raw === 'string') {
      const t = raw.trim();
      if ((t.startsWith('{') || t.startsWith('['))) {
        try {
          const parsed = JSON.parse(t);
          if (parsed && typeof parsed === 'object') return formatJsonAsKv(parsed);
        } catch {}
      }
      return raw;
    }
    if (Array.isArray(raw)) {
      const diffs = raw.filter((c) => c && c.type === 'diff').map((c) => {
        const p = c.path || 'file';
        const oldLines = String(c.oldText || '').split('\n').slice(0, 20).map((l) => `-${l}`);
        const newLines = String(c.newText || '').split('\n').slice(0, 20).map((l) => `+${l}`);
        return `--- ${p}\n+++ ${p}\n${oldLines.join('\n')}\n${newLines.join('\n')}`;
      });
      if (diffs.length) return diffs.join('\n');
      const texts = raw.map((c) => (typeof c === 'string' ? c : (c && (c.text || (c.content && c.content.text))))).filter(Boolean);
      if (texts.length) return formatToolOutput(texts.join('\n'));
    }
    if (typeof raw === 'object') {
      if (typeof raw.output === 'string') return formatToolOutput(raw.output);
      if (typeof raw.stdout === 'string' || typeof raw.stderr === 'string') {
        return [raw.stdout, raw.stderr].filter(Boolean).join('\n');
      }
      if (typeof raw.text === 'string') return formatToolOutput(raw.text);
      return formatJsonAsKv(raw);
    }
    return String(raw);
  }

  function handleWsMessage(raw) {
    let msg;
    try { msg = JSON.parse(raw); } catch { return; }
    if (!msg.method && msg.id != null) {
      const pending = state.pendingRpc.get(msg.id);
      if (pending) {
        state.pendingRpc.delete(msg.id);
        if (msg.error) pending.reject(new Error(msg.error.message || JSON.stringify(msg.error)));
        else pending.resolve(msg.result);
      }
      return;
    }
    if (msg.method === 'session/request_permission') {
      const tc = msg.params && msg.params.toolCall;
      const questions = (tc && tc._meta && Array.isArray(tc._meta.qwenQuestions) && tc._meta.qwenQuestions)
        || (tc && tc.rawInput && Array.isArray(tc.rawInput.questions) && tc.rawInput.questions)
        || [];
      const permTitle = (tc && tc.title) || 'Approve tool?';
      notifyBrowserAttention('Redstart · Needs your input', permTitle);
      state.items.push({ type: 'permission', requestId: msg.id, title: permTitle, options: (msg.params && msg.params.options) || [], questions });
      renderTimeline();
      return;
    }
    if (msg.method === 'session/update' && msg.params) {
      const sid = msg.params.sessionId;
      const u = msg.params.update || {};
      const kind = u.sessionUpdate;
      if ((kind === 'tool_call' || kind === 'tool_call_update') && isAskQuestionTitle(u.title) && (!u.status || u.status === 'in_progress' || u.status === 'pending')) {
        const qPreview = u.rawInput && Array.isArray(u.rawInput.questions) && u.rawInput.questions[0] ? u.rawInput.questions[0].question : 'Agent asked a question.';
        notifyBrowserAttention('Redstart · Needs your answer', qPreview);
      }
      if (state.sessionId && sid && sid !== state.sessionId) return;
      if (kind === 'user_message_chunk' && u.content && u.content.text) {
        const last = state.items[state.items.length - 1];
        if (last && last.type === 'user') last.body += u.content.text;
        else state.items.push({ type: 'user', body: u.content.text });
        scheduleRenderTimeline();
      } else if (kind === 'agent_message_chunk' && u.content && u.content.text) {
        const last = state.items[state.items.length - 1];
        if (last && last.type === 'agent') last.body += u.content.text;
        else state.items.push({ type: 'agent', thought: '', body: u.content.text });
        scheduleRenderTimeline();
      } else if (kind === 'agent_thought_chunk' && u.content && u.content.text) {
        const last = state.items[state.items.length - 1];
        if (last && last.type === 'agent') last.thought += u.content.text;
        else state.items.push({ type: 'agent', thought: u.content.text, body: '' });
        scheduleRenderTimeline();
      } else if (kind === 'tool_call' || kind === 'tool_call_update') {
        const existing = state.items.find((i) => i.type === 'tool' && i.toolCallId === u.toolCallId);
        const detail = formatToolOutput(u.content ?? u.rawOutput ?? u.rawInput);
        const rawObj = (u.rawInput && typeof u.rawInput === 'object') ? u.rawInput : ((u.rawOutput && typeof u.rawOutput === 'object') ? u.rawOutput : null);
        if (existing) {
          if (u.title) existing.title = u.title;
          if (u.kind) existing.kind = u.kind;
          if (u.status) existing.status = u.status;
          if (detail) existing.detail = detail;
          if (rawObj) existing.rawObj = rawObj;
        }
        else state.items.push({ type: 'tool', toolCallId: u.toolCallId, title: u.title || 'Tool call', kind: u.kind || '', status: u.status || 'in_progress', detail, rawObj });
        scheduleRenderTimeline();
      } else if (kind === 'session_info_update' && u.title) {
        $('rs-session-title').textContent = u.title;
        const found = state.sessions.find((s) => s.sessionId === sid);
        if (found) found.title = u.title;
        renderSessions();
      } else if (kind === 'config_option_update' && u.configOptions) {
        state.configOptions = u.configOptions;
        renderConfigOptions();
      } else if (kind === 'available_commands_update' && Array.isArray(u.availableCommands)) {
        state.slashCommands = u.availableCommands.map((c) => ({
          name: String(c.name || '').startsWith('/') ? String(c.name) : `/${c.name || ''}`,
          description: c.description || '',
        })).filter((c) => c.name.length > 1);
        renderSlashPopup();
      }
    }
  }

  function renderSlashPopup() {
    const popup = $('rs-slash-popup');
    const val = $('rs-prompt-input').value || '';
    if (!val.startsWith('/') || val.includes(' ') || !state.slashCommands.length) {
      popup.hidden = true;
      popup.innerHTML = '';
      return;
    }
    const q = val.trim().toLowerCase();
    const matches = state.slashCommands.filter((c) => c.name.toLowerCase().startsWith(q)).slice(0, 6);
    if (!matches.length) {
      popup.hidden = true;
      popup.innerHTML = '';
      return;
    }
    popup.hidden = false;
    popup.innerHTML = '';
    for (const cmd of matches) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'rs-slash-item';
      btn.innerHTML = `<span class="rs-mono" style="color:var(--rs-accent);font-weight:600;">${escapeHtml(cmd.name)}</span><span class="rs-muted" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(cmd.description)}</span>`;
      btn.onclick = () => {
        $('rs-prompt-input').value = `${cmd.name} `;
        $('rs-prompt-input').focus();
        renderSlashPopup();
      };
      popup.appendChild(btn);
    }
  }

  function rejectPendingRpcs(reason) {
    for (const [, pending] of state.pendingRpc.entries()) {
      pending.reject(new Error(reason));
    }
    state.pendingRpc.clear();
  }

  async function connectAgent(agentId) {
    rejectPendingRpcs('Connection switched');
    if (state.ws) { try { state.ws.close(); } catch {} }
    state.activeAgentId = agentId;
    state.sessionId = null;
    state.sessions = [];
    state.items = [];
    state.configOptions = [];
    state.isReplaying = false;
    renderConfigOptions();
    renderSessions();
    renderTimeline();
    shell.classList.remove('show-mobile-sidebar');
    $('rs-session-title').textContent = 'Redstart';
    $('rs-conn-status').textContent = 'Connecting…';
    const ws = new WebSocket(wsUrlForAgent(agentId));
    state.ws = ws;
    ws.onmessage = (ev) => {
      if (state.ws !== ws) return;
      handleWsMessage(ev.data);
    };
    ws.onclose = () => {
      if (state.ws !== ws) return;
      rejectPendingRpcs('Disconnected');
      $('rs-conn-status').textContent = 'Paused';
      $('rs-continue-msg').textContent = 'Redstart is paused or active on another device.';
      $('rs-continue-banner').hidden = false;
    };
    ws.onopen = async () => {
      if (state.ws !== ws) return;
      $('rs-continue-banner').hidden = true;
      try {
        const init = await rpcCall('initialize', { protocolVersion: 1, clientCapabilities: { terminal: true }, clientInfo: { name: 'redstart-web', version: '0.1.0' } });
        if (state.ws !== ws) return;
        const info = init.agentInfo || {};
        $('rs-conn-status').textContent = `${info.name || 'ACP'} ${info.version || ''}`.trim();
        await refreshSessions();
        if (state.ws !== ws) return;
        const savedForAgent = agentId && state.savedState.last_sessions_by_agent
          ? state.savedState.last_sessions_by_agent[agentId]
          : state.savedState.active_session_id;
        const preferred = (savedForAgent && state.sessions.find((s) => s.sessionId === savedForAgent))
          || state.sessions.find((s) => !(state.meta[s.sessionId] || {}).archived);
        if (preferred) await selectSession(preferred, true);
        else await startNewSession();
      } catch (e) {
        if (state.ws !== ws) return;
        $('rs-conn-status').textContent = `Error: ${e.message}`;
      }
    };
  }

  async function boot() {
    try {
      const [cat, saved] = await Promise.all([
        apiGet('/agents'),
        apiGet('/api/state').catch(() => null),
      ]);
      if (saved) {
        state.savedState = saved;
        if (saved.active_cwd) state.cwd = saved.active_cwd;
      }
      state.agents = cat.agents || [];
      const initialAgent = (saved && saved.active_agent_id && state.agents.some((a) => a.id === saved.active_agent_id))
        ? saved.active_agent_id
        : (cat.default || null);
      const wrap = $('rs-agent-chips');
      wrap.innerHTML = '';
      for (const a of state.agents) {
        const b = document.createElement('button');
        b.type = 'button';
        b.className = 'rs-chip' + (a.id === initialAgent ? ' active' : '');
        b.textContent = a.label;
        b.onclick = () => {
          wrap.querySelectorAll('.rs-chip').forEach((c) => c.classList.remove('active'));
          b.classList.add('active');
          persistClientState({ active_agent_id: a.id });
          connectAgent(a.id);
        };
        wrap.appendChild(b);
      }
      connectAgent(initialAgent);
    } catch {
      connectAgent(null);
    }
    refreshInspector();
  }

  $('rs-composer-form').onsubmit = async (e) => {
    e.preventDefault();
    const input = $('rs-prompt-input');
    const text = input.value.trim();
    if (!text && !state.pendingImages.length) return;
    if (!state.sessionId) return;
    if (state.isGenerating && state.ws) {
      state.ws.send(JSON.stringify({ jsonrpc: '2.0', method: 'session/cancel', params: { sessionId: state.sessionId } }));
    }
    const blocks = state.pendingImages.map((img) => ({ type: 'image', mimeType: img.mimeType, data: img.data }));
    if (text) blocks.push({ type: 'text', text });
    state.items.push({ type: 'user', body: text || '[Image attached]' });
    input.value = '';
    state.pendingImages = [];
    renderPendingAttachments();
    state.isGenerating = true;
    $('rs-stop-btn').hidden = false;
    $('rs-activity-pill').hidden = false;
    $('rs-activity-pill').textContent = 'Thinking…';
    renderTimeline();
    try {
      if ('Notification' in window && Notification.permission === 'default') {
        Notification.requestPermission().catch(() => {});
      }
      await rpcCall('session/prompt', { sessionId: state.sessionId, prompt: blocks });
      notifyBrowserAttention('Redstart · Waiting for response', 'Agent finished its turn.');
    } catch (err) {
      state.items.push({ type: 'agent', thought: '', body: `Error: ${err.message}` });
      renderTimeline();
    } finally {
      state.isGenerating = false;
      $('rs-stop-btn').hidden = true;
      $('rs-activity-pill').hidden = true;
      refreshInspector();
    }
  };

  $('rs-prompt-input').addEventListener('input', renderSlashPopup);
  $('rs-prompt-input').addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      $('rs-slash-popup').hidden = true;
      $('rs-composer-form').requestSubmit();
    }
  });

  $('rs-stop-btn').onclick = () => {
    if (state.ws && state.sessionId) {
      state.ws.send(JSON.stringify({ jsonrpc: '2.0', method: 'session/cancel', params: { sessionId: state.sessionId } }));
    }
  };

  function renderPendingAttachments() {
    const row = $('rs-pending-row');
    row.innerHTML = '';
    if (!state.pendingImages.length) {
      row.hidden = true;
      return;
    }
    row.hidden = false;
    row.style.cssText = 'display:flex;flex-wrap:wrap;gap:0.4rem;align-items:center;';
    state.pendingImages.forEach((img, idx) => {
      const chip = document.createElement('div');
      chip.style.cssText = 'display:inline-flex;align-items:center;gap:0.4rem;padding:0.2rem 0.45rem 0.2rem 0.25rem;border:1px solid var(--rs-border);border-radius:0.5rem;background:rgba(148,163,184,0.1);font-size:0.76rem;';
      chip.innerHTML = `<img src="data:${escapeHtml(img.mimeType)};base64,${img.data}" alt="" style="width:24px;height:24px;object-fit:cover;border-radius:0.3rem;"><span class="rs-mono" style="max-width:150px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(img.name)}</span>`;
      const rm = document.createElement('button');
      rm.type = 'button';
      rm.className = 'rs-mini-icon-btn';
      rm.title = 'Remove attachment';
      rm.setAttribute('aria-label', 'Remove attachment');
      rm.innerHTML = lucideSvg('x', 13);
      rm.onclick = () => {
        state.pendingImages.splice(idx, 1);
        renderPendingAttachments();
      };
      chip.appendChild(rm);
      row.appendChild(chip);
    });
  }

  $('rs-image-input').onchange = (e) => {
    const file = e.target.files && e.target.files[0];
    e.target.value = '';
    if (!file) return;
    const reader = new FileReader();
    reader.onload = () => {
      const b64 = String(reader.result || '').split(',')[1] || '';
      if (b64) {
        state.pendingImages.push({ mimeType: file.type || 'image/png', data: b64, name: file.name });
        renderPendingAttachments();
      }
    };
    reader.readAsDataURL(file);
  };

  const pairDialog = $('rs-pair-dialog');
  const urlParams = new URLSearchParams(window.location.search);
  const initialTab = urlParams.get('tab');
  if (initialTab && ['changes', 'files', 'history', 'host'].includes(initialTab)) {
    state.inspectorTab = initialTab;
    $('rs-inspector-tabs').querySelectorAll('.rs-chip').forEach((c) => {
      c.classList.toggle('active', c.dataset.tab === initialTab);
    });
  }
  const markPairSeen = () => {
    try { localStorage.setItem('rs_pair_onboarded', '1'); } catch {}
  };
  $('rs-continue-btn').onclick = () => {
    $('rs-continue-banner').hidden = true;
    boot();
  };
  document.addEventListener('visibilitychange', async () => {
    if (document.visibilityState !== 'visible') return;
    if (!state.ws || state.ws.readyState !== WebSocket.OPEN) {
      $('rs-continue-msg').textContent = 'Redstart was paused while in the background.';
      $('rs-continue-banner').hidden = false;
      return;
    }
    try {
      const latest = await apiGet('/api/state');
      if (latest && latest.active_session_id && latest.active_session_id !== state.sessionId) {
        $('rs-continue-msg').textContent = 'Another device switched sessions.';
        $('rs-continue-banner').hidden = false;
      }
    } catch {}
  });
  $('rs-new-session-btn').onclick = openNewSessionDialog;
  $('rs-new-session-close').onclick = () => $('rs-new-session-dialog').close();
  $('rs-new-session-cancel').onclick = () => $('rs-new-session-dialog').close();
  $('rs-dir-home-btn').onclick = () => {
    $('rs-new-cwd-input').value = '~';
    loadDirSuggestions('~');
  };
  let dirInputTimer = null;
  $('rs-new-cwd-input').addEventListener('input', (ev) => {
    clearTimeout(dirInputTimer);
    dirInputTimer = setTimeout(() => loadDirSuggestions(ev.target.value), 120);
  });
  $('rs-new-cwd-input').addEventListener('keydown', (ev) => {
    if (ev.key === 'Tab' && state.dirListing && state.dirListing.entries && state.dirListing.entries.length) {
      ev.preventDefault();
      const top = state.dirListing.entries[0];
      $('rs-new-cwd-input').value = top.path;
      loadDirSuggestions(top.path);
    }
  });
  $('rs-new-session-form').onsubmit = async (ev) => {
    ev.preventDefault();
    const dir = $('rs-new-cwd-input').value.trim();
    $('rs-new-session-dialog').close();
    shell.classList.remove('show-mobile-sidebar');
    await startNewSession(dir || state.cwd);
  };
  const openPairDialog = () => {
    const img = $('rs-pair-qr-img');
    if (img) loadAuthImageInto(img, '/pair.svg');
    pairDialog.showModal();
  };
  $('rs-pair-btn').onclick = openPairDialog;
  $('rs-pair-close').onclick = () => pairDialog.close();
  $('rs-pair-done').onclick = () => pairDialog.close();
  pairDialog.addEventListener('close', markPairSeen);
  const viewerDialog = $('rs-viewer-dialog');
  $('rs-viewer-close').onclick = closeViewerDialog;
  viewerDialog.addEventListener('click', (ev) => {
    if (ev.target === viewerDialog) closeViewerDialog();
  });
  try {
    if (!localStorage.getItem('rs_pair_onboarded') && urlParams.get('nopair') !== '1') {
      openPairDialog();
    }
  } catch {}
  $('rs-ws-refresh-btn').onclick = refreshInspector;
  $('rs-ws-toggle-btn').onclick = () => {
    if (window.innerWidth <= 1024) {
      shell.classList.remove('show-mobile-sidebar');
      shell.classList.toggle('show-mobile-inspector');
    } else {
      shell.classList.toggle('hide-inspector');
    }
  };
  $('rs-menu-btn').onclick = () => {
    shell.classList.remove('show-mobile-inspector');
    shell.classList.toggle('show-mobile-sidebar');
  };
  $('rs-drawer-backdrop').onclick = () => {
    shell.classList.remove('show-mobile-sidebar', 'show-mobile-inspector');
  };
  $('rs-theme-btn').onclick = () => {
    const cur = document.documentElement.getAttribute('data-theme');
    document.documentElement.setAttribute('data-theme', cur === 'dark' ? 'light' : 'dark');
  };
  $('rs-export-btn').onclick = () => {
    const lines = [`# ${$('rs-session-title').textContent}\n`];
    for (const i of state.items) {
      if (i.type === 'user') lines.push(`## You\n\n${i.body}\n`);
      else if (i.type === 'agent' && i.body) lines.push(`## Agent\n\n${i.body}\n`);
    }
    const blob = new Blob([lines.join('\n')], { type: 'text/markdown' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = 'redstart-transcript.md';
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  };

  $('rs-filter-chips').querySelectorAll('.rs-chip').forEach((btn) => {
    btn.onclick = () => {
      state.filter = btn.dataset.filter;
      $('rs-filter-chips').querySelectorAll('.rs-chip').forEach((c) => c.classList.remove('active'));
      btn.classList.add('active');
      renderSessions();
    };
  });

  $('rs-inspector-tabs').querySelectorAll('.rs-chip').forEach((btn) => {
    btn.onclick = () => {
      state.inspectorTab = btn.dataset.tab;
      $('rs-inspector-tabs').querySelectorAll('.rs-chip').forEach((c) => c.classList.remove('active'));
      btn.classList.add('active');
      renderInspectorBody();
    };
  });

  let searchTimer = null;
  $('rs-search-input').oninput = (e) => {
    state.searchQuery = e.target.value;
    clearTimeout(searchTimer);
    if (state.searchQuery.trim().length < 2) {
      state.searchSnippets = {};
      renderSessions();
      return;
    }
    searchTimer = setTimeout(async () => {
      try {
        const hits = await apiGet(`/api/search?q=${encodeURIComponent(state.searchQuery)}`);
        state.searchSnippets = {};
        for (const h of hits) state.searchSnippets[h.session_id] = h.snippet;
      } catch {}
      renderSessions();
    }, 150);
  };

  boot();
})();
"#;
