//! Shared mobile domain reducers, formatters, and protocol wrappers exported over `UniFFI`.

mod code_fold;
mod diff_expand;
mod diff_structured;
mod fleet_url_merge;
mod timeline_reconcile;
mod turn_telemetry;
mod unified_menu;

pub use code_fold::*;
pub use diff_expand::*;
pub use diff_structured::*;
pub use fleet_url_merge::*;
pub use timeline_reconcile::*;
pub use turn_telemetry::*;
pub use unified_menu::*;

#[cfg(test)]
mod tests;
