//! Typed remote inspection conversation and report acceptance policy.
//!
//! No networking or serialization lives here. A client executes a prepared call;
//! its adapter authenticates the peer and bounds wire bytes before decoding.
//! Validation bounds the already-built typed report, not decoder allocation or
//! synchronous parser time. Reports remain potentially sensitive metadata.

mod contract;
mod inspect;
mod validate;

pub use contract::{
    InspectCall, InspectCommand, InspectKind, InspectReply, ProjectAlias, RemoteIdeClient,
    RemoteInspectError, CONTRACT_VERSION, IDE_INSPECT,
};
pub use inspect::{RemoteInspectInput, RemoteInspectTask};
pub use validate::{validate_reply, validate_report, ReportLimits};
