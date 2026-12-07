//! Line-framed JSON-RPC connection and RPC process lifecycle.

use serde_json::{Map, Value};
use std::time::{Duration, Instant};

use super::failure::{ProviderFailure, ProviderResult};
use super::json::parse_strict_json;
use super::port::{GroupSignal, MetadataProcess, ProcessPorts, StreamEvent, StreamKind};

const MAX_FRAME: usize = 256 * 1024;
const MAX_STREAM: usize = 1024 * 1024;

/// The line-framed JSON-RPC connection over a spawned process
/// (_Connection in usage_rpc.py).
pub struct Connection<'a> {
    process: &'a mut dyn MetadataProcess,
    deadline: Instant,
    buffer: Vec<u8>,
    seen: usize,
    stderr_open: bool,
}

impl<'a> Connection<'a> {
    pub fn new(process: &'a mut dyn MetadataProcess, timeout: Duration) -> Connection<'a> {
        Connection {
            process,
            deadline: Instant::now() + timeout,
            buffer: Vec::new(),
            seen: 0,
            stderr_open: true,
        }
    }

    pub fn line(&mut self) -> ProviderResult<Vec<u8>> {
        loop {
            if let Some(end) = self.buffer.iter().position(|byte| *byte == b'\n') {
                if end > MAX_FRAME {
                    return Err(ProviderFailure::new("response_limit"));
                }
                let line = self.buffer[..end].to_vec();
                self.buffer.drain(..end + 1);
                return Ok(line);
            }
            if self.buffer.len() > MAX_FRAME {
                return Err(ProviderFailure::new("response_limit"));
            }
            let remaining = self
                .deadline
                .checked_duration_since(Instant::now())
                .unwrap_or(Duration::ZERO);
            if remaining.is_zero() {
                return Err(ProviderFailure::new("timeout"));
            }
            let Some((kind, event)) = self.process.next_event(remaining) else {
                return Err(ProviderFailure::new("timeout"));
            };
            match event {
                StreamEvent::Eof => match kind {
                    StreamKind::Stdout => return Err(ProviderFailure::unavailable()),
                    StreamKind::Stderr => self.stderr_open = false,
                },
                StreamEvent::Chunk(data) => {
                    self.seen += data.len();
                    if self.seen > MAX_STREAM {
                        return Err(ProviderFailure::new("response_limit"));
                    }
                    if kind == StreamKind::Stdout {
                        self.buffer.extend_from_slice(&data);
                    }
                    // stderr is deliberately drained but never retained
                    // or forwarded.
                }
            }
        }
    }

    pub fn send(&mut self, value: &Value) -> ProviderResult<()> {
        let mut bytes = serde_json::to_string(value)
            .map_err(|_| ProviderFailure::unavailable())?
            .into_bytes();
        bytes.push(b'\n');
        self.process.write_stdin(&bytes)
    }

    pub fn request(
        &mut self,
        request_id: i64,
        method: &str,
        params: Option<Value>,
    ) -> ProviderResult<Value> {
        let mut request = Map::new();
        request.insert("id".into(), Value::from(request_id));
        request.insert("method".into(), Value::String(method.to_string()));
        if let Some(params) = params {
            request.insert("params".into(), params);
        }
        self.send(&Value::Object(request))?;
        for _ in 0..128 {
            let line = self.line()?;
            let Some(item) = parse_strict_json(&line) else {
                return Err(ProviderFailure::new("malformed_metadata"));
            };
            let Some(object) = item.as_object() else {
                return Err(ProviderFailure::new("malformed_metadata"));
            };
            if object.contains_key("method") {
                if let Some(id) = object.get("id") {
                    // No authentication, approval, process or filesystem
                    // request from a provider can execute through this
                    // metadata channel.
                    let mut error = Map::new();
                    error.insert("code".into(), Value::from(-32601));
                    error.insert(
                        "message".into(),
                        Value::String("Unsupported metadata client request".to_string()),
                    );
                    let mut reply = Map::new();
                    reply.insert("id".into(), id.clone());
                    reply.insert("error".into(), Value::Object(error));
                    self.send(&Value::Object(reply))?;
                }
                continue;
            }
            if object.get("id").and_then(Value::as_i64) != Some(request_id) {
                continue;
            }
            if object.contains_key("error") {
                return Err(ProviderFailure::unavailable());
            }
            match object.get("result") {
                Some(result) if result.is_object() => return Ok(result.clone()),
                _ => return Err(ProviderFailure::new("malformed_metadata")),
            }
        }
        Err(ProviderFailure::new("response_limit"))
    }
}

/// Stop an RPC process: close stdin, TERM then KILL the owned group,
/// and reap — without polling the leader before signaling, so its PID
/// stays reserved against reuse (_stop in usage_rpc.py).
pub fn stop_rpc_process(
    ports: &ProcessPorts,
    process: &mut dyn MetadataProcess,
) -> ProviderResult<()> {
    process.close_stdin();
    let pid = process.pid();
    let _ = ports.system.signal_group(pid, GroupSignal::Term);
    ports.sleep(Duration::from_millis(50));
    let _ = ports.system.signal_group(pid, GroupSignal::Kill);
    let result = process.wait(Duration::from_secs(2));
    process.close_streams();
    result.map(|_| ())
}
