//! Wire codec for admitted agent routes. It maps verified bytes onto the
//! command sum and replies back; admission and handlers stay with the service.

use super::command::{AgentCommand, AgentReply, AgentRequest};
use forge_core::ingress::Envelope;
use forge_ide::managed_edit::IDE_MANAGED_WRITE;
use forge_ide::remote::{InspectCall, InspectCommand, ReportLimits, IDE_INSPECT};
use forge_ide::remote_source::{SourceCall, IDE_SOURCE};
use forge_remote::{NodeCall, RemoteError, NODE_INFO};
use forge_remote_https::managed_write::{ManagedCall, ManagedCodec};
use forge_remote_https::source::SourceCodec;
use forge_remote_https::{
    gateway::{GatewayCodec, NodeCodec, RequestMetadata},
    ide::IdeCodec,
};

pub(crate) struct Codec {
    ide: IdeCodec,
}
impl Codec {
    pub fn new(limits: ReportLimits) -> Result<Self, RemoteError> {
        Ok(Self {
            ide: IdeCodec::new(limits)?,
        })
    }
}
impl GatewayCodec for Codec {
    type Request = AgentRequest;
    type Response = AgentReply;
    fn decode(&self, meta: RequestMetadata, body: &[u8]) -> Result<AgentRequest, RemoteError> {
        if meta.header.route().version() != 1 {
            return Err(RemoteError::UnknownRoute);
        }
        match meta.header.route().destination() {
            NODE_INFO => {
                let NodeCall {
                    target,
                    request,
                    expires_unix_ms,
                } = NodeCodec.decode(meta, body)?;
                Ok(AgentRequest {
                    target,
                    request: Envelope::new(request.header, AgentCommand::NodeInfo),
                    expires: expires_unix_ms,
                })
            }
            IDE_INSPECT => {
                let InspectCall {
                    target,
                    request,
                    expires_unix_ms,
                } = self.ide.decode(meta, body)?;
                let InspectCommand::Project(project) = request.payload;
                Ok(AgentRequest {
                    target,
                    request: Envelope::new(request.header, AgentCommand::Inspect(project)),
                    expires: expires_unix_ms,
                })
            }
            IDE_SOURCE => {
                let SourceCall {
                    target,
                    request,
                    expires_unix_ms,
                } = SourceCodec.decode(meta, body)?;
                Ok(AgentRequest {
                    target,
                    request: Envelope::new(request.header, AgentCommand::Source(request.payload)),
                    expires: expires_unix_ms,
                })
            }
            IDE_MANAGED_WRITE => {
                let ManagedCall {
                    target,
                    request,
                    expires_unix_ms,
                } = ManagedCodec.decode(meta, body)?;
                Ok(AgentRequest {
                    target,
                    request: Envelope::new(request.header, AgentCommand::Write(request.payload)),
                    expires: expires_unix_ms,
                })
            }
            _ => Err(RemoteError::UnknownRoute),
        }
    }
    fn encode(
        &self,
        result: Result<AgentReply, RemoteError>,
        max: usize,
    ) -> Result<Vec<u8>, RemoteError> {
        match result {
            Ok(AgentReply::Node(reply)) => NodeCodec.encode(Ok(reply), max),
            Ok(AgentReply::Inspect(reply)) => self.ide.encode(Ok(*reply), max),
            Ok(AgentReply::Source(reply)) => SourceCodec.encode(Ok(reply), max),
            Ok(AgentReply::Write(reply)) => ManagedCodec.encode(Ok(reply), max),
            Err(error) => NodeCodec.encode(Err(error), max),
        }
    }
}
