use maud::{Html, html};

use crate::web::{ICON_INFO, ICON_QR, ICON_SLIDERS, ICON_X, lucide};
use crate::web_attention_partial::ICON_BELL;

const ICON_PALETTE: &str = r#"<circle cx="13.5" cy="6.5" r=".5" fill="currentColor"/><circle cx="17.5" cy="10.5" r=".5" fill="currentColor"/><circle cx="8.5" cy="7.5" r=".5" fill="currentColor"/><circle cx="6.5" cy="12.5" r=".5" fill="currentColor"/><path d="M12 2C6.5 2 2 6.5 2 12s4.5 10 10 10c.926 0 1.648-.746 1.648-1.688 0-.437-.18-.835-.437-1.125-.29-.289-.438-.652-.438-1.125a1.64 1.64 0 0 1 1.668-1.668h1.996c3.051 0 5.555-2.503 5.555-5.554C21.965 6.012 17.461 2 12 2z"/>"#;
const ICON_MIC: &str = r#"<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" x2="12" y1="19" y2="22"/>"#;
const ICON_KEY_ROUND: &str = r#"<path d="M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4z"/><circle cx="16.5" cy="7.5" r=".5" fill="currentColor"/>"#;

/// Renders the 5-tab Preferences dialog (General / Display / Alerts / Voice / Auth) with flush hairline rows.
#[must_use]
pub fn render_prefs_dialog() -> Html {
    html! {
        dialog id="rs-prefs-dialog" class="rs-viewer-dialog" {
            article class="rs-prefs-article" {
                header class="rs-prefs-hdr" {
                    strong { "Preferences" }
                    button type="button" class="rs-icon-btn" id="rs-prefs-close" aria-label="Close" title="Close" {
                        (lucide(ICON_X, 15))
                    }
                }
                div class="rs-underline-tabs" id="rs-prefs-tabs" role="tablist" aria-label="Preference categories" {
                    (render_prefs_tab("general", "General", ICON_SLIDERS, true))
                    (render_prefs_tab("display", "Display", ICON_PALETTE, false))
                    (render_prefs_tab("alerts", "Alerts", ICON_BELL, false))
                    (render_prefs_tab("voice", "Voice", ICON_MIC, false))
                    (render_prefs_tab("auth", "Auth", ICON_KEY_ROUND, false))
                }
                div class="rs-prefs-body" {
                    (render_prefs_general_panel())
                    (render_prefs_display_panel())
                    (render_prefs_alerts_panel())
                    (render_prefs_voice_panel())
                    (render_prefs_auth_panel())
                }
                footer class="rs-prefs-footer" {
                    button type="button" class="rs-sm-btn" id="rs-pref-tts-stop" hidden { "Stop speaking" }
                    button type="button" class="rs-sm-btn" style="margin-left:auto;min-width:88px;" id="rs-prefs-done" { "Done" }
                }
            }
        }
    }
}

fn render_prefs_tab(id: &str, label: &str, icon: &str, active: bool) -> Html {
    let tab_id = format!("rs-prefs-tab-{id}");
    let panel_id = format!("rs-prefs-panel-{id}");
    let cls = if active {
        "rs-underline-tab active"
    } else {
        "rs-underline-tab"
    };
    html! {
        button
            type="button"
            class=(cls)
            role="tab"
            id=(tab_id)
            data-prefs-tab=(id)
            aria-selected=(if active { "true" } else { "false" })
            aria-controls=(panel_id) {
            (lucide(icon, 14))
            span { (label) }
        }
    }
}

