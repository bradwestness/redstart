//! Maud modal dialog markup for Peer-to-Peer Worktree Teleport ("Continue on another host")
//! and Cross-OS Build/Verify Matrix ("Verify across hosts").

use maud::{Markup, html};

/// Renders `#rs-teleport-dialog` and `#rs-matrix-dialog`.
pub(crate) fn render_teleport_and_matrix_dialogs() -> Markup {
    html! {
        dialog id="rs-teleport-dialog" {
            article style="max-width: 540px; width: 92vw;" {
                header {
                    button type="button" aria-label="Close" rel="prev" id="rs-teleport-close" {}
                    strong { "Continue on Another Host" }
                }
                form id="rs-teleport-form" style="margin:0;display:flex;flex-direction:column;gap:0.7rem;" {
                    div class="rs-muted rs-mono" id="rs-teleport-source-meta" style="font-size:0.78rem;" {}
                    div {
                        div class="rs-section-label" { "Target Host" }
                        div class="rs-chips" id="rs-teleport-hosts" {}
                    }
                    div id="rs-teleport-agents-wrap" hidden {
                        div class="rs-section-label" { "Agent on Target Host" }
                        div class="rs-chips" id="rs-teleport-agents" {}
                    }
                    div style="display:flex;flex-direction:column;gap:0.35rem;" {
                        label class="rs-filter-archived-lbl" {
                            input type="checkbox" id="rs-teleport-wip-cb" checked;
                            span { "Include uncommitted changes (staged, unstaged & untracked)" }
                        }
                        label class="rs-filter-archived-lbl" {
                            input type="checkbox" id="rs-teleport-ckpt-cb" checked;
                            span { "Include hidden Redstart checkpoint refs for rewind" }
                        }
                    }
                    div class="rs-muted" id="rs-teleport-status" style="font-size:0.8rem;" hidden {}
                    footer style="display:flex;justify-content:flex-end;gap:0.5rem;margin-top:0.25rem;" {
                        button type="button" class="outline secondary rs-sm-btn" id="rs-teleport-cancel" { "Cancel" }
                        button type="submit" class="rs-sm-btn rs-btn-accent" id="rs-teleport-submit" { "Teleport & Continue" }
                    }
                }
            }
        }
        dialog id="rs-matrix-dialog" {
            article style="max-width: 660px; width: 94vw;" {
                header {
                    button type="button" aria-label="Close" rel="prev" id="rs-matrix-close" {}
                    strong { "Cross-OS Verify Matrix" }
                }
                form id="rs-matrix-form" style="margin:0;display:flex;flex-direction:column;gap:0.7rem;" {
                    div {
                        div class="rs-section-label" { "Target Hosts (OS / Arch)" }
                        div class="rs-chips" id="rs-matrix-hosts" {}
                    }
                    div id="rs-matrix-presets-wrap" hidden {
                        div class="rs-section-label" { "Presets" }
                        div class="rs-chips" id="rs-matrix-presets" {}
                    }
                    label style="margin:0;" {
                        "Build / test command"
                        input type="text" id="rs-matrix-cmd-input" class="rs-mono" placeholder="cargo test" autocomplete="off" style="margin-top:0.3rem;margin-bottom:0;font-size:0.84rem;";
                    }
                    label style="margin:0;" {
                        "Artifacts to pull back (optional, comma-separated relative paths)"
                        input type="text" id="rs-matrix-artifacts-input" class="rs-mono" placeholder="target/release/redstart-server" autocomplete="off" style="margin-top:0.3rem;margin-bottom:0;font-size:0.82rem;";
                    }
                    div style="display:flex;flex-wrap:wrap;gap:0.9rem;" {
                        label class="rs-filter-archived-lbl" {
                            input type="checkbox" id="rs-matrix-wip-cb" checked;
                            span { "Include uncommitted WIP" }
                        }
                        label class="rs-filter-archived-lbl" {
                            input type="checkbox" id="rs-matrix-keep-cb";
                            span { "Keep worktrees after pass" }
                        }
                    }
                    div class="rs-muted" id="rs-matrix-status" style="font-size:0.8rem;" hidden {}
                    div id="rs-matrix-results" class="rs-matrix-results" hidden {}
                    footer style="display:flex;justify-content:flex-end;gap:0.5rem;margin-top:0.25rem;" {
                        button type="button" class="outline secondary rs-sm-btn" id="rs-matrix-cancel" { "Close" }
                        button type="submit" class="rs-sm-btn rs-btn-accent" id="rs-matrix-submit" { "Run Matrix" }
                    }
                }
            }
        }
    }
}
