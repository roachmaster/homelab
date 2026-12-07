//! Loopback Forge HTTP client (`127.0.0.1:18082`) over a plain `TcpStream`.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use serde_json::Value;

use super::error::{forge_error, ForgeError};
use super::TOKEN_PATH;

/// Typed runtime HTTP request executed across the `IoClient` boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeRequest {
    pub method: String,
    pub path: String,
    pub payload: Option<Value>,
}

impl RuntimeRequest {
    pub fn new(method: impl Into<String>, path: impl Into<String>, payload: Option<Value>) -> Self {
        Self {
            method: method.into(),
            path: path.into(),
            payload,
        }
    }
}

const LOCAL_FORGE_ENDPOINT: &str = "127.0.0.1:18082";
const LOCAL_FORGE_TIMEOUT: Duration = Duration::from_secs(185);

/// Default local Forge HTTP client (127.0.0.1:18082) over a plain `TcpStream`.
pub struct LocalForgeClient {
    token: String,
}

impl LocalForgeClient {
    pub fn new() -> Result<Self, ForgeError> {
        let token = std::fs::read_to_string(TOKEN_PATH)
            .map_err(|error| forge_error(error.to_string()))?
            .trim()
            .to_string();
        if token.is_empty() {
            return Err(forge_error("The local Forge token is empty".to_string()));
        }
        Ok(Self { token })
    }
}

impl IoClient for LocalForgeClient {
    type Request = RuntimeRequest;
    type Response = Value;
    type Error = ForgeError;

    fn execute(&self, request: RuntimeRequest) -> Result<Value, ForgeError> {
        let method = request.method.as_str();
        let path = request.path.as_str();
        let failed = |kind: &str| forge_error(format!("{method} {path} failed ({kind})"));
        let mut stream = TcpStream::connect(LOCAL_FORGE_ENDPOINT).map_err(|_| failed("OSError"))?;
        stream
            .set_read_timeout(Some(LOCAL_FORGE_TIMEOUT))
            .map_err(|_| failed("OSError"))?;
        stream
            .set_write_timeout(Some(LOCAL_FORGE_TIMEOUT))
            .map_err(|_| failed("OSError"))?;
        let body = request.payload.as_ref().map(Value::to_string);
        let mut wire = format!(
            "{method} {path} HTTP/1.1\r\nHost: {LOCAL_FORGE_ENDPOINT}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nConnection: close\r\n",
            self.token
        );
        if let Some(body) = &body {
            wire.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        wire.push_str("\r\n");
        stream
            .write_all(wire.as_bytes())
            .and_then(|_| {
                if let Some(body) = &body {
                    stream.write_all(body.as_bytes())?;
                }
                stream.flush()
            })
            .map_err(|_| failed("OSError"))?;
        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .map_err(|_| failed("OSError"))?;
        let split = raw
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .ok_or_else(|| failed("HTTPException"))?;
        let head = String::from_utf8_lossy(&raw[..split]).into_owned();
        let status: u32 = head
            .split_whitespace()
            .nth(1)
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| failed("HTTPException"))?;
        if !(200..300).contains(&status) {
            return Err(forge_error(format!(
                "{method} {path} returned HTTP {status}"
            )));
        }
        let data = &raw[split + 4..];
        if data.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(data).map_err(|_| failed("ValueError"))
    }
}

/// Repeatable factory that constructs the loopback `LocalForgeClient`.
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalForgeClientFactory;

impl Factory<LocalForgeClient> for LocalForgeClientFactory {
    type Error = ForgeError;

    fn create(&self) -> Result<LocalForgeClient, ForgeError> {
        LocalForgeClient::new()
    }
}
