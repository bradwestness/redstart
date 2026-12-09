use maud::{Markup, html};

use crate::web::{ICON_SLIDERS, ICON_X, lucide};

const ICON_MIC: &str = r#"<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" x2="12" y1="19" y2="22"/>"#;
const ICON_KEY_ROUND: &str = r#"<path d="M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4z"/><circle cx="16.5" cy="7.5" r=".5" fill="currentColor"/>"#;

/// Renders the 3-tab Preferences dialog (General / Voice / Auth) with flush hairline rows.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn render_prefs_dialog() -> Markup {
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
                                div style="display:flex;align-items:center;gap:0.45rem;flex-wrap:wrap;" {
                                    strong { "Sending While Busy" }
                                    span class="rs-pref-sync-badge" title="Synced across Web and Android via redstart-server" { "Synced" }
                                }
                                span class="rs-muted" { "Queue follow-up messages or interrupt immediately during an active turn." }
                            }
                            div class="rs-pref-seg" id="rs-pref-busy-mode" role="radiogroup" aria-label="Sending while busy" {
                                button type="button" class="rs-pref-seg-btn active" data-busy-mode="queue" aria-pressed="true" { "Queue" }
                                button type="button" class="rs-pref-seg-btn" data-busy-mode="interrupt" aria-pressed="false" { "Interrupt" }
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
                                    strong { "Feature Tips & Nudges" }
                                    span class="rs-pref-sync-badge" title="Synced across Web, Android, and peer hosts" { "Synced" }
                                }
                                span class="rs-muted" { "Show occasional in-context hints for shortcuts and features." }
                            }
                            div class="rs-pref-inline-ctrl" {
                                button type="button" class="rs-sm-btn" id="rs-pref-reset-tips" { "Reset tips" }
                                input type="checkbox" role="switch" id="rs-pref-tips-enabled" aria-label="Feature Tips & Nudges" checked;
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
