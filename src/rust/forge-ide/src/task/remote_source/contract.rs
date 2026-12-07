//! Typed remote source request and reply contracts.

use crate::{boot::ProjectAlias, model::Name, task::source::SourceDocument};
use forge_core::ingress::{Envelope, Payload, Response};
use forge_remote::Target;

pub const IDE_SOURCE: &str = "ide.source";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceSelection {
    pub project: ProjectAlias,
    pub path: Vec<Name>,
    pub sha256: [u8; 32],
}

impl Payload for SourceSelection {
    type Kind = ();
    fn kind(&self) {}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceCall {
    pub target: Target,
    pub request: Envelope<SourceSelection>,
    pub expires_unix_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceReply {
    pub responder: Target,
    pub response: Response<SourceDocument>,
}
