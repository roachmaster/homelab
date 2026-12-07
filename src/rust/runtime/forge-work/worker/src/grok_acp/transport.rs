use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::worker::cli_transport::parse_record;
use crate::worker::quota::quota_diagnostic;

use super::descriptors::*;
use super::permissions::*;
use super::*;

/// One fresh ACP session, serial host requests, bounded JSONL
/// frames (work_grok_acp.Transport). Only initialize/new/prompt and
/// permission replies can leave this adapter. No authenticate,
/// extension RPC, MCP, file or terminal service is offered.
#[derive(Debug)]
pub struct GrokAcpTransport {
    prompt: String,
    pub permissions: Permissions,
    buffer: Vec<u8>,
    total: usize,
    pub complete: bool,
    pub session: Option<String>,
    pub phase: &'static str,
    seen: HashSet<String>,
    calls: BTreeMap<String, Value>,
    pub usage: Option<Value>,
    pub cancellation: Option<String>,
    early: Vec<Value>,
    terminal_stop: Option<String>,
    pub quota_diagnostic: Option<Value>,
    outbound: Vec<u8>,
}

impl GrokAcpTransport {
    pub fn new(prompt: &str, permissions: Permissions) -> Result<GrokAcpTransport, String> {
        if prompt.len() > MAX_FRAME / 2 {
            return Err("Invalid ACP prompt bound".to_string());
        }
        let prompt = format!("{prompt}\n\nCONTROLLER PERMISSION BOUNDARY: {DIRECTION}");
        let outbound = wire(&json!({"jsonrpc": "2.0", "id": "host-initialize",
            "method": "initialize", "params": {
                "protocolVersion": 1,
                "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false},
                                       "terminal": false},
                "clientInfo": {"name": "homelab-constrained-grok", "version": "1"}}}));
        Ok(GrokAcpTransport {
            prompt,
            permissions,
            buffer: Vec::new(),
            total: 0,
            complete: false,
            session: None,
            phase: "initialize",
            seen: HashSet::new(),
            calls: BTreeMap::new(),
            usage: None,
            cancellation: None,
            early: Vec::new(),
            terminal_stop: None,
            quota_diagnostic: None,
            outbound,
        })
    }

    pub fn drain(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.outbound)
    }

    pub(super) fn send(&mut self, value: &Value) -> Result<(), String> {
        let data = wire(value);
        if self.outbound.len() + data.len() > MAX_FRAME {
            return Err("ACP outbound bound exceeded".to_string());
        }
        self.outbound.extend_from_slice(&data);
        Ok(())
    }

    pub fn feed(&mut self, chunk: &[u8]) -> Result<Vec<u8>, String> {
        self.total += chunk.len();
        if self.total > MAX_TOTAL {
            return Err("ACP output bound exceeded".to_string());
        }
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();
        while let Some(index) = self.buffer.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.buffer.drain(..=index).collect();
            let line = &line[..line.len() - 1];
            if line.is_empty() || line.len() > MAX_FRAME {
                return Err("Invalid ACP frame".to_string());
            }
            let value = parse_record(line, "grok").map_err(|error| error.to_string())?;
            events.extend(self.record(value)?);
        }
        if self.buffer.len() > MAX_FRAME {
            return Err("ACP frame bound exceeded".to_string());
        }
        let mut out = Vec::new();
        for event in &events {
            out.extend_from_slice(&wire(event));
        }
        Ok(out)
    }

    pub fn eof(&self) -> Result<(), String> {
        if !self.buffer.is_empty() || !self.complete {
            return Err("Incomplete ACP turn".to_string());
        }
        Ok(())
    }

    pub(super) fn record(&mut self, value: Value) -> Result<Vec<Value>, String> {
        let object = value.as_object().ok_or("Invalid ACP envelope")?;
        if object.get("jsonrpc").and_then(|v| v.as_str()) != Some("2.0") || self.complete {
            return Err("Invalid ACP envelope".to_string());
        }
        if let Some(method) = object.get("method").filter(|v| !v.is_null()).cloned() {
            let Some(method) = method.as_str() else {
                return Err("Invalid ACP request".to_string());
            };
            if object.contains_key("result") || object.contains_key("error") {
                return Err("Invalid ACP request".to_string());
            }
            let params = object
                .get("params")
                .and_then(|v| v.as_object())
                .ok_or("Invalid ACP parameters")?;
            if self.session.is_none()
                && self.phase == "new"
                && !object.contains_key("id")
                && method == "session/update"
            {
                if self.early.len() >= 8 {
                    return Err("ACP early notification bound exceeded".to_string());
                }
                self.early.push(value.clone());
                return Ok(Vec::new());
            }
            if self.session.is_none()
                || params.get("sessionId").and_then(|v| v.as_str()) != self.session.as_deref()
            {
                return Err("ACP session changed".to_string());
            }
            if let Some(identity) = object.get("id").cloned() {
                return self.permission_request(&identity, method, params);
            }
            if method == "session/update" {
                return self.update(params.get("update"));
            }
            if method == "_x.ai/session/update" {
                return self.terminal_update(params);
            }
            return Err("Unsupported ACP notification".to_string());
        }
        // A host response.
        let allowed: HashSet<&str> = ["jsonrpc", "id", "result", "error"].into_iter().collect();
        if !object.keys().all(|key| allowed.contains(key.as_str()))
            || object.get("id").and_then(|v| v.as_str()) != Some(&format!("host-{}", self.phase))
        {
            return Err("ACP host response identity changed".to_string());
        }
        if let Some(error) = object.get("error").cloned() {
            return self.error_response(&value, &error);
        }
        let result = object
            .get("result")
            .and_then(|v| v.as_object())
            .ok_or("Invalid ACP response")?;
        match self.phase {
            "initialize" => {
                let version = result.get("protocolVersion");
                if version.and_then(|v| v.as_i64()) != Some(1)
                    || version
                        .map(|v| v.is_number() && !v.is_i64() && !v.is_u64())
                        .unwrap_or(false)
                {
                    return Err("Unsupported ACP version".to_string());
                }
                let meta = result
                    .get("_meta")
                    .cloned()
                    .unwrap_or(Value::Object(Map::new()));
                let Some(meta) = meta.as_object() else {
                    return Err("ACP native capability identity changed".to_string());
                };
                if meta
                    .get("currentWorkingDirectory")
                    .and_then(|v| v.as_str())
                    .unwrap_or(WORKSPACE)
                    != WORKSPACE
                    || meta
                        .get("agentVersion")
                        .and_then(|v| v.as_str())
                        .unwrap_or("1.0.92")
                        != "1.0.92"
                {
                    return Err("ACP native capability identity changed".to_string());
                }
                self.phase = "new";
                self.send(&json!({"jsonrpc": "2.0", "id": "host-new",
                    "method": "session/new",
                    "params": {"cwd": WORKSPACE, "mcpServers": []}}))?;
                Ok(Vec::new())
            }
            "new" => {
                let session = result
                    .get("sessionId")
                    .and_then(|v| v.as_str())
                    .filter(|text| {
                        uuid::Uuid::parse_str(text)
                            .map(|parsed| parsed.to_string() == *text)
                            .unwrap_or(false)
                    })
                    .ok_or("Invalid ACP session")?
                    .to_string();
                self.session = Some(session.clone());
                self.phase = "prompt";
                let prompt = std::mem::take(&mut self.prompt);
                self.send(&json!({"jsonrpc": "2.0", "id": "host-prompt",
                    "method": "session/prompt",
                    "params": {"sessionId": session,
                               "prompt": [{"type": "text", "text": prompt}]}}))?;
                let early = std::mem::take(&mut self.early);
                let mut events = Vec::new();
                for notification in early {
                    events.extend(self.record(notification)?);
                }
                Ok(events)
            }
            "prompt" => {
                let stop = result
                    .get("stopReason")
                    .and_then(|v| v.as_str())
                    .filter(|stop| STOP_REASONS.contains(stop))
                    .ok_or("Invalid ACP stop reason")?
                    .to_string();
                if let Some(terminal) = &self.terminal_stop {
                    if *terminal != stop {
                        return Err("ACP stop identity changed".to_string());
                    }
                }
                let meta = result
                    .get("_meta")
                    .cloned()
                    .unwrap_or(Value::Object(Map::new()));
                let Some(meta) = meta.as_object() else {
                    return Err("Invalid ACP result metadata".to_string());
                };
                self.usage = terminal_usage(meta.get("usage"))?;
                self.complete = true;
                Ok(vec![json!({
                    "cancellationCategory": self.cancellation,
                    "type": "end",
                    "sessionId": self.session,
                    "cwd": WORKSPACE,
                    "requestId": "host-prompt",
                    "stopReason": stop,
                    "usage": self.usage,
                })])
            }
            _ => Err("Invalid ACP phase".to_string()),
        }
    }

    pub(super) fn permission_request(
        &mut self,
        identity: &Value,
        method: &str,
        params: &Map<String, Value>,
    ) -> Result<Vec<Value>, String> {
        let key = match identity {
            Value::String(text) => {
                if !valid_identity(text) || text.starts_with("host-") {
                    return Err("Invalid ACP request identity".to_string());
                }
                format!("s:{text}")
            }
            Value::Number(number) => {
                if number.as_i64().is_none() && number.as_u64().is_none() {
                    return Err("Invalid ACP request identity".to_string());
                }
                format!("i:{number}")
            }
            _ => return Err("Invalid ACP request identity".to_string()),
        };
        if self.seen.contains(&key) || self.seen.len() >= 4096 {
            return Err("Invalid ACP request identity".to_string());
        }
        self.seen.insert(key);
        if method != "session/request_permission" {
            self.send(&json!({"jsonrpc": "2.0", "id": identity,
                "error": {"code": -32601, "message": "Client capability unavailable"}}))?;
            return Ok(Vec::new());
        }
        if self.phase != "prompt" {
            return Err("ACP permission outside turn".to_string());
        }
        let tool = params.get("toolCall").and_then(|v| v.as_object());
        let options = params.get("options").and_then(|v| v.as_array());
        let (Some(tool), Some(options)) = (tool, options) else {
            return Err("Invalid ACP permission".to_string());
        };
        if options.is_empty() || options.len() > 8 {
            return Err("Invalid ACP permission".to_string());
        }
        let call = tool
            .get("toolCallId")
            .and_then(|v| v.as_str())
            .ok_or("Unbound ACP tool request")?;
        let previous = self
            .calls
            .get(call)
            .cloned()
            .ok_or("Unbound ACP tool request")?;
        let tool_value = Value::Object(tool.clone());
        if !same_tool_identity(&previous, &tool_value) {
            return Err("ACP permission identity changed".to_string());
        }
        let allowed_notes: Vec<String> = self
            .permissions
            .paths
            .notes
            .iter()
            .map(|(child, _host)| child.clone())
            .collect();
        let admitted = same_tool_input(&previous, &tool_value, &allowed_notes)
            && self.permissions.admit(&previous);
        let wanted = if admitted {
            "allow_once"
        } else {
            "reject_once"
        };
        let ids: Vec<Option<&str>> = options
            .iter()
            .map(|option| {
                option
                    .as_object()
                    .and_then(|option| option.get("optionId"))
                    .and_then(|id| id.as_str())
            })
            .collect();
        let selected: Vec<&Map<String, Value>> = options
            .iter()
            .filter_map(|option| option.as_object())
            .filter(|option| option.get("kind").and_then(|v| v.as_str()) == Some(wanted))
            .collect();
        if ids.len() != options.len()
            || ids
                .iter()
                .any(|id| id.map(|id| !valid_identity(id)).unwrap_or(true))
            || {
                let unique: HashSet<&str> = ids.iter().flatten().cloned().collect();
                unique.len() != ids.len()
            }
            || selected.len() != 1
        {
            return Err("Missing one-call ACP permission option".to_string());
        }
        let option_id = selected[0].get("optionId").cloned().unwrap_or(Value::Null);
        self.send(&json!({"jsonrpc": "2.0", "id": identity,
            "result": {"outcome": {"outcome": "selected", "optionId": option_id},
                       "_meta": {"homelab/permission": if admitted { "admitted" } else { DIRECTION }}}}))?;
        Ok(Vec::new())
    }

    pub(super) fn terminal_update(
        &mut self,
        params: &Map<String, Value>,
    ) -> Result<Vec<Value>, String> {
        // Ignore no arbitrary extensions: recognized final metadata
        // alone may provide terminal counters; per-response spend is
        // never summed.
        let update = params.get("update").and_then(|v| v.as_object());
        let Some(update) = update else {
            return Err("Invalid ACP terminal metadata".to_string());
        };
        let stop = update.get("stop_reason").and_then(|v| v.as_str());
        if update.get("sessionUpdate").and_then(|v| v.as_str()) != Some("turn_completed")
            || stop
                .map(|stop| !STOP_REASONS.contains(&stop))
                .unwrap_or(true)
        {
            return Err("Invalid ACP terminal metadata".to_string());
        }
        let stop = stop.unwrap_or("").to_string();
        if self.terminal_stop.is_some() {
            return Err("Duplicate ACP terminal metadata".to_string());
        }
        self.terminal_stop = Some(stop.clone());
        if stop == "cancelled" {
            if let Some(meta) = params.get("_meta").and_then(|v| v.as_object()) {
                if meta.get("cancellationCategory").and_then(|v| v.as_str())
                    == Some("PermissionCancelled")
                {
                    self.cancellation = Some("permission_cancelled".to_string());
                }
            }
        }
        // Notification usage can be partial. Only the matching final
        // prompt result's cumulative _meta.usage grants spend
        // authority.
        Ok(Vec::new())
    }

    pub(super) fn error_response(
        &mut self,
        value: &Value,
        error: &Value,
    ) -> Result<Vec<Value>, String> {
        let object = value.as_object().ok_or("Invalid ACP error response")?;
        let error = error.as_object().ok_or("Invalid ACP error response")?;
        let code = error.get("code").and_then(|v| v.as_i64());
        let message = error.get("message").and_then(|v| v.as_str());
        if object.contains_key("result")
            || code.is_none()
            || message.map(|text| text.len() > 4096).unwrap_or(true)
        {
            return Err("Invalid ACP error response".to_string());
        }
        let code = code.unwrap_or(0);
        let message = message.unwrap_or("");
        let lowered = message.to_lowercase();
        self.quota_diagnostic = quota_diagnostic(message);
        let canonical = if self.quota_diagnostic.is_some() {
            "usage_limit_reached"
        } else if [
            "unauthorized",
            "authentication_required",
            "authentication required",
            "invalid_grant",
            "not logged in",
        ]
        .iter()
        .any(|key| lowered.contains(key))
        {
            "authentication_required"
        } else if [
            "permission_denied",
            "permission denied",
            "approval required",
        ]
        .iter()
        .any(|key| lowered.contains(key))
        {
            "permission_denied"
        } else if code == -32800 {
            "cancelled"
        } else {
            "Grok ACP request failed."
        };
        self.complete = true;
        self.prompt.clear();
        let mut event = json!({"type": "error", "message": canonical});
        if let Some(session) = &self.session {
            event["sessionId"] = json!(session);
            event["cwd"] = json!(WORKSPACE);
            event["requestId"] = json!(format!("host-{}", self.phase));
        }
        Ok(vec![event])
    }

    pub(super) fn update(&mut self, update: Option<&Value>) -> Result<Vec<Value>, String> {
        if self.phase != "prompt" {
            return Err("Invalid ACP update".to_string());
        }
        let Some(update) = update.and_then(|v| v.as_object()) else {
            return Err("Invalid ACP update".to_string());
        };
        let kind = update
            .get("sessionUpdate")
            .and_then(|v| v.as_str())
            .ok_or("Invalid ACP update kind")?;
        match kind {
            "agent_message_chunk" => {
                let content = update.get("content").and_then(|v| v.as_object());
                let text = content.and_then(|content| {
                    if content.get("type").and_then(|v| v.as_str()) == Some("text") {
                        content.get("text").and_then(|v| v.as_str())
                    } else {
                        None
                    }
                });
                let Some(text) = text else {
                    return Err("Invalid ACP text".to_string());
                };
                Ok(vec![json!({"type": "text", "data": text})])
            }
            "tool_call" => {
                let identity = update.get("toolCallId").and_then(|v| v.as_str());
                let Some(identity) = identity else {
                    return Err("Invalid ACP tool identity".to_string());
                };
                if !valid_identity(identity)
                    || self.calls.contains_key(identity)
                    || self.calls.len() >= 4096
                {
                    return Err("Invalid ACP tool identity".to_string());
                }
                // The captured call is the permission evidence; its
                // native metadata must be a well-formed descriptor.
                // (The stored Value is owned - the deepcopy in the
                // Python transport - so progress can never alias it.)
                let empty = Map::new();
                let meta = match update.get("_meta") {
                    None => &empty,
                    Some(value) => value
                        .as_object()
                        .ok_or("Invalid ACP native tool metadata")?,
                };
                if !meta
                    .keys()
                    .all(|key| matches!(key.as_str(), "x.ai/tool" | "toolNotRun"))
                    || (meta.contains_key("x.ai/tool")
                        && native_metadata(meta.get("x.ai/tool")).is_none())
                {
                    return Err("Invalid ACP native tool metadata".to_string());
                }
                self.calls
                    .insert(identity.to_string(), Value::Object(update.clone()));
                Ok(Vec::new())
            }
            "tool_call_update" => {
                let identity = update.get("toolCallId").and_then(|v| v.as_str());
                let Some(previous) = identity.and_then(|id| self.calls.get(id)) else {
                    return Err("Unbound ACP tool update".to_string());
                };
                if !same_tool_identity(previous, &Value::Object(update.clone())) {
                    return Err("ACP tool identity changed after binding".to_string());
                }
                // rawInput and vendor input in an update are bounded
                // display/progress annotations: neither merged nor
                // used later as permission evidence.
                Ok(Vec::new())
            }
            "user_message_chunk"
            | "agent_thought_chunk"
            | "plan"
            | "available_commands"
            | "current_mode_update"
            | "config_option_update"
            | "usage_update" => Ok(Vec::new()),
            _ => Err("Unsupported ACP update".to_string()),
        }
    }
}