fn render_prefs_general_panel() -> Html {
    html! {
        div class="rs-prefs-list" id="rs-prefs-panel-general" role="tabpanel" aria-labelledby="rs-prefs-tab-general" data-prefs-panel="general" {
            div class="rs-pref-row rs-pref-row-stack" title="Synced across Web and mobile apps via redstart-server" {
                div class="rs-pref-copy" {
                    strong { "Sending While Busy" }
                    span class="rs-muted" { "Queue follow-up messages or interrupt immediately during an active turn." }
                }
                div class="rs-pref-seg" id="rs-pref-busy-mode" role="radiogroup" aria-label="Sending while busy" {
                    button type="button" class="rs-pref-seg-btn active" data-busy-mode="queue" aria-pressed="true" { "Queue" }
                    button type="button" class="rs-pref-seg-btn" data-busy-mode="interrupt" aria-pressed="false" { "Interrupt" }
                }
            }
            div class="rs-pref-row rs-pref-row-stack" title="Synced across Web, mobile apps, and peer hosts" {
                div class="rs-pref-copy" {
                    strong { "Auto-Archive Idle Sessions" }
                    span class="rs-muted" { "Automatically archive unpinned, disconnected sessions older than the chosen threshold." }
                }
                div class="rs-pref-seg" id="rs-pref-auto-archive" role="radiogroup" aria-label="Auto-archive idle sessions" {
                    button type="button" class="rs-pref-seg-btn active" data-auto-archive="0" aria-pressed="true" { "Off" }
                    button type="button" class="rs-pref-seg-btn" data-auto-archive="7" aria-pressed="false" { "7d" }
                    button type="button" class="rs-pref-seg-btn" data-auto-archive="14" aria-pressed="false" { "14d" }
                    button type="button" class="rs-pref-seg-btn" data-auto-archive="30" aria-pressed="false" { "30d" }
                }
            }
            label class="rs-pref-row" {
                div class="rs-pref-copy" {
                    strong { "Send on Enter" }
                    span class="rs-muted" { "Press Enter to send (Shift+Enter for newline). When off, use Ctrl/Cmd+Enter." }
                }
                input type="checkbox" role="switch" id="rs-pref-enter-send" checked;
            }
            div class="rs-pref-row" title="Synced across Web, mobile apps, and peer hosts" {
                div class="rs-pref-copy" {
                    strong { "Feature Tips & Nudges" }
                    span class="rs-muted" { "Show occasional in-context hints for shortcuts and features." }
                }
                div class="rs-pref-inline-ctrl" {
                    button type="button" class="rs-sm-btn" id="rs-pref-reset-tips" { "Reset tips" }
                    input type="checkbox" role="switch" id="rs-pref-tips-enabled" aria-label="Feature Tips & Nudges" checked;
                }
            }
            div class="rs-pref-row" id="rs-pref-pwa-row" hidden {
                div class="rs-pref-copy" {
                    div style="display:flex;align-items:center;gap:0.45rem;flex-wrap:wrap;" {
                        strong { "Install Redstart App" }
                        span class="rs-pref-sync-badge" id="rs-pref-pwa-badge" { "Ready" }
                    }
                    span class="rs-muted" { "Install Redstart as a standalone desktop or mobile web app." }
                }
                div class="rs-pref-inline-ctrl" {
                    button type="button" class="rs-sm-btn rs-btn-accent" id="rs-pref-pwa-install" { "Install" }
                }
            }
            div class="rs-pref-row" {
                div class="rs-pref-copy" {
                    strong { "Pair Mobile App" }
                    span class="rs-muted" { "Display this host's QR code for quick iOS or Android pairing." }
                }
                div class="rs-pref-inline-ctrl" {
                    button type="button" class="rs-sm-btn" id="rs-side-pair-btn" style="display:inline-flex;align-items:center;gap:0.35rem;" {
                        (lucide(ICON_QR, 14))
                        span { "Pair QR" }
                    }
                }
            }
            div class="rs-pref-row" {
                div class="rs-pref-copy" {
                    strong { "About Redstart" }
                    span class="rs-muted" { "Version " (crate::SERVER_VERSION) " · Etymology & links." }
                }
                div class="rs-pref-inline-ctrl" {
                    button type="button" class="rs-sm-btn" id="rs-about-btn" style="display:inline-flex;align-items:center;gap:0.35rem;" {
                        (lucide(ICON_INFO, 14))
                        span { "About" }
                    }
                }
            }
        }
    }
}

fn render_prefs_display_panel() -> Html {
    html! {
        div class="rs-prefs-list" id="rs-prefs-panel-display" role="tabpanel" aria-labelledby="rs-prefs-tab-display" data-prefs-panel="display" hidden {
            div class="rs-pref-row rs-pref-row-stack" {
                div class="rs-pref-copy" {
                    strong { "Appearance" }
                    span class="rs-muted" { "Theme for this browser." }
                }
                div class="rs-pref-seg" id="rs-theme-chips" {
                    button type="button" class="rs-pref-seg-btn" data-theme-pref="system" { "System" }
                    button type="button" class="rs-pref-seg-btn" data-theme-pref="light" { "Light" }
                    button type="button" class="rs-pref-seg-btn" data-theme-pref="dark" { "Dark" }
                }
            }
            div class="rs-pref-row rs-pref-row-stack" {
                div class="rs-pref-copy" {
                    strong { "Chat Font" }
                    span class="rs-muted" { "Reading typeface for chat history on this browser (Inter, Literata, or Monaspace Neon)." }
                }
                div class="rs-pref-seg" id="rs-pref-chat-font" role="radiogroup" aria-label="Chat font" {
                    button type="button" class="rs-pref-seg-btn" data-chat-font="sans" aria-pressed="false" { "Sans" }
                    button type="button" class="rs-pref-seg-btn active" data-chat-font="serif" aria-pressed="true" { "Serif" }
                    button type="button" class="rs-pref-seg-btn" data-chat-font="mono" aria-pressed="false" { "Mono" }
                }
            }
            div class="rs-pref-row rs-pref-row-stack" {
                div class="rs-pref-copy" {
                    strong { "Chat Text Size" }
                    span class="rs-muted" { "Reading scale for chat messages on this browser." }
                }
                div class="rs-pref-seg" id="rs-pref-chat-size" role="radiogroup" aria-label="Chat text size" {
                    button type="button" class="rs-pref-seg-btn" data-chat-size="small" aria-pressed="false" { "Small" }
                    button type="button" class="rs-pref-seg-btn active" data-chat-size="medium" aria-pressed="true" { "Medium" }
                    button type="button" class="rs-pref-seg-btn" data-chat-size="large" aria-pressed="false" { "Large" }
                }
            }
        }
    }
}

