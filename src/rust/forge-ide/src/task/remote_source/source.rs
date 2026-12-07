//! Remote source fetch task over an injected transport client.

use super::contract::{SourceCall, SourceReply, SourceSelection, IDE_SOURCE};
use super::validate::{validate_reply, validate_selection};
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::io_client::IoClient;
use forge_core::task::Task;
use forge_remote::{RemoteError, Target};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteSourceInput {
    pub target: Target,
    pub selection: SourceSelection,
    pub request_id: String,
    pub expires_unix_ms: u64,
}

pub struct RemoteSourceTask<C>(C);

impl<C> RemoteSourceTask<C> {
    pub fn new(client: C) -> Self {
        Self(client)
    }
}

impl<C: IoClient<Request = SourceCall, Response = SourceReply, Error = RemoteError>> Task
    for RemoteSourceTask<C>
{
    type Input = RemoteSourceInput;
    type Output = SourceReply;
    type Error = RemoteError;
    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        validate_selection(&input.selection)?;
        let header = Header::new(
            RouteKey::new(IDE_SOURCE, 1).expect("static route"),
            input.request_id,
        )
        .map_err(|_| RemoteError::InvalidRequest)?;
        let call = SourceCall {
            target: input.target,
            request: Envelope::new(header, input.selection),
            expires_unix_ms: input.expires_unix_ms,
        };
        let reply = self.0.execute(call.clone())?;
        validate_reply(&call, &reply)?;
        Ok(reply)
    }
}
