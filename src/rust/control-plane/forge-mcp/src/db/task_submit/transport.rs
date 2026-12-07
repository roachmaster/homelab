//! Runner submission transport and its injectable credential-free boundary.

use super::submitter::MAX_DISPATCH_BYTES;
use forge_core::io_client::IoClient;

use std::{path::PathBuf, time::Duration};

pub struct SubmitRequest {
    pub destination: &'static str,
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

pub(crate) struct RunnerSubmitClient {
    dispatch_url: String,
    credential_file: PathBuf,
    client: ureq::Agent,
}

impl RunnerSubmitClient {
    pub(crate) fn new(url: &str, credential: &std::path::Path) -> Self {
        let client = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .into();
        Self {
            dispatch_url: url.to_owned(),
            credential_file: credential.to_path_buf(),
            client,
        }
    }
}

impl IoClient for RunnerSubmitClient {
    type Request = SubmitRequest;
    type Response = SubmitResponse;
    type Error = SubmitTransportError;

    fn execute(&self, request: SubmitRequest) -> Result<SubmitResponse, SubmitTransportError> {
        let credential = crate::db::credential_file::read(&self.credential_file)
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
            .header("Forge-Destination", request.destination)
            .send(request.body.as_slice())
            .map_err(|_| SubmitTransportError::Unavailable)?;
        let status = response.status().as_u16();
        let body = if matches!(status, 200 | 202) {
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
