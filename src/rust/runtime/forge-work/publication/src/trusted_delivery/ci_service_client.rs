//! Loopback HTTP client for `forge-ci-service` (`/forge/v1/dispatch`),
//! replacing Jenkins CLI calls for both branch and main verification.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Component, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use forge_ci_common::native_policy::{
    native_manifest_sha256_for_policy, native_policy_sha256, NATIVE_PROFILE,
};
use forge_ci_common::strict_json::strict_parse;
use serde_json::{json, Value};

use crate::publication::durable_files::read_private;
use crate::publication::trusted_delivery::{DeliveryError, DeliveryResult};

const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const IO_TIMEOUT: Duration = Duration::from_secs(15);

static REQUEST_SEQ: AtomicU64 = AtomicU64::new(1);

/// Validated `forge-ci-service` loopback endpoint and private bearer token file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiServiceConfig {
    pub endpoint: String,
    pub token_file: PathBuf,
}

impl CiServiceConfig {
    /// Parse `{ "endpoint": "http://127.0.0.1:<port>", "token_file": "/abs/path" }`.
    pub fn parse(raw: &Value) -> DeliveryResult<Self> {
        let obj = raw
            .as_object()
            .ok_or_else(|| DeliveryError::value("Invalid ci_service configuration"))?;
        if obj.len() != 2 || !obj.contains_key("endpoint") || !obj.contains_key("token_file") {
            return Err(DeliveryError::value(
                "Invalid ci_service configuration fields",
            ));
        }
        let raw_endpoint = raw["endpoint"].as_str().unwrap_or_default().trim();
        let endpoint = validate_loopback_endpoint(raw_endpoint)?;
        let raw_token = raw["token_file"].as_str().unwrap_or_default();
        let token_file = PathBuf::from(raw_token);
        if raw_token.is_empty()
            || !token_file.is_absolute()
            || token_file
                .components()
                .any(|part| part == Component::ParentDir)
        {
            return Err(DeliveryError::value(
                "ci_service token_file must be an explicit absolute path",
            ));
        }
        Ok(Self {
            endpoint,
            token_file,
        })
    }

    pub fn socket_addr(&self) -> DeliveryResult<SocketAddr> {
        let host_port = self
            .endpoint
            .strip_prefix("http://")
            .ok_or_else(|| DeliveryError::value("Invalid ci_service endpoint"))?;
        host_port
            .parse::<SocketAddr>()
            .map_err(|_| DeliveryError::value("Invalid ci_service socket address"))
    }

    /// Read and validate the bearer token without following symlinks.
    pub fn read_token(&self) -> DeliveryResult<String> {
        let raw = read_private(&self.token_file, 4096, None).map_err(DeliveryError::value)?;
        let text = String::from_utf8(raw)
            .map_err(|_| DeliveryError::value("ci_service token_file must be valid UTF-8"))?;
        let trimmed = text.trim();
        if trimmed.len() < 16 || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(DeliveryError::value(
                "ci_service bearer token must be at least 16 non-whitespace characters",
            ));
        }
        Ok(trimmed.to_string())
    }
}

fn validate_loopback_endpoint(raw: &str) -> DeliveryResult<String> {
    let trimmed = raw.strip_suffix('/').unwrap_or(raw);
    let rest = trimmed.strip_prefix("http://127.0.0.1:").ok_or_else(|| {
        DeliveryError::value("ci_service endpoint must use http://127.0.0.1:<port>")
    })?;
    let port: u16 = rest
        .parse()
        .map_err(|_| DeliveryError::value("Invalid ci_service loopback port"))?;
    if port == 0 {
        return Err(DeliveryError::value("ci_service port must be non-zero"));
    }
    Ok(format!("http://127.0.0.1:{port}"))
}

fn parse_gate_manifest_ref(gate: &str) -> DeliveryResult<(&str, &str)> {
    let (profile, scope) = gate
        .split_once(':')
        .ok_or_else(|| DeliveryError::value("Invalid FORGE_GATE_MANIFEST reference"))?;
    if profile.is_empty() || scope.is_empty() {
        return Err(DeliveryError::value(
            "Invalid FORGE_GATE_MANIFEST reference",
        ));
    }
    Ok((profile, scope))
}

