//! Application-owned command and reply sums. Admission and routing stay with
//! the service; these types only name the selected operations and replies.

use forge_core::ingress::{Envelope, Payload};
use forge_ide::assembly::ProjectAlias;
use forge_ide::managed_edit::ManagedWriteRequest;
use forge_ide::remote::InspectReply;
use forge_ide::remote_source::{SourceReply, SourceSelection};
use forge_remote::{NodeReply, Target};
use forge_remote_https::managed_write::ManagedReply;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Node,
    Inspect,
    Source,
    Write,
}
pub(crate) enum AgentCommand {
    NodeInfo,
    Inspect(ProjectAlias),
    Source(SourceSelection),
    Write(ManagedWriteRequest),
}
impl Payload for AgentCommand {
    type Kind = Kind;
    fn kind(&self) -> Kind {
        match self {
            Self::NodeInfo => Kind::Node,
            Self::Inspect(_) => Kind::Inspect,
            Self::Source(_) => Kind::Source,
            Self::Write(_) => Kind::Write,
        }
    }
}
pub(crate) struct AgentRequest {
    pub(super) target: Target,
    pub(super) request: Envelope<AgentCommand>,
    pub(super) expires: u64,
}
pub(crate) enum AgentReply {
    Node(NodeReply),
    Inspect(Box<InspectReply>),
    Source(SourceReply),
    Write(ManagedReply),
}