/// The factory port the runner provider composes (work_grok_acp
/// .Factory.create). Implementations create one fresh transport per
/// attempt.
pub trait GrokTransportFactory {
    fn create(
        &self,
        mode: &str,
        workspace_path: &Path,
        git_configs: Vec<PathBuf>,
        notes: Vec<(String, PathBuf)>,
        prompt: &str,
        progress: bool,
    ) -> Result<GrokAcpTransport, String>;
}

/// The built-in factory (work_grok_acp.Factory).
pub struct GrokAcpFactory;

impl GrokTransportFactory for GrokAcpFactory {
    fn create(
        &self,
        mode: &str,
        workspace_path: &Path,
        git_configs: Vec<PathBuf>,
        notes: Vec<(String, PathBuf)>,
        prompt: &str,
        progress: bool,
    ) -> Result<GrokAcpTransport, String> {
        let paths = NativePaths::new(workspace_path.to_path_buf(), notes, git_configs);
        let permissions = Permissions::new(mode, paths, progress)?;
        GrokAcpTransport::new(prompt, permissions)
    }
}

/// The transport selection (work_grok_acp.selected_factory).
pub fn selected_factory(
    config: &crate::worker::config::WorkerConfig,
) -> Result<Option<GrokAcpFactory>, String> {
    if config.grok_transport == "headless-v1" {
        return Ok(None);
    }
    if config.grok_transport != SELECTION {
        return Err("Unsupported Grok transport selection".to_string());
    }
    Ok(Some(GrokAcpFactory))
}
