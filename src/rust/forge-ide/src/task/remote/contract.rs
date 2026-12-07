//! Typed remote inspection request, reply, and client contract.

use crate::model::ProjectReport;
use forge_core::ingress::{Envelope, Payload, Response};
use forge_core::io_client::IoClient;
use forge_remote::Target;

pub use crate::boot::ProjectAlias;
pub use forge_remote::RemoteError as RemoteInspectError;

pub const IDE_INSPECT: &str = "ide.inspect";
pub const CONTRACT_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectKind {
    Project,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InspectCommand {
    Project(ProjectAlias),
}

impl Payload for InspectCommand {
    type Kind = InspectKind;
    fn kind(&self) -> InspectKind {
        InspectKind::Project
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InspectCall {
    pub target: Target,
    pub request: Envelope<InspectCommand>,
    pub expires_unix_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InspectReply {
    pub responder: Target,
    pub response: Response<ProjectReport>,
}

/// Behavioral obligations: authenticate the peer, preserve addressing and expiry,
/// enforce wire/report limits and never silently retry. Typing cannot prove them.
pub trait RemoteIdeClient:
    IoClient<Request = InspectCall, Response = InspectReply, Error = RemoteInspectError>
{
}

impl<
        T: IoClient<Request = InspectCall, Response = InspectReply, Error = RemoteInspectError>
            + ?Sized,
    > RemoteIdeClient for T
{
}
