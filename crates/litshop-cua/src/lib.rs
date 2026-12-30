//! Local, owner-reviewed Computer Use (CUA) capability broker.
//! An adapter is trusted native code, not a sandbox or an Agent API. Only
//! explicitly selected surfaces are eligible; unknown capabilities are off.
//! The public wire-safe DTOs contain broker-generated opaque IDs, never backend
//! surface or accessibility handles. No platform adapter is enabled by default.
mod broker;
mod release;
mod snapshot;
mod types;

pub use broker::{CuaBroker, CuaSession, OwnerDiscovery, SessionReview, ActionReview, DisclosureReview};
pub use types::*;

#[cfg(test)]
mod tests;
