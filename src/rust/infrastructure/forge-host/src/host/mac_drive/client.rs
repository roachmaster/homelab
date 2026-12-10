//! Claim and settlement client port supporting both direct in-process `DrivePacketService`
//! and remote Mac mini HTTP `POST /forge/v1/dispatch` (`claim` / `settle`).

use forge_work::drive_packet::{
    decode_claim_response, decode_settled_response, encode_claim_request, encode_settle_request,
    DrivePacketClaimDisposition, DrivePacketClaimInput, DrivePacketDispatchPort, DrivePacketError,
    DrivePacketSettleInput, DrivePacketSettled, DRIVE_PACKET_CLAIM_DESTINATION,
    DRIVE_PACKET_SETTLE_DESTINATION, MAX_REQUEST_BYTES,
};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const MAX_DISPATCH_RESPONSE_BYTES: u64 = 256 * 1024;

/// Narrow client port used by `MacDriveIngestWorker` to claim and settle Drive packet jobs.
pub trait DrivePacketClientPort: Send + Sync {
    fn claim(
        &self,
        input: DrivePacketClaimInput,
    ) -> Result<DrivePacketClaimDisposition, DrivePacketError>;

    fn settle(&self, input: DrivePacketSettleInput)
        -> Result<DrivePacketSettled, DrivePacketError>;
}

impl<T> DrivePacketClientPort for Arc<T>
where
    T: DrivePacketDispatchPort + ?Sized,
{
    fn claim(
        &self,
        input: DrivePacketClaimInput,
    ) -> Result<DrivePacketClaimDisposition, DrivePacketError> {
        (**self).claim(input)
    }

    fn settle(
        &self,
        input: DrivePacketSettleInput,
    ) -> Result<DrivePacketSettled, DrivePacketError> {
        (**self).settle(input)
    }
}

/// Canonical `/forge/v1/dispatch` HTTP client authenticated with `drive-packet.token`.
pub struct HttpDrivePacketClient {
    dispatch_url: String,
    credential_file: PathBuf,
    agent: ureq::Agent,
}

impl HttpDrivePacketClient {
    pub fn new(dispatch_url: impl Into<String>, credential_file: &Path) -> Self {
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(15)))
            .build()
            .into();
        Self {
            dispatch_url: dispatch_url.into(),
            credential_file: credential_file.to_path_buf(),
            agent,
        }
    }

    fn post_dispatch(
        &self,
        destination: &'static str,
        request_id: &str,
        body: &Value,
    ) -> Result<Value, DrivePacketError> {
        let raw_token = std::fs::read_to_string(&self.credential_file).map_err(|e| {
            DrivePacketError::Unavailable(format!("cannot read drive packet credential: {e}"))
        })?;
        let token = raw_token.trim();
        if !(32..=128).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(DrivePacketError::rejected(
                401,
                "denied",
                "drive packet credential file must contain 32..=128 hex characters",
            ));
        }

        let payload = serde_json::to_vec(body)
            .map_err(|e| DrivePacketError::invalid(format!("request encoding failed: {e}")))?;
        if payload.len() > MAX_REQUEST_BYTES {
            return Err(DrivePacketError::invalid(
                "dispatch request exceeds 32 KiB limit",
            ));
        }

        let mut response = self
            .agent
            .post(&self.dispatch_url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .header("Forge-Envelope-Version", "1")
            .header("Forge-Contract-Version", "1")
            .header("Forge-Destination", destination)
            .header("Forge-Request-Id", request_id)
            .send(payload.as_slice())
            .map_err(|e| {
                DrivePacketError::Unavailable(format!("runner dispatch unreachable: {e}"))
            })?;

        let status = response.status().as_u16();
        let resp_bytes = response
            .body_mut()
            .with_config()
            .limit(MAX_DISPATCH_RESPONSE_BYTES)
            .read_to_vec()
            .map_err(|e| {
                DrivePacketError::Unavailable(format!("cannot read runner response body: {e}"))
            })?;
        let parsed: Value = serde_json::from_slice(&resp_bytes).unwrap_or(Value::Null);

        if status == 200 {
            return Ok(parsed);
        }
        let reason = parsed
            .pointer("/event/reason")
            .and_then(Value::as_str)
            .or_else(|| parsed.get("error").and_then(Value::as_str))
            .unwrap_or("runner rejected drive packet dispatch");
        match status {
            400 => Err(DrivePacketError::invalid(reason)),
            401 | 403 => Err(DrivePacketError::rejected(status, "denied", reason)),
            404 => Err(DrivePacketError::rejected(404, "not_found", reason)),
            409 => Err(DrivePacketError::rejected(409, "conflict", reason)),
            _ => Err(DrivePacketError::Unavailable(format!(
                "runner returned HTTP {status}: {reason}"
            ))),
        }
    }
}

impl DrivePacketClientPort for HttpDrivePacketClient {
    fn claim(
        &self,
        input: DrivePacketClaimInput,
    ) -> Result<DrivePacketClaimDisposition, DrivePacketError> {
        let body = encode_claim_request(&input);
        let resp = self.post_dispatch(DRIVE_PACKET_CLAIM_DESTINATION, &input.request_id, &body)?;
        decode_claim_response(&resp)
    }

    fn settle(
        &self,
        input: DrivePacketSettleInput,
    ) -> Result<DrivePacketSettled, DrivePacketError> {
        let body = encode_settle_request(&input);
        let resp = self.post_dispatch(DRIVE_PACKET_SETTLE_DESTINATION, &input.request_id, &body)?;
        decode_settled_response(&resp)
    }
}
