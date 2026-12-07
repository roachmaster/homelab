//! Driven `IoClient` ports for filesystem and local llama-server HTTP access.

use crate::model::ChatMessage;
#[cfg(feature = "http")]
use forge_core::io_client::IoClient;
use std::fmt;

mod fs;

pub use fs::{FsError, FsRequest, FsResponse, SystemFsClient};

/// LLM server operations required by `forge-design-forge`.
#[derive(Clone, Debug, PartialEq)]
pub enum LlmRequest {
    ChatCompletion {
        url: String,
        model: String,
        messages: Vec<ChatMessage>,
        temperature: f32,
        max_tokens: usize,
        timeout_secs: u64,
    },
    EraseSlot {
        slots_url: String,
        timeout_secs: u64,
    },
}

/// Typed responses from the LLM server `IoClient`.
#[derive(Clone, Debug, PartialEq)]
pub enum LlmResponse {
    Completion {
        content: String,
        finish_reason: Option<String>,
        elapsed_secs: f64,
    },
    SlotErased {
        http_status: Option<u16>,
        body: String,
    },
}

/// Errors produced by the LLM server `IoClient`.
#[derive(Clone, Debug, PartialEq)]
pub enum LlmError {
    Timeout { elapsed_secs: f64 },
    Transport(String),
    Protocol(String),
}

impl fmt::Display for LlmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout { elapsed_secs } => {
                write!(f, "LLM request timed out after {elapsed_secs:.1}s")
            }
            Self::Transport(msg) => write!(f, "LLM transport error: {msg}"),
            Self::Protocol(msg) => write!(f, "LLM protocol error: {msg}"),
        }
    }
}

impl std::error::Error for LlmError {}

/// Production HTTP adapter for the local `llama-server` over `ureq` (opt-in `http` feature).
#[cfg(feature = "http")]
#[derive(Clone, Copy, Debug, Default)]
pub struct UreqLlmClient;

#[cfg(feature = "http")]
impl IoClient for UreqLlmClient {
    type Request = LlmRequest;
    type Response = LlmResponse;
    type Error = LlmError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        use std::time::{Duration, Instant};

        match request {
            LlmRequest::ChatCompletion {
                url,
                model,
                messages,
                temperature,
                max_tokens,
                timeout_secs,
            } => {
                let agent = ureq::Agent::new_with_config(
                    ureq::config::Config::builder()
                        .timeout_global(Some(Duration::from_secs(timeout_secs)))
                        .http_status_as_error(false)
                        .build(),
                );
                let payload = serde_json::json!({
                    "model": model,
                    "messages": messages,
                    "temperature": temperature,
                    "max_tokens": max_tokens,
                });
                let body_bytes = serde_json::to_vec(&payload)
                    .map_err(|e| LlmError::Protocol(format!("serialize request: {e}")))?;
                let start = Instant::now();
                let mut resp = match agent
                    .post(&url)
                    .header("Content-Type", "application/json")
                    .send(body_bytes.as_slice())
                {
                    Ok(r) => r,
                    Err(e) => {
                        let elapsed = start.elapsed().as_secs_f64();
                        let text = e.to_string();
                        if elapsed >= (timeout_secs as f64) * 0.95
                            || text.to_ascii_lowercase().contains("timeout")
                            || text.to_ascii_lowercase().contains("timed out")
                        {
                            return Err(LlmError::Timeout {
                                elapsed_secs: elapsed,
                            });
                        }
                        return Err(LlmError::Transport(text));
                    }
                };
                let elapsed_secs = start.elapsed().as_secs_f64();
                let status = resp.status().as_u16();
                let body_text = resp
                    .body_mut()
                    .read_to_string()
                    .map_err(|e| LlmError::Transport(e.to_string()))?;
                if status != 200 {
                    return Err(LlmError::Transport(format!("HTTP {status}: {body_text}")));
                }
                let parsed: serde_json::Value = serde_json::from_str(&body_text)
                    .map_err(|e| LlmError::Protocol(format!("invalid JSON: {e}")))?;
                let choice = parsed
                    .get("choices")
                    .and_then(|c| c.as_array())
                    .and_then(|a| a.first())
                    .ok_or_else(|| LlmError::Protocol("missing choices[0]".into()))?;
                let content = choice
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(|c| c.as_str())
                    .ok_or_else(|| LlmError::Protocol("missing choices[0].message.content".into()))?
                    .to_string();
                let finish_reason = choice
                    .get("finish_reason")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                Ok(LlmResponse::Completion {
                    content,
                    finish_reason,
                    elapsed_secs,
                })
            }
            LlmRequest::EraseSlot {
                slots_url,
                timeout_secs,
            } => {
                let agent = ureq::Agent::new_with_config(
                    ureq::config::Config::builder()
                        .timeout_global(Some(Duration::from_secs(timeout_secs)))
                        .http_status_as_error(false)
                        .build(),
                );
                let url = format!("{}/0?action=erase", slots_url.trim_end_matches('/'));
                match agent.post(&url).send_empty() {
                    Ok(mut r) => {
                        let status = r.status().as_u16();
                        let body = r.body_mut().read_to_string().unwrap_or_default();
                        Ok(LlmResponse::SlotErased {
                            http_status: Some(status),
                            body: crate::assemble::truncate_chars(&body, 200),
                        })
                    }
                    Err(e) => Ok(LlmResponse::SlotErased {
                        http_status: None,
                        body: crate::assemble::truncate_chars(&e.to_string(), 200),
                    }),
                }
            }
        }
    }
}
