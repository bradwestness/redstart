use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::mcp_hub_store::McpHubServerRecord;

const MAX_LOCAL_CONFIG_BYTES: u64 = 512 * 1024;

/// A curated well-known MCP server preset for one-tap setup and autocomplete.
#[derive(Debug, Clone, Serialize)]
pub struct WellKnownMcpEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub transport: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint_url: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdio_command: Option<&'static str>,
    pub auth_mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_scopes: Option<&'static str>,
}

/// Overlap warning when a Redstart MCP Hub connection duplicates a local agent MCP config entry.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct LocalMcpOverlapWarning {
    pub server_id: String,
    pub server_name: String,
    pub source_agent: String,
    pub config_path: String,
    pub local_entry_name: String,
    pub hint: String,
}

/// Curated well-known remote & local MCP servers exposed in the Web UI and Android catalog.
pub const WELL_KNOWN_MCP_CATALOG: &[WellKnownMcpEntry] = &[
    WellKnownMcpEntry {
        id: "linear",
        name: "Linear",
        category: "Issues",
        description: "Issues, projects, cycles, and team roadmaps via Linear's official OAuth 2.1 MCP.",
        transport: "http",
        endpoint_url: Some("https://mcp.linear.app/mcp"),
        stdio_command: None,
        auth_mode: "oauth2",
        default_scopes: Some("read write"),
    },
    WellKnownMcpEntry {
        id: "github",
        name: "GitHub",
        category: "Code",
        description: "Repositories, pull requests, issues, Actions, and code search via GitHub MCP.",
        transport: "http",
        endpoint_url: Some("https://api.githubcopilot.com/mcp/"),
        stdio_command: None,
        auth_mode: "oauth2",
        default_scopes: None,
    },
    WellKnownMcpEntry {
        id: "notion",
        name: "Notion",
        category: "Docs",
        description: "Search and update Notion pages, databases, and comments over OAuth 2.1.",
        transport: "http",
        endpoint_url: Some("https://mcp.notion.com/mcp"),
        stdio_command: None,
        auth_mode: "oauth2",
        default_scopes: None,
    },
    WellKnownMcpEntry {
        id: "cloudflare",
        name: "Cloudflare",
        category: "Cloud",
        description: "Workers, KV, D1, R2, DNS, and Zero Trust diagnostics via Cloudflare MCP.",
        transport: "http",
        endpoint_url: Some("https://mcp.cloudflare.com/mcp"),
        stdio_command: None,
        auth_mode: "oauth2",
        default_scopes: None,
    },
    WellKnownMcpEntry {
        id: "sentry",
        name: "Sentry",
        category: "Observability",
        description: "Inspect Sentry issues, stack traces, releases, and root-cause analysis.",
        transport: "http",
        endpoint_url: Some("https://mcp.sentry.dev/mcp"),
        stdio_command: None,
        auth_mode: "oauth2",
        default_scopes: None,
    },
    WellKnownMcpEntry {
        id: "stripe",
        name: "Stripe",
        category: "Payments",
        description: "Customers, invoices, subscriptions, and Stripe documentation via official MCP.",
        transport: "http",
        endpoint_url: Some("https://mcp.stripe.com/"),
        stdio_command: None,
        auth_mode: "oauth2",
        default_scopes: None,
    },
    WellKnownMcpEntry {
        id: "figma",
        name: "Figma",
        category: "Design",
        description: "Read Figma frames, design tokens, variables, and component specs.",
        transport: "http",
        endpoint_url: Some("https://mcp.figma.com/mcp"),
        stdio_command: None,
        auth_mode: "oauth2",
        default_scopes: None,
    },
    WellKnownMcpEntry {
        id: "atlassian",
        name: "Atlassian (Jira & Confluence)",
        category: "Issues",
        description: "Jira issues, boards, and Confluence docs via Atlassian's remote MCP.",
        transport: "http",
        endpoint_url: Some("https://mcp.atlassian.com/v1/mcp"),
        stdio_command: None,
        auth_mode: "oauth2",
        default_scopes: None,
    },
    WellKnownMcpEntry {
        id: "supabase",
        name: "Supabase",
        category: "Database",
        description: "Manage Supabase projects, Postgres schemas, Edge Functions, and logs.",
        transport: "http",
        endpoint_url: Some("https://mcp.supabase.com/mcp"),
        stdio_command: None,
        auth_mode: "oauth2",
        default_scopes: None,
    },
    WellKnownMcpEntry {
        id: "vercel",
        name: "Vercel",
        category: "Cloud",
        description: "Deployments, build logs, projects, and domains via Vercel's OAuth MCP.",
        transport: "http",
        endpoint_url: Some("https://mcp.vercel.com/"),
        stdio_command: None,
        auth_mode: "oauth2",
        default_scopes: None,
    },
    WellKnownMcpEntry {
        id: "slack",
        name: "Slack",
        category: "Messaging",
        description: "Search channels, read threads, and draft messages via Slack MCP.",
        transport: "http",
        endpoint_url: Some("https://mcp.slack.com/mcp"),
        stdio_command: None,
        auth_mode: "oauth2",
        default_scopes: None,
    },
    WellKnownMcpEntry {
        id: "folio",
        name: "Folio (Mail, Calendar & Contacts)",
        category: "Personal",
        description: "Local token-blind stdio MCP server for GNOME/system Mail, Calendar, Contacts, and Tasks.",
        transport: "stdio",
        endpoint_url: None,
        stdio_command: Some("folio-mcp"),
        auth_mode: "none",
        default_scopes: None,
    },
];

