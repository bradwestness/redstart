use maud::{Html, html};

use crate::web::{ICON_INFO, ICON_QR, ICON_SLIDERS, ICON_X, lucide};

const ICON_MIC: &str = r#"<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" x2="12" y1="19" y2="22"/>"#;
const ICON_KEY_ROUND: &str = r#"<path d="M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4z"/><circle cx="16.5" cy="7.5" r=".5" fill="currentColor"/>"#;

/// Renders the 3-tab Preferences dialog (General / Voice / Auth) with flush hairline rows.
#[must_use]
#[allow(clippy::too_many_lines)]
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
                    button type="button" class="rs-underline-tab active" role="tab" id="rs-prefs-tab-general" data-prefs-tab="general" aria-selected="true" aria-controls="rs-prefs-panel-general" {
                        (lucide(ICON_SLIDERS, 14))
                        span { "General" }
                    }
                    button type="button" class="rs-underline-tab" role="tab" id="rs-prefs-tab-voice" data-prefs-tab="voice" aria-selected="false" aria-controls="rs-prefs-panel-voice" {
                        (lucide(ICON_MIC, 14))
                        span { "Voice" }
                    }
                    button type="button" class="rs-underline-tab" role="tab" id="rs-prefs-tab-auth" data-prefs-tab="auth" aria-selected="false" aria-controls="rs-prefs-panel-auth" {
                        (lucide(ICON_KEY_ROUND, 14))
                        span { "Auth" }
                    }
                }
                div class="rs-prefs-body" {
                    div class="rs-prefs-list" id="rs-prefs-panel-general" role="tabpanel" aria-labelledby="rs-prefs-tab-general" data-prefs-panel="general" {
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
                                    strong { "Wake-Up Push Notifications" }
                                    span class="rs-pref-sync-badge" id="rs-pref-push-badge" { "Off" }
                                }
                                span class="rs-muted" { "Self-hosted ntfy, UnifiedPush, or webhook alerts over your private tailnet—wake your phone even when closed." }
                            }
                            div class="rs-pref-inline-ctrl" {
                                button type="button" class="rs-sm-btn" id="rs-pref-push-add-toggle" { "Add target" }
                            }
                        }
                        div class="rs-pref-sub" id="rs-pref-push-section" hidden {
                            div id="rs-pref-push-status" class="rs-muted" style="font-size:0.78rem;" hidden {}
                            div id="rs-pref-push-list" style="display:flex;flex-direction:column;gap:0.45rem;" {}
                            form id="rs-pref-push-form" style="display:flex;flex-direction:column;gap:0.5rem;margin-top:0.35rem;" hidden {
                                div style="display:grid;grid-template-columns:130px 1fr;gap:0.45rem;" {
                                    select id="rs-push-kind" aria-label="Push transport" style="margin:0;font-size:0.8rem;padding:0.35rem 0.5rem;" {
                                        option value="ntfy" { "ntfy" }
                                        option value="webhook" { "Webhook" }
                                        option value="unifiedpush" { "UnifiedPush" }
                                    }
                                    input type="text" id="rs-push-label" placeholder="Target label (e.g. Tailnet ntfy)" maxlength="128" required style="margin:0;font-size:0.8rem;padding:0.35rem 0.55rem;";
                                }
                                input type="url" id="rs-push-url" placeholder="https://ntfy.my-tailnet.ts.net/redstart" maxlength="1024" required style="margin:0;font-size:0.8rem;padding:0.35rem 0.55rem;";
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
                footer class="rs-prefs-footer" {
                    button type="button" class="rs-sm-btn" id="rs-pref-tts-stop" hidden { "Stop speaking" }
                    button type="button" class="rs-sm-btn" style="margin-left:auto;min-width:88px;" id="rs-prefs-done" { "Done" }
                }
            }
        }
    }
}
