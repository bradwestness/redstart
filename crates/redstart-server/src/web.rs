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
const ICON_PANEL_RIGHT_CLOSE: &str = r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M15 3v18"/><path d="m8 9 3 3-3 3"/>"#;
const ICON_REFRESH: &str = r#"<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>"#;
const ICON_IMAGE_PLUS: &str = r#"<path d="M16 5h6"/><path d="M19 2v6"/><path d="M21 11.5V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7.5"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/><circle cx="9" cy="9" r="2"/>"#;
const ICON_SEND: &str = r#"<path d="M3.714 3.048a.498.498 0 0 0-.683.627l2.843 7.627a2 2 0 0 1 0 1.396l-2.842 7.627a.498.498 0 0 0 .682.627l18-8.5a.5.5 0 0 0 0-.904z"/><path d="M6 12h16"/>"#;
const ICON_SQUARE: &str = r#"<rect width="14" height="14" x="5" y="5" rx="2"/>"#;
const ICON_X: &str = r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#;
const ICON_CLOCK: &str = r#"<circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/>"#;
const ICON_INFO: &str =
    r#"<circle cx="12" cy="12" r="10"/><path d="M12 16v-4"/><path d="M12 8h.01"/>"#;
const ICON_FOLDER: &str = r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#;
const ICON_MIC: &str = r#"<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" x2="12" y1="19" y2="22"/>"#;
const ICON_VOLUME_X: &str = r#"<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><line x1="22" x2="16" y1="9" y2="15"/><line x1="16" x2="22" y1="9" y2="15"/>"#;
const ICON_SLIDERS: &str = r#"<line x1="21" x2="14" y1="4" y2="4"/><line x1="10" x2="3" y1="4" y2="4"/><line x1="21" x2="12" y1="12" y2="12"/><line x1="8" x2="3" y1="12" y2="12"/><line x1="21" x2="16" y1="20" y2="20"/><line x1="12" x2="3" y1="20" y2="20"/><line x1="14" x2="14" y1="2" y2="6"/><line x1="8" x2="8" y1="10" y2="14"/><line x1="16" x2="16" y1="18" y2="22"/>"#;

