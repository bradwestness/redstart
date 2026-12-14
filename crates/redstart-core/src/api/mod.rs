//! Typed `UniFFI` HTTP & JSON API clients shared across Android and future iOS clients.
//!
//! All networking uses the shared `rustls` + `webpki-roots` `reqwest` client in `http_client.rs`
//! with bounded reads, no-redirect enforcement, and root/subpath candidate endpoint fallback.

mod fleet_menu;
mod fleet_menu_models;
mod host_discovery;
mod session;
mod session_extras;
mod session_extras_models;
mod session_models;
mod telemetry_worktrees;
#[cfg(test)]
mod tests;

pub use fleet_menu::*;
pub use fleet_menu_models::*;
pub use host_discovery::*;
pub use session::*;
pub use session_extras::*;
pub use session_extras_models::*;
pub use session_models::*;
pub use telemetry_worktrees::*;
