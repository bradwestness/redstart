//! Shared mobile domain reducers, formatters, and protocol wrappers exported over `UniFFI`.

mod code_fold;
mod diff_expand;
mod diff_structured;
mod fleet_url_merge;
mod streaming_text;
mod timeline_reconcile;
mod turn_telemetry;
mod unified_menu;

pub use code_fold::*;
pub use diff_expand::*;
pub use diff_structured::*;
pub use fleet_url_merge::*;
pub use streaming_text::*;
pub use timeline_reconcile::*;
pub use turn_telemetry::*;
pub use unified_menu::*;

use redstart_protocol::{
    CLIENT_API_VERSION, CLIENT_MIN_SERVER_API_VERSION, evaluate_server_compatibility,
    parse_healthz_handshake, parse_server_handshake,
};

use crate::{ServerHandshakeEventInfo, map_handshake_report};

/// Evaluates client ↔ server compatibility from an authenticated `GET /healthz` JSON payload.
#[uniffi::export]
#[must_use]
pub fn evaluate_healthz_compatibility(healthz_json: &str) -> Option<ServerHandshakeEventInfo> {
    let info = parse_healthz_handshake(healthz_json)?;
    Some(map_handshake_report(evaluate_server_compatibility(
        &info,
        CLIENT_API_VERSION,
        CLIENT_MIN_SERVER_API_VERSION,
    )))
}

/// Evaluates client ↔ server compatibility from an ACP `initialize` response JSON payload.
#[uniffi::export]
#[must_use]
pub fn evaluate_initialize_compatibility(
    initialize_response_json: &str,
) -> ServerHandshakeEventInfo {
    let info = parse_server_handshake(initialize_response_json);
    map_handshake_report(evaluate_server_compatibility(
        &info,
        CLIENT_API_VERSION,
        CLIENT_MIN_SERVER_API_VERSION,
    ))
}

#[cfg(test)]
mod tests;