fn render_prefs_alerts_panel() -> Html {
    html! {
        div class="rs-prefs-list" id="rs-prefs-panel-alerts" role="tabpanel" aria-labelledby="rs-prefs-tab-alerts" data-prefs-panel="alerts" hidden {
            div class="rs-pref-row" {
                div class="rs-pref-copy" {
                    div style="display:flex;align-items:center;gap:0.45rem;flex-wrap:wrap;" {
                        strong { "Browser Notifications" }
                        span class="rs-pref-sync-badge" id="rs-pref-notif-badge" { "Off" }
                    }
                    span class="rs-muted" id="rs-pref-notif-desc" { "Notify when an agent finishes a turn or needs your input while this tab is in the background." }
                }
                div class="rs-pref-inline-ctrl" {
                    div id="rs-pref-notif-actions" style="display:inline-flex;align-items:center;gap:0.35rem;" hidden {
                        button type="button" class="rs-sm-btn rs-btn-accent" id="rs-pref-notif-enable" hidden { "Enable" }
                        button type="button" class="rs-sm-btn" id="rs-pref-notif-test" hidden { "Test" }
                    }
                    input type="checkbox" role="switch" id="rs-pref-notifications" aria-label="Browser Notifications" checked;
                }
            }
            div class="rs-pref-row" {
                div class="rs-pref-copy" {
                    div style="display:flex;align-items:center;gap:0.45rem;flex-wrap:wrap;" {
                        strong { "Wake-Up Push & Smart Speakers" }
                        span class="rs-pref-sync-badge" id="rs-pref-push-badge" { "Off" }
                    }
                    span class="rs-muted" { "Self-hosted ntfy, UnifiedPush, webhooks, or LAN Google Home / Nest Cast speakers—zero cloud relays." }
                }
                div class="rs-pref-inline-ctrl" {
                    button type="button" class="rs-sm-btn" id="rs-speaker-scan-btn" { "Scan LAN Speakers" }
                    button type="button" class="rs-sm-btn" id="rs-pref-push-add-toggle" { "Add target" }
                }
            }
            (render_prefs_push_form())
        }
    }
}

fn render_prefs_push_form() -> Html {
    html! {
        div class="rs-pref-sub" id="rs-pref-push-section" hidden {
            div id="rs-pref-push-status" class="rs-muted" style="font-size:0.78rem;" hidden {}
            div id="rs-speaker-scan-results" style="display:flex;flex-direction:column;gap:0.4rem;" hidden {}
            div id="rs-pref-push-list" style="display:flex;flex-direction:column;gap:0.45rem;" {}
            form id="rs-pref-push-form" style="display:flex;flex-direction:column;gap:0.5rem;margin-top:0.35rem;" hidden {
                div style="display:grid;grid-template-columns:150px 1fr;gap:0.45rem;" {
                    select id="rs-push-kind" aria-label="Push transport" style="margin:0;font-size:0.8rem;padding:0.35rem 0.5rem;" {
                        option value="ntfy" { "ntfy" }
                        option value="webhook" { "Webhook" }
                        option value="unifiedpush" { "UnifiedPush" }
                        option value="cast" { "Google Home / Cast" }
                    }
                    input type="text" id="rs-push-label" placeholder="Target label (e.g. Tailnet ntfy)" maxlength="128" required style="margin:0;font-size:0.8rem;padding:0.35rem 0.55rem;";
                }
                input type="text" inputmode="url" id="rs-push-url" placeholder="https://ntfy.my-tailnet.ts.net/redstart" maxlength="1024" required style="margin:0;font-size:0.8rem;padding:0.35rem 0.55rem;";
                input type="password" id="rs-push-token" placeholder="Optional Bearer auth token" maxlength="512" autocomplete="off" style="margin:0;font-size:0.8rem;padding:0.35rem 0.55rem;";
                div id="rs-push-events" style="display:flex;flex-wrap:wrap;gap:0.4rem 0.75rem;font-size:0.76rem;" {
                    label style="display:inline-flex;align-items:center;gap:0.25rem;margin:0;" {
                        input type="checkbox" data-push-event="permission" checked;
                        span { "Permissions" }
                    }
                    label style="display:inline-flex;align-items:center;gap:0.25rem;margin:0;" {
                        input type="checkbox" data-push-event="elicitation" checked;
                        span { "Questions" }
                    }
                    label style="display:inline-flex;align-items:center;gap:0.25rem;margin:0;" {
                        input type="checkbox" data-push-event="turn_completed" checked;
                        span { "Turn Done" }
                    }
                    label style="display:inline-flex;align-items:center;gap:0.25rem;margin:0;" {
                        input type="checkbox" data-push-event="schedule" checked;
                        span { "Schedules" }
                    }
                    label style="display:inline-flex;align-items:center;gap:0.25rem;margin:0;" {
                        input type="checkbox" data-push-event="notify" checked;
                        span { "MCP Notify" }
                    }
                    label style="display:inline-flex;align-items:center;gap:0.25rem;margin:0;" {
                        input type="checkbox" data-push-event="watch" checked;
                        span { "Watch Alerts" }
                    }
                }
                div style="display:flex;justify-content:flex-end;gap:0.4rem;" {
                    button type="button" class="rs-sm-btn" id="rs-push-cancel" { "Cancel" }
                    button type="submit" class="rs-sm-btn rs-btn-accent" id="rs-push-save" { "Save target" }
                }
            }
        }
    }
}

