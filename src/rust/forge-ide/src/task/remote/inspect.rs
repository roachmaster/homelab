//! Remote project inspection task over an injected `RemoteIdeClient`.

use super::contract::{
    InspectCall, InspectCommand, InspectReply, ProjectAlias, RemoteIdeClient, RemoteInspectError,
    CONTRACT_VERSION, IDE_INSPECT,
};
use super::validate::{validate_reply, ReportLimits};
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::io_client::IoClient;
use forge_core::task::Task;
use forge_remote::Target;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteInspectInput {
    pub target: Target,
    pub project: ProjectAlias,
    pub request_id: String,
    pub correlation_id: Option<String>,
    pub expires_unix_ms: u64,
}

pub struct RemoteInspectTask<C> {
    client: C,
    limits: ReportLimits,
}

impl<C> RemoteInspectTask<C> {
    pub fn new(client: C, limits: ReportLimits) -> Result<Self, RemoteInspectError> {
        Ok(Self {
            client,
            limits: limits.validate()?,
        })
    }
}

impl<C: RemoteIdeClient> Task for RemoteInspectTask<C> {
    type Input = RemoteInspectInput;
    type Output = InspectReply;
    type Error = RemoteInspectError;
    fn run(&self, input: RemoteInspectInput) -> Result<InspectReply, RemoteInspectError> {
        let mut header = Header::new(
            RouteKey::new(IDE_INSPECT, CONTRACT_VERSION).expect("static route"),
            input.request_id,
        )
        .map_err(|_| RemoteInspectError::InvalidRequest)?;
        if let Some(id) = input.correlation_id {
            header = header
                .with_correlation_id(id)
                .map_err(|_| RemoteInspectError::InvalidRequest)?;
        }
        let call = InspectCall {
            target: input.target,
            request: Envelope::new(header, InspectCommand::Project(input.project)),
            expires_unix_ms: input.expires_unix_ms,
        };
        let reply = self.client.execute(call.clone())?;
        validate_reply(&call, &reply, self.limits)?;
        Ok(reply)
    }
}
