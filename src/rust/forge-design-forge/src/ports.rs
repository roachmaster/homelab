//! Driven `IoClient` ports for filesystem and local llama-server HTTP access.

use crate::model::ChatMessage;
use forge_core::io_client::IoClient;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

/// Filesystem operations required by `forge-design-forge`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsRequest {
    ListDir(PathBuf),
    ReadText(PathBuf),
    WriteText { path: PathBuf, content: String },
    AppendText { path: PathBuf, content: String },
    CreateDirAll(PathBuf),
    Exists(PathBuf),
}

/// Typed responses returned by the filesystem `IoClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsResponse {
    Entries(Vec<String>),
    Text(String),
    Bool(bool),
    Unit,
}

/// Filesystem adapter error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FsError(pub String);

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FsError {}

/// Production filesystem adapter implementing `IoClient`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemFsClient;

impl IoClient for SystemFsClient {
    type Request = FsRequest;
    type Response = FsResponse;
    type Error = FsError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            FsRequest::ListDir(path) => {
                let mut entries = Vec::new();
                let dir = fs::read_dir(&path)
                    .map_err(|e| FsError(format!("read_dir {}: {e}", path.display())))?;
                for entry in dir {
                    let entry = entry.map_err(|e| FsError(e.to_string()))?;
                    if let Some(name) = entry.file_name().to_str() {
                        entries.push(name.to_string());
                    }
                }
                entries.sort();
                Ok(FsResponse::Entries(entries))
            }
            FsRequest::ReadText(path) => fs::read_to_string(&path)
                .map(FsResponse::Text)
                .map_err(|e| FsError(format!("read {}: {e}", path.display()))),
            FsRequest::WriteText { path, content } => {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent).map_err(|e| {
                            FsError(format!("create_dir_all {}: {e}", parent.display()))
                        })?;
                    }
                }
                fs::write(&path, content)
                    .map(|()| FsResponse::Unit)
                    .map_err(|e| FsError(format!("write {}: {e}", path.display())))
            }
            FsRequest::AppendText { path, content } => {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent).map_err(|e| {
                            FsError(format!("create_dir_all {}: {e}", parent.display()))
                        })?;
                    }
                }
                let mut file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .map_err(|e| FsError(format!("open {}: {e}", path.display())))?;
                file.write_all(content.as_bytes())
                    .map(|()| FsResponse::Unit)
                    .map_err(|e| FsError(format!("append {}: {e}", path.display())))
            }
            FsRequest::CreateDirAll(path) => fs::create_dir_all(&path)
                .map(|()| FsResponse::Unit)
                .map_err(|e| FsError(format!("create_dir_all {}: {e}", path.display()))),
            FsRequest::Exists(path) => Ok(FsResponse::Bool(path.exists())),
        }
    }
}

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
