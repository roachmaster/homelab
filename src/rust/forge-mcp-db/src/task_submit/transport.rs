//! Runner submission transport and its injectable credential-free boundary.

use super::{Config, MAX_DISPATCH_BYTES};
use forge_core::io_client::IoClient;
use forge_mcp::WORK_SUBMIT_DESTINATION;
use std::{path::PathBuf, time::Duration};

pub struct SubmitRequest {
    pub request_id: String,
    pub body: Vec<u8>,
}

pub struct SubmitResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitTransportError {
    Credential,
    Unavailable,
}

pub type SubmitClient = dyn IoClient<Request = SubmitRequest, Response = SubmitResponse, Error = SubmitTransportError>
    + Send
    + Sync;

pub(super) struct RunnerSubmitClient {
    dispatch_url: String,
    credential_file: PathBuf,
    client: ureq::Agent,
}

impl RunnerSubmitClient {
    pub(super) fn new(config: &Config) -> Self {
        let client = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .into();
        Self {
            dispatch_url: config.dispatch_url.clone(),
            credential_file: config.credential_file.clone(),
            client,
        }
    }
}

impl IoClient for RunnerSubmitClient {
    type Request = SubmitRequest;
    type Response = SubmitResponse;
    type Error = SubmitTransportError;

    fn execute(&self, request: SubmitRequest) -> Result<SubmitResponse, SubmitTransportError> {
        let credential = crate::credential_file::read(&self.credential_file)
            .map_err(|_| SubmitTransportError::Credential)?;
        let token = std::str::from_utf8(&credential)
            .ok()
            .map(str::trim)
            .filter(|token| {
                (32..=128).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_hexdigit())
            })
            .ok_or(SubmitTransportError::Credential)?;
        let mut response = self
            .client
            .post(&self.dispatch_url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .header("Forge-Envelope-Version", "1")
            .header("Forge-Contract-Version", "1")
            .header("Forge-Request-Id", &request.request_id)
            .header("Forge-Destination", WORK_SUBMIT_DESTINATION)
            .send(request.body.as_slice())
            .map_err(|_| SubmitTransportError::Unavailable)?;
        let status = response.status().as_u16();
        let body = if status == 202 {
            response
                .body_mut()
                .with_config()
                .limit(MAX_DISPATCH_BYTES as u64)
                .read_to_vec()
                .map_err(|_| SubmitTransportError::Unavailable)?
        } else {
            Vec::new()
        };
        Ok(SubmitResponse { status, body })
    }
}
