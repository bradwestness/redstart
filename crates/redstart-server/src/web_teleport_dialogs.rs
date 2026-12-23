//! Maud modal dialog markup for Peer-to-Peer Worktree Teleport ("Continue on another host")
//! and Cross-OS Build/Verify Matrix ("Verify across hosts").

use maud::{Markup, html};

use crate::web::{ICON_X, lucide};

/// Renders `#rs-teleport-dialog` and `#rs-matrix-dialog`.
pub(crate) fn render_teleport_and_matrix_dialogs() -> Markup {
    html! {
        dialog id="rs-teleport-dialog" {
            article style="max-width: 540px; width: 92vw;" {
                header class="rs-dialog-hdr" {
                    strong { "Continue on Another Host" }
                    button type="button" class="rs-icon-btn" aria-label="Close" title="Close (Esc)" id="rs-teleport-close" { (lucide(ICON_X, 15)) }
                }
                form id="rs-teleport-form" style="margin:0;display:flex;flex-direction:column;gap:0.75rem;" {
                    div class="rs-muted rs-mono" id="rs-teleport-source-meta" style="font-size:0.78rem;" {}
                    div {
                        div class="rs-section-label" { "Target Host" }
                        div class="rs-chips" id="rs-teleport-hosts" {}
                        div class="rs-muted" id="rs-teleport-single-hint" style="font-size:0.74rem;margin-top:0.35rem;" hidden {
                            "Only this host is currently online. Teleporting will create an isolated worktree here — add sibling Tailscale hosts in Hosts to teleport across machines."
                        }
                    }
                    div id="rs-teleport-agents-wrap" hidden {
                        div class="rs-section-label" { "Agent on Target Host" }
                        div class="rs-chips" id="rs-teleport-agents" {}
                    }
                    div class="rs-teleport-checks" {
                        label class="rs-teleport-check" {
                            input type="checkbox" id="rs-teleport-wip-cb" checked;
                            span { "Include uncommitted changes (staged, unstaged & untracked)" }
                        }
                        label class="rs-teleport-check" {
                            input type="checkbox" id="rs-teleport-ckpt-cb" checked;
                            span { "Include hidden Redstart checkpoint refs for rewind" }
                        }
                    }
                    div class="rs-muted" id="rs-teleport-status" style="font-size:0.8rem;" hidden {}
                    footer class="rs-dialog-actions" {
                        button type="button" class="outline secondary rs-sm-btn rs-dialog-cancel-btn" id="rs-teleport-cancel" { "Cancel" }
                        button type="submit" class="rs-sm-btn rs-btn-accent" id="rs-teleport-submit" { "Teleport & Continue" }
                    }
                }
            }
        }
        dialog id="rs-matrix-dialog" {
            article style="max-width: 660px; width: 94vw;" {
                header class="rs-dialog-hdr" {
                    strong { "Cross-OS Verify Matrix" }
                    button type="button" class="rs-icon-btn" aria-label="Close" title="Close (Esc)" id="rs-matrix-close" { (lucide(ICON_X, 15)) }
                }
                form id="rs-matrix-form" style="margin:0;display:flex;flex-direction:column;gap:0.72rem;" {
                    div {
                        div class="rs-section-label" { "Target Hosts (OS / Arch)" }
                        div class="rs-chips" id="rs-matrix-hosts" {}
                    }
                    div id="rs-matrix-presets-wrap" hidden {
                        div class="rs-section-label" { "Presets" }
                        div class="rs-chips" id="rs-matrix-presets" {}
                    }
                    div {
                        label class="rs-section-label" for="rs-matrix-cmd-input" { "Build / test command" }
                        input type="text" id="rs-matrix-cmd-input" class="rs-mono rs-matrix-input" placeholder="cargo test" autocomplete="off";
                    }
                    div {
                        label class="rs-section-label" for="rs-matrix-artifacts-input" { "Artifacts to pull back (optional, comma-separated)" }
                        input type="text" id="rs-matrix-artifacts-input" class="rs-mono rs-matrix-input" placeholder="target/release/redstart-server" autocomplete="off";
                    }
                    div class="rs-teleport-checks rs-teleport-checks-row" {
                        label class="rs-teleport-check" {
                            input type="checkbox" id="rs-matrix-wip-cb" checked;
                            span { "Include uncommitted WIP" }
                        }
                        label class="rs-teleport-check" {
                            input type="checkbox" id="rs-matrix-keep-cb";
                            span { "Keep worktrees after pass" }
                        }
                    }
                    div class="rs-muted" id="rs-matrix-status" style="font-size:0.8rem;" hidden {}
                    div id="rs-matrix-results" class="rs-matrix-results" hidden {}
                    footer class="rs-dialog-actions" {
                        button type="button" class="outline secondary rs-sm-btn rs-dialog-cancel-btn" id="rs-matrix-cancel" { "Close" }
                        button type="submit" class="rs-sm-btn rs-btn-accent" id="rs-matrix-submit" { "Run Matrix" }
                    }
                }
            }
        }
        (render_handoff_dialog())
    }
}

fn render_handoff_dialog() -> Markup {
    html! {
        dialog id="rs-handoff-dialog" {
            article style="max-width: 520px; width: 92vw;" {
                header class="rs-dialog-hdr" {
                    strong { "Continue with Another Agent" }
                    button type="button" class="rs-icon-btn" aria-label="Close" title="Close (Esc)" id="rs-handoff-close" { (lucide(ICON_X, 15)) }
                }
                form id="rs-handoff-form" style="margin:0;display:flex;flex-direction:column;gap:0.75rem;" {
                    div class="rs-muted rs-mono" id="rs-handoff-source-meta" style="font-size:0.78rem;" {}
                    div {
                        div class="rs-section-label" { "Target Agent (Local or Remote Peer)" }
                        div class="rs-chips" id="rs-handoff-agents" {}
                    }
                    div {
                        label class="rs-section-label" for="rs-handoff-note-input" { "Handoff note (optional)" }
                        textarea id="rs-handoff-note-input" rows="3" placeholder="e.g. Finish fixing the failing test and tighten error handling." style="margin:0;" {}
                    }
                    div class="rs-muted" id="rs-handoff-status" style="font-size:0.8rem;" hidden {}
                    footer class="rs-dialog-actions" {
                        button type="button" class="outline secondary rs-sm-btn rs-dialog-cancel-btn" id="rs-handoff-cancel" { "Cancel" }
                        button type="submit" class="rs-sm-btn rs-btn-accent" id="rs-handoff-submit" { "Hand Off & Continue" }
                    }
                }
            }
        }
    }
}
