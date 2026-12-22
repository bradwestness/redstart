//! Typed REST API clients and JSON parsers shared across Android and future iOS clients.

mod agent_hub;
mod attention;
mod attention_models;
mod fleet_inbox_ops;
mod fleet_menu;
mod fleet_menu_models;
mod fleet_ops;
mod fleet_ops_models;
mod fleet_ops_parse;
mod git_actions;
mod git_actions_models;
mod git_actions_parse;
mod host_discovery;
mod lsp;
mod panels;
mod panels_models;
mod pty_tabs;
mod quota_and_host_stats;
mod session;
mod session_extras;
mod session_extras_models;
mod session_models;
mod telemetry_worktrees;
mod teleport;
mod teleport_models;
mod vdisplay;

pub use agent_hub::*;
pub use attention::*;
pub use attention_models::*;
pub use fleet_inbox_ops::*;
pub use fleet_menu::*;
pub use fleet_menu_models::*;
pub use fleet_ops::*;
pub use fleet_ops_models::*;
pub use fleet_ops_parse::{
    core_parse_fleet_health, core_parse_fleet_inbox, core_parse_fleet_peer, core_parse_fleet_peers,
    core_parse_fleet_schedules, core_parse_fleet_search,
};
pub use git_actions::*;
pub use git_actions_models::*;
pub use git_actions_parse::*;
pub use host_discovery::*;
pub use lsp::*;
pub use panels::*;
pub use panels_models::*;
pub use pty_tabs::*;
pub use quota_and_host_stats::*;
pub use session::*;
pub use session_extras::*;
pub use session_extras_models::*;
pub use session_models::*;
pub use telemetry_worktrees::*;
pub use teleport::*;
pub use teleport_models::*;
pub use vdisplay::*;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_fleet_ops;