fn render_prefs_voice_panel() -> Html {
    html! {
        div class="rs-prefs-list" id="rs-prefs-panel-voice" role="tabpanel" aria-labelledby="rs-prefs-tab-voice" data-prefs-panel="voice" hidden {
            label class="rs-pref-row" {
                div class="rs-pref-copy" {
                    strong { "Spoken Replies (Text-to-Speech)" }
                    span class="rs-muted" { "Read agent replies aloud sentence-by-sentence via browser speech synthesis." }
                }
                input type="checkbox" role="switch" id="rs-pref-voice-replies";
            }
            div class="rs-pref-sub" id="rs-pref-tts-controls" hidden {
                label style="margin:0;font-size:0.8rem;" {
                    span class="rs-muted" { "Voice" }
                    select id="rs-pref-tts-voice" style="margin:0.25rem 0 0;font-size:0.8rem;padding:0.35rem 0.5rem;" {
                        option value="" { "System default" }
                    }
                }
                label style="margin:0;font-size:0.8rem;" {
                    div style="display:flex;justify-content:space-between;align-items:center;" {
                        span class="rs-muted" { "Speech rate" }
                        span class="rs-mono rs-muted" id="rs-pref-tts-rate-val" { "1.00×" }
                    }
                    input type="range" id="rs-pref-tts-rate" min="0.8" max="1.5" step="0.05" value="1.0" style="margin:0.25rem 0 0;";
                }
            }
            label class="rs-pref-row" {
                div class="rs-pref-copy" {
                    strong { "Voice / Mobile Concise Mode" }
                    span class="rs-muted" { "Append a concise, speakable style instruction to new sessions." }
                }
                input type="checkbox" role="switch" id="rs-pref-concise-mode";
            }
            label class="rs-pref-row" {
                div class="rs-pref-copy" {
                    strong { "Auto-send Push-to-Talk" }
                    span class="rs-muted" { "Send automatically when voice dictation finishes; turn off to edit first." }
                }
                input type="checkbox" role="switch" id="rs-pref-ptt-autosend" checked;
            }
            label class="rs-pref-row" {
                div class="rs-pref-copy" {
                    strong { "Direct Audio Clip Mode" }
                    span class="rs-muted" id="rs-pref-ptt-raw-desc" { "Record and attach local audio clips via MediaRecorder instead of browser speech recognition." }
                }
                input type="checkbox" role="switch" id="rs-pref-ptt-raw";
            }
        }
    }
}

fn render_prefs_auth_panel() -> Html {
    html! {
        div class="rs-prefs-list" id="rs-prefs-panel-auth" role="tabpanel" aria-labelledby="rs-prefs-tab-auth" data-prefs-panel="auth" hidden {
            div class="rs-pref-row" id="rs-pref-host-auth-card" {
                div class="rs-pref-copy" {
                    strong { "Host Identity & Tailscale Auth" }
                    span class="rs-muted" id="rs-pref-host-auth-status" { "Checking host authentication…" }
                    span class="rs-muted rs-mono" id="rs-pref-host-auth-meta" style="font-size:0.74rem;" hidden {}
                }
            }
            div class="rs-pref-auth-wrap" id="rs-pref-auth-section" {
                div class="rs-muted" style="padding:0.9rem 1rem;" {
                    "The active agent does not advertise separate sign-in methods."
                }
            }
        }
    }
}