fn map_service_result(status: &str) -> Option<&'static str> {
    match status {
        "passed" => Some("SUCCESS"),
        "cancelled" => Some("ABORTED"),
        "failed" | "timed_out" | "interrupted" => Some("FAILURE"),
        _ => None,
    }
}

/// Loopback dispatcher talking directly to `forge-ci-service`'s `/forge/v1/dispatch`.
pub struct CiServiceClient {
    config: CiServiceConfig,
    policy_sha256: String,
}

impl CiServiceClient {
    pub fn new(config: CiServiceConfig) -> Self {
        Self::for_policy(config, None)
    }

    pub(super) fn for_policy(config: CiServiceConfig, policy: Option<&str>) -> Self {
        Self {
            config,
            policy_sha256: policy
                .map(String::from)
                .unwrap_or_else(native_policy_sha256),
        }
    }

    pub fn submit(&self, parameters: &Value) -> DeliveryResult<i64> {
        let action_id = parameters["FORGE_ACTION_ID"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| DeliveryError::value("Missing FORGE_ACTION_ID"))?;
        let gate_ref = parameters["FORGE_GATE_MANIFEST"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| DeliveryError::value("Missing FORGE_GATE_MANIFEST"))?;
        let (profile, branch_scope) = parse_gate_manifest_ref(gate_ref)?;
        let manifest_sha = if profile == NATIVE_PROFILE {
            Some(
                native_manifest_sha256_for_policy(branch_scope, &self.policy_sha256)
                    .map_err(DeliveryError::value)?,
            )
        } else {
            None
        };
        let correlation_id = parameters["FORGE_CORRELATION_ID"]
            .as_str()
            .filter(|s| !s.is_empty());

        let mut payload = json!({
            "action_id": action_id,
            "branch_scope": branch_scope,
            "verification_profile": profile,
        });
        if let Some(sha) = manifest_sha {
            payload["gate_manifest_sha256"] = json!(sha);
        }

        let (status, body) = self.dispatch("ci.verifier.submit", &payload, correlation_id)?;
        if status != 200 && status != 202 {
            return Err(DeliveryError::value(format!(
                "forge-ci-service submit rejected request ({status}): {}",
                body["detail"].as_str().unwrap_or("unknown")
            )));
        }
        let run_number = body["payload"]["run"]["run_number"]
            .as_i64()
            .filter(|n| *n >= 1)
            .ok_or_else(|| DeliveryError::value("Invalid forge-ci-service submit receipt"))?;
        Ok(run_number)
    }

    pub fn find(&self, job: &str, expected: &Value) -> DeliveryResult<Option<(String, Value)>> {
        let action_id = expected["FORGE_ACTION_ID"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| DeliveryError::value("Missing FORGE_ACTION_ID"))?;
        let expected_gate = expected["FORGE_GATE_MANIFEST"].as_str().unwrap_or_default();
        let correlation_id = expected["FORGE_CORRELATION_ID"]
            .as_str()
            .filter(|s| !s.is_empty());

        let (status, body) = self
            .dispatch(
                "ci.verifier.status",
                &json!({ "action_id": action_id }),
                correlation_id,
            )
            .map_err(|err| match err {
                DeliveryError::Value(msg) if msg.contains("connect") => {
                    DeliveryError::Unavailable("forge-ci-service observation unavailable".into())
                }
                other => other,
            })?;
        if status == 404 {
            return Ok(None);
        }
        if status != 200 {
            return Err(DeliveryError::Unavailable(format!(
                "forge-ci-service status unavailable ({status})"
            )));
        }
        let run = &body["payload"]["run"];
        if run["action_id"].as_str() != Some(action_id)
            || (!expected_gate.is_empty()
                && run["gate_profile_ref"].as_str() != Some(expected_gate))
        {
            return Err(DeliveryError::value(
                "forge-ci-service run identity mismatch",
            ));
        }
        if run["verification_profile"].as_str() == Some(NATIVE_PROFILE) {
            let scope = run["branch_scope"].as_str().unwrap_or_default();
            let expected_sha = native_manifest_sha256_for_policy(scope, &self.policy_sha256)
                .map_err(DeliveryError::value)?;
            if run["gate_manifest_sha256"].as_str() != Some(expected_sha.as_str()) {
                return Err(DeliveryError::value(
                    "forge-ci-service gate manifest digest mismatch",
                ));
            }
        }
        let run_number = run["run_number"]
            .as_i64()
            .filter(|n| *n >= 1)
            .ok_or_else(|| DeliveryError::value("Invalid forge-ci-service run_number"))?;
        let run_status = run["status"].as_str().unwrap_or_default();
        if run_status == "queued" {
            return Ok(Some((
                "queue".to_string(),
                json!({
                    "id": run_number,
                    "job": job,
                    "parameters": expected,
                }),
            )));
        }
        let building = run_status == "running";
        let result = if building {
            Value::Null
        } else {
            Value::String(
                map_service_result(run_status)
                    .unwrap_or("FAILURE")
                    .to_string(),
            )
        };
        Ok(Some((
            "build".to_string(),
            json!({
                "number": run_number,
                "queue_id": run_number,
                "building": building,
                "result": result,
                "parameters": expected,
            }),
        )))
    }

