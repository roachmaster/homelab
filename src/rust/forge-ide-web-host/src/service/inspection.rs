//! Consumer-owned inspection, source read, and managed write port contracts and adapters.

use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::io_client::IoClient;
use forge_core::provider::{InstanceProvider, Singleton};
use forge_core::task::Task;
use forge_ide::remote::{InspectCall, InspectReply, RemoteInspectInput, RemoteInspectTask};
use forge_ide::remote_source::{RemoteSourceInput, RemoteSourceTask, SourceReply};
use forge_remote::RemoteError;
use forge_remote_https::managed_write::{ManagedCall, ManagedReply, ManagedWriteClient};

/// Consumer-owned seam for the prepared remote inspection use case. Implementors
/// must preserve target, correlation, expiry and typed report validation. No locator.
pub trait InspectionPort {
    fn inspect(&self, input: RemoteInspectInput) -> Result<InspectReply, RemoteError>;
    /// Optional bounded read capability; old inspection-only consumers deny it.
    fn source(&self, _input: RemoteSourceInput) -> Result<SourceReply, RemoteError> {
        Err(RemoteError::Forbidden)
    }
    fn managed_write(&self, _input: ManagedCall) -> Result<ManagedReply, RemoteError> {
        Err(RemoteError::Forbidden)
    }
}

impl<C: forge_ide::remote::RemoteIdeClient> InspectionPort for RemoteInspectTask<C> {
    fn inspect(&self, input: RemoteInspectInput) -> Result<InspectReply, RemoteError> {
        self.run(input)
    }
}

pub(super) struct RemotePorts<I, S> {
    pub(super) inspect: RemoteInspectTask<I>,
    pub(super) source: RemoteSourceTask<S>,
    pub(super) write: ManagedWriteClient,
}

impl<
        I: forge_ide::remote::RemoteIdeClient,
        S: IoClient<
            Request = forge_ide::remote_source::SourceCall,
            Response = SourceReply,
            Error = RemoteError,
        >,
    > InspectionPort for RemotePorts<I, S>
{
    fn inspect(&self, input: RemoteInspectInput) -> Result<InspectReply, RemoteError> {
        self.inspect.run(input)
    }
    fn source(&self, input: RemoteSourceInput) -> Result<SourceReply, RemoteError> {
        self.source.run(input)
    }
    fn managed_write(&self, input: ManagedCall) -> Result<ManagedReply, RemoteError> {
        self.write.execute(input)
    }
}

pub(super) struct Provided<C>(pub(super) Singleton<C>);

impl<C: IoClient<Request = InspectCall, Response = InspectReply, Error = RemoteError>> IoClient
    for Provided<C>
{
    type Request = InspectCall;
    type Response = InspectReply;
    type Error = RemoteError;
    fn execute(&self, r: InspectCall) -> Result<InspectReply, RemoteError> {
        self.0
            .acquire()
            .unwrap_or_else(|never| match never {})
            .execute(r)
    }
}

pub(super) fn checked_source(
    port: &dyn InspectionPort,
    input: RemoteSourceInput,
) -> Result<SourceReply, RemoteError> {
    let reply = port.source(input.clone())?;
    let header = Header::new(
        RouteKey::new("ide.source", 1).expect("static route"),
        input.request_id,
    )
    .map_err(|_| RemoteError::InvalidResponse)?;
    let call = forge_ide::remote_source::SourceCall {
        target: input.target,
        request: Envelope::new(header, input.selection),
        expires_unix_ms: input.expires_unix_ms,
    };
    forge_ide::remote_source::validate_reply(&call, &reply)?;
    Ok(reply)
}
