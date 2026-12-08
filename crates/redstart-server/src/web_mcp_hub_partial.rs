use maud::{Markup, html};

use crate::web::{ICON_REFRESH, lucide};

const ICON_PLUG: &str = r#"<path d="M12 22v-5"/><path d="M9 8V2"/><path d="M15 8V2"/><path d="M18 8v5a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V8Z"/>"#;
const ICON_X: &str = r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#;

/// Renders the topbar MCP Hub button (`#rs-mcp-hub-btn`) alongside the Fleet button.
#[must_use]
pub(crate) fn render_mcp_hub_topbar_button() -> Markup {
    html! {
        button type="button" class="outline secondary rs-icon-btn"
            id="rs-mcp-hub-btn"
            title="MCP OAuth Hub & Catalog"
            aria-label="MCP OAuth Hub & Catalog" {
            (lucide(ICON_PLUG, 17))
        }
    }
}

/// Renders the `<dialog id="rs-mcp-hub-dialog">` modal shell for managing remote/local MCP servers.
#[must_use]
pub(crate) fn render_mcp_hub_dialog() -> Markup {
    html! {
        dialog id="rs-mcp-hub-dialog" class="rs-viewer-dialog" {
            article class="rs-viewer-article" style="max-width:760px;" {
                header class="rs-viewer-hdr" {
                    div class="rs-viewer-title-wrap" {
                        strong style="display:inline-flex;align-items:center;gap:0.45rem;" {
                            (lucide(ICON_PLUG, 16))
                            "MCP OAuth Hub"
                        }
                        div id="rs-mcp-hub-subtitle" class="rs-muted" style="font-size:0.74rem;" {
                            "Token-blind OAuth 2.1 proxy & well-known MCP catalog"
                        }
                    }
                    div class="rs-viewer-actions" {
                        button type="button" class="outline secondary rs-icon-btn"
                            id="rs-mcp-hub-refresh"
                            title="Refresh MCP Hub"
                            aria-label="Refresh MCP Hub" {
                            (lucide(ICON_REFRESH, 15))
                        }
                        button type="button" class="outline secondary rs-icon-btn"
                            id="rs-mcp-hub-close"
                            title="Close (Esc)"
                            aria-label="Close" {
                            (lucide(ICON_X, 16))
                        }
                    }
                }
                div class="rs-viewer-body" style="gap:0.75rem;" {
                    div class="rs-chips" id="rs-mcp-hub-tabs" role="tablist" {
                        button type="button" class="rs-chip active" data-mcp-tab="servers" role="tab" { "Connected" }
                        button type="button" class="rs-chip" data-mcp-tab="catalog" role="tab" { "Well-Known Catalog" }
                        button type="button" class="rs-chip" data-mcp-tab="custom" role="tab" { "Add Custom" }
                    }
                    div id="rs-mcp-hub-feedback" class="rs-muted" style="font-size:0.78rem;" hidden {}
                    div id="rs-mcp-hub-overlaps" hidden {}

                    section id="rs-mcp-hub-panel-servers" {
                        div id="rs-mcp-hub-list" class="rs-muted" { "Loading MCP servers…" }
                    }

                    section id="rs-mcp-hub-panel-catalog" hidden {
                        input type="search" id="rs-mcp-hub-catalog-search"
                            placeholder="Search Linear, GitHub, Notion, Cloudflare, Sentry…"
                            autocomplete="off"
                            style="margin-bottom:0.65rem;";
                        div id="rs-mcp-hub-catalog-list" {}
                    }

                    section id="rs-mcp-hub-panel-custom" hidden {
                        form id="rs-mcp-hub-custom-form" style="display:flex;flex-direction:column;gap:0.55rem;" {
                            div style="display:grid;grid-template-columns:1fr 1fr;gap:0.55rem;" {
                                label style="margin:0;font-size:0.78rem;" {
                                    "Display Name"
                                    input type="text" id="rs-mcp-name" placeholder="e.g. Linear" required;
                                }
                                label style="margin:0;font-size:0.78rem;" {
                                    "Transport & Auth"
                                    select id="rs-mcp-auth-mode" {
                                        option value="http:oauth2" { "Remote HTTP (OAuth 2.1 + PKCE)" }
                                        option value="http:bearer" { "Remote HTTP (Static Bearer Token)" }
                                        option value="http:none" { "Remote HTTP (No Auth)" }
                                        option value="stdio:none" { "Local Stdio Command" }
                                    }
                                }
                            }
                            label style="margin:0;font-size:0.78rem;" {
                                "Endpoint URL (or Stdio Command)"
                                input type="text" id="rs-mcp-endpoint" placeholder="https://mcp.linear.app/mcp" required;
                            }
                            div style="display:grid;grid-template-columns:1fr 1fr;gap:0.55rem;" {
                                label style="margin:0;font-size:0.78rem;" {
                                    "Optional OAuth Client ID / Bearer Token"
                                    input type="password" id="rs-mcp-secret" placeholder="Leave blank for OAuth DCR";
                                }
                                label style="margin:0;font-size:0.78rem;" {
                                    "Optional Approval-Gated Tools (comma-separated or *)"
                                    input type="text" id="rs-mcp-approval" placeholder="e.g. create_issue, delete_record";
                                }
                            }
                            div style="display:flex;flex-wrap:wrap;gap:1rem;font-size:0.8rem;" {
                                label style="display:inline-flex;align-items:center;gap:0.35rem;margin:0;cursor:pointer;" {
                                    input type="checkbox" id="rs-mcp-attach-default" checked style="margin:0;";
                                    "Attach to new sessions by default"
                                }
                                label style="display:inline-flex;align-items:center;gap:0.35rem;margin:0;cursor:pointer;" {
                                    input type="checkbox" id="rs-mcp-share-fleet" style="margin:0;";
                                    "Share proxy with trusted fleet hosts"
                                }
                            }
                            div style="display:flex;justify-content:flex-end;" {
                                button type="submit" class="rs-sm-btn" style="margin:0;" { "Save MCP Server" }
                            }
                        }
                    }
                }
            }
        }
    }
}