    pub fn stop(&self, queue: Option<i64>, build: Option<i64>) -> DeliveryResult<Value> {
        let Some(run_number) = build.or(queue).filter(|n| *n >= 1) else {
            return Ok(Value::Null);
        };
        let (status, body) = self.dispatch(
            "ci.verifier.cancel",
            &json!({ "run_number": run_number }),
            None,
        )?;
        if status == 404 {
            return Ok(Value::Null);
        }
        if status != 200 {
            return Err(DeliveryError::value(format!(
                "forge-ci-service cancel rejected request ({status})"
            )));
        }
        Ok(body["payload"].clone())
    }

    pub fn queue_cancelled_without_build(&self, queue_id: i64) -> DeliveryResult<bool> {
        let (status, body) = self.dispatch(
            "ci.verifier.status",
            &json!({ "run_number": queue_id }),
            None,
        )?;
        if status != 200 {
            return Ok(false);
        }
        let run = &body["payload"]["run"];
        Ok(run["status"].as_str() == Some("cancelled") && run["started_at_ms"].is_null())
    }

    fn dispatch(
        &self,
        destination: &str,
        payload: &Value,
        correlation_id: Option<&str>,
    ) -> DeliveryResult<(u16, Value)> {
        let addr = self.config.socket_addr()?;
        let token = self.config.read_token()?;
        let req_id = format!("pub-{}", REQUEST_SEQ.fetch_add(1, Ordering::Relaxed));
        let body = serde_json::to_vec(payload)
            .map_err(|e| DeliveryError::value(format!("encode dispatch body: {e}")))?;

        let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).map_err(|err| {
            DeliveryError::Unavailable(format!("forge-ci-service connect failed: {err}"))
        })?;
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));

        let mut head = format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\n\
             Host: {addr}\r\n\
             Connection: close\r\n\
             Authorization: Bearer {token}\r\n\
             Content-Type: application/json\r\n\
             Content-Length: {}\r\n\
             Forge-Envelope-Version: 1\r\n\
             Forge-Contract-Version: 1\r\n\
             Forge-Destination: {destination}\r\n\
             Forge-Request-Id: {req_id}\r\n",
            body.len()
        );
        if let Some(corr) = correlation_id {
            head.push_str(&format!("Forge-Correlation-Id: {corr}\r\n"));
        }
        head.push_str("\r\n");

        stream
            .write_all(head.as_bytes())
            .and_then(|_| stream.write_all(&body))
            .map_err(|err| {
                DeliveryError::Unavailable(format!("forge-ci-service write failed: {err}"))
            })?;

        let mut raw = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if raw.len().saturating_add(n) > MAX_RESPONSE_BYTES {
                        return Err(DeliveryError::value("Oversized forge-ci-service response"));
                    }
                    raw.extend_from_slice(&chunk[..n]);
                }
                Err(err) => {
                    return Err(DeliveryError::Unavailable(format!(
                        "forge-ci-service read failed: {err}"
                    )));
                }
            }
        }
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or_else(|| DeliveryError::value("Malformed forge-ci-service HTTP response"))?;
        let header_text = std::str::from_utf8(&raw[..split])
            .map_err(|_| DeliveryError::value("Malformed forge-ci-service response headers"))?;
        let status = header_text
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .ok_or_else(|| DeliveryError::value("Malformed forge-ci-service status line"))?;
        let parsed = strict_parse(&raw[split + 4..])
            .map_err(|_| DeliveryError::value("Malformed forge-ci-service JSON response"))?;
        Ok((status, parsed))
    }
}
