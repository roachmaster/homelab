//! Forge conversation client: model select, restore, and chat generation.

use forge_core::io_client::IoClient;
use forge_core::provider::{InstanceProvider, Transient};
use serde_json::{json, Value};

use super::runtime::{LocalForgeClient, LocalForgeClientFactory, RuntimeRequest};
use super::error::{forge_error, ForgeError};
use super::{Case, SYSTEM};

/// The local Forge HTTP client (127.0.0.1:18082) over a plain
/// TcpStream, mirroring the http.client calls upstream.
pub struct Forge<C = LocalForgeClient> {
    client: C,
}

impl Forge<LocalForgeClient> {
    pub fn new() -> Result<Forge, ForgeError> {
        let provider = Transient::new(LocalForgeClientFactory);
        let client = InstanceProvider::<LocalForgeClient>::acquire(&provider)?.into_inner();
        Ok(Forge { client })
    }
}

impl<C> Forge<C>
where
    C: IoClient<Request = RuntimeRequest, Response = Value, Error = ForgeError>,
{
    pub fn with_client(client: C) -> Self {
        Self { client }
    }

    pub fn client(&self) -> &C {
        &self.client
    }

    pub fn request(
        &self,
        method: &str,
        path: &str,
        payload: Option<&Value>,
    ) -> Result<Value, ForgeError> {
        self.client
            .execute(RuntimeRequest::new(method, path, payload.cloned()))
    }

    pub fn select(&self, model: &str) -> Result<(), ForgeError> {
        let runtime = self.request("GET", "/v1/runtime", None)?;
        if runtime.get("state").and_then(Value::as_str) == Some("ready")
            && runtime.get("model").and_then(Value::as_str) == Some(model)
        {
            return Ok(());
        }
        self.request("PUT", "/v1/runtime", Some(&json!({"model": model})))?;
        let runtime = self.request("GET", "/v1/runtime", None)?;
        if runtime.get("state").and_then(Value::as_str) != Some("ready")
            || runtime.get("model").and_then(Value::as_str) != Some(model)
        {
            return Err(forge_error(format!(
                "Forge did not become ready with {model}"
            )));
        }
        Ok(())
    }

    pub fn restore(&self, original: &Value) -> Result<Value, ForgeError> {
        if original.get("state").and_then(Value::as_str) == Some("ready") {
            if let Some(model) = original.get("model").and_then(Value::as_str) {
                self.select(model)?;
            }
        } else if self
            .request("GET", "/v1/runtime", None)?
            .get("state")
            .and_then(Value::as_str)
            != Some("stopped")
        {
            self.request("DELETE", "/v1/runtime", None)?;
        }
        let restored = self.request("GET", "/v1/runtime", None)?;
        if restored.get("state") != original.get("state") {
            return Err(forge_error(
                "Forge did not return to the initial state".to_string(),
            ));
        }
        Ok(restored)
    }

    pub fn generate(
        &self,
        model: &str,
        case: &Case,
    ) -> Result<(Option<String>, Option<String>, Value), ForgeError> {
        let filenames = case.files.keys().cloned().collect::<Vec<_>>().join(", ");
        let response = self.request(
            "POST",
            "/v1/chat/completions",
            Some(&json!({
                "model": model,
                "messages": [
                    {"role": "system", "content": SYSTEM},
                    {"role": "user", "content": format!("{} Available files: {filenames}.", case.task)},
                ],
                "temperature": 0.0,
                "max_tokens": 512,
                "stream": false,
            })),
        )?;
        let choice = response
            .get("choices")
            .and_then(|choices| choices.get(0))
            .ok_or_else(|| forge_error("Forge returned an invalid chat response".to_string()))?;
        let content = choice
            .get("message")
            .and_then(|message| message.get("content"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let finish = choice
            .get("finish_reason")
            .and_then(Value::as_str)
            .map(str::to_string);
        Ok((
            content,
            finish,
            response.get("usage").cloned().unwrap_or(Value::Null),
        ))
    }
}