/// Filters the curated well-known MCP catalog by optional case-insensitive substring query.
#[must_use]
pub fn search_well_known_catalog(query: Option<&str>) -> Vec<&'static WellKnownMcpEntry> {
    let q = query.map_or_default(str::trim).to_ascii_lowercase();
    if q.is_empty() {
        return WELL_KNOWN_MCP_CATALOG.iter().collect();
    }
    WELL_KNOWN_MCP_CATALOG
        .iter()
        .filter(|e| {
            e.id.contains(&q)
                || e.name.to_ascii_lowercase().contains(&q)
                || e.category.to_ascii_lowercase().contains(&q)
                || e.description.to_ascii_lowercase().contains(&q)
                || e.endpoint_url
                    .is_some_and(|u| u.to_ascii_lowercase().contains(&q))
        })
        .collect()
}

#[derive(Debug, Clone)]
struct LocalMcpEntry {
    source_agent: &'static str,
    config_path: String,
    name: String,
    url_host: Option<String>,
}

/// Scans well-known local agent MCP config files (read-only, never reading secrets) to warn
/// when a Redstart-managed hub server overlaps a locally configured agent MCP server.
#[must_use]
pub fn detect_local_mcp_overlaps(servers: &[McpHubServerRecord]) -> Vec<LocalMcpOverlapWarning> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    detect_local_mcp_overlaps_in(&home, servers)
}

/// Testable variant of [`detect_local_mcp_overlaps`] rooted at an explicit home directory.
#[must_use]
pub fn detect_local_mcp_overlaps_in(
    home: &Path,
    servers: &[McpHubServerRecord],
) -> Vec<LocalMcpOverlapWarning> {
    if servers.is_empty() {
        return Vec::new();
    }
    let local_entries = scan_local_agent_configs(home);
    let mut warnings = Vec::new();
    for srv in servers {
        let srv_host = srv
            .endpoint_url
            .as_deref()
            .and_then(|u| reqwest::Url::parse(u).ok())
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase));
        let srv_id_low = srv.id.to_ascii_lowercase();
        let srv_name_low = srv.name.to_ascii_lowercase();
        for local in &local_entries {
            let local_low = local.name.to_ascii_lowercase();
            let name_match = local_low == srv_id_low
                || local_low == srv_name_low
                || local_low.contains(&srv_id_low);
            let host_match = srv_host.is_some() && srv_host == local.url_host;
            if name_match || host_match {
                warnings.push(LocalMcpOverlapWarning {
                    server_id: srv.id.clone(),
                    server_name: srv.name.clone(),
                    source_agent: local.source_agent.to_owned(),
                    config_path: local.config_path.clone(),
                    local_entry_name: local.name.clone(),
                    hint: format!(
                        "Also configured locally in {} ({}). Remove the local entry to avoid duplicate tools.",
                        local.source_agent, local.config_path
                    ),
                });
            }
        }
    }
    warnings
}

fn scan_local_agent_configs(home: &Path) -> Vec<LocalMcpEntry> {
    let mut entries = Vec::new();
    let json_targets: &[(&'static str, &str)] = &[
        ("Antigravity", ".gemini/antigravity/mcp_config.json"),
        ("Claude Code", ".claude.json"),
        ("Claude Code", ".claude/settings.json"),
        ("Qwen", ".qwen/settings.json"),
        ("Gemini CLI", ".gemini/settings.json"),
    ];
    for &(agent, rel) in json_targets {
        let path = home.join(rel);
        if let Some(raw) = read_bounded_config_file(&path)
            && let Ok(val) = serde_json::from_str::<Value>(&raw)
            && let Some(map) = val.get("mcpServers").and_then(Value::as_object)
        {
            for (name, cfg) in map {
                let url_host = cfg
                    .get("serverUrl")
                    .or_else(|| cfg.get("url"))
                    .and_then(Value::as_str)
                    .and_then(|u| reqwest::Url::parse(u).ok())
                    .and_then(|u| u.host_str().map(str::to_ascii_lowercase));
                entries.push(LocalMcpEntry {
                    source_agent: agent,
                    config_path: format!("~/{rel}"),
                    name: name.clone(),
                    url_host,
                });
            }
        }
    }

    let codex_path = home.join(".codex/config.toml");
    if let Some(raw) = read_bounded_config_file(&codex_path) {
        for name in extract_toml_mcp_server_names(&raw) {
            entries.push(LocalMcpEntry {
                source_agent: "Codex",
                config_path: "~/.codex/config.toml".to_owned(),
                name,
                url_host: None,
            });
        }
    }
    entries
}

fn read_bounded_config_file(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_LOCAL_CONFIG_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn extract_toml_mcp_server_names(content: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("[mcp_servers.")
            && let Some(end) = rest.find(']')
        {
            let name = rest[..end]
                .split('.')
                .next()
                .unwrap_or_default()
                .trim_matches(['"', '\'', ' ']);
            if !name.is_empty() && !out.iter().any(|existing| existing == name) {
                out.push(name.to_owned());
            }
        }
    }
    out
}
