//! Reusable `/forge/v1/dispatch` wire protocol, admission helpers, and typed bridge.
//!
//! This module extracts the IDE-agnostic `/forge/v1/dispatch` header parser,
//! trust-boundary [`DispatchContext`], canonical [`DispatchReply`] envelope,
//! session route admission helpers, and single-owner [`Bridge`] over
//! [`forge_core::bridge::Bridge`].

mod bridge;
mod protocol;

#[cfg(test)]
mod tests;

pub use bridge::{map_dispatch_error, Bridge, BridgeBuilder, DispatchBuildError};
pub use protocol::{
    admit_session_destination, admit_with, parse_dispatch_head, DispatchConfig, DispatchContext,
    DispatchHead, DispatchReply, ALLOWED_FORGE_HEADERS, CONTRACT_VERSION, CONTRACT_VERSION_HEADER,
    DISPATCH_PATH, ENVELOPE_VERSION, SESSION_OPEN_DESTINATION, SESSION_RESUME_DESTINATION,
    TARGET_ONLY_HEADERS,
};
