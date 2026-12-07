//! Staged IDE inspect client. Registration validates shape only; the factory
//! builds the retained mTLS transport and the typed `IoClient`.

use super::codec::{IdeCodec, Payload, Request};
use crate::{assembly, gateway::RequestMetadata, wire, AssemblyError, ClientConfig, HttpsClient};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_ide::remote::{
    InspectCall, InspectCommand, InspectReply, ReportLimits, CONTRACT_VERSION, IDE_INSPECT,
};
use forge_remote::RemoteError;

#[derive(Clone, Debug)]
pub struct IdeClientConfig {
    pub transport: ClientConfig,
    pub report_limits: ReportLimits,
    pub max_response_bytes: usize,
}
pub struct IdeClientFactory {
    config: IdeClientConfig,
}
pub fn register_ide_client(
    id: impl Into<String>,
    config: IdeClientConfig,
) -> Result<PreparedGroup<IdeClientFactory>, AssemblyError> {
    assembly::validate_client_config(&config.transport)?;
    config
        .report_limits
        .validate()
        .map_err(|_| AssemblyError::Configuration)?;
    if !(256..=16 * 1024 * 1024).contains(&config.max_response_bytes) {
        return Err(AssemblyError::Configuration);
    }
    let id = id.into();
    PreparedGroup::new(id.clone(), &[&id], &[], IdeClientFactory { config })
        .map_err(AssemblyError::Registration)
}
impl Factory<HttpsIdeClient> for IdeClientFactory {
    type Error = AssemblyError;
    fn create(&self) -> Result<HttpsIdeClient, AssemblyError> {
        Ok(HttpsIdeClient {
            client: assembly::create_client(&self.config.transport)?,
            codec: IdeCodec::new(self.config.report_limits)
                .map_err(|_| AssemblyError::Configuration)?,
            max_response_bytes: self.config.max_response_bytes,
        })
    }
}
pub struct HttpsIdeClient {
    client: HttpsClient,
    codec: IdeCodec,
    max_response_bytes: usize,
}
impl IoClient for HttpsIdeClient {
    type Request = InspectCall;
    type Response = InspectReply;
    type Error = RemoteError;
    fn execute(&self, call: InspectCall) -> Result<InspectReply, RemoteError> {
        if call.request.header.route().destination() != IDE_INSPECT
            || call.request.header.route().version() != CONTRACT_VERSION
        {
            return Err(RemoteError::InvalidRequest);
        }
        let InspectCommand::Project(ref alias) = call.request.payload;
        let bytes = wire::to_json(
            &Request {
                payload: Payload::Project {
                    alias: alias.as_str().into(),
                },
            },
            4096,
        )?;
        let metadata = RequestMetadata {
            target: call.target.clone(),
            header: call.request.header.clone(),
            expires_unix_ms: call.expires_unix_ms,
        };
        let deadline = self.client.call_deadline(call.expires_unix_ms)?;
        let bytes = self
            .client
            .exchange(&metadata, bytes, self.max_response_bytes)?;
        let result = self.codec.decode_reply(&bytes, &call);
        crate::transport::check_completed_deadline(deadline, call.expires_unix_ms)?;
        result
    }
}