/// Renders the MASH-stack + Pico CSS Redstart Web UI shell.
#[must_use]
#[allow(clippy::too_many_lines)]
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
                            button type="button" class="rs-brand-trigger" id="rs-brand-about-btn" title="About Redstart" aria-label="About Redstart" {
                                img src=(favicon_href) alt="Redstart" class="rs-logo";
                                div style="min-width:0;text-align:left;" {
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
                                button type="button" class="rs-chip active" data-filter="recent" { "Recent" }
                                button type="button" class="rs-chip" data-filter="pinned" { "Pinned" }
                                button type="button" class="rs-chip" data-filter="archived" { "Archived" }
                                button type="button" class="rs-chip" data-filter="all" { "All" }
                            }
                        }

                        div class="rs-session-list" id="rs-session-list" {
                            div class="rs-muted" { "Connecting…" }
                        }

                        div class="rs-sidebar-footer" {
                            button type="button" class="rs-sidebar-about-btn" id="rs-side-schedules-btn" title="Scheduled Tasks" aria-label="Scheduled Tasks" {
                                span class="rs-sidebar-about-left" {
                                    (lucide(ICON_CLOCK, 15))
                                    span { "Scheduled Tasks" }
                                }
                            }
                            button type="button" class="rs-sidebar-about-btn" id="rs-side-prefs-btn" title="Voice & Composer Preferences" aria-label="Voice and composer preferences" {
                                span class="rs-sidebar-about-left" {
                                    (lucide(ICON_SLIDERS, 15))
                                    span { "Voice & Composer" }
                                }
                            }
                            button type="button" class="rs-sidebar-about-btn" id="rs-side-pair-btn" title="Show Pairing QR" aria-label="Show Pairing QR" {
                                span class="rs-sidebar-about-left" {
                                    (lucide(ICON_QR, 15))
                                    span { "Show Pairing QR" }
                                }
                            }
                            button type="button" class="rs-sidebar-about-btn" id="rs-about-btn" title="About Redstart" aria-label="About Redstart" {
                                span class="rs-sidebar-about-left" {
                                    (lucide(ICON_INFO, 15))
                                    span { "About Redstart" }
                                }
                                span class="rs-muted rs-mono" style="font-size:0.74rem;" { "v" (env!("CARGO_PKG_VERSION")) }
                            }
                            div class="rs-sidebar-appearance" {
                                span class="rs-section-label" style="margin:0;" { "Appearance" }
                                div class="rs-theme-seg" id="rs-theme-chips" {
                                    button type="button" class="rs-chip" data-theme-pref="system" { "System" }
                                    button type="button" class="rs-chip" data-theme-pref="light" { "Light" }
                                    button type="button" class="rs-chip" data-theme-pref="dark" { "Dark" }
                                }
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
                                button type="button" class="outline secondary rs-icon-btn" id="rs-export-btn" title="Download Markdown transcript" aria-label="Download Markdown transcript" { (lucide(ICON_DOWNLOAD, 18)) }
                                button type="button" class="outline secondary rs-icon-btn" id="rs-tts-btn" title="Spoken Replies (Off)" aria-label="Toggle spoken replies" { (lucide(ICON_VOLUME_X, 18)) }
                                button type="button" class="outline secondary rs-icon-btn" id="rs-ws-toggle-btn" title="Hide workspace panel" aria-label="Toggle workspace panel" { (lucide(ICON_PANEL_RIGHT_CLOSE, 18)) }
                            }
                        }

                        div class="rs-continue-banner" id="rs-continue-banner" hidden {
                            span id="rs-continue-msg" { "Connection paused." }
                            button type="button" class="rs-sm-btn" id="rs-continue-btn" { "Continue here" }
                        }

                        div class="rs-timeline-wrap" {
                            div class="rs-timeline" id="rs-timeline" {}
                            button type="button" class="rs-jump-latest-btn" id="rs-jump-latest-btn" hidden { "↓ Jump to latest" }
                        }

                        div class="rs-plan-bar" id="rs-plan-bar" hidden {}

                        footer class="rs-composer-dock" {
                            div class="rs-live-progress" id="rs-live-progress" hidden {}
                            div class="rs-slash-popup" id="rs-slash-popup" hidden {}
                            div class="rs-status-strip" id="rs-status-strip" {
                                span class="rs-activity-pill" id="rs-activity-pill" hidden {}
                                button type="button" class="rs-plan-chip rs-mono" id="rs-plan-chip" hidden {}
                                span class="rs-branch-pill rs-mono" id="rs-branch-pill" hidden {}
                                div class="rs-config-chips" id="rs-config-chips" {}
                                span class="rs-usage-pill rs-mono" id="rs-usage-pill" hidden {}
                            }
                            div class="rs-pending-row" id="rs-pending-row" hidden {}
                            form class="rs-composer-row" id="rs-composer-form" {
                                label class="rs-attach-btn" title="Attach image or file (or drop anywhere)" aria-label="Attach image or file" {
                                    input type="file" id="rs-image-input" multiple hidden;
                                    (lucide(ICON_IMAGE_PLUS, 18))
                                }
                                textarea id="rs-prompt-input" rows="2" enterkeyhint="send" placeholder="Message or /command…" {}
                                button type="button" id="rs-ptt-btn" class="outline secondary rs-ptt-btn" title="Push-to-Talk (hold or click)" aria-label="Push-to-Talk" { (lucide(ICON_MIC, 19)) }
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
                    div class="rs-drop-overlay" id="rs-drop-overlay" hidden {
                        div class="rs-drop-card" {
                            div style="color:var(--rs-accent);margin-bottom:0.35rem;" { (lucide(ICON_IMAGE_PLUS, 34)) }
                            strong { "Drop files to attach" }
                            div class="rs-muted" { "Images, videos, audio, PDFs, or text/code files will attach to this session’s composer" }
                        }
                    }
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
                            div class="rs-muted rs-mono" style="font-size:0.8rem;" { "Version " (env!("CARGO_PKG_VERSION")) }
                            p class="rs-muted" style="margin:0.45rem 0 0;font-size:0.86rem;max-width:360px;" {
                                "Tailscale-native ACP host server, Web UI, and Android client."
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
                            "MIT Licensed · Built with Rust, Axum, Maud, Pico CSS & UniFFI"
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
                            strong { "Voice & Composer Preferences" }
                        }
                        div class="rs-prefs-list" {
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
                        }
                        footer style="display:flex;justify-content:space-between;align-items:center;margin-top:0.85rem;gap:0.5rem;" {
                            button type="button" class="outline secondary rs-sm-btn" id="rs-pref-tts-stop" hidden { "Stop speaking" }
                            button type="button" class="outline secondary rs-sm-btn" style="margin-left:auto;min-width:100px;" id="rs-prefs-done" { "Done" }
                        }
                    }
                }
                dialog id="rs-schedules-dialog" class="rs-viewer-dialog" {
                    article class="rs-viewer-article" style="max-width:760px;" {
                        header class="rs-viewer-hdr" {
                            div class="rs-viewer-title-wrap" {
                                strong { "Scheduled Tasks" }
                                div class="rs-muted" style="font-size:0.76rem;" { "Cron prompts that run automatically on redstart-server and notify your devices" }
                            }
                            button type="button" class="outline secondary rs-icon-btn" id="rs-schedules-close" aria-label="Close" title="Close" { (lucide(ICON_X, 16)) }
                        }
                        div class="rs-viewer-body" style="display:flex;flex-direction:column;gap:0.9rem;" {
                            div id="rs-schedules-list" style="display:flex;flex-direction:column;gap:0.55rem;" {}
                            form id="rs-schedule-form" style="border-top:1px solid var(--rs-border);padding-top:0.85rem;display:flex;flex-direction:column;gap:0.6rem;margin:0;" {
                                strong id="rs-sched-form-title" { "New Scheduled Task" }
                                input type="hidden" id="rs-sched-id" value="";
                                div style="display:grid;grid-template-columns:1fr 1fr;gap:0.55rem;" {
                                    input type="text" id="rs-sched-name" placeholder="Name (e.g. Morning CI check)" required style="margin:0;";
                                    input type="text" id="rs-sched-cron" class="rs-mono" placeholder="Cron (e.g. 0 8 * * 1-5)" required style="margin:0;";
                                }
                                div class="rs-chips" id="rs-sched-presets" {
                                    button type="button" class="rs-chip rs-mono" data-cron="*/30 * * * *" { "Every 30m" }
                                    button type="button" class="rs-chip rs-mono" data-cron="0 * * * *" { "Hourly" }
                                    button type="button" class="rs-chip rs-mono" data-cron="0 8 * * *" { "Daily 8 AM" }
                                    button type="button" class="rs-chip rs-mono" data-cron="0 9 * * 1-5" { "Weekdays 9 AM" }
                                    button type="button" class="rs-chip rs-mono" data-cron="0 9 * * 1" { "Weekly Mon 9 AM" }
                                }
                                div style="display:grid;grid-template-columns:160px 1fr;gap:0.55rem;" {
                                    select id="rs-sched-agent" style="margin:0;" {}
                                    input type="text" id="rs-sched-cwd" class="rs-mono" placeholder="Working directory" style="margin:0;";
                                }
                                textarea id="rs-sched-prompt" rows="3" placeholder="Prompt to run on schedule…" required style="margin:0;" {}
                                div style="display:flex;align-items:center;justify-content:space-between;gap:0.6rem;flex-wrap:wrap;" {
                                    label style="display:flex;align-items:center;gap:0.4rem;margin:0;font-size:0.84rem;" {
                                        input type="checkbox" id="rs-sched-reuse" style="margin:0;";
                                        span { "Reuse previous session" }
                                    }
                                    div style="display:flex;gap:0.45rem;" {
                                        button type="button" class="outline secondary" id="rs-sched-reset-btn" style="padding:0.38rem 0.7rem;margin:0;" { "Clear" }
                                        button type="submit" id="rs-sched-save-btn" style="padding:0.38rem 0.85rem;margin:0;" { "Save Schedule" }
                                    }
                                }
                                div id="rs-sched-error" style="color:#f87171;font-size:0.8rem;" hidden {}
                            }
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
  --rs-accent-rgb: 240, 90, 40;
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
  --rs-accent: #d9481c;
  --rs-accent-rgb: 217, 72, 28;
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
/* Per-agent brand accent palettes */
[data-agent="qwen"] { --rs-accent: #8b5cf6; --rs-accent-rgb: 139, 92, 246; }
[data-theme="light"][data-agent="qwen"] { --rs-accent: #7c3aed; --rs-accent-rgb: 124, 58, 237; }
[data-agent="claude"] { --rs-accent: #d97757; --rs-accent-rgb: 217, 119, 87; }
[data-theme="light"][data-agent="claude"] { --rs-accent: #c4623e; --rs-accent-rgb: 196, 98, 62; }
[data-agent="codex"] { --rs-accent: #10a37f; --rs-accent-rgb: 16, 163, 127; }
[data-theme="light"][data-agent="codex"] { --rs-accent: #0d8a6a; --rs-accent-rgb: 13, 138, 106; }
[data-agent="gemini"] { --rs-accent: #4285f4; --rs-accent-rgb: 66, 133, 244; }
[data-theme="light"][data-agent="gemini"] { --rs-accent: #2563eb; --rs-accent-rgb: 37, 99, 235; }
[data-agent="opencode"] { --rs-accent: #06b6d4; --rs-accent-rgb: 6, 182, 212; }
[data-theme="light"][data-agent="opencode"] { --rs-accent: #0891b2; --rs-accent-rgb: 8, 145, 178; }
[data-agent="goose"] { --rs-accent: #eab308; --rs-accent-rgb: 234, 179, 8; }
[data-theme="light"][data-agent="goose"] { --rs-accent: #ca8a04; --rs-accent-rgb: 202, 138, 4; }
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
.rs-drop-overlay {
  position: fixed; inset: 0; z-index: 90; display: flex; align-items: center; justify-content: center;
  background: rgba(2, 6, 23, 0.68); backdrop-filter: blur(4px); pointer-events: none;
}
.rs-drop-card {
  padding: 2rem 2.6rem; border-radius: 1.1rem; text-align: center;
  background: var(--rs-surface); border: 2px dashed var(--rs-accent);
  box-shadow: 0 20px 50px rgba(0, 0, 0, 0.45); max-width: 90vw;
  display: flex; flex-direction: column; align-items: center; gap: 0.25rem;
}
.rs-title-block { min-width: 0; flex: 1; }
.rs-title-block > strong { display: block; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.rs-title-meta { display: flex; align-items: center; gap: 0.4rem; min-width: 0; margin-top: 0.08rem; }
.rs-title-meta #rs-conn-status { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.rs-title-sep { color: var(--rs-muted); opacity: 0.55; flex-shrink: 0; font-size: 0.8rem; }
.rs-topbar-cwd {
  display: inline-flex; align-items: center; gap: 0.3rem; min-width: 0; max-width: 65%; flex-shrink: 0;
  margin: 0; padding: 0.08rem 0.42rem; border-radius: 0.35rem;
  border: 1px solid var(--rs-border); background: var(--rs-surface-2);
  color: var(--rs-text); font-size: 0.74rem; line-height: 1.3; cursor: pointer;
  overflow: hidden; text-align: left; width: auto;
}
.rs-topbar-cwd:hover { border-color: var(--rs-accent); color: var(--rs-accent); }
.rs-topbar-cwd span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.rs-brand-trigger {
  display: flex; align-items: center; gap: 0.6rem; min-width: 0; flex: 1;
  background: transparent; border: none; padding: 0.15rem 0.25rem; margin: -0.15rem -0.25rem;
  border-radius: 0.5rem; cursor: pointer; color: inherit; width: auto;
}
.rs-brand-trigger:hover { background: var(--rs-surface-2); }
.rs-sidebar-footer {
  padding: 0.4rem 0.65rem; border-top: 1px solid var(--rs-border); flex-shrink: 0;
  display: flex; flex-direction: column; gap: 0.12rem;
}
.rs-sidebar-about-btn {
  display: flex; align-items: center; justify-content: space-between; gap: 0.5rem;
  width: 100%; margin: 0; padding: 0.36rem 0.55rem; border-radius: 0.48rem;
  background: transparent; border: 1px solid transparent; color: var(--rs-muted);
  font-size: 0.8rem; font-weight: 500; cursor: pointer;
}
.rs-sidebar-about-btn:hover { background: var(--rs-surface-2); border-color: var(--rs-border); color: var(--rs-text); }
.rs-sidebar-about-left { display: inline-flex; align-items: center; gap: 0.45rem; }
.rs-sidebar-appearance {
  display: flex; flex-direction: column; gap: 0.35rem;
  margin-top: 0.25rem; padding: 0.45rem 0.2rem 0.1rem;
  border-top: 1px solid var(--rs-border);
}
.rs-theme-seg { display: grid; grid-template-columns: repeat(3, 1fr); gap: 0.3rem; }
.rs-theme-seg .rs-chip { text-align: center; justify-content: center; width: 100%; }
.rs-about-article { max-width: 460px; width: 92vw; }
.rs-about-hero { display: flex; flex-direction: column; align-items: center; text-align: center; padding: 0.35rem 0 0.75rem; }
.rs-about-logo { width: 64px; height: 64px; border-radius: 50%; border: 1px solid var(--rs-border); }
.rs-about-etymology {
  background: var(--rs-surface-2); border: 1px solid var(--rs-border);
  border-left: 3px solid var(--rs-accent); border-radius: 0.55rem;
  padding: 0.65rem 0.8rem; margin: 0.25rem 0 0.8rem;
}
.rs-about-links { display: flex; flex-direction: column; gap: 0.45rem; }
.rs-about-link {
  display: flex; flex-direction: column; gap: 0.08rem; padding: 0.55rem 0.75rem;
  border-radius: 0.5rem; border: 1px solid var(--rs-border); background: var(--rs-surface-2);
  text-decoration: none; color: var(--rs-text);
}
.rs-about-link:hover { border-color: var(--rs-accent); text-decoration: none; }
.rs-about-link-title { font-size: 0.88rem; font-weight: 500; }
.rs-about-link-url { font-size: 0.76rem; color: var(--rs-accent); }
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
.rs-chip.active { background: rgba(var(--rs-accent-rgb), 0.16); border-color: var(--rs-accent); color: var(--rs-accent); }
.rs-session-list { flex: 1; overflow-y: auto; padding: 0.45rem; display: flex; flex-direction: column; gap: 0.2rem; }
.rs-session-row {
  display: flex; align-items: center; gap: 0.4rem; padding: 0.48rem 0.65rem; border-radius: 0.55rem;
  cursor: pointer; border: 1px solid transparent;
}
.rs-session-row:hover { background: rgba(148, 163, 184, 0.08); }
.rs-session-row.active { background: rgba(var(--rs-accent-rgb), 0.14); border-color: rgba(var(--rs-accent-rgb), 0.4); }
.rs-session-meta { flex: 1; min-width: 0; }
.rs-session-title { font-size: 0.9rem; font-weight: 500; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; line-height: 1.35; }
.rs-session-snippet { font-size: 0.78rem; color: var(--rs-muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.rs-session-live {
  display: inline-flex; align-items: center; gap: 0.32rem; margin-top: 0.12rem;
  font-size: 0.7rem; color: var(--rs-accent); font-weight: 500;
  white-space: nowrap; overflow: hidden; text-overflow: ellipsis; max-width: 100%;
}
.rs-chip-live-dot {
  display: inline-block; width: 6px; height: 6px; border-radius: 50%;
  background: var(--rs-accent); margin-left: 0.32rem; vertical-align: middle;
  animation: rs-pulse 1.1s ease-in-out infinite;
}
.rs-row-actions { display: flex; gap: 0.2rem; }
.rs-mini-btn { padding: 0.18rem 0.45rem; font-size: 0.76rem; font-weight: 500; margin: 0; width: auto; border-radius: 0.35rem; background: transparent; border: 1px solid var(--rs-border); color: var(--rs-muted); cursor: pointer; flex-shrink: 0; }
.rs-mini-btn:hover { border-color: var(--rs-accent); color: var(--rs-accent); }
.rs-main { display: flex; flex-direction: column; min-width: 0; min-height: 0; height: 100vh; height: 100dvh; overflow: hidden; }
.rs-topbar-actions { display: flex; gap: 0.4rem; }
.rs-sm-btn, .rs-icon-btn { padding: 0.32rem 0.65rem; font-size: 0.82rem; font-weight: 500; margin: 0; width: auto; }
.rs-continue-banner {
  display: flex; align-items: center; justify-content: space-between; gap: 0.75rem;
  padding: 0.55rem 0.9rem; background: rgba(var(--rs-accent-rgb), 0.14);
  border-bottom: 1px solid rgba(var(--rs-accent-rgb), 0.45); font-size: 0.88rem;
}
.rs-continue-banner button { background: var(--rs-accent); border-color: var(--rs-accent); color: #fff; }
.rs-timeline-wrap { position: relative; flex: 1; min-height: 0; display: flex; flex-direction: column; }
.rs-timeline { flex: 1; overflow-y: auto; padding: 1rem 1.35rem; display: flex; flex-direction: column; gap: 0.85rem; transition: opacity 110ms ease; }
.rs-timeline.is-loading { opacity: 0.45; }
.rs-inspector-panel { display: flex; flex-direction: column; gap: 0.5rem; }
.rs-jump-latest-btn {
  position: absolute; left: 50%; bottom: 0.75rem; transform: translateX(-50%); z-index: 10;
  width: auto; margin: 0; padding: 0.34rem 0.85rem; border-radius: 999px;
  font-size: 0.78rem; font-weight: 600; white-space: nowrap;
  background: var(--rs-surface); color: var(--rs-accent);
  border: 1px solid rgba(var(--rs-accent-rgb), 0.55); box-shadow: 0 6px 18px rgba(2, 6, 23, 0.45);
  cursor: pointer;
}
.rs-jump-latest-btn:hover { background: rgba(var(--rs-accent-rgb), 0.16); }
.rs-plan-bar {
  margin: 0 1rem 0.45rem; padding: 0.5rem 0.85rem; border-radius: 0.8rem;
  border: 1px solid var(--rs-border); background: var(--rs-surface);
  font-size: 0.82rem; flex-shrink: 0;
}
.rs-plan-chip {
  display: inline-flex; align-items: center; gap: 0.3rem; width: auto; margin: 0;
  font-size: 0.74rem; font-weight: 500; padding: 0.14rem 0.5rem; border-radius: 999px;
  border: 1px solid var(--rs-border); background: transparent; color: var(--rs-muted);
  cursor: pointer; flex-shrink: 0; white-space: nowrap;
}
.rs-plan-chip:hover { border-color: var(--rs-accent); color: var(--rs-accent); }
.rs-plan-chip.active { background: rgba(var(--rs-accent-rgb), 0.14); border-color: rgba(var(--rs-accent-rgb), 0.5); color: var(--rs-accent); }
.rs-plan-chip.done { color: #4ade80; border-color: rgba(74, 222, 128, 0.4); }
.rs-plan-chip.done.active { background: rgba(74, 222, 128, 0.14); }
.rs-plan-hdr {
  display: flex; align-items: center; gap: 0.55rem; cursor: pointer; user-select: none;
}
.rs-plan-progress-track {
  height: 3px; border-radius: 999px; background: rgba(148, 163, 184, 0.18);
  overflow: hidden; margin-top: 0.38rem;
}
.rs-plan-progress-fill {
  height: 100%; background: var(--rs-accent); border-radius: 999px; transition: width 0.2s ease;
}
.rs-plan-steps {
  display: flex; flex-direction: column; gap: 0.28rem; margin-top: 0.48rem; padding-top: 0.42rem;
  border-top: 1px solid var(--rs-border);
}
.rs-plan-step { display: flex; align-items: flex-start; gap: 0.45rem; font-size: 0.8rem; line-height: 1.4; }
.rs-plan-step.done { color: var(--rs-muted); text-decoration: line-through; }
.rs-plan-step.active { font-weight: 600; }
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
  background: rgba(var(--rs-accent-rgb), 0.08); display: flex; flex-direction: column; gap: 0.5rem;
}
.rs-agent-body { font-size: 0.94rem; line-height: 1.58; letter-spacing: -0.005em; }
.rs-agent-body > :first-child { margin-top: 0; }
.rs-agent-body > :last-child { margin-bottom: 0; }
.rs-agent-body p { margin: 0 0 0.65rem 0; line-height: 1.58; }
.rs-agent-body h1, .rs-agent-body h2, .rs-agent-body h3, .rs-agent-body h4 {
  margin: 0.95rem 0 0.4rem 0; font-weight: 650; letter-spacing: -0.015em; line-height: 1.3;
}
.rs-agent-body h1 { font-size: 1.2rem; }
.rs-agent-body h2 { font-size: 1.08rem; }
.rs-agent-body h3 { font-size: 0.98rem; }
.rs-agent-body h4 { font-size: 0.92rem; color: var(--rs-muted); }
.rs-agent-body ul, .rs-agent-body ol { margin: 0 0 0.65rem 0; padding-left: 1.35rem; }
.rs-agent-body li { margin: 0.22rem 0; line-height: 1.52; }
.rs-agent-body :not(pre) > code {
  font-family: var(--rs-font-mono); font-size: 0.84em;
  padding: 0.1rem 0.35rem; border-radius: 0.3rem;
  background: rgba(148, 163, 184, 0.14); border: 1px solid rgba(148, 163, 184, 0.16);
}
.rs-agent-body pre { overflow-x: auto; padding: 0.75rem; border-radius: 0.5rem; background: #09101d; color: #e2e8f0; border: 1px solid var(--rs-border); margin: 0.5rem 0; }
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
  position: relative; overflow: hidden;
  margin: 0 1rem 0.9rem; padding: 0.6rem 0.75rem; border-radius: 1rem;
  background: var(--rs-surface); border: 1px solid var(--rs-border); display: flex; flex-direction: column; gap: 0.45rem;
}
.rs-live-progress {
  position: absolute; top: 0; left: 0; right: 0; height: 2.5px;
  background: rgba(var(--rs-accent-rgb), 0.16); overflow: hidden;
}
.rs-live-progress::after {
  content: ''; position: absolute; top: 0; bottom: 0; left: -35%; width: 35%;
  background: linear-gradient(90deg, transparent, var(--rs-accent), transparent);
  animation: rs-slide 1.25s ease-in-out infinite;
}
@keyframes rs-slide {
  0% { left: -35%; }
  100% { left: 100%; }
}
@keyframes rs-pulse {
  0%, 100% { opacity: 1; transform: scale(1); }
  50% { opacity: 0.35; transform: scale(0.75); }
}
@keyframes rs-spin {
  to { transform: rotate(360deg); }
}
.rs-live-dot {
  width: 7px; height: 7px; border-radius: 50%; background: var(--rs-accent); flex-shrink: 0;
  animation: rs-pulse 1.2s ease-in-out infinite;
}
.rs-working-row {
  display: inline-flex; align-items: center; gap: 0.5rem; align-self: flex-start;
  padding: 0.38rem 0.7rem; border-radius: 999px;
  background: rgba(var(--rs-accent-rgb), 0.12); border: 1px solid rgba(var(--rs-accent-rgb), 0.3);
  color: var(--rs-accent); font-size: 0.8rem; font-weight: 500;
}
.rs-working-spinner {
  width: 13px; height: 13px; border-radius: 50%; flex-shrink: 0;
  border: 2px solid rgba(var(--rs-accent-rgb), 0.25); border-top-color: var(--rs-accent);
  animation: rs-spin 0.8s linear infinite;
}
.rs-status-strip { display: flex; align-items: center; gap: 0.4rem; flex-wrap: nowrap; overflow-x: auto; scrollbar-width: none; }
.rs-status-strip::-webkit-scrollbar { display: none; }
.rs-activity-pill { display: inline-flex; align-items: center; gap: 0.38rem; font-size: 0.75rem; padding: 0.15rem 0.55rem; border-radius: 999px; background: rgba(var(--rs-accent-rgb), 0.18); color: var(--rs-accent); font-weight: 500; flex-shrink: 0; white-space: nowrap; }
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
button.rs-ptt-btn {
  display: inline-flex; align-items: center; justify-content: center;
  margin: 0; width: 44px; flex: 0 0 44px; border-radius: 0.75rem; padding: 0;
  touch-action: none; user-select: none; -webkit-user-select: none;
  transition: background-color 140ms ease, border-color 140ms ease, color 140ms ease, box-shadow 140ms ease;
}
button.rs-ptt-btn:hover { border-color: var(--rs-accent); color: var(--rs-accent); }
button.rs-ptt-btn.listening {
  background: var(--rs-accent); border-color: var(--rs-accent); color: #fff;
  box-shadow: 0 0 0 4px rgba(var(--rs-accent-rgb), 0.28);
  animation: rs-pulse 1.1s ease-in-out infinite;
}
button.rs-icon-btn.active {
  border-color: var(--rs-accent); color: var(--rs-accent);
  background: rgba(var(--rs-accent-rgb), 0.14);
}
.rs-prefs-article { max-width: 480px; width: 92vw; }
.rs-prefs-list { display: flex; flex-direction: column; gap: 0.65rem; }
.rs-pref-row {
  display: flex; align-items: center; justify-content: space-between; gap: 0.85rem;
  margin: 0; padding: 0.55rem 0.7rem; border-radius: 0.55rem;
  border: 1px solid var(--rs-border); background: var(--rs-surface-2); cursor: pointer;
}
.rs-pref-row input[type="checkbox"] { flex-shrink: 0; margin: 0; }
.rs-pref-copy { display: flex; flex-direction: column; gap: 0.12rem; min-width: 0; }
.rs-pref-copy strong { font-size: 0.88rem; font-weight: 600; }
.rs-pref-copy span { font-size: 0.76rem; line-height: 1.35; }
.rs-pref-sub {
  display: flex; flex-direction: column; gap: 0.55rem;
  padding: 0.55rem 0.75rem; border-radius: 0.55rem;
  border: 1px dashed var(--rs-border); background: var(--rs-bg);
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
.rs-files-toolbar { display: flex; align-items: center; gap: 0.35rem; margin-bottom: 0.35rem; }
.rs-files-toolbar input[type="search"] { flex: 1; min-width: 0; margin: 0; padding: 0.3rem 0.6rem; font-size: 0.78rem; height: auto; }
.rs-tree-wrap { display: flex; flex-direction: column; gap: 1px; }
.rs-tree-row {
  position: relative; display: flex; align-items: center; gap: 0.32rem;
  padding: 0.26rem 0.4rem; border-radius: 0.38rem; cursor: pointer;
  font-family: ui-monospace, monospace; font-size: 0.76rem; line-height: 1.35;
  user-select: none; min-width: 0;
}
.rs-tree-row:hover { background: rgba(148, 163, 184, 0.11); }
.rs-tree-dir { font-weight: 500; }
.rs-tree-guides { display: inline-flex; align-self: stretch; flex-shrink: 0; }
.rs-tree-guide { width: 13px; border-left: 1px solid rgba(148, 163, 184, 0.2); margin-left: 5px; box-sizing: border-box; }
.rs-tree-chev { width: 14px; display: inline-flex; align-items: center; justify-content: center; color: var(--rs-muted); flex-shrink: 0; }
.rs-tree-icon { display: inline-flex; align-items: center; justify-content: center; color: var(--rs-muted); flex-shrink: 0; }
.rs-tree-dir .rs-tree-icon { color: #e2a74e; }
.rs-tree-label { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.rs-tree-count { font-size: 0.66rem; color: var(--rs-muted); opacity: 0.8; flex-shrink: 0; }
.rs-tree-git-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--rs-accent); flex-shrink: 0; }
.rs-tree-git-badge { font-size: 0.66rem; font-weight: 700; padding: 0 0.28rem; border-radius: 0.25rem; flex-shrink: 0; }
.rs-tree-git-badge.add { color: #4ade80; background: rgba(74, 222, 128, 0.14); }
.rs-tree-git-badge.del { color: #f87171; background: rgba(248, 113, 113, 0.14); }
.rs-tree-git-badge.mod { color: #fbbf24; background: rgba(251, 191, 36, 0.15); }
.rs-session-more-btn {
  display: block; width: 100%; text-align: left; background: transparent; border: 0;
  color: var(--rs-accent); font-size: 0.78rem; font-weight: 500; padding: 0.4rem 0.6rem;
  margin-top: 0.15rem; border-radius: 0.45rem; cursor: pointer;
}
.rs-session-more-btn:hover { background: rgba(var(--rs-accent-rgb), 0.1); }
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
.rs-ref-pill { font-size: 0.66rem; padding: 0.05rem 0.35rem; border-radius: 0.3rem; background: rgba(var(--rs-accent-rgb), 0.2); border: 1px solid rgba(var(--rs-accent-rgb), 0.5); color: var(--rs-accent); font-family: ui-monospace, monospace; }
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
  background: rgba(var(--rs-accent-rgb), 0.2); border: 1px solid rgba(var(--rs-accent-rgb), 0.45);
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
  background: rgba(var(--rs-accent-rgb), 0.18); border: 1px solid rgba(var(--rs-accent-rgb), 0.45);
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
.rs-slash-item:hover, .rs-slash-item.active { background: rgba(var(--rs-accent-rgb), 0.14); }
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
    filter: 'recent',
    searchQuery: '',
    sessionId: null,
    configOptions: [],
    items: [],
    replayBuffer: null,
    replayPlanSteps: null,
    replayConfigOptions: null,
    sessionCache: new Map(),
    inspectorScroll: {},
    inspectorPanelSigs: {},
    planSteps: [],
    planExpanded: true,
    planVisibleOverride: null,
    isGenerating: false,
    activityLabel: null,
    pendingImages: [],
    pendingFiles: [],
    drafts: new Map(),
    expandedDetails: new Set(),
    isPinnedToBottom: true,
    unseenUpdates: 0,
    inspectorTab: 'changes',
    gitStatus: null,
    wsFiles: [],
    wsFilesCwd: '',
    wsFileQuery: '',
    wsExpandedDirs: new Set(),
    gitHistory: null,
    historyPath: null,
    hostStats: null,
    slashCommands: [],
    dirListing: null,
    recentOrder: new Map(),
    activeTurns: new Map(),
    localPromptSessions: new Set(),
    activeTurnsTimer: null,
    lastActiveTurnsSig: '',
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
    chevronDown: '<path d="m6 9 6 6 6-6"/>',
    folder: '<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>',
    folderOpen: '<path d="m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2"/>',
    file: '<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/>',
    chevronsUpDown: '<path d="m7 15 5 5 5-5"/><path d="m7 9 5-5 5 5"/>',
    chevronsDownUp: '<path d="m7 20 5-5 5 5"/><path d="m7 4 5 5 5-5"/>',
    panelRightOpen: '<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M15 3v18"/><path d="m10 15-3-3 3-3"/>',
    panelRightClose: '<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M15 3v18"/><path d="m8 9 3 3-3 3"/>',
    checkCircle: '<circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/>',
    copy: '<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>',
    check: '<path d="M20 6 9 17l-5-5"/>',
    x: '<path d="M18 6 6 18"/><path d="m6 6 12 12"/>',
    pin: '<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>',
    archive: '<rect width="20" height="5" x="2" y="3" rx="1"/><path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8"/><path d="M10 12h4"/>',
    archiveRestore: '<rect width="20" height="5" x="2" y="3" rx="1"/><path d="M4 8v11a2 2 0 0 0 2 2h2"/><path d="M20 8v11a2 2 0 0 1-2 2h-2"/><path d="m9 15 3-3 3 3"/><path d="M12 12v9"/>',
    volume2: '<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><path d="M16 9a5 5 0 0 1 0 6"/><path d="M19.364 18.364a9 9 0 0 0 0-12.728"/>',
    volumeX: '<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><line x1="22" x2="16" y1="9" y2="15"/><line x1="16" x2="22" y1="9" y2="15"/>',
    mic: '<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" x2="12" y1="19" y2="22"/>',
    square: '<rect width="14" height="14" x="5" y="5" rx="2"/>',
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
        html += `<p>${para.join('<br>')}</p>`;
      }
    }
    return html;
  }

  function updateJumpLatestBtn() {
    const btn = $('rs-jump-latest-btn');
    if (!btn) return;
    if (state.isPinnedToBottom) {
      btn.hidden = true;
      return;
    }
    btn.hidden = false;
    btn.textContent = state.unseenUpdates > 0
      ? `↓ View latest ${state.unseenUpdates === 1 ? 'update' : `${state.unseenUpdates} updates`}`
      : '↓ Jump to latest';
  }

  function noteUnseenUpdate() {
    if (!state.isReplaying && !state.isPinnedToBottom) {
      state.unseenUpdates += 1;
      updateJumpLatestBtn();
    }
  }

  function extractPlanStepsFromObj(rawObj) {
    if (!rawObj || typeof rawObj !== 'object' || Array.isArray(rawObj)) return null;
    const arr = rawObj.steps || rawObj.todos || rawObj.plan || rawObj.entries;
    if (!Array.isArray(arr)) return null;
    const steps = arr
      .filter((s) => s && (s.title || s.content || s.step || s.description))
      .map((s) => ({
        title: String(s.title || s.content || s.step || s.description).trim(),
        status: String(s.status || 'pending').toLowerCase(),
      }))
      .filter((s) => s.title.length > 0);
    return steps.length ? steps : null;
  }

  function isChecklistToolTitle(title) {
    const low = String(title || '').toLowerCase();
    return low.includes('update_steps')
      || low.includes('update_plan')
      || low.includes('todo_write')
      || low.includes('todowrite')
      || low.includes('write_todos');
  }

  let planBarDelegated = false;
  function ensurePlanBarStructure(bar) {
    if (!bar) return null;
    if (!planBarDelegated) {
      planBarDelegated = true;
      bar.addEventListener('click', (ev) => {
        if (ev.target.closest('.rs-plan-hdr')) {
          state.planExpanded = !state.planExpanded;
          renderPlanBar();
        }
      });
    }
    if (!bar.querySelector('.rs-plan-hdr')) {
      bar.innerHTML = '<div class="rs-plan-hdr" id="rs-plan-toggle"><span class="rs-plan-chev"></span><strong class="rs-mono rs-plan-count" style="flex-shrink:0;"></strong><span class="rs-plan-summary" style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;"></span></div><div class="rs-plan-progress-track"><div class="rs-plan-progress-fill"></div></div><div class="rs-plan-steps" hidden></div>';
    }
    return {
      chev: bar.querySelector('.rs-plan-chev'),
      count: bar.querySelector('.rs-plan-count'),
      summary: bar.querySelector('.rs-plan-summary'),
      fill: bar.querySelector('.rs-plan-progress-fill'),
      stepsEl: bar.querySelector('.rs-plan-steps'),
    };
  }

  function renderPlanBar() {
    const bar = $('rs-plan-bar');
    const chip = $('rs-plan-chip');
    const steps = state.planSteps || [];
    if (!steps.length) {
      if (bar) bar.hidden = true;
      if (chip) { chip.hidden = true; chip.textContent = ''; }
      return;
    }
    const done = steps.filter((s) => s.status === 'done' || s.status === 'completed').length;
    const allDone = done === steps.length;
    const showBar = state.planVisibleOverride !== null ? state.planVisibleOverride : !allDone;
    if (chip) {
      chip.hidden = false;
      chip.className = 'rs-plan-chip rs-mono' + (allDone ? ' done' : '') + (showBar ? ' active' : '');
      chip.textContent = allDone ? `✓ Plan ${done}/${steps.length}` : `Plan ${done}/${steps.length}`;
      chip.title = showBar ? 'Hide plan card' : 'Show plan card';
      chip.onclick = () => {
        state.planVisibleOverride = !showBar;
        renderPlanBar();
      };
    }
    if (!bar) return;
    if (!showBar) {
      bar.hidden = true;
      return;
    }
    bar.hidden = false;
    const parts = ensurePlanBarStructure(bar);
    if (!parts) return;
    const active = steps.find((s) => s.status === 'in_progress') || steps.find((s) => s.status !== 'done' && s.status !== 'completed');
    const pct = Math.round((done / steps.length) * 100);
    const accent = allDone ? '#4ade80' : 'var(--rs-accent)';
    const chevHtml = lucideSvg(state.planExpanded ? 'chevronDown' : 'chevronRight', 14);
    if (parts.chev && parts.chev.innerHTML !== chevHtml) parts.chev.innerHTML = chevHtml;
    if (parts.count) {
      const countText = `Plan ${done}/${steps.length}`;
      if (parts.count.textContent !== countText) parts.count.textContent = countText;
      parts.count.style.color = accent;
    }
    if (parts.summary) {
      const summaryText = active ? `· ${active.title}` : '· All steps complete';
      if (parts.summary.textContent !== summaryText) parts.summary.textContent = summaryText;
      parts.summary.className = active ? 'rs-plan-summary rs-muted' : 'rs-plan-summary';
      parts.summary.style.color = active ? '' : '#4ade80';
      parts.summary.style.fontWeight = active ? '' : '500';
    }
    if (parts.fill) {
      parts.fill.style.width = `${pct}%`;
      parts.fill.style.background = accent;
    }
    if (parts.stepsEl) {
      parts.stepsEl.hidden = !state.planExpanded;
      if (state.planExpanded) {
        const stepsHtml = steps.map((s) => {
          const isDone = s.status === 'done' || s.status === 'completed';
          const isActive = s.status === 'in_progress';
          const isFailed = s.status === 'failed';
          const mark = isDone
            ? '<span style="color:#4ade80">✓</span>'
            : (isActive ? '<span style="color:var(--rs-accent)">▸</span>' : (isFailed ? '<span style="color:#f87171">✕</span>' : '<span class="rs-muted">○</span>'));
          const cls = isDone ? 'rs-plan-step done' : (isActive ? 'rs-plan-step active' : 'rs-plan-step');
          return `<div class="${cls}">${mark}<span>${escapeHtml(s.title)}</span></div>`;
        }).join('');
        if (parts.stepsEl.innerHTML !== stepsHtml) parts.stepsEl.innerHTML = stepsHtml;
      }
    }
  }

  function applyPlanSteps(nextSteps) {
    const prevIncomplete = (state.planSteps || []).some((s) => s.status !== 'done' && s.status !== 'completed');
    const nextIncomplete = nextSteps.some((s) => s.status !== 'done' && s.status !== 'completed');
    state.planSteps = nextSteps;
    if (nextIncomplete !== prevIncomplete) {
      state.planVisibleOverride = null;
    }
    renderPlanBar();
  }

  function updateAgentChipActivity() {
    const wrap = $('rs-agent-chips');
    if (!wrap) return;
    const busyAgents = new Set();
    for (const t of state.activeTurns.values()) {
      if (t && t.agent_id) busyAgents.add(t.agent_id);
    }
    wrap.querySelectorAll('button[data-agent-id]').forEach((btn) => {
      const aid = btn.dataset.agentId;
      const busy = busyAgents.has(aid);
      let dot = btn.querySelector('.rs-chip-live-dot');
      if (busy && !dot) {
        dot = document.createElement('span');
        dot.className = 'rs-chip-live-dot';
        dot.title = 'Agent is working in background';
        btn.appendChild(dot);
      } else if (!busy && dot) {
        dot.remove();
      }
    });
  }

  function scheduleActiveTurnsPoll() {
    if (state.activeTurnsTimer) {
      clearTimeout(state.activeTurnsTimer);
      state.activeTurnsTimer = null;
    }
    if (state.activeTurns.size > 0 || state.localPromptSessions.size > 0) {
      state.activeTurnsTimer = setTimeout(() => {
        state.activeTurnsTimer = null;
        syncActiveTurns();
      }, 4000);
    }
  }

  function setSessionActiveTurn(sid, label, agentId) {
    if (!sid) return;
    const prev = state.activeTurns.get(sid);
    const nextLabel = label || (prev && prev.label) || 'Working…';
    const nextAgent = agentId || (prev && prev.agent_id) || state.activeAgentId || '';
    const changed = !prev || prev.label !== nextLabel || prev.agent_id !== nextAgent;
    state.activeTurns.set(sid, {
      agent_id: nextAgent,
      session_id: sid,
      label: nextLabel,
      started_at: (prev && prev.started_at) || Math.floor(Date.now() / 1000),
    });
    if (changed) {
      updateAgentChipActivity();
      if (!state.isReplaying) renderSessions();
    }
    scheduleActiveTurnsPoll();
  }

  function clearSessionActiveTurn(sid) {
    if (!sid) return;
    const removed = state.activeTurns.delete(sid);
    state.localPromptSessions.delete(sid);
    if (removed) {
      updateAgentChipActivity();
      if (!state.isReplaying) renderSessions();
    }
    scheduleActiveTurnsPoll();
  }

  async function syncActiveTurns() {
    try {
      const turns = await apiGet('/api/active-turns');
      if (!Array.isArray(turns)) return;
      const nextMap = new Map();
      for (const t of turns) {
        if (t && t.session_id) nextMap.set(t.session_id, t);
      }
      for (const sid of state.localPromptSessions) {
        if (!nextMap.has(sid)) {
          const prev = state.activeTurns.get(sid);
          nextMap.set(sid, prev || {
            agent_id: state.activeAgentId || '',
            session_id: sid,
            label: 'Working…',
            started_at: Math.floor(Date.now() / 1000),
          });
        }
      }
      state.activeTurns = nextMap;
      const sig = Array.from(nextMap.values())
        .map((t) => `${t.agent_id || ''}:${t.session_id}:${t.label || ''}`)
        .sort()
        .join('|');
      updateAgentChipActivity();
      if (sig !== state.lastActiveTurnsSig) {
        state.lastActiveTurnsSig = sig;
        if (!state.isReplaying) renderSessions();
      }
      if (state.sessionId) {
        const match = nextMap.get(state.sessionId);
        if (match) {
          setLiveActivity(match.label || 'Working…');
        } else if (!state.localPromptSessions.has(state.sessionId)) {
          setLiveActivity(null);
        }
      }
      scheduleActiveTurnsPoll();
    } catch {}
  }

  function saveCurrentDraft() {
    if (!state.sessionId) return;
    const inp = $('rs-prompt-input');
    const text = inp ? inp.value : '';
    const images = state.pendingImages.slice();
    const files = state.pendingFiles.slice();
    if (!text && !images.length && !files.length) {
      state.drafts.delete(state.sessionId);
    } else {
      state.drafts.set(state.sessionId, { text, images, files });
    }
  }

  function restoreDraft(sessionId) {
    const inp = $('rs-prompt-input');
    const draft = (sessionId && state.drafts.get(sessionId)) || null;
    if (inp) inp.value = draft ? draft.text : '';
    state.pendingImages = draft ? draft.images.slice() : [];
    state.pendingFiles = draft && Array.isArray(draft.files) ? draft.files.slice() : [];
    renderPendingAttachments();
    renderSlashPopup();
  }

  function saveSessionCache() {
    if (!state.sessionId || !state.items.length) return;
    const el = $('rs-timeline');
    if (state.sessionCache.has(state.sessionId)) state.sessionCache.delete(state.sessionId);
    state.sessionCache.set(state.sessionId, {
      items: state.items.map((it) => ({ ...it })),
      planSteps: (state.planSteps || []).map((s) => ({ ...s })),
      configOptions: (state.configOptions || []).slice(),
      scrollTop: el ? el.scrollTop : 0,
      isPinnedToBottom: state.isPinnedToBottom,
    });
    while (state.sessionCache.size > 15) {
      const oldest = state.sessionCache.keys().next().value;
      state.sessionCache.delete(oldest);
    }
  }

  function timelineItemKeyAndSig(item, idx, lastUserIdx) {
    if (item.type === 'user') {
      const b = item.body || '';
      return [`u:${idx}`, `${b.length}:${b.slice(-24)}`];
    }
    if (item.type === 'tool') {
      const qList = parseAskQuestionTool(item.title, item.rawObj);
      const qAns = qList && (idx < lastUserIdx || item.status === 'completed');
      const k = `t:${item.toolCallId || idx}`;
      return [k, `${item.status || ''}:${(item.title || '').length}:${(item.detail || '').length}:${qAns ? 1 : 0}:${item.rawObj ? 1 : 0}`];
    }
    if (item.type === 'permission') {
      return [`p:${item.requestId || idx}`, `${item.resolved || ''}:${(item.options || []).length}`];
    }
    const th = item.thought || '';
    const bd = item.body || '';
    return [`a:${idx}`, `${th.length}:${bd.length}:${bd.slice(-24)}`];
  }

  function patchAgentNode(div, item, idx) {
    if (item.thought) {
      const thoughtKey = `thought:${idx}`;
      let td = div.querySelector(':scope > details.rs-thought');
      if (!td) {
        td = document.createElement('details');
        td.className = 'rs-thought';
        td.open = state.expandedDetails.has(thoughtKey);
        const sum = document.createElement('summary');
        sum.textContent = 'Thought';
        const contentDiv = document.createElement('div');
        td.append(sum, contentDiv);
        td.addEventListener('toggle', () => {
          if (td.open) state.expandedDetails.add(thoughtKey);
          else state.expandedDetails.delete(thoughtKey);
        });
        div.prepend(td);
      }
      const contentDiv = td.querySelector(':scope > div');
      if (contentDiv && contentDiv.textContent !== item.thought) {
        contentDiv.textContent = item.thought;
      }
    }
    if (item.body) {
      let body = div.querySelector(':scope > .rs-agent-body');
      if (!body) {
        body = document.createElement('div');
        body.className = 'rs-agent-body';
        div.appendChild(body);
      }
      body.innerHTML = renderMarkdown(item.body);
      body.querySelectorAll('.rs-copy-code').forEach((btn) => {
        btn.onclick = () => {
          navigator.clipboard.writeText(decodeURIComponent(btn.dataset.code || ''));
          btn.innerHTML = lucideSvg('check', 13);
          setTimeout(() => { btn.innerHTML = lucideSvg('copy', 13); }, 1200);
        };
      });
      let footer = div.querySelector(':scope > .rs-agent-footer');
      if (!footer) {
        footer = document.createElement('div');
        footer.className = 'rs-agent-footer';
        const tokSpan = document.createElement('span');
        tokSpan.className = 'rs-mono rs-tok-span';
        const copyBtn = document.createElement('button');
        copyBtn.type = 'button'; copyBtn.className = 'rs-mini-icon-btn'; copyBtn.title = 'Copy reply'; copyBtn.innerHTML = lucideSvg('copy', 14);
        footer.append(tokSpan, copyBtn);
        div.appendChild(footer);
      }
      const tokSpan = footer.querySelector('.rs-tok-span');
      if (tokSpan) tokSpan.textContent = `~${Math.max(1, Math.floor(item.body.length / 4))} out`;
      const copyBtn = footer.querySelector('button');
      if (copyBtn) {
        copyBtn.onclick = () => {
          navigator.clipboard.writeText(item.body);
          copyBtn.innerHTML = lucideSvg('check', 14);
          setTimeout(() => { copyBtn.innerHTML = lucideSvg('copy', 14); }, 1200);
        };
      }
    }
  }

  function renderTimeline(forceReset = false) {
    const el = $('rs-timeline');
    const prevScrollTop = el.scrollTop;
    if (forceReset) el.innerHTML = '';
    const loadingStub = el.querySelector(':scope > .rs-loading-stub');
    if (loadingStub) loadingStub.remove();

    let workingEl = el.querySelector(':scope > .rs-working-row');
    if (workingEl) workingEl.remove();

    let lastUserIdx = -1;
    state.items.forEach((it, idx) => { if (it.type === 'user') lastUserIdx = idx; });

    const commitNode = (idx, key, sig, node) => {
      node.dataset.rsKey = key;
      node.dataset.rsSig = sig;
      const existing = el.children[idx];
      if (existing) existing.replaceWith(node);
      else el.appendChild(node);
    };

    state.items.forEach((item, idx) => {
      const [key, sig] = timelineItemKeyAndSig(item, idx, lastUserIdx);
      const existing = el.children[idx];
      if (existing && existing.dataset.rsKey === key) {
        if (existing.dataset.rsSig === sig) return;
        if (item.type === 'agent' && existing.classList.contains('rs-agent-msg')) {
          patchAgentNode(existing, item, idx);
          existing.dataset.rsSig = sig;
          return;
        }
      }
      if (item.type === 'user') {
        const div = document.createElement('div');
        div.className = 'rs-user-msg';
        div.innerHTML = `<span class="rs-user-chev">${lucideSvg('chevronRight', 15)}</span><span>${escapeHtml(item.body)}</span>`;
        commitNode(idx, key, sig, div);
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
          commitNode(idx, key, sig, div);
          return;
        }
        const d = document.createElement('details');
        d.className = 'rs-tool-card';
        const detailKey = `tool:${item.toolCallId || idx}`;
        const normStatus = String(item.status || 'in_progress').toLowerCase();
        const effectiveDone = normStatus === 'completed' || Boolean(qAnswered);
        const isFailed = normStatus === 'failed' || normStatus === 'error';
        const isCancelled = normStatus === 'cancelled' || normStatus === 'canceled';
        const icon = effectiveDone
          ? `<span style="color:#4ade80">${lucideSvg('checkCircle', 14)}</span>`
          : (isFailed
            ? `<span style="color:#f87171">${lucideSvg('x', 14)}</span>`
            : (isCancelled
              ? `<span class="rs-muted">${lucideSvg('x', 14)}</span>`
              : `<span style="color:var(--rs-accent)">${lucideSvg('chevronRight', 14)}</span>`));
        const statusPill = isCancelled
          ? '<span class="rs-mono rs-muted" style="font-size:0.7rem;">Cancelled</span>'
          : (isFailed ? '<span class="rs-mono" style="font-size:0.7rem;color:#f87171;">Failed</span>' : '');
        const mediaTarget = resolveToolMediaTarget(item.title, item.kind, item.detail, state.cwd);
        if (mediaTarget) {
          const badgeHtml = `<span class="rs-mono" style="font-size:0.72rem;color:var(--rs-accent);">${escapeHtml(mediaTarget.badgeLabel)}</span>`;
          d.innerHTML = `<summary style="display:flex;align-items:center;gap:0.4rem;" title="${escapeHtml(item.title)}">${icon}<span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(`File ${mediaTarget.fileName}`)}</span>${statusPill}${badgeHtml}</summary><div class="rs-tool-media-slot" style="padding:0.45rem 0.65rem;font-size:0.82rem;"><span class="rs-muted">Expand to load preview…</span></div>`;
          let loaded = false;
          d.addEventListener('toggle', () => {
            if (d.open) state.expandedDetails.add(detailKey);
            else state.expandedDetails.delete(detailKey);
            if (!d.open || loaded) return;
            loaded = true;
            const slot = d.querySelector('.rs-tool-media-slot');
            if (slot) loadToolMediaPreview(slot, mediaTarget, item.detail || '');
          });
          if (state.expandedDetails.has(detailKey)) d.open = true;
        } else if (qList) {
          const badgeHtml = `<span class="rs-mono" style="font-size:0.72rem;color:#4ade80;">Answered</span>`;
          const summaryTitle = qList[0].question || item.title;
          const bodyHtml = `<div style="padding:0.45rem 0.65rem;font-size:0.82rem;">${qList.map((q) => `<div><strong>${escapeHtml(q.question)}</strong></div>${(q.options || []).map((o) => `<div class="rs-muted">• ${escapeHtml(o.label)}</div>`).join('')}`).join('')}</div>`;
          d.innerHTML = `<summary style="display:flex;align-items:center;gap:0.4rem;">${icon}<span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(summaryTitle)}</span>${badgeHtml}</summary>${bodyHtml}`;
          d.open = state.expandedDetails.has(detailKey);
          d.addEventListener('toggle', () => {
            if (d.open) state.expandedDetails.add(detailKey);
            else state.expandedDetails.delete(detailKey);
          });
        } else {
          const { badgeHtml, bodyHtml } = renderWellKnownOrDetail(item.title, item.detail, item.rawObj);
          d.innerHTML = `<summary style="display:flex;align-items:center;gap:0.4rem;">${icon}<span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(item.title)}</span>${statusPill}${badgeHtml}</summary>${bodyHtml}`;
          d.open = state.expandedDetails.has(detailKey);
          d.addEventListener('toggle', () => {
            if (d.open) state.expandedDetails.add(detailKey);
            else state.expandedDetails.delete(detailKey);
          });
        }
        commitNode(idx, key, sig, d);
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
        commitNode(idx, key, sig, div);
      } else {
        const div = document.createElement('div');
        div.className = 'rs-agent-msg';
        patchAgentNode(div, item, idx);
        commitNode(idx, key, sig, div);
      }
    });
    while (el.children.length > state.items.length) {
      el.lastElementChild.remove();
    }
    if (state.isGenerating && state.activityLabel) {
      if (!workingEl) {
        workingEl = document.createElement('div');
        workingEl.className = 'rs-working-row';
      }
      const nextHtml = `<span class="rs-working-spinner" aria-hidden="true"></span><span>${escapeHtml(state.activityLabel)}</span>`;
      if (workingEl.innerHTML !== nextHtml) workingEl.innerHTML = nextHtml;
      el.appendChild(workingEl);
    }
    if (state.isPinnedToBottom) {
      el.scrollTop = el.scrollHeight;
    } else {
      el.scrollTop = prevScrollTop;
    }
    updateJumpLatestBtn();
  }

  function setLiveActivity(label) {
    const nextLabel = label ? String(label) : null;
    const nextGen = Boolean(nextLabel);
    const changed = state.isGenerating !== nextGen || state.activityLabel !== nextLabel;
    state.isGenerating = nextGen;
    state.activityLabel = nextLabel;
    const stopBtn = $('rs-stop-btn');
    const pill = $('rs-activity-pill');
    const bar = $('rs-live-progress');
    if (stopBtn) stopBtn.hidden = !nextGen;
    if (bar) bar.hidden = !nextGen;
    if (pill) {
      pill.hidden = !nextGen;
      if (nextLabel) {
        pill.innerHTML = `<span class="rs-live-dot" aria-hidden="true"></span><span>${escapeHtml(nextLabel)}</span>`;
      } else {
        pill.textContent = '';
      }
    }
    if (changed && !state.isReplaying) scheduleRenderTimeline();
  }

  const RECENT_SESSION_LIMIT = 5;

  function normalizeSession(raw) {
    if (!raw || typeof raw !== 'object') return null;
    const sessionId = raw.sessionId || raw.id;
    if (!sessionId) return null;
    return { ...raw, sessionId };
  }

  function upsertLocalSession(sessionId, patch = {}, bumpRecency = false) {
    if (!sessionId) return;
    if (bumpRecency) {
      state.recentOrder.set(sessionId, Date.now());
    }
    const idx = state.sessions.findIndex((s) => s.sessionId === sessionId);
    if (idx >= 0) {
      const existing = state.sessions[idx];
      state.sessions[idx] = {
        ...existing,
        ...patch,
        sessionId,
        title: patch.title !== undefined ? patch.title : existing.title,
        cwd: patch.cwd !== undefined ? patch.cwd : existing.cwd,
      };
    } else {
      state.sessions.unshift({
        sessionId,
        title: patch.title || null,
        cwd: patch.cwd || state.cwd || null,
      });
    }
    renderSessions();
  }

  function sessionRecencyScore(s) {
    const localTs = state.recentOrder.get(s.sessionId) || 0;
    if (localTs) return localTs;
    const m = state.meta[s.sessionId] || {};
    const rawTs = s.updatedAt || s.updated_at || s.createdAt || s.created_at || (m.updated_at ? m.updated_at * 1000 : 0);
    if (typeof rawTs === 'number' && Number.isFinite(rawTs)) return rawTs > 1e12 ? rawTs : rawTs * 1000;
    if (typeof rawTs === 'string' && rawTs) {
      const parsed = Date.parse(rawTs);
      if (!Number.isNaN(parsed)) return parsed;
    }
    return 0;
  }

  function respondPermission(item, opt, answers) {
    if (!state.ws || state.ws.readyState !== WebSocket.OPEN) return;
    const outcome = opt ? { outcome: 'selected', optionId: opt.optionId } : { outcome: 'cancelled' };
    const result = answers && Object.keys(answers).length ? { outcome, answers } : { outcome };
    state.ws.send(JSON.stringify({ jsonrpc: '2.0', id: item.requestId, result }));
    item.resolved = answers && Object.keys(answers).length
      ? Object.values(answers).join(' · ')
      : (opt ? opt.name : 'Denied');
    if (opt || (answers && Object.keys(answers).length)) setLiveActivity('Working…');
    renderTimeline();
  }

  function setSessionFilter(filterName) {
    state.filter = filterName;
    $('rs-filter-chips').querySelectorAll('.rs-chip').forEach((c) => {
      c.classList.toggle('active', c.dataset.filter === filterName);
    });
    renderSessions();
  }

  let sessionListDelegated = false;
  function ensureSessionListDelegation(list) {
    if (sessionListDelegated || !list) return;
    sessionListDelegated = true;
    list.addEventListener('click', async (ev) => {
      const moreBtn = ev.target.closest('.rs-session-more-btn');
      if (moreBtn) {
        setSessionFilter('all');
        return;
      }
      const row = ev.target.closest('.rs-session-row[data-session-id]');
      if (!row) return;
      const sid = row.dataset.sessionId;
      if (!sid) return;
      const pinBtn = ev.target.closest('button[data-action="pin"]');
      if (pinBtn) {
        ev.stopPropagation();
        const m = state.meta[sid] || {};
        await updateMeta(sid, { pinned: !m.pinned });
        return;
      }
      const archBtn = ev.target.closest('button[data-action="archive"]');
      if (archBtn) {
        ev.stopPropagation();
        const m = state.meta[sid] || {};
        await updateMeta(sid, { archived: !m.archived });
        return;
      }
      const target = state.sessions.find((x) => x.sessionId === sid) || { sessionId: sid };
      shell.classList.remove('show-mobile-sidebar');
      selectSession(target);
    });
  }

  function renderSessions() {
    const list = $('rs-session-list');
    ensureSessionListDelegation(list);
    const q = state.searchQuery.trim().toLowerCase();
    const matched = state.sessions.filter((s) => {
      const m = state.meta[s.sessionId] || {};
      if (q) {
        return (s.title || '').toLowerCase().includes(q)
          || (s.cwd || '').toLowerCase().includes(q)
          || (s.sessionId || '').toLowerCase().includes(q)
          || Boolean(state.searchSnippets[s.sessionId]);
      }
      if (state.filter === 'recent') return !m.archived;
      if (state.filter === 'pinned') return Boolean(m.pinned) && !m.archived;
      if (state.filter === 'archived') return Boolean(m.archived);
      return true;
    }).map((s, idx) => ({ s, idx })).sort((a, b) => {
      const pinDiff = Number(Boolean((state.meta[b.s.sessionId] || {}).pinned)) - Number(Boolean((state.meta[a.s.sessionId] || {}).pinned));
      if (pinDiff !== 0) return pinDiff;
      const recDiff = sessionRecencyScore(b.s) - sessionRecencyScore(a.s);
      if (recDiff !== 0) return recDiff;
      return a.idx - b.idx;
    }).map((x) => x.s);

    const isCappedRecent = !q && state.filter === 'recent' && matched.length > RECENT_SESSION_LIMIT;
    const visible = isCappedRecent ? matched.slice(0, RECENT_SESSION_LIMIT) : matched;
    if (isCappedRecent && state.sessionId && !visible.some((s) => s.sessionId === state.sessionId)) {
      const current = matched.find((s) => s.sessionId === state.sessionId);
      if (current) visible.push(current);
    }

    if (!visible.length) {
      const emptyMsg = q
        ? 'No sessions match.'
        : (state.filter === 'archived'
          ? 'No archived sessions.'
          : (state.filter === 'pinned' ? 'No pinned sessions.' : 'No recent sessions yet.'));
      const html = `<div class="rs-muted" style="padding:0.5rem">${emptyMsg}</div>`;
      if (list.innerHTML !== html) list.innerHTML = html;
      return;
    }

    // Index existing session rows by sessionId so live badge updates patch in-place
    // without tearing down DOM nodes mid-click.
    const existingRows = new Map();
    list.querySelectorAll(':scope > .rs-session-row[data-session-id]').forEach((el) => {
      existingRows.set(el.dataset.sessionId, el);
    });
    let moreBtn = list.querySelector(':scope > .rs-session-more-btn');
    // Remove any non-row placeholder (e.g. "Connecting…")
    Array.from(list.children).forEach((ch) => {
      if (!ch.classList.contains('rs-session-row') && !ch.classList.contains('rs-session-more-btn')) {
        ch.remove();
      }
    });

    const desiredIds = new Set(visible.map((s) => s.sessionId));
    existingRows.forEach((el, sid) => {
      if (!desiredIds.has(sid)) {
        el.remove();
        existingRows.delete(sid);
      }
    });

    let cursor = list.firstElementChild;
    for (const s of visible) {
      const m = state.meta[s.sessionId] || {};
      let row = existingRows.get(s.sessionId);
      if (!row) {
        row = document.createElement('div');
        row.className = 'rs-session-row';
        row.dataset.sessionId = s.sessionId;
        row.innerHTML = `<div class="rs-session-meta"><div class="rs-session-title"></div><div class="rs-session-live" hidden></div><div class="rs-session-snippet" hidden></div></div><div class="rs-row-actions"><button type="button" class="rs-mini-icon-btn" data-action="pin"></button><button type="button" class="rs-mini-icon-btn" data-action="archive"></button></div>`;
      }
      row.classList.toggle('active', s.sessionId === state.sessionId);

      const title = s.title || (m.title && m.title.trim()) || (s.sessionId === state.sessionId ? 'New session' : s.sessionId.slice(0, 12));
      const pinPrefix = m.pinned ? `<span style="color:var(--rs-accent);margin-right:0.25rem">${lucideSvg('pin', 12)}</span>` : '';
      const titleHtml = `${pinPrefix}${escapeHtml(title)}`;
      const titleEl = row.querySelector('.rs-session-title');
      if (titleEl && titleEl.innerHTML !== titleHtml) titleEl.innerHTML = titleHtml;

      const activeTurn = state.activeTurns.get(s.sessionId);
      const liveEl = row.querySelector('.rs-session-live');
      if (liveEl) {
        if (activeTurn) {
          const liveHtml = `<span class="rs-live-dot" aria-hidden="true"></span><span>${escapeHtml(activeTurn.label || 'Working…')}</span>`;
          if (liveEl.innerHTML !== liveHtml) liveEl.innerHTML = liveHtml;
          liveEl.hidden = false;
        } else {
          if (!liveEl.hidden) liveEl.hidden = true;
        }
      }

      const snippet = state.searchSnippets[s.sessionId] || '';
      const snipEl = row.querySelector('.rs-session-snippet');
      if (snipEl) {
        if (snippet) {
          if (snipEl.textContent !== snippet) snipEl.textContent = snippet;
          snipEl.hidden = false;
        } else {
          if (!snipEl.hidden) snipEl.hidden = true;
        }
      }

      const pinBtn = row.querySelector('button[data-action="pin"]');
      if (pinBtn) {
        pinBtn.classList.toggle('active', Boolean(m.pinned));
        const pinTitle = m.pinned ? 'Unpin session' : 'Pin session';
        if (pinBtn.title !== pinTitle) {
          pinBtn.title = pinTitle;
          pinBtn.innerHTML = lucideSvg('pin', 14);
        } else if (!pinBtn.innerHTML) {
          pinBtn.innerHTML = lucideSvg('pin', 14);
        }
      }
      const archBtn = row.querySelector('button[data-action="archive"]');
      if (archBtn) {
        const archTitle = m.archived ? 'Restore session' : 'Archive session';
        if (archBtn.title !== archTitle || !archBtn.innerHTML) {
          archBtn.title = archTitle;
          archBtn.innerHTML = lucideSvg(m.archived ? 'archiveRestore' : 'archive', 14);
        }
      }

      if (row !== cursor) {
        list.insertBefore(row, cursor);
      } else {
        cursor = cursor.nextElementSibling;
      }
    }

    if (isCappedRecent) {
      if (!moreBtn) {
        moreBtn = document.createElement('button');
        moreBtn.type = 'button';
        moreBtn.className = 'rs-session-more-btn';
      }
      const label = `Show all (${matched.length})…`;
      if (moreBtn.textContent !== label) moreBtn.textContent = label;
      if (moreBtn !== list.lastElementChild) list.appendChild(moreBtn);
    } else if (moreBtn) {
      moreBtn.remove();
    }
  }

  async function updateMeta(sessionId, patch) {
    const res = await apiPost('/api/meta', { session_id: sessionId, ...patch });
    state.meta[sessionId] = res;
    renderSessions();
  }

  function renderConfigOptions() {
    const wrap = $('rs-config-chips');
    const valid = (state.configOptions || []).filter((o) => o && o.options && o.options.length);
    const existing = new Map();
    wrap.querySelectorAll(':scope > select[data-config-id]').forEach((el) => {
      existing.set(el.dataset.configId, el);
    });
    const desiredIds = new Set(valid.map((o) => String(o.id)));
    existing.forEach((el, id) => {
      if (!desiredIds.has(id)) {
        el.remove();
        existing.delete(id);
      }
    });
    let cursor = wrap.firstElementChild;
    for (const opt of valid) {
      const id = String(opt.id);
      let sel = existing.get(id);
      if (!sel) {
        sel = document.createElement('select');
        sel.dataset.configId = id;
        sel.onchange = async () => {
          if (!state.sessionId) return;
          const r = await rpcCall('session/set_config_option', { sessionId: state.sessionId, configId: id, value: sel.value });
          if (r && r.configOptions) { state.configOptions = r.configOptions; renderConfigOptions(); }
        };
      }
      sel.title = opt.name;
      const optSig = opt.options.map((ch) => `${ch.value}:${opt.name}:${ch.name}`).join('|');
      if (sel.dataset.optSig !== optSig && document.activeElement !== sel) {
        sel.dataset.optSig = optSig;
        sel.innerHTML = '';
        for (const ch of opt.options) {
          const o = document.createElement('option');
          o.value = ch.value;
          o.textContent = `${opt.name}: ${ch.name}`;
          sel.appendChild(o);
        }
      }
      if (document.activeElement !== sel && opt.currentValue !== undefined && sel.value !== String(opt.currentValue)) {
        sel.value = String(opt.currentValue);
      }
      if (sel !== cursor) {
        wrap.insertBefore(sel, cursor);
      } else {
        cursor = cursor.nextElementSibling;
      }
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
    switchInspectorTab('history');
    const panels = ensureInspectorPanels();
    if (panels && panels.history) {
      panels.history.innerHTML = '<div class="rs-muted">Loading git history…</div>';
      state.inspectorPanelSigs.history = '';
    }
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

  function inspectorDataSignatureFor(tab) {
    if (tab === 'changes') {
      const g = state.gitStatus;
      return `changes:${state.cwd}:${g ? `${g.is_repo}:${g.branch}:${(g.files || []).map((f) => `${f.path}:${f.status}:${f.added}:${f.removed}`).join('|')}` : 'null'}`;
    }
    if (tab === 'files') {
      const g = state.gitStatus;
      return `files:${state.cwd}:${state.wsFiles.length}:${state.wsFiles[0] || ''}:${state.wsFiles[state.wsFiles.length - 1] || ''}:${g && g.files ? g.files.map((f) => `${f.path}:${f.status}`).join('|') : ''}`;
    }
    if (tab === 'history') {
      const h = state.gitHistory;
      return `history:${state.cwd}:${state.historyPath || ''}:${h && h.commits ? h.commits.map((c) => c.hash).join(',') : 'null'}`;
    }
    const st = state.hostStats;
    return `host:${st ? JSON.stringify(st) : 'null'}`;
  }

  function ensureInspectorPanels() {
    const body = $('rs-inspector-body');
    if (!body) return {};
    const panels = {};
    for (const tab of ['changes', 'files', 'history', 'host']) {
      let p = body.querySelector(`:scope > .rs-inspector-panel[data-panel="${tab}"]`);
      if (!p) {
        if (tab === 'changes' && !body.querySelector(':scope > .rs-inspector-panel')) {
          body.innerHTML = '';
        }
        p = document.createElement('div');
        p.className = 'rs-inspector-panel';
        p.dataset.panel = tab;
        p.hidden = tab !== state.inspectorTab;
        body.appendChild(p);
      }
      panels[tab] = p;
    }
    return panels;
  }

  function switchInspectorTab(nextTab) {
    const bodyEl = $('rs-inspector-body');
    if (bodyEl) state.inspectorScroll[state.inspectorTab] = bodyEl.scrollTop;
    state.inspectorTab = nextTab;
    $('rs-inspector-tabs').querySelectorAll('.rs-chip').forEach((c) => {
      c.classList.toggle('active', c.dataset.tab === nextTab);
    });
    const panels = ensureInspectorPanels();
    for (const [tab, panel] of Object.entries(panels)) {
      panel.hidden = tab !== nextTab;
    }
    const sig = inspectorDataSignatureFor(nextTab);
    if (state.inspectorPanelSigs[nextTab] !== sig) {
      renderInspectorPanel(nextTab, panels[nextTab]);
    }
    if (bodyEl) bodyEl.scrollTop = state.inspectorScroll[nextTab] || 0;
  }

  function formatDisplayCwd(path) {
    const raw = (path || '').trim();
    if (!raw) return '';
    return raw.replace(/^\/(?:var\/)?home\/[^/]+(?=\/|$)/, '~').replace(/^\/Users\/[^/]+(?=\/|$)/, '~');
  }

  function updateTopbarCwd() {
    const btn = $('rs-topbar-cwd');
    const txt = $('rs-topbar-cwd-text');
    const sep = $('rs-topbar-cwd-sep');
    const wsCwd = $('rs-ws-cwd');
    const raw = (state.cwd || '').trim();
    if (wsCwd) { wsCwd.textContent = raw; wsCwd.title = raw; }
    if (!btn || !txt) return;
    const display = formatDisplayCwd(raw);
    btn.hidden = !display;
    if (sep) sep.hidden = !display;
    txt.textContent = display;
    btn.title = raw ? `Workspace: ${raw} (click to toggle Workspace panel)` : '';
  }

  async function refreshInspector() {
    updateTopbarCwd();
    const cwdParam = encodeURIComponent(state.cwd);
    const histPath = state.historyPath ? `&path=${encodeURIComponent(state.historyPath)}` : '';
    try {
      const [git, files, host, hist] = await Promise.all([
        apiGet(`/workspace/git?cwd=${cwdParam}`).catch(() => null),
        apiGet(`/workspace/files?cwd=${cwdParam}`).catch(() => ({ files: [] })),
        apiGet(`/host/stats?cwd=${cwdParam}`).catch(() => null),
        apiGet(`/workspace/history?cwd=${cwdParam}${histPath}`).catch(() => null),
      ]);
      if (state.wsFilesCwd !== state.cwd) {
        state.wsFilesCwd = state.cwd;
        state.wsExpandedDirs = new Set();
      }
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
      const panels = ensureInspectorPanels();
      const activeTab = state.inspectorTab;
      const activePanel = panels[activeTab];
      const nextSig = inspectorDataSignatureFor(activeTab);
      const typingInFiles = activeTab === 'files'
        && activePanel
        && document.activeElement
        && activePanel.contains(document.activeElement)
        && document.activeElement.tagName === 'INPUT';
      if (nextSig !== state.inspectorPanelSigs[activeTab] && !typingInFiles) {
        renderInspectorPanel(activeTab, activePanel);
      }
    } catch (_) {}
  }

  function renderInspectorBody() {
    const panels = ensureInspectorPanels();
    for (const [tab, panel] of Object.entries(panels)) {
      panel.hidden = tab !== state.inspectorTab;
    }
    renderInspectorPanel(state.inspectorTab, panels[state.inspectorTab]);
  }

  function renderInspectorPanel(tab, body) {
    if (!body) return;
    state.inspectorPanelSigs[tab] = inspectorDataSignatureFor(tab);
    body.innerHTML = '';
    if (tab === 'changes') {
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
    } else if (tab === 'files') {
      const toolbar = document.createElement('div');
      toolbar.className = 'rs-files-toolbar';
      const searchInp = document.createElement('input');
      searchInp.type = 'search';
      searchInp.placeholder = 'Filter workspace files…';
      searchInp.value = state.wsFileQuery || '';
      const toggleAllBtn = document.createElement('button');
      toggleAllBtn.type = 'button';
      toggleAllBtn.className = 'rs-mini-icon-btn';
      toolbar.append(searchInp, toggleAllBtn);

      const listWrap = document.createElement('div');
      listWrap.className = 'rs-tree-wrap';

      const buildFileTree = (paths) => {
        const root = { name: '', path: '', dirs: new Map(), files: [] };
        for (const rawPath of paths) {
          const norm = String(rawPath || '').replace(/\\/g, '/').replace(/^\/+/, '');
          if (!norm) continue;
          const parts = norm.split('/').filter(Boolean);
          if (!parts.length) continue;
          let node = root;
          for (let i = 0; i < parts.length - 1; i++) {
            const seg = parts[i];
            const dirPath = node.path ? `${node.path}/${seg}` : seg;
            let child = node.dirs.get(seg);
            if (!child) {
              child = { name: seg, path: dirPath, dirs: new Map(), files: [] };
              node.dirs.set(seg, child);
            }
            node = child;
          }
          node.files.push({ name: parts[parts.length - 1], path: norm });
        }
        const finalize = (dirNode, isRoot) => {
          const sortedDirs = [...dirNode.dirs.values()]
            .sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()))
            .map((d) => finalize(d, false));
          const sortedFiles = dirNode.files
            .slice()
            .sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()));
          let out = {
            name: dirNode.name,
            path: dirNode.path,
            dirs: sortedDirs,
            files: sortedFiles,
            fileCount: sortedFiles.length + sortedDirs.reduce((acc, d) => acc + d.fileCount, 0),
          };
          if (!isRoot && out.files.length === 0 && out.dirs.length === 1) {
            const only = out.dirs[0];
            out = {
              name: `${out.name}/${only.name}`,
              path: only.path,
              dirs: only.dirs,
              files: only.files,
              fileCount: only.fileCount,
            };
          }
          return out;
        };
        return finalize(root, true);
      };

      const collectDirPaths = (node, out = []) => {
        for (const d of node.dirs) {
          out.push(d.path);
          collectDirPaths(d, out);
        }
        return out;
      };

      const gitMap = new Map();
      const dirtyDirs = new Set();
      if (state.gitStatus && Array.isArray(state.gitStatus.files)) {
        for (const gf of state.gitStatus.files) {
          const norm = String(gf.path || '').replace(/\\/g, '/');
          if (!norm) continue;
          gitMap.set(norm, (gf.status || 'M').trim());
          const parts = norm.split('/');
          let acc = '';
          for (let i = 0; i < parts.length - 1; i++) {
            acc = acc ? `${acc}/${parts[i]}` : parts[i];
            dirtyDirs.add(acc);
          }
        }
      }

      const gitBadgeClass = (st) => {
        if (!st) return 'mod';
        if (st.includes('D')) return 'del';
        if (st.includes('A') || st.includes('?')) return 'add';
        return 'mod';
      };

      let currentFiles = [];
      const renderTree = (files) => {
        currentFiles = files;
        listWrap.innerHTML = '';
        if (!files.length) {
          toggleAllBtn.hidden = true;
          listWrap.innerHTML = '<div class="rs-muted">No matching files.</div>';
          return;
        }
        const tree = buildFileTree(files);
        const allDirs = collectDirPaths(tree);
        const isSearching = Boolean((state.wsFileQuery || '').trim());
        const anyExpanded = allDirs.some((p) => state.wsExpandedDirs.has(p));
        toggleAllBtn.hidden = allDirs.length === 0 || isSearching;
        toggleAllBtn.title = anyExpanded ? 'Collapse all folders' : 'Expand all folders';
        toggleAllBtn.setAttribute('aria-label', toggleAllBtn.title);
        toggleAllBtn.innerHTML = lucideSvg(anyExpanded ? 'chevronsDownUp' : 'chevronsUpDown', 14);
        toggleAllBtn.onclick = () => {
          if (anyExpanded) state.wsExpandedDirs.clear();
          else for (const p of allDirs) state.wsExpandedDirs.add(p);
          renderTree(currentFiles);
        };

        const makeGuides = (depth) => {
          if (depth <= 0) return '';
          let html = '<span class="rs-tree-guides" aria-hidden="true">';
          for (let i = 0; i < depth; i++) html += '<span class="rs-tree-guide"></span>';
          html += '</span>';
          return html;
        };

        const appendNode = (dirNode, depth) => {
          for (const d of dirNode.dirs) {
            const expanded = isSearching || state.wsExpandedDirs.has(d.path);
            const row = document.createElement('div');
            row.className = 'rs-tree-row rs-tree-dir';
            row.title = d.path;
            const dirtyDot = dirtyDirs.has(d.path) ? '<span class="rs-tree-git-dot" title="Contains modified files"></span>' : '';
            row.innerHTML = `${makeGuides(depth)}<span class="rs-tree-chev">${lucideSvg(expanded ? 'chevronDown' : 'chevronRight', 13)}</span><span class="rs-tree-icon">${lucideSvg(expanded ? 'folderOpen' : 'folder', 14)}</span><span class="rs-tree-label">${escapeHtml(d.name)}</span>${dirtyDot}<span class="rs-tree-count">${d.fileCount}</span>`;
            row.onclick = () => {
              if (state.wsExpandedDirs.has(d.path)) state.wsExpandedDirs.delete(d.path);
              else state.wsExpandedDirs.add(d.path);
              renderTree(currentFiles);
            };
            listWrap.appendChild(row);
            if (expanded) appendNode(d, depth + 1);
          }
          for (const f of dirNode.files) {
            const row = document.createElement('div');
            row.className = 'rs-tree-row rs-tree-file';
            row.title = f.path;
            const st = gitMap.get(f.path);
            const badge = st ? `<span class="rs-tree-git-badge ${gitBadgeClass(st)}">${escapeHtml(st)}</span>` : '';
            row.innerHTML = `${makeGuides(depth)}<span class="rs-tree-chev"></span><span class="rs-tree-icon">${lucideSvg('file', 13)}</span><span class="rs-tree-label">${escapeHtml(f.name)}</span>${badge}`;
            row.onclick = () => previewFile(f.path);
            listWrap.appendChild(row);
          }
        };

        appendNode(tree, 0);
      };

      let fileSearchTimer = null;
      searchInp.oninput = (ev) => {
        state.wsFileQuery = ev.target.value;
        const q = state.wsFileQuery.trim().toLowerCase();
        renderTree(q ? state.wsFiles.filter((f) => f.toLowerCase().includes(q)) : state.wsFiles);
        clearTimeout(fileSearchTimer);
        fileSearchTimer = setTimeout(async () => {
          try {
            const res = await apiGet(`/workspace/files?cwd=${encodeURIComponent(state.cwd)}${q ? `&q=${encodeURIComponent(state.wsFileQuery.trim())}` : ''}`);
            if (res && Array.isArray(res.files)) renderTree(res.files);
          } catch {}
        }, 160);
      };
      body.append(toolbar, listWrap);
      const q0 = (state.wsFileQuery || '').trim().toLowerCase();
      renderTree(q0 ? state.wsFiles.filter((f) => f.toLowerCase().includes(q0)) : state.wsFiles);
    } else if (tab === 'history') {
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

  function persistedEventToTimelineItem(ev) {
    if (!ev || !ev.kind) return null;
    if (ev.kind === 'user') {
      return { type: 'user', body: ev.body || '' };
    }
    if (ev.kind === 'agent') {
      return { type: 'agent', thought: ev.thought || '', body: ev.body || '' };
    }
    if (ev.kind === 'tool') {
      let rawObj = null;
      if (ev.raw_json) {
        try { rawObj = JSON.parse(ev.raw_json); } catch {}
      }
      if (isChecklistToolTitle(ev.title) && extractPlanStepsFromObj(rawObj)) {
        return null;
      }
      return {
        type: 'tool',
        toolCallId: ev.tool_call_id || ev.item_key,
        title: ev.title || 'Tool call',
        kind: ev.tool_kind || '',
        status: ev.status || 'completed',
        detail: ev.body || '',
        rawObj,
      };
    }
    return null;
  }

  function isTerminalToolStatus(st) {
    const low = String(st || '').toLowerCase();
    return low === 'completed' || low === 'failed' || low === 'error' || low === 'cancelled' || low === 'canceled';
  }

  function itemMatchKey(item) {
    if (!item) return '';
    if (item.type === 'tool' && item.toolCallId) return `tool:${item.toolCallId}`;
    if (item.type === 'user') return `user:${String(item.body || '').trim().slice(0, 160)}`;
    if (item.type === 'agent') {
      const b = String(item.body || '').trim().slice(0, 160);
      const t = String(item.thought || '').trim().slice(0, 80);
      return `agent:${b || t}`;
    }
    return '';
  }

  function mergeTailItems(base, extra) {
    if (!Array.isArray(extra) || !extra.length) return base;
    if (!base.length) return extra.map((it) => ({ ...it }));
    const merged = base.slice();
    const extraToolsById = new Map();
    for (const p of extra) {
      if (p.type === 'tool' && p.toolCallId) extraToolsById.set(p.toolCallId, p);
    }
    for (const item of merged) {
      if (item.type === 'tool' && item.toolCallId && extraToolsById.has(item.toolCallId)) {
        const p = extraToolsById.get(item.toolCallId);
        if (!isTerminalToolStatus(item.status) && isTerminalToolStatus(p.status)) {
          item.status = p.status;
        }
        if ((!item.detail || (p.detail && p.detail.length > item.detail.length)) && p.detail) item.detail = p.detail;
        if (!item.rawObj && p.rawObj) item.rawObj = p.rawObj;
      }
    }
    const mergedKeys = new Set(merged.map(itemMatchKey).filter(Boolean));
    let anchorIdx = -1;
    for (let i = extra.length - 1; i >= 0; i -= 1) {
      const k = itemMatchKey(extra[i]);
      if (k && mergedKeys.has(k)) {
        anchorIdx = i;
        break;
      }
    }
    if (anchorIdx >= 0 && anchorIdx < extra.length - 1) {
      const tail = extra.slice(anchorIdx + 1);
      for (const p of tail) {
        const k = itemMatchKey(p);
        if (k && mergedKeys.has(k)) continue;
        merged.push({ ...p });
        if (k) mergedKeys.add(k);
      }
    } else if (anchorIdx === -1 && extra.length > merged.length) {
      for (const p of extra.slice(merged.length)) {
        const k = itemMatchKey(p);
        if (k && mergedKeys.has(k)) continue;
        merged.push({ ...p });
        if (k) mergedKeys.add(k);
      }
    }
    return merged;
  }

  function reconcileSessionHistory(replayedItems, persistedHistory, cachedItems = []) {
    const persistedRaw = (persistedHistory && Array.isArray(persistedHistory.items)) ? persistedHistory.items : [];
    const persistedItems = persistedRaw.map(persistedEventToTimelineItem).filter(Boolean);
    const hasActiveTurn = Boolean(persistedHistory && persistedHistory.active_turn);

    let merged;
    if (replayedItems.length) {
      merged = replayedItems.slice();
      merged = mergeTailItems(merged, persistedItems);
      merged = mergeTailItems(merged, cachedItems);
    } else if (cachedItems.length) {
      merged = cachedItems.map((it) => ({ ...it }));
      merged = mergeTailItems(merged, persistedItems);
    } else {
      merged = persistedItems;
    }

    if (!hasActiveTurn) {
      for (const item of merged) {
        if (item.type === 'tool' && !isTerminalToolStatus(item.status)) {
          item.status = 'cancelled';
        }
      }
    }
    return merged;
  }

  async function selectSession(rawSession, persist = true) {
    const s = (typeof rawSession === 'string')
      ? { sessionId: rawSession, cwd: state.cwd, title: null }
      : normalizeSession(rawSession);
    if (!s || !s.sessionId) return;
    saveCurrentDraft();
    saveSessionCache();
    ttsStop();
    if (pttState.active) stopPtt(true);
    const seq = ++state.loadSeq;
    state.sessionId = s.sessionId;
    if (s.cwd) state.cwd = s.cwd;
    updateTopbarCwd();
    if (persist) {
      persistClientState({ active_agent_id: state.activeAgentId, active_session_id: s.sessionId, active_cwd: state.cwd });
    }
    upsertLocalSession(s.sessionId, { cwd: s.cwd || state.cwd, title: s.title || undefined }, false);
    const cached = state.sessionCache.get(s.sessionId) || null;
    const cachedItemsSnapshot = cached ? cached.items.map((it) => ({ ...it })) : [];
    const knownActiveTurn = state.activeTurns.get(s.sessionId) || null;
    state.replayBuffer = [];
    state.replayPlanSteps = null;
    state.replayConfigOptions = null;
    state.planVisibleOverride = null;
    state.expandedDetails.clear();
    state.unseenUpdates = 0;
    restoreDraft(s.sessionId);
    state.isReplaying = true;
    setLiveActivity(knownActiveTurn ? (knownActiveTurn.label || 'Working…') : null);
    $('rs-session-title').textContent = s.title || s.sessionId.slice(0, 12);
    renderSessions();

    const tl = $('rs-timeline');
    if (cached) {
      state.items = cached.items.map((it) => ({ ...it }));
      state.planSteps = cached.planSteps.map((st) => ({ ...st }));
      state.isPinnedToBottom = cached.isPinnedToBottom;
      if (cached.configOptions && cached.configOptions.length) {
        state.configOptions = cached.configOptions.slice();
        renderConfigOptions();
      }
      renderPlanBar();
      renderTimeline(false);
      if (tl) {
        tl.classList.remove('is-loading');
        if (!cached.isPinnedToBottom) tl.scrollTop = cached.scrollTop;
      }
    } else {
      state.isPinnedToBottom = true;
      if (tl) {
        if (!state.items.length) {
          tl.innerHTML = '<div class="rs-muted rs-loading-stub" style="padding:1rem;">Loading session…</div>';
        } else {
          tl.classList.add('is-loading');
        }
      }
      const bar = $('rs-live-progress');
      if (bar) bar.hidden = false;
    }

    const historyPromise = apiGet(`/api/sessions/${encodeURIComponent(s.sessionId)}/history`).catch(() => null);
    let loadRes = null;
    if (!knownActiveTurn) {
      try {
        loadRes = await rpcCall('session/load', { sessionId: s.sessionId, cwd: state.cwd, mcpServers: DEFAULT_MCP });
      } catch (_) {
        // If the ACP agent cannot replay this session, fall back cleanly to persisted SQLite history.
      }
    } else {
      loadRes = { _redstartActiveTurn: true };
    }
    if (seq !== state.loadSeq) return;
    const persisted = await historyPromise;
    if (seq !== state.loadSeq) return;

    const replayed = state.replayBuffer || [];
    const replayedPlan = state.replayPlanSteps;
    const replayedCfg = state.replayConfigOptions;
    state.replayBuffer = null;
    state.replayPlanSteps = null;
    state.replayConfigOptions = null;
    state.isReplaying = false;

    const shortCircuited = Boolean(loadRes && loadRes._redstartActiveTurn);
    if (loadRes && !shortCircuited) {
      const nextCfg = extractConfigOptions(loadRes);
      if (nextCfg.length) {
        state.configOptions = nextCfg;
        renderConfigOptions();
      }
    } else if (replayedCfg && replayedCfg.length) {
      state.configOptions = replayedCfg;
      renderConfigOptions();
    }
    const activeTurn = (persisted && persisted.active_turn) || state.activeTurns.get(s.sessionId) || null;
    const reconciledPersisted = activeTurn && persisted && !persisted.active_turn
      ? { ...persisted, active_turn: activeTurn }
      : persisted;
    state.items = reconcileSessionHistory(replayed, reconciledPersisted, cachedItemsSnapshot);
    if (replayedPlan && replayedPlan.length) {
      state.planSteps = replayedPlan;
    } else if (persisted && persisted.plan_json) {
      try {
        const parsedPlan = extractPlanStepsFromObj(JSON.parse(persisted.plan_json));
        state.planSteps = parsedPlan || (cached ? cached.planSteps : []);
      } catch {
        state.planSteps = cached ? cached.planSteps : [];
      }
    } else if (!cached) {
      state.planSteps = [];
    }
    if (tl) tl.classList.remove('is-loading');
    if (activeTurn) {
      setSessionActiveTurn(s.sessionId, activeTurn.label || 'Working…', state.activeAgentId);
      setLiveActivity(activeTurn.label || 'Working…');
    } else {
      const bar = $('rs-live-progress');
      if (bar && !state.isGenerating) bar.hidden = true;
      syncActiveTurns();
    }
    renderPlanBar();
    renderTimeline(false);
    saveSessionCache();
    refreshInspector();
  }

  async function startNewSession(targetCwd) {
    saveCurrentDraft();
    const nextCwd = (typeof targetCwd === 'string' && targetCwd.trim()) ? targetCwd.trim() : state.cwd;
    state.cwd = nextCwd;
    updateTopbarCwd();
    setLiveActivity(null);
    const res = await rpcCall('session/new', { cwd: state.cwd, mcpServers: DEFAULT_MCP });
    const newId = res.sessionId || res.id;
    state.sessionId = newId;
    state.items = [];
    state.planSteps = [];
    state.planVisibleOverride = null;
    state.expandedDetails.clear();
    state.isPinnedToBottom = true;
    state.unseenUpdates = 0;
    renderPlanBar();
    updateJumpLatestBtn();
    restoreDraft(newId);
    state.configOptions = extractConfigOptions(res);
    renderConfigOptions();
    $('rs-session-title').textContent = 'New session';
    upsertLocalSession(newId, { cwd: state.cwd, title: null }, true);
    persistClientState({ active_agent_id: state.activeAgentId, active_session_id: newId, active_cwd: state.cwd });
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
    const prevById = new Map(state.sessions.map((s) => [s.sessionId, s]));
    const nextList = ((listRes && listRes.sessions) || []).map(normalizeSession).filter(Boolean);
    state.meta = {};
    for (const m of metaRes || []) state.meta[m.session_id] = m;
    // Preserve newly created active session if the ACP agent hasn't persisted it to session/list yet.
    if (state.sessionId && !nextList.some((s) => s.sessionId === state.sessionId)) {
      const prev = prevById.get(state.sessionId);
      const m = state.meta[state.sessionId] || {};
      nextList.unshift({
        sessionId: state.sessionId,
        title: (prev && prev.title) || m.title || null,
        cwd: (prev && prev.cwd) || m.cwd || state.cwd || null,
      });
    }
    state.sessions = nextList;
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
      } else if (msg.result && msg.result.stopReason) {
        const stoppedSid = msg.result.sessionId || state.sessionId;
        if (stoppedSid) clearSessionActiveTurn(stoppedSid);
        if (!stoppedSid || stoppedSid === state.sessionId) {
          ttsFlush();
          setLiveActivity(null);
        }
        syncActiveTurns();
        refreshSessions();
        refreshInspector();
      }
      return;
    }
    if (msg.method === 'redstart/phone_action' && msg.params) {
      const action = msg.params.action;
      if (action === 'notify') {
        const title = msg.params.title || 'Redstart';
        const body = msg.params.body || '';
        notifyBrowserAttention(title, body);
        refreshSessions();
        const dlg = $('rs-schedules-dialog');
        if (dlg && dlg.open) refreshSchedules();
      } else if (action === 'refresh_sessions') {
        refreshSessions();
      } else if (action === 'refresh_schedules') {
        const dlg = $('rs-schedules-dialog');
        if (dlg && dlg.open) refreshSchedules();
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
      setLiveActivity('Waiting for input…');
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
      if (kind === 'session_info_update' && u.title) {
        if (!state.sessionId || sid === state.sessionId) {
          $('rs-session-title').textContent = u.title;
        }
        if (!state.isReplaying) {
          upsertLocalSession(sid, { title: u.title }, false);
        } else {
          const found = state.sessions.find((s) => s.sessionId === sid);
          if (found) found.title = u.title;
        }
        return;
      }
      const isBackground = Boolean(state.sessionId && sid && sid !== state.sessionId);
      if (isBackground) {
        const bgCache = state.sessionCache.get(sid) || null;
        if (kind === 'agent_message_chunk' && u.content && u.content.text) {
          setSessionActiveTurn(sid, 'Responding…', state.activeAgentId);
          if (bgCache) {
            const last = bgCache.items[bgCache.items.length - 1];
            if (last && last.type === 'agent') last.body += u.content.text;
            else bgCache.items.push({ type: 'agent', thought: '', body: u.content.text });
          }
        } else if (kind === 'agent_thought_chunk' && u.content && u.content.text) {
          setSessionActiveTurn(sid, 'Thinking…', state.activeAgentId);
          if (bgCache) {
            const last = bgCache.items[bgCache.items.length - 1];
            if (last && last.type === 'agent') last.thought += u.content.text;
            else bgCache.items.push({ type: 'agent', thought: u.content.text, body: '' });
          }
        } else if (kind === 'plan' && Array.isArray(u.entries) && bgCache) {
          const parsedPlan = extractPlanStepsFromObj({ entries: u.entries });
          if (parsedPlan) bgCache.planSteps = parsedPlan;
        } else if (kind === 'tool_call' || kind === 'tool_call_update') {
          const st = (u.status || 'in_progress').toLowerCase();
          const label = (st === 'completed' || st === 'failed' || st === 'error')
            ? 'Working…'
            : `Running ${u.title ? String(u.title).slice(0, 32) : 'tool'}…`;
          setSessionActiveTurn(sid, label, state.activeAgentId);
          const rawObj = (u.rawInput && typeof u.rawInput === 'object') ? u.rawInput : ((u.rawOutput && typeof u.rawOutput === 'object') ? u.rawOutput : null);
          const planFromTool = extractPlanStepsFromObj(rawObj);
          if (planFromTool && bgCache) {
            bgCache.planSteps = planFromTool;
            if (isChecklistToolTitle(u.title)) return;
          }
          if (bgCache) {
            const detail = formatToolOutput(u.content ?? u.rawOutput ?? u.rawInput);
            const existing = bgCache.items.find((i) => i.type === 'tool' && i.toolCallId === u.toolCallId);
            if (existing) {
              if (u.title) existing.title = u.title;
              if (u.kind) existing.kind = u.kind;
              if (u.status) existing.status = u.status;
              if (detail) existing.detail = detail;
              if (rawObj) existing.rawObj = rawObj;
            } else {
              bgCache.items.push({ type: 'tool', toolCallId: u.toolCallId, title: u.title || 'Tool call', kind: u.kind || '', status: u.status || 'in_progress', detail, rawObj });
            }
          }
        }
        return;
      }
      const targetItems = (state.isReplaying && Array.isArray(state.replayBuffer)) ? state.replayBuffer : state.items;
      if (kind === 'user_message_chunk' && u.content && u.content.text) {
        const last = targetItems[targetItems.length - 1];
        if (last && last.type === 'user') last.body += u.content.text;
        else { targetItems.push({ type: 'user', body: u.content.text }); noteUnseenUpdate(); }
        scheduleRenderTimeline();
      } else if (kind === 'agent_message_chunk' && u.content && u.content.text) {
        if (!state.isReplaying) {
          setLiveActivity('Responding…');
          if (state.sessionId) setSessionActiveTurn(state.sessionId, 'Responding…', state.activeAgentId);
          ttsFeedDelta(u.content.text);
        }
        const last = targetItems[targetItems.length - 1];
        if (last && last.type === 'agent') last.body += u.content.text;
        else { targetItems.push({ type: 'agent', thought: '', body: u.content.text }); noteUnseenUpdate(); }
        scheduleRenderTimeline();
      } else if (kind === 'agent_thought_chunk' && u.content && u.content.text) {
        if (!state.isReplaying) {
          setLiveActivity('Thinking…');
          if (state.sessionId) setSessionActiveTurn(state.sessionId, 'Thinking…', state.activeAgentId);
        }
        const last = targetItems[targetItems.length - 1];
        if (last && last.type === 'agent') last.thought += u.content.text;
        else { targetItems.push({ type: 'agent', thought: u.content.text, body: '' }); noteUnseenUpdate(); }
        scheduleRenderTimeline();
      } else if (kind === 'plan' && Array.isArray(u.entries)) {
        const parsedPlan = extractPlanStepsFromObj({ entries: u.entries });
        if (parsedPlan) {
          if (state.isReplaying) state.replayPlanSteps = parsedPlan;
          else applyPlanSteps(parsedPlan);
        }
      } else if (kind === 'tool_call' || kind === 'tool_call_update') {
        const detail = formatToolOutput(u.content ?? u.rawOutput ?? u.rawInput);
        const rawObj = (u.rawInput && typeof u.rawInput === 'object') ? u.rawInput : ((u.rawOutput && typeof u.rawOutput === 'object') ? u.rawOutput : null);
        const planFromTool = extractPlanStepsFromObj(rawObj);
        if (planFromTool) {
          if (state.isReplaying) state.replayPlanSteps = planFromTool;
          else applyPlanSteps(planFromTool);
          if (isChecklistToolTitle(u.title)) {
            if (!state.isReplaying) setLiveActivity('Working…');
            return;
          }
        }
        if (!state.isReplaying) {
          const st = (u.status || 'in_progress').toLowerCase();
          const label = (st === 'completed' || st === 'failed' || st === 'error')
            ? 'Working…'
            : `Running ${u.title ? String(u.title).slice(0, 32) : 'tool'}…`;
          setLiveActivity(label);
          if (state.sessionId) setSessionActiveTurn(state.sessionId, label, state.activeAgentId);
        }
        const existing = targetItems.find((i) => i.type === 'tool' && i.toolCallId === u.toolCallId);
        if (existing) {
          if (u.title) existing.title = u.title;
          if (u.kind) existing.kind = u.kind;
          if (u.status) existing.status = u.status;
          if (detail) existing.detail = detail;
          if (rawObj) existing.rawObj = rawObj;
        } else {
          targetItems.push({ type: 'tool', toolCallId: u.toolCallId, title: u.title || 'Tool call', kind: u.kind || '', status: u.status || 'in_progress', detail, rawObj });
          noteUnseenUpdate();
        }
        scheduleRenderTimeline();
      } else if (kind === 'config_option_update' && u.configOptions) {
        if (state.isReplaying) {
          state.replayConfigOptions = u.configOptions;
        } else {
          state.configOptions = u.configOptions;
          renderConfigOptions();
        }
      } else if (kind === 'available_commands_update' && Array.isArray(u.availableCommands)) {
        state.slashCommands = u.availableCommands.map((c) => ({
          name: String(c.name || '').startsWith('/') ? String(c.name) : `/${c.name || ''}`,
          description: c.description || '',
        })).filter((c) => c.name.length > 1);
        renderSlashPopup();
      }
    }
  }

  let slashSelectedIdx = 0;
  let slashMatches = [];

  function acceptSlashMatch(idx) {
    const cmd = slashMatches[idx];
    if (!cmd) return false;
    $('rs-prompt-input').value = `${cmd.name} `;
    $('rs-prompt-input').focus();
    renderSlashPopup();
    return true;
  }

  function renderSlashPopup() {
    const popup = $('rs-slash-popup');
    const val = $('rs-prompt-input').value || '';
    if (!val.startsWith('/') || val.includes(' ') || val.includes('\n') || !state.slashCommands.length) {
      slashMatches = [];
      slashSelectedIdx = 0;
      popup.hidden = true;
      popup.innerHTML = '';
      return;
    }
    const q = val.trim().toLowerCase();
    const qBare = q.slice(1);
    const prefix = state.slashCommands.filter((c) => c.name.toLowerCase().startsWith(q));
    const substr = qBare
      ? state.slashCommands.filter((c) => {
          const low = c.name.toLowerCase();
          return !low.startsWith(q) && low.includes(qBare);
        })
      : [];
    const matches = prefix.concat(substr).slice(0, 8);
    slashMatches = matches;
    if (!matches.length) {
      slashSelectedIdx = 0;
      popup.hidden = true;
      popup.innerHTML = '';
      return;
    }
    if (slashSelectedIdx >= matches.length) slashSelectedIdx = 0;
    popup.hidden = false;
    popup.innerHTML = '';
    matches.forEach((cmd, idx) => {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'rs-slash-item' + (idx === slashSelectedIdx ? ' active' : '');
      btn.innerHTML = `<span class="rs-mono" style="color:var(--rs-accent);font-weight:600;">${escapeHtml(cmd.name)}</span><span class="rs-muted" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(cmd.description)}</span>`;
      btn.onclick = () => acceptSlashMatch(idx);
      popup.appendChild(btn);
    });
  }

  function rejectPendingRpcs(reason) {
    for (const [, pending] of state.pendingRpc.entries()) {
      pending.reject(new Error(reason));
    }
    state.pendingRpc.clear();
  }

  function canonicalAgentBrand(agentId) {
    const raw = String(agentId || '').trim().toLowerCase();
    if (!raw) return 'agy';
    if (raw.includes('qwen')) return 'qwen';
    if (raw.includes('claude')) return 'claude';
    if (raw.includes('codex')) return 'codex';
    if (raw.includes('gemini')) return 'gemini';
    if (raw.includes('opencode')) return 'opencode';
    if (raw.includes('goose')) return 'goose';
    return 'agy';
  }

  function applyAgentAccentTheme(agentId) {
    document.documentElement.setAttribute('data-agent', canonicalAgentBrand(agentId));
  }

  async function connectAgent(agentId) {
    saveCurrentDraft();
    saveSessionCache();
    rejectPendingRpcs('Connection switched');
    if (state.ws) { try { state.ws.close(); } catch {} }
    state.activeAgentId = agentId;
    applyAgentAccentTheme(agentId);
    state.sessionId = null;
    state.sessions = [];
    state.items = [];
    state.planSteps = [];
    state.planVisibleOverride = null;
    state.expandedDetails.clear();
    state.isPinnedToBottom = true;
    state.unseenUpdates = 0;
    renderPlanBar();
    updateJumpLatestBtn();
    restoreDraft(null);
    state.configOptions = [];
    state.isReplaying = false;
    setLiveActivity(null);
    renderConfigOptions();
    renderSessions();
    renderTimeline();
    syncActiveTurns();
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
      setLiveActivity(null);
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
        await Promise.all([refreshSessions(), syncActiveTurns()]);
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
      updateTopbarCwd();
      state.agents = cat.agents || [];
      const initialAgent = (saved && saved.active_agent_id && state.agents.some((a) => a.id === saved.active_agent_id))
        ? saved.active_agent_id
        : (cat.default || null);
      const wrap = $('rs-agent-chips');
      wrap.innerHTML = '';
      for (const a of state.agents) {
        const b = document.createElement('button');
        b.type = 'button';
        b.dataset.agentId = a.id;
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
      updateAgentChipActivity();
      connectAgent(initialAgent);
    } catch {
      connectAgent(null);
    }
    refreshInspector();
  }

  async function ensureSessionConnectedForSend() {
    $('rs-continue-banner').hidden = true;
    if (state.ws && state.ws.readyState === WebSocket.OPEN && state.sessionId) {
      persistClientState({ active_agent_id: state.activeAgentId, active_session_id: state.sessionId, active_cwd: state.cwd });
      return true;
    }
    const targetAgent = state.activeAgentId;
    const targetSessionId = state.sessionId;
    const targetCwd = state.cwd;
    const savedText = ($('rs-prompt-input') && $('rs-prompt-input').value) || '';
    const savedImages = state.pendingImages.slice();
    const savedFiles = state.pendingFiles.slice();
    return new Promise((resolve) => {
      rejectPendingRpcs('Reconnecting');
      if (state.ws) { try { state.ws.close(); } catch {} }
      const ws = new WebSocket(wsUrlForAgent(targetAgent));
      state.ws = ws;
      ws.onmessage = (ev) => {
        if (state.ws !== ws) return;
        handleWsMessage(ev.data);
      };
      ws.onclose = () => {
        if (state.ws !== ws) return;
        rejectPendingRpcs('Disconnected');
        setLiveActivity(null);
        $('rs-conn-status').textContent = 'Paused';
        $('rs-continue-msg').textContent = 'Redstart is paused or active on another device.';
        $('rs-continue-banner').hidden = false;
      };
      ws.onerror = () => resolve(false);
      ws.onopen = async () => {
        if (state.ws !== ws) { resolve(false); return; }
        $('rs-continue-banner').hidden = true;
        try {
          const init = await rpcCall('initialize', { protocolVersion: 1, clientCapabilities: { terminal: true }, clientInfo: { name: 'redstart-web', version: '0.1.0' } });
          if (state.ws !== ws) { resolve(false); return; }
          const info = init.agentInfo || {};
          $('rs-conn-status').textContent = `${info.name || 'ACP'} ${info.version || ''}`.trim();
          await refreshSessions();
          if (state.ws !== ws) { resolve(false); return; }
          const preferred = (targetSessionId && state.sessions.find((s) => s.sessionId === targetSessionId))
            || state.sessions.find((s) => !(state.meta[s.sessionId] || {}).archived);
          if (preferred) {
            await selectSession(preferred, true);
          } else {
            await startNewSession(targetCwd);
          }
          if ($('rs-prompt-input')) $('rs-prompt-input').value = savedText;
          state.pendingImages = savedImages;
          state.pendingFiles = savedFiles;
          renderPendingAttachments();
          resolve(Boolean(state.sessionId));
        } catch {
          resolve(false);
        }
      };
    });
  }

  $('rs-composer-form').onsubmit = async (e) => {
    e.preventDefault();
    const input = $('rs-prompt-input');
    const text = input.value.trim();
    if (!text && !state.pendingImages.length && !state.pendingFiles.length) return;
    const ready = await ensureSessionConnectedForSend();
    if (!ready || !state.sessionId) return;
    if (state.isGenerating && state.ws) {
      state.ws.send(JSON.stringify({ jsonrpc: '2.0', method: 'session/cancel', params: { sessionId: state.sessionId } }));
    }
    const blocks = state.pendingImages.map((img) => ({ type: 'image', mimeType: img.mimeType, data: img.data }));
    const fileLabels = [];
    const uploadedNotes = [];
    for (const f of state.pendingFiles) {
      if (f.uploading || f.error) continue;
      fileLabels.push(f.name);
      if (f.kind === 'audio') {
        blocks.push({ type: 'audio', mimeType: f.mimeType, data: f.data });
      } else if (f.kind === 'uploaded' && f.serverPath) {
        uploadedNotes.push(`[Attached file: ${f.serverPath} (${f.mimeType || 'application/octet-stream'})]`);
      } else {
        blocks.push({
          type: 'resource',
          resource: {
            uri: `attachment://${encodeURIComponent(f.name)}`,
            mimeType: f.mimeType || 'text/plain',
            text: f.text || '',
          },
        });
      }
    }
    const combinedText = [text, ...uploadedNotes].filter(Boolean).join('\n');
    if (combinedText) blocks.push({ type: 'text', text: combinedText });
    const displayFallback = fileLabels.length
      ? `[Attached ${fileLabels.join(', ')}]`
      : (state.pendingImages.length === 1 ? '[Image attached]' : `[${state.pendingImages.length} images attached]`);
    const displayText = text
      ? (fileLabels.length ? `${text}\n[Attached: ${fileLabels.join(', ')}]` : text)
      : displayFallback;
    const pendingImagesSnapshot = state.pendingImages.slice();
    const pendingFilesSnapshot = state.pendingFiles.slice();
    const optimisticUserItem = { type: 'user', body: displayText };
    state.items.push(optimisticUserItem);
    input.value = '';
    state.pendingImages = [];
    state.pendingFiles = [];
    state.drafts.delete(state.sessionId);
    state.isPinnedToBottom = true;
    state.unseenUpdates = 0;
    updateJumpLatestBtn();
    renderPendingAttachments();
    const isTransientPromptBusyError = (rawMsg) => {
      const low = String(rawMsg || '').toLowerCase();
      return low.includes('being cancelled')
        || low.includes('being canceled')
        || low.includes('wait for it to finish')
        || low.includes('already running')
        || low.includes('prompt in progress')
        || low.includes('session is busy');
    };
    const promptSessionId = state.sessionId;
    const rawUserText = text;
    const savedPendingImages = pendingImagesSnapshot;
    const savedPendingFiles = pendingFilesSnapshot;
    upsertLocalSession(promptSessionId, { cwd: state.cwd }, true);
    state.localPromptSessions.add(promptSessionId);
    setSessionActiveTurn(promptSessionId, 'Thinking…', state.activeAgentId);
    setLiveActivity('Thinking…');
    renderTimeline();
    saveSessionCache();
    let switchedAway = false;
    const retryDelaysMs = [350, 500, 750, 1000, 1300, 1600, 2000, 2500];
    try {
      if ('Notification' in window && Notification.permission === 'default') {
        Notification.requestPermission().catch(() => {});
      }
      let attempt = 0;
      while (true) {
        try {
          await rpcCall('session/prompt', { sessionId: promptSessionId, prompt: blocks });
          break;
        } catch (err) {
          const msg = String((err && err.message) || '');
          if (isTransientPromptBusyError(msg) && attempt < retryDelaysMs.length && state.ws && state.ws.readyState === WebSocket.OPEN) {
            const waitMs = retryDelaysMs[attempt++];
            setSessionActiveTurn(promptSessionId, 'Waiting for previous turn…', state.activeAgentId);
            if (state.sessionId === promptSessionId) setLiveActivity('Waiting for previous turn…');
            await new Promise((resolve) => setTimeout(resolve, waitMs));
            if (!state.ws || state.ws.readyState !== WebSocket.OPEN) {
              throw new Error('Connection switched');
            }
            setSessionActiveTurn(promptSessionId, 'Thinking…', state.activeAgentId);
            if (state.sessionId === promptSessionId) setLiveActivity('Thinking…');
            continue;
          }
          throw err;
        }
      }
      notifyBrowserAttention('Redstart · Waiting for response', 'Agent finished its turn.');
    } catch (err) {
      const msg = String((err && err.message) || '');
      if (msg === 'Connection switched' || msg === 'Disconnected') {
        switchedAway = true;
      } else if (isTransientPromptBusyError(msg)) {
        if (state.sessionId === promptSessionId) {
          const optIdx = state.items.lastIndexOf(optimisticUserItem);
          if (optIdx >= 0) {
            state.items.splice(optIdx, 1);
            renderTimeline();
          }
          if (!input.value.trim() && rawUserText) input.value = rawUserText;
          if (!state.pendingImages.length && savedPendingImages.length) state.pendingImages = savedPendingImages;
          if (!state.pendingFiles.length && savedPendingFiles.length) state.pendingFiles = savedPendingFiles;
          renderPendingAttachments();
          const pill = $('rs-activity-pill');
          if (pill) {
            pill.textContent = 'Previous turn is still wrapping up — try sending again in a moment.';
            pill.hidden = false;
            setTimeout(() => { if (!state.isGenerating) pill.hidden = true; }, 4500);
          }
        }
      } else if (state.sessionId === promptSessionId) {
        state.items.push({ type: 'agent', thought: '', body: `Error: ${msg}` });
        renderTimeline();
      }
    } finally {
      state.localPromptSessions.delete(promptSessionId);
      if (!switchedAway) {
        clearSessionActiveTurn(promptSessionId);
      } else {
        syncActiveTurns();
      }
      if (state.sessionId === promptSessionId) {
        ttsFlush();
        if (!switchedAway) setLiveActivity(null);
      }
      refreshSessions();
      refreshInspector();
    }
  };

  function formatScheduleTime(unixSec) {
    if (!unixSec) return '—';
    try { return new Date(unixSec * 1000).toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }); }
    catch { return String(unixSec); }
  }

  function resetScheduleForm() {
    $('rs-sched-id').value = '';
    $('rs-sched-form-title').textContent = 'New Scheduled Task';
    $('rs-sched-name').value = '';
    $('rs-sched-cron').value = '0 8 * * 1-5';
    $('rs-sched-cwd').value = state.cwd || shell.dataset.defaultCwd || '';
    $('rs-sched-prompt').value = '';
    $('rs-sched-reuse').checked = false;
    $('rs-sched-error').hidden = true;
    const sel = $('rs-sched-agent');
    sel.innerHTML = '<option value="">Default agent</option>';
    for (const a of state.agents || []) {
      const opt = document.createElement('option');
      opt.value = a.id;
      opt.textContent = a.label || a.id;
      sel.appendChild(opt);
    }
    if (state.agentId) sel.value = state.agentId;
  }

  async function refreshSchedules() {
    const listEl = $('rs-schedules-list');
    listEl.innerHTML = '<div class="rs-muted">Loading schedules…</div>';
    try {
      const items = await apiGet('/api/schedules');
      listEl.innerHTML = '';
      if (!items || !items.length) {
        listEl.innerHTML = '<div class="rs-muted">No scheduled tasks yet. Create one below or ask an agent to schedule a task for you.</div>';
        return;
      }
      for (const task of items) {
        const card = document.createElement('div');
        card.style.cssText = 'border:1px solid var(--rs-border);border-radius:10px;padding:0.65rem 0.75rem;display:flex;flex-direction:column;gap:0.4rem;background:var(--rs-bg);';
        const statusColor = task.last_status === 'ok' ? '#4ade80' : (task.last_status === 'error' ? '#f87171' : (task.last_status === 'running' ? 'var(--rs-accent)' : 'var(--rs-muted)'));
        const statusBadge = task.last_status ? `<span class="rs-mono" style="font-size:0.72rem;color:${statusColor};">${escapeHtml(task.last_status)}</span>` : '';
        card.innerHTML = `
          <div style="display:flex;align-items:center;justify-content:space-between;gap:0.5rem;">
            <div style="display:flex;align-items:center;gap:0.45rem;min-width:0;">
              <input type="checkbox" class="rs-sched-toggle" ${task.enabled ? 'checked' : ''} style="margin:0;" title="Enable / pause schedule" />
              <strong style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(task.name)}</strong>
              <span class="rs-branch-pill rs-mono">${escapeHtml(task.cron_expr)}</span>
              ${statusBadge}
            </div>
            <div style="display:flex;gap:0.3rem;flex-shrink:0;">
              <button type="button" class="outline secondary rs-sm-btn rs-sched-run">Run now</button>
              ${task.last_session_id ? '<button type="button" class="outline secondary rs-sm-btn rs-sched-open">Open run</button>' : ''}
              <button type="button" class="outline secondary rs-sm-btn rs-sched-edit">Edit</button>
              <button type="button" class="outline secondary rs-sm-btn rs-sched-del" style="color:#f87171;">Delete</button>
            </div>
          </div>
          <div class="rs-muted" style="font-size:0.8rem;white-space:pre-wrap;">${escapeHtml(task.prompt.slice(0, 200))}${task.prompt.length > 200 ? '…' : ''}</div>
          <div class="rs-muted rs-mono" style="font-size:0.74rem;display:flex;gap:0.75rem;flex-wrap:wrap;">
            <span>Next: ${escapeHtml(task.enabled ? formatScheduleTime(task.next_run_at) : 'Paused')}</span>
            <span>Last: ${escapeHtml(formatScheduleTime(task.last_run_at))}</span>
            <span>${escapeHtml(task.agent_id || 'default')} · ${escapeHtml(task.cwd)}</span>
          </div>
          ${task.last_error ? `<div style="color:#f87171;font-size:0.76rem;">Error: ${escapeHtml(task.last_error)}</div>` : (task.last_preview ? `<div class="rs-muted" style="font-size:0.76rem;">Last reply: ${escapeHtml(task.last_preview.slice(0, 140))}</div>` : '')}
        `;
        card.querySelector('.rs-sched-toggle').onchange = async (ev) => {
          try {
            await apiPost('/api/schedules', {
              id: task.id, name: task.name, prompt: task.prompt, cron_expr: task.cron_expr,
              agent_id: task.agent_id, cwd: task.cwd, reuse_session: task.reuse_session, enabled: ev.target.checked,
            });
            refreshSchedules();
          } catch {}
        };
        card.querySelector('.rs-sched-run').onclick = async () => {
          try {
            await apiPost(`/api/schedules/${encodeURIComponent(task.id)}/run`, {});
            refreshSchedules();
          } catch (err) {
            $('rs-sched-error').textContent = err.message;
            $('rs-sched-error').hidden = false;
          }
        };
        const openBtn = card.querySelector('.rs-sched-open');
        if (openBtn) {
          openBtn.onclick = () => {
            $('rs-schedules-dialog').close();
            selectSession({ sessionId: task.last_session_id, cwd: task.cwd, title: task.name });
          };
        }
        card.querySelector('.rs-sched-edit').onclick = () => {
          resetScheduleForm();
          $('rs-sched-id').value = task.id;
          $('rs-sched-form-title').textContent = `Edit: ${task.name}`;
          $('rs-sched-name').value = task.name;
          $('rs-sched-cron').value = task.cron_expr;
          $('rs-sched-cwd').value = task.cwd;
          $('rs-sched-prompt').value = task.prompt;
          $('rs-sched-reuse').checked = Boolean(task.reuse_session);
          $('rs-sched-agent').value = task.agent_id || '';
          $('rs-sched-name').focus();
        };
        card.querySelector('.rs-sched-del').onclick = async () => {
          try {
            const res = await fetch(`${basePrefix}/api/schedules/${encodeURIComponent(task.id)}`, {
              method: 'DELETE',
              headers: authHeaders(),
            });
            if (res.ok) refreshSchedules();
          } catch {}
        };
        listEl.appendChild(card);
      }
    } catch (err) {
      listEl.innerHTML = `<div style="color:#f87171;">Failed loading schedules: ${escapeHtml(err.message)}</div>`;
    }
  }

  const openSchedulesDialog = () => {
    shell.classList.remove('show-mobile-sidebar');
    resetScheduleForm();
    $('rs-schedules-dialog').showModal();
    refreshSchedules();
  };
  if ($('rs-side-schedules-btn')) $('rs-side-schedules-btn').onclick = openSchedulesDialog;
  $('rs-schedules-close').onclick = () => $('rs-schedules-dialog').close();
  $('rs-sched-reset-btn').onclick = resetScheduleForm;
  $('rs-sched-presets').querySelectorAll('button[data-cron]').forEach((btn) => {
    btn.onclick = () => { $('rs-sched-cron').value = btn.dataset.cron; };
  });
  $('rs-schedule-form').onsubmit = async (e) => {
    e.preventDefault();
    const errEl = $('rs-sched-error');
    errEl.hidden = true;
    try {
      const payload = {
        id: $('rs-sched-id').value.trim() || null,
        name: $('rs-sched-name').value.trim(),
        cron_expr: $('rs-sched-cron').value.trim(),
        agent_id: $('rs-sched-agent').value || null,
        cwd: $('rs-sched-cwd').value.trim() || state.cwd || shell.dataset.defaultCwd,
        prompt: $('rs-sched-prompt').value.trim(),
        reuse_session: $('rs-sched-reuse').checked,
        enabled: true,
      };
      const res = await fetch(`${basePrefix}/api/schedules`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', ...authHeaders() },
        body: JSON.stringify(payload),
      });
      if (!res.ok) {
        const msg = await res.text();
        throw new Error(msg || `HTTP ${res.status}`);
      }
      resetScheduleForm();
      refreshSchedules();
    } catch (err) {
      errEl.textContent = err.message;
      errEl.hidden = false;
    }
  };

  const promptInputEl = $('rs-prompt-input');

  // --- Voice (Web Speech TTS + Push-to-Talk) & Composer Preferences ---
  const SpeechRecognitionCtor = window.SpeechRecognition || window.webkitSpeechRecognition || null;
  const hasSpeechSynthesis = ('speechSynthesis' in window) && typeof SpeechSynthesisUtterance !== 'undefined';
  const hasMediaRecorder = Boolean(navigator.mediaDevices && navigator.mediaDevices.getUserMedia && typeof MediaRecorder !== 'undefined');

  function readBoolPref(key, fallback) {
    try {
      const v = localStorage.getItem(key);
      if (v === '1' || v === 'true') return true;
      if (v === '0' || v === 'false') return false;
    } catch {}
    return fallback;
  }
  function writePref(key, val) {
    try { localStorage.setItem(key, String(val)); } catch {}
  }

  const prefs = {
    enterToSend: readBoolPref('rs_pref_enter_to_send', true),
    pttAutoSend: readBoolPref('rs_pref_ptt_auto_send', true),
    voiceReplies: readBoolPref('rs_pref_voice_replies', false),
    pttRawAudio: readBoolPref('rs_pref_ptt_raw_audio', !SpeechRecognitionCtor),
    ttsVoice: (() => { try { return localStorage.getItem('rs_pref_tts_voice') || ''; } catch { return ''; } })(),
    ttsRate: (() => {
      try {
        const n = parseFloat(localStorage.getItem('rs_pref_tts_rate') || '1.0');
        return Number.isFinite(n) ? Math.min(1.5, Math.max(0.8, n)) : 1.0;
      } catch { return 1.0; }
    })(),
  };

  const ttsState = { buffer: '', inCodeFence: false, speakingCount: 0, fenceCarry: '' };

  function sanitizeSpeechText(raw) {
    let t = String(raw || '');
    t = t.replace(/!\[[^\]]*\]\([^)]*\)/g, ' ');
    t = t.replace(/\[([^\]]+)\]\([^)]*\)/g, '$1');
    t = t.replace(/https?:\/\/\S+/g, ' ');
    t = t.replace(/`([^`]{1,48})`/g, '$1');
    t = t.replace(/`[^`]+`/g, ' ');
    t = t.replace(/^\s{0,3}(?:#{1,6}\s+|>\s*|[-*+]\s+|\d+\.\s+)/gm, '');
    t = t.replace(/[*_~]+/g, '');
    t = t.replace(/\s+/g, ' ').trim();
    return t;
  }

  function updateTtsSpeakingUi() {
    const stopBtn = $('rs-pref-tts-stop');
    if (stopBtn) stopBtn.hidden = ttsState.speakingCount <= 0;
    if (ttsState.speakingCount > 0 && !state.isGenerating && !pttState.active) {
      const pill = $('rs-activity-pill');
      if (pill) {
        pill.innerHTML = '<span class="rs-activity-dot"></span>Speaking…';
        pill.hidden = false;
      }
    } else if (!state.isGenerating && !pttState.active) {
      const pill = $('rs-activity-pill');
      if (pill && pill.textContent === 'Speaking…') pill.hidden = true;
    }
  }

  function ttsSpeakChunk(rawSentence) {
    if (!hasSpeechSynthesis || !prefs.voiceReplies) return;
    const clean = sanitizeSpeechText(rawSentence);
    if (!clean || !/[A-Za-z0-9]/.test(clean)) return;
    try {
      const utt = new SpeechSynthesisUtterance(clean);
      utt.rate = prefs.ttsRate;
      if (prefs.ttsVoice) {
        const match = window.speechSynthesis.getVoices().find((v) => v.voiceURI === prefs.ttsVoice || v.name === prefs.ttsVoice);
        if (match) utt.voice = match;
      }
      utt.onstart = () => { ttsState.speakingCount += 1; updateTtsSpeakingUi(); };
      const done = () => { ttsState.speakingCount = Math.max(0, ttsState.speakingCount - 1); updateTtsSpeakingUi(); };
      utt.onend = done;
      utt.onerror = done;
      window.speechSynthesis.speak(utt);
    } catch {}
  }

  function ttsFeedDelta(delta) {
    if (!hasSpeechSynthesis || !prefs.voiceReplies || !delta) return;
    const combined = ttsState.fenceCarry + String(delta);
    ttsState.fenceCarry = '';
    let i = 0;
    while (i < combined.length) {
      const idx = combined.indexOf('```', i);
      if (idx === -1) {
        let tail = combined.slice(i);
        const m = tail.match(/`{1,2}$/);
        if (m) {
          ttsState.fenceCarry = m[0];
          tail = tail.slice(0, tail.length - m[0].length);
        }
        if (!ttsState.inCodeFence) ttsState.buffer += tail;
        break;
      }
      if (!ttsState.inCodeFence) {
        ttsState.buffer += combined.slice(i, idx);
      }
      ttsState.inCodeFence = !ttsState.inCodeFence;
      i = idx + 3;
      if (ttsState.inCodeFence) {
        const nl = combined.indexOf('\n', i);
        if (nl !== -1) i = nl + 1;
      }
    }
    const re = /([\s\S]*?(?:[.!?]+(?:\s+|$)|\n{2,}))/g;
    let lastEnd = 0;
    let match;
    while ((match = re.exec(ttsState.buffer)) !== null) {
      const sentence = match[1];
      if (sentence.trim().length >= 3) {
        ttsSpeakChunk(sentence);
        lastEnd = re.lastIndex;
      }
    }
    if (lastEnd > 0) {
      ttsState.buffer = ttsState.buffer.slice(lastEnd);
    }
  }

  function ttsFlush() {
    if (!hasSpeechSynthesis || !prefs.voiceReplies) {
      ttsState.buffer = '';
      ttsState.fenceCarry = '';
      ttsState.inCodeFence = false;
      return;
    }
    const rem = ttsState.buffer.trim();
    ttsState.buffer = '';
    ttsState.fenceCarry = '';
    ttsState.inCodeFence = false;
    if (rem) ttsSpeakChunk(rem);
  }

  function ttsStop() {
    ttsState.buffer = '';
    ttsState.fenceCarry = '';
    ttsState.inCodeFence = false;
    ttsState.speakingCount = 0;
    if (hasSpeechSynthesis) {
      try { window.speechSynthesis.cancel(); } catch {}
    }
    updateTtsSpeakingUi();
  }

  function populateTtsVoices() {
    const sel = $('rs-pref-tts-voice');
    if (!sel || !hasSpeechSynthesis) return;
    const voices = window.speechSynthesis.getVoices() || [];
    const cur = prefs.ttsVoice;
    sel.innerHTML = '<option value="">System default</option>';
    voices.forEach((v) => {
      const opt = document.createElement('option');
      opt.value = v.voiceURI || v.name;
      opt.textContent = `${v.name} (${v.lang})${v.localService ? '' : ' · cloud'}`;
      sel.appendChild(opt);
    });
    if (cur) sel.value = cur;
  }
  if (hasSpeechSynthesis) {
    populateTtsVoices();
    window.speechSynthesis.onvoiceschanged = populateTtsVoices;
  }

  const pttState = {
    active: false,
    mode: null,
    downAt: 0,
    toggleMode: false,
    recognition: null,
    mediaRecorder: null,
    mediaStream: null,
    audioChunks: [],
    baseText: '',
    finalText: '',
    cancelled: false,
  };

  function setPttVisual(active, label) {
    const btn = $('rs-ptt-btn');
    if (btn) {
      btn.classList.toggle('listening', active);
      btn.innerHTML = lucideSvg(active ? 'square' : 'mic', 19);
      btn.title = active
        ? 'Listening… release or click to finish'
        : `Push-to-Talk (${prefs.pttAutoSend ? 'auto-send' : 'fill composer'}) — hold or click`;
    }
    const pill = $('rs-activity-pill');
    if (active && pill) {
      pill.innerHTML = `<span class="rs-activity-dot"></span>${escapeHtml(label || 'Listening…')}`;
      pill.hidden = false;
    } else if (!active && pill && !state.isGenerating) {
      pill.hidden = true;
    }
  }

  function finalizePttText(spoken) {
    const clean = (spoken || '').trim();
    const combined = pttState.baseText
      ? (clean ? `${pttState.baseText.trimEnd()} ${clean}` : pttState.baseText)
      : clean;
    promptInputEl.value = combined;
    renderSlashPopup();
    if (clean && prefs.pttAutoSend) {
      $('rs-composer-form').requestSubmit();
    } else {
      promptInputEl.focus();
    }
  }

  function startPtt() {
    if (pttState.active) return;
    ttsStop();
    pttState.cancelled = false;
    pttState.baseText = promptInputEl.value;
    pttState.finalText = '';
    const useSpeech = Boolean(SpeechRecognitionCtor) && !prefs.pttRawAudio;

    if (useSpeech) {
      try {
        const rec = new SpeechRecognitionCtor();
        rec.continuous = true;
        rec.interimResults = true;
        rec.lang = navigator.language || 'en-US';
        pttState.active = true;
        pttState.mode = 'speech';
        pttState.recognition = rec;
        setPttVisual(true, 'Listening…');

        rec.onresult = (ev) => {
          let finals = '';
          let interim = '';
          for (let i = 0; i < ev.results.length; i += 1) {
            const res = ev.results[i];
            const text = (res[0] && res[0].transcript) || '';
            if (res.isFinal) finals += text;
            else interim += text;
          }
          pttState.finalText = (finals + interim).trim();
          const preview = pttState.baseText
            ? (pttState.finalText ? `${pttState.baseText.trimEnd()} ${pttState.finalText}` : pttState.baseText)
            : pttState.finalText;
          promptInputEl.value = preview;
        };
        rec.onerror = (ev) => {
          const err = ev && ev.error ? String(ev.error) : 'error';
          if (err !== 'no-speech' && err !== 'aborted') {
            setPttVisual(false);
            const pill = $('rs-activity-pill');
            if (pill) {
              pill.textContent = `Mic error: ${err}`;
              pill.hidden = false;
              setTimeout(() => { if (!state.isGenerating && !pttState.active) pill.hidden = true; }, 3000);
            }
          }
        };
        rec.onend = () => {
          const spoken = pttState.finalText;
          const wasCancelled = pttState.cancelled;
          pttState.active = false;
          pttState.mode = null;
          pttState.recognition = null;
          pttState.toggleMode = false;
          setPttVisual(false);
          if (!wasCancelled) finalizePttText(spoken);
        };
        rec.start();
        return;
      } catch {
        pttState.active = false;
        pttState.mode = null;
        pttState.recognition = null;
      }
    }

    if (!hasMediaRecorder) {
      const pill = $('rs-activity-pill');
      if (pill) {
        pill.textContent = 'Microphone API unavailable in this browser';
        pill.hidden = false;
        setTimeout(() => { if (!state.isGenerating) pill.hidden = true; }, 3200);
      }
      return;
    }

    pttState.active = true;
    pttState.mode = 'media';
    pttState.audioChunks = [];
    setPttVisual(true, 'Recording audio…');
    navigator.mediaDevices.getUserMedia({ audio: true }).then((stream) => {
      if (!pttState.active || pttState.cancelled) {
        stream.getTracks().forEach((t) => t.stop());
        return;
      }
      pttState.mediaStream = stream;
      const preferredMime = ['audio/webm;codecs=opus', 'audio/webm', 'audio/mp4', 'audio/ogg']
        .find((m) => MediaRecorder.isTypeSupported && MediaRecorder.isTypeSupported(m)) || '';
      const recorder = preferredMime ? new MediaRecorder(stream, { mimeType: preferredMime }) : new MediaRecorder(stream);
      pttState.mediaRecorder = recorder;
      recorder.ondataavailable = (ev) => {
        if (ev.data && ev.data.size > 0) pttState.audioChunks.push(ev.data);
      };
      recorder.onstop = () => {
        const chunks = pttState.audioChunks.slice();
        const mime = (recorder.mimeType || preferredMime || 'audio/webm').split(';')[0];
        const wasCancelled = pttState.cancelled;
        if (pttState.mediaStream) {
          pttState.mediaStream.getTracks().forEach((t) => t.stop());
        }
        pttState.active = false;
        pttState.mode = null;
        pttState.mediaRecorder = null;
        pttState.mediaStream = null;
        pttState.audioChunks = [];
        pttState.toggleMode = false;
        setPttVisual(false);
        if (wasCancelled || !chunks.length) return;
        const blob = new Blob(chunks, { type: mime });
        const ext = mime.includes('mp4') ? 'm4a' : (mime.includes('ogg') ? 'ogg' : 'webm');
        const reader = new FileReader();
        reader.onload = () => {
          const b64 = String(reader.result || '').split(',')[1] || '';
          if (!b64) return;
          state.pendingFiles.push({
            kind: 'audio',
            mimeType: mime,
            data: b64,
            name: `voice-note.${ext}`,
            size: blob.size,
          });
          renderPendingAttachments();
          if (prefs.pttAutoSend) $('rs-composer-form').requestSubmit();
        };
        reader.readAsDataURL(blob);
      };
      recorder.start();
    }).catch((err) => {
      pttState.active = false;
      pttState.mode = null;
      setPttVisual(false);
      const pill = $('rs-activity-pill');
      if (pill) {
        pill.textContent = `Mic denied: ${err && err.message ? err.message : 'permission needed'}`;
        pill.hidden = false;
        setTimeout(() => { if (!state.isGenerating) pill.hidden = true; }, 3200);
      }
    });
  }

  function stopPtt(cancel = false) {
    if (!pttState.active) return;
    pttState.cancelled = cancel;
    if (pttState.mode === 'speech' && pttState.recognition) {
      try {
        if (cancel) pttState.recognition.abort();
        else pttState.recognition.stop();
      } catch {}
    } else if (pttState.mode === 'media') {
      if (pttState.mediaRecorder && pttState.mediaRecorder.state !== 'inactive') {
        try { pttState.mediaRecorder.stop(); } catch {}
      } else {
        if (pttState.mediaStream) pttState.mediaStream.getTracks().forEach((t) => t.stop());
        pttState.active = false;
        pttState.mode = null;
        setPttVisual(false);
      }
    }
  }

  function applyPrefsUI() {
    promptInputEl.setAttribute('enterkeyhint', prefs.enterToSend ? 'send' : 'enter');
    promptInputEl.placeholder = prefs.enterToSend
      ? 'Message or /command…'
      : 'Message or /command… (Ctrl/Cmd+Enter to send)';
    const ttsBtn = $('rs-tts-btn');
    if (ttsBtn) {
      ttsBtn.hidden = !hasSpeechSynthesis;
      ttsBtn.classList.toggle('active', prefs.voiceReplies);
      ttsBtn.innerHTML = lucideSvg(prefs.voiceReplies ? 'volume2' : 'volumeX', 18);
      ttsBtn.title = prefs.voiceReplies ? 'Spoken Replies (On — click to turn off)' : 'Spoken Replies (Off — click to enable)';
    }
    const pttBtn = $('rs-ptt-btn');
    if (pttBtn) {
      pttBtn.hidden = !SpeechRecognitionCtor && !hasMediaRecorder;
      if (!pttState.active) {
        pttBtn.title = `Push-to-Talk (${prefs.pttAutoSend ? 'auto-send' : 'fill composer'}) — hold or click`;
      }
    }
    const cbEnter = $('rs-pref-enter-send');
    if (cbEnter) cbEnter.checked = prefs.enterToSend;
    const cbPttAuto = $('rs-pref-ptt-autosend');
    if (cbPttAuto) cbPttAuto.checked = prefs.pttAutoSend;
    const cbVoice = $('rs-pref-voice-replies');
    if (cbVoice) {
      cbVoice.checked = prefs.voiceReplies;
      cbVoice.disabled = !hasSpeechSynthesis;
    }
    const ttsControls = $('rs-pref-tts-controls');
    if (ttsControls) ttsControls.hidden = !hasSpeechSynthesis;
    const rateInput = $('rs-pref-tts-rate');
    if (rateInput) rateInput.value = String(prefs.ttsRate);
    const rateVal = $('rs-pref-tts-rate-val');
    if (rateVal) rateVal.textContent = `${prefs.ttsRate.toFixed(2)}×`;
    const cbRaw = $('rs-pref-ptt-raw');
    if (cbRaw) {
      cbRaw.checked = prefs.pttRawAudio || !SpeechRecognitionCtor;
      cbRaw.disabled = !SpeechRecognitionCtor || !hasMediaRecorder;
    }
    const rawDesc = $('rs-pref-ptt-raw-desc');
    if (rawDesc && !SpeechRecognitionCtor) {
      rawDesc.textContent = 'This browser does not support SpeechRecognition; Push-to-Talk automatically records local audio clips via MediaRecorder.';
    }
  }

  function setVoiceRepliesEnabled(next) {
    prefs.voiceReplies = Boolean(next) && hasSpeechSynthesis;
    writePref('rs_pref_voice_replies', prefs.voiceReplies ? '1' : '0');
    if (!prefs.voiceReplies) {
      ttsStop();
    } else if (hasSpeechSynthesis) {
      try {
        const unlock = new SpeechSynthesisUtterance('');
        unlock.volume = 0;
        window.speechSynthesis.speak(unlock);
      } catch {}
    }
    applyPrefsUI();
  }

  const pttBtnEl = $('rs-ptt-btn');
  if (pttBtnEl) {
    pttBtnEl.addEventListener('pointerdown', (ev) => {
      if (ev.button !== 0) return;
      ev.preventDefault();
      if (pttState.active) {
        stopPtt(false);
        return;
      }
      pttState.downAt = Date.now();
      pttState.toggleMode = false;
      try { pttBtnEl.setPointerCapture(ev.pointerId); } catch {}
      startPtt();
    });
    pttBtnEl.addEventListener('pointerup', (ev) => {
      if (!pttState.active) return;
      const heldMs = Date.now() - pttState.downAt;
      if (heldMs >= 320) {
        stopPtt(false);
      } else {
        pttState.toggleMode = true;
      }
      try { pttBtnEl.releasePointerCapture(ev.pointerId); } catch {}
    });
    pttBtnEl.addEventListener('pointercancel', () => {
      if (pttState.active && !pttState.toggleMode) stopPtt(true);
    });
    pttBtnEl.addEventListener('keydown', (ev) => {
      if (ev.key === 'Enter' || ev.key === ' ') {
        ev.preventDefault();
        if (pttState.active) stopPtt(false);
        else { pttState.toggleMode = true; startPtt(); }
      }
    });
  }

  if ($('rs-tts-btn')) {
    $('rs-tts-btn').onclick = () => setVoiceRepliesEnabled(!prefs.voiceReplies);
  }
  const prefsDialog = $('rs-prefs-dialog');
  const openPrefsDialog = () => {
    shell.classList.remove('show-mobile-sidebar');
    populateTtsVoices();
    applyPrefsUI();
    updateTtsSpeakingUi();
    if (prefsDialog && !prefsDialog.open) prefsDialog.showModal();
  };
  if ($('rs-side-prefs-btn')) $('rs-side-prefs-btn').onclick = openPrefsDialog;
  if ($('rs-prefs-close')) $('rs-prefs-close').onclick = () => prefsDialog.close();
  if ($('rs-prefs-done')) $('rs-prefs-done').onclick = () => prefsDialog.close();
  if (prefsDialog) {
    prefsDialog.addEventListener('click', (ev) => {
      if (ev.target === prefsDialog) prefsDialog.close();
    });
  }
  if ($('rs-pref-enter-send')) {
    $('rs-pref-enter-send').onchange = (ev) => {
      prefs.enterToSend = Boolean(ev.target.checked);
      writePref('rs_pref_enter_to_send', prefs.enterToSend ? '1' : '0');
      applyPrefsUI();
    };
  }
  if ($('rs-pref-ptt-autosend')) {
    $('rs-pref-ptt-autosend').onchange = (ev) => {
      prefs.pttAutoSend = Boolean(ev.target.checked);
      writePref('rs_pref_ptt_auto_send', prefs.pttAutoSend ? '1' : '0');
      applyPrefsUI();
    };
  }
  if ($('rs-pref-voice-replies')) {
    $('rs-pref-voice-replies').onchange = (ev) => setVoiceRepliesEnabled(ev.target.checked);
  }
  if ($('rs-pref-tts-voice')) {
    $('rs-pref-tts-voice').onchange = (ev) => {
      prefs.ttsVoice = ev.target.value || '';
      writePref('rs_pref_tts_voice', prefs.ttsVoice);
    };
  }
  if ($('rs-pref-tts-rate')) {
    $('rs-pref-tts-rate').oninput = (ev) => {
      const val = parseFloat(ev.target.value);
      if (Number.isFinite(val)) {
        prefs.ttsRate = val;
        writePref('rs_pref_tts_rate', String(val));
        const lbl = $('rs-pref-tts-rate-val');
        if (lbl) lbl.textContent = `${val.toFixed(2)}×`;
      }
    };
  }
  if ($('rs-pref-ptt-raw')) {
    $('rs-pref-ptt-raw').onchange = (ev) => {
      prefs.pttRawAudio = Boolean(ev.target.checked);
      writePref('rs_pref_ptt_raw_audio', prefs.pttRawAudio ? '1' : '0');
      applyPrefsUI();
    };
  }
  if ($('rs-pref-tts-stop')) {
    $('rs-pref-tts-stop').onclick = ttsStop;
  }

  let promptShiftHeld = false;
  applyPrefsUI();
  promptInputEl.addEventListener('input', renderSlashPopup);
  promptInputEl.addEventListener('keydown', (e) => {
    if (e.key === 'Shift') promptShiftHeld = true;
    const popup = $('rs-slash-popup');
    if (popup && !popup.hidden && slashMatches.length) {
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        slashSelectedIdx = (slashSelectedIdx + 1) % slashMatches.length;
        renderSlashPopup();
        return;
      }
      if (e.key === 'ArrowUp') {
        e.preventDefault();
        slashSelectedIdx = (slashSelectedIdx - 1 + slashMatches.length) % slashMatches.length;
        renderSlashPopup();
        return;
      }
      if (e.key === 'Tab') {
        e.preventDefault();
        acceptSlashMatch(slashSelectedIdx);
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        popup.hidden = true;
        slashMatches = [];
        return;
      }
    }
    const isEnter = (e.key === 'Enter' || e.keyCode === 13) && !e.isComposing;
    if (isEnter && ((prefs.enterToSend && !e.shiftKey) || (!prefs.enterToSend && (e.ctrlKey || e.metaKey)))) {
      e.preventDefault();
      $('rs-slash-popup').hidden = true;
      $('rs-composer-form').requestSubmit();
    }
  });
  promptInputEl.addEventListener('keyup', (e) => {
    if (e.key === 'Shift') promptShiftHeld = false;
  });
  promptInputEl.addEventListener('blur', () => { promptShiftHeld = false; });
  promptInputEl.addEventListener('beforeinput', (e) => {
    if (prefs.enterToSend && e.inputType === 'insertLineBreak' && !promptShiftHeld && !e.isComposing) {
      e.preventDefault();
      $('rs-slash-popup').hidden = true;
      $('rs-composer-form').requestSubmit();
    }
  });

  $('rs-stop-btn').onclick = () => {
    ttsStop();
    if (pttState.active) stopPtt(true);
    if (state.ws && state.sessionId) {
      state.ws.send(JSON.stringify({ jsonrpc: '2.0', method: 'session/cancel', params: { sessionId: state.sessionId } }));
      setLiveActivity(null);
    }
  };

  function renderPendingAttachments() {
    const row = $('rs-pending-row');
    row.innerHTML = '';
    if (!state.pendingImages.length && !state.pendingFiles.length) {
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
    state.pendingFiles.forEach((f, idx) => {
      const chip = document.createElement('div');
      chip.style.cssText = 'display:inline-flex;align-items:center;gap:0.4rem;padding:0.22rem 0.45rem;border:1px solid var(--rs-border);border-radius:0.5rem;background:rgba(148,163,184,0.1);font-size:0.76rem;';
      if (f.error) chip.style.borderColor = '#f87171';
      const sizeLabel = f.size >= 1024 * 1024
        ? `${(f.size / (1024 * 1024)).toFixed(1)} MB`
        : `${Math.max(1, Math.round((f.size || 0) / 1024))} KB`;
      const metaText = f.error ? f.error : (f.uploading ? 'Uploading…' : sizeLabel);
      const metaColor = f.error ? 'color:#f87171;' : '';
      chip.innerHTML = `${lucideSvg('file', 14)}<span class="rs-mono" style="max-width:160px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;" title="${escapeHtml(f.name)}">${escapeHtml(f.name)}</span><span class="rs-muted" style="font-size:0.68rem;${metaColor}">${escapeHtml(metaText)}</span>`;
      const rm = document.createElement('button');
      rm.type = 'button';
      rm.className = 'rs-mini-icon-btn';
      rm.title = 'Remove attachment';
      rm.setAttribute('aria-label', 'Remove attachment');
      rm.innerHTML = lucideSvg('x', 13);
      rm.onclick = () => {
        state.pendingFiles.splice(idx, 1);
        renderPendingAttachments();
      };
      chip.appendChild(rm);
      row.appendChild(chip);
    });
  }

  function isLikelyTextFile(file) {
    const mime = (file.type || '').toLowerCase();
    if (mime.startsWith('text/') || mime === 'application/json' || mime === 'application/xml' || mime === 'application/javascript') {
      return true;
    }
    const ext = (file.name || '').split('.').pop().toLowerCase();
    return ['txt', 'md', 'markdown', 'rs', 'kt', 'kts', 'java', 'ts', 'tsx', 'js', 'jsx', 'py', 'go', 'c', 'h', 'cpp', 'hpp', 'cs', 'json', 'toml', 'yaml', 'yml', 'xml', 'html', 'css', 'sh', 'bash', 'sql', 'csv', 'log', 'diff', 'patch'].includes(ext);
  }

  async function uploadBinaryAttachment(file, entry) {
    try {
      const qs = new URLSearchParams({ filename: file.name || 'upload.bin' });
      const res = await fetch(`${basePrefix}/api/uploads?${qs.toString()}`, {
        method: 'POST',
        headers: {
          ...authHeaders(),
          'Content-Type': file.type || 'application/octet-stream',
        },
        body: file,
      });
      if (!res.ok) {
        const msg = await res.text().catch(() => '');
        throw new Error(msg || `HTTP ${res.status}`);
      }
      const data = await res.json();
      entry.kind = 'uploaded';
      entry.serverPath = data.path;
      entry.mimeType = data.mime_type || file.type || 'application/octet-stream';
      entry.uploading = false;
      renderPendingAttachments();
    } catch (err) {
      entry.uploading = false;
      entry.error = `Upload failed (${err.message || 'error'})`;
      renderPendingAttachments();
    }
  }

  function attachBrowserFiles(fileList) {
    if (!fileList || !fileList.length) return;
    const files = Array.from(fileList);
    for (const file of files) {
      const mime = (file.type || '').toLowerCase();
      const name = file.name || 'attachment';
      if (mime.startsWith('image/') && file.size <= 10 * 1024 * 1024) {
        const reader = new FileReader();
        reader.onload = () => {
          const b64 = String(reader.result || '').split(',')[1] || '';
          if (b64) {
            state.pendingImages.push({ mimeType: mime || 'image/png', data: b64, name });
            renderPendingAttachments();
          }
        };
        reader.readAsDataURL(file);
      } else if (mime.startsWith('audio/') && file.size <= 8 * 1024 * 1024) {
        const reader = new FileReader();
        reader.onload = () => {
          const b64 = String(reader.result || '').split(',')[1] || '';
          if (b64) {
            state.pendingFiles.push({ kind: 'audio', mimeType: mime, data: b64, name, size: file.size });
            renderPendingAttachments();
          }
        };
        reader.readAsDataURL(file);
      } else if (isLikelyTextFile(file) && file.size <= 256 * 1024) {
        const reader = new FileReader();
        reader.onload = () => {
          const text = String(reader.result || '');
          state.pendingFiles.push({ kind: 'text', mimeType: mime || 'text/plain', text, name, size: file.size });
          renderPendingAttachments();
        };
        reader.readAsText(file);
      } else if (file.size <= 50 * 1024 * 1024) {
        const entry = { kind: 'uploaded', mimeType: mime || 'application/octet-stream', name, size: file.size, uploading: true, serverPath: '' };
        state.pendingFiles.push(entry);
        renderPendingAttachments();
        uploadBinaryAttachment(file, entry);
      } else {
        state.pendingFiles.push({ kind: 'error', name, size: file.size, error: 'Too large (>50 MB)' });
        renderPendingAttachments();
      }
    }
  }

  $('rs-image-input').onchange = (e) => {
    attachBrowserFiles(e.target.files);
    e.target.value = '';
  };

  $('rs-prompt-input').addEventListener('paste', (e) => {
    const files = e.clipboardData && e.clipboardData.files;
    if (files && files.length) {
      e.preventDefault();
      attachBrowserFiles(files);
    }
  });

  // Window-wide drag-and-drop file attachment overlay.
  let dragDepth = 0;
  const dropOverlay = $('rs-drop-overlay');
  const hasFilesTransfer = (ev) => {
    const dt = ev.dataTransfer;
    if (!dt || !dt.types) return false;
    return Array.from(dt.types).includes('Files');
  };
  window.addEventListener('dragenter', (ev) => {
    if (!hasFilesTransfer(ev)) return;
    ev.preventDefault();
    dragDepth += 1;
    if (dropOverlay) dropOverlay.hidden = false;
  });
  window.addEventListener('dragover', (ev) => {
    if (!hasFilesTransfer(ev)) return;
    ev.preventDefault();
    if (ev.dataTransfer) ev.dataTransfer.dropEffect = 'copy';
  });
  window.addEventListener('dragleave', (ev) => {
    if (dragDepth <= 0) return;
    dragDepth = Math.max(0, dragDepth - 1);
    if (dragDepth === 0 && dropOverlay) dropOverlay.hidden = true;
  });
  window.addEventListener('drop', (ev) => {
    dragDepth = 0;
    if (dropOverlay) dropOverlay.hidden = true;
    if (!hasFilesTransfer(ev)) return;
    ev.preventDefault();
    attachBrowserFiles(ev.dataTransfer.files);
    const inp = $('rs-prompt-input');
    if (inp) inp.focus();
  });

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
      syncActiveTurns();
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
    shell.classList.remove('show-mobile-sidebar');
    const img = $('rs-pair-qr-img');
    if (img) loadAuthImageInto(img, '/pair.svg');
    pairDialog.showModal();
  };
  if ($('rs-side-pair-btn')) $('rs-side-pair-btn').onclick = openPairDialog;
  $('rs-pair-close').onclick = () => pairDialog.close();
  $('rs-pair-done').onclick = () => pairDialog.close();
  pairDialog.addEventListener('close', markPairSeen);
  const aboutDialog = $('rs-about-dialog');
  const openAboutDialog = () => {
    shell.classList.remove('show-mobile-sidebar');
    if (aboutDialog && !aboutDialog.open) aboutDialog.showModal();
  };
  if ($('rs-about-btn')) $('rs-about-btn').onclick = openAboutDialog;
  if ($('rs-brand-about-btn')) $('rs-brand-about-btn').onclick = openAboutDialog;
  if ($('rs-about-close')) $('rs-about-close').onclick = () => aboutDialog.close();
  if ($('rs-about-done')) $('rs-about-done').onclick = () => aboutDialog.close();
  if (aboutDialog) {
    aboutDialog.addEventListener('click', (ev) => {
      if (ev.target === aboutDialog) aboutDialog.close();
    });
  }
  const toggleWorkspacePanel = () => {
    if (window.innerWidth <= 1024) {
      shell.classList.remove('show-mobile-sidebar');
      shell.classList.toggle('show-mobile-inspector');
    } else {
      shell.classList.toggle('hide-inspector');
    }
    syncWorkspaceToggleIcon();
  };
  if ($('rs-topbar-cwd')) $('rs-topbar-cwd').onclick = toggleWorkspacePanel;
  updateTopbarCwd();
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
  function syncWorkspaceToggleIcon() {
    const btn = $('rs-ws-toggle-btn');
    if (!btn) return;
    const isOpen = window.innerWidth <= 1024
      ? shell.classList.contains('show-mobile-inspector')
      : !shell.classList.contains('hide-inspector');
    btn.innerHTML = lucideSvg(isOpen ? 'panelRightClose' : 'panelRightOpen', 18);
    btn.title = isOpen ? 'Hide workspace panel' : 'Show workspace panel';
    btn.setAttribute('aria-label', btn.title);
  }
  $('rs-ws-refresh-btn').onclick = refreshInspector;
  $('rs-ws-toggle-btn').onclick = toggleWorkspacePanel;
  $('rs-menu-btn').onclick = () => {
    shell.classList.remove('show-mobile-inspector');
    shell.classList.toggle('show-mobile-sidebar');
    syncWorkspaceToggleIcon();
  };
  $('rs-drawer-backdrop').onclick = () => {
    shell.classList.remove('show-mobile-sidebar', 'show-mobile-inspector');
    syncWorkspaceToggleIcon();
  };
  window.addEventListener('resize', syncWorkspaceToggleIcon);
  syncWorkspaceToggleIcon();
  const themeMq = window.matchMedia('(prefers-color-scheme: light)');
  function getStoredThemePref() {
    try {
      const v = localStorage.getItem('rs_theme_pref');
      if (v === 'system' || v === 'light' || v === 'dark') return v;
    } catch {}
    return 'system';
  }
  function applyThemePref(pref) {
    const mode = (pref === 'light' || pref === 'dark') ? pref : 'system';
    const effective = mode === 'system' ? (themeMq.matches ? 'light' : 'dark') : mode;
    document.documentElement.setAttribute('data-theme', effective);
    const chips = $('rs-theme-chips');
    if (chips) {
      chips.querySelectorAll('button[data-theme-pref]').forEach((btn) => {
        btn.classList.toggle('active', btn.dataset.themePref === mode);
      });
    }
  }
  const themeChipsEl = $('rs-theme-chips');
  if (themeChipsEl) {
    themeChipsEl.querySelectorAll('button[data-theme-pref]').forEach((btn) => {
      btn.onclick = () => {
        const next = btn.dataset.themePref || 'system';
        try { localStorage.setItem('rs_theme_pref', next); } catch {}
        applyThemePref(next);
      };
    });
  }
  if (themeMq.addEventListener) {
    themeMq.addEventListener('change', () => {
      if (getStoredThemePref() === 'system') applyThemePref('system');
    });
  }
  applyThemePref(getStoredThemePref());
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
    btn.onclick = () => setSessionFilter(btn.dataset.filter);
  });

  $('rs-inspector-tabs').querySelectorAll('.rs-chip').forEach((btn) => {
    btn.onclick = () => switchInspectorTab(btn.dataset.tab);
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

  const timelineEl = $('rs-timeline');
  if (timelineEl) {
    timelineEl.addEventListener('scroll', () => {
      const dist = timelineEl.scrollHeight - timelineEl.scrollTop - timelineEl.clientHeight;
      const nearBottom = dist <= 48;
      if (nearBottom !== state.isPinnedToBottom) {
        state.isPinnedToBottom = nearBottom;
        if (nearBottom) state.unseenUpdates = 0;
        updateJumpLatestBtn();
      }
    }, { passive: true });
  }
  const jumpLatestBtn = $('rs-jump-latest-btn');
  if (jumpLatestBtn) {
    jumpLatestBtn.onclick = () => {
      state.isPinnedToBottom = true;
      state.unseenUpdates = 0;
      updateJumpLatestBtn();
      if (timelineEl) timelineEl.scrollTo({ top: timelineEl.scrollHeight, behavior: 'smooth' });
    };
  }

  boot();
})();
"#;
