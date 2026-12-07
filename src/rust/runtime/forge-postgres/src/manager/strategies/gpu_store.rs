//! forge_work::worker's GpuStorePort, implemented over the typed
//! GpuWorkerApi surface (see worker_adapter for the conversion
//! discipline).

use forge_core::provider::Factory;

use crate::boot::{compose_gpu_store, gpu_passfile_config, DatabaseSessionFactory};
use crate::dao::GpuWorkerApi;
use crate::worker_adapter::{map_err, parse_uuid};
use forge_work::worker::error::WorkerError;
use forge_work::worker::gpu::{GpuJob, GpuStorePort};
use serde_json::Value;

pub fn job_from_json(value: &Value) -> Result<GpuJob, WorkerError> {
    let field = |name: &str| {
        value
            .get(name)
            .cloned()
            .ok_or_else(|| WorkerError::protocol(format!("gpu job missing {name}")))
    };
    let text = |name: &str| -> Result<String, WorkerError> {
        field(name)?
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| WorkerError::protocol(format!("gpu job {name} is not text")))
    };
    Ok(GpuJob {
        run_id: text("run_id")?,
        attempt_token: text("attempt_token")?,
        model: text("model")?,
        messages: field("messages")?,
        max_tokens: field("max_tokens")?,
        temperature: field("temperature")?,
        allow_partial: value
            .get("allow_partial")
            .and_then(|flag| flag.as_bool())
            .unwrap_or(false),
        mail_profile: value.get("mail_profile").filter(|v| !v.is_null()).cloned(),
    })
}

impl GpuStorePort for GpuWorkerApi {
    fn advertise(&mut self, model: &str, ready: bool) -> Result<(), WorkerError> {
        GpuWorkerApi::advertise(self, model, ready).map_err(map_err)
    }

    fn next_model(&mut self, models: &[String]) -> Result<Option<String>, WorkerError> {
        GpuWorkerApi::next_model(self, models).map_err(map_err)
    }

    fn claim(&mut self, model: &str) -> Result<Option<GpuJob>, WorkerError> {
        match GpuWorkerApi::claim(self, model).map_err(map_err)? {
            Some(value) => Ok(Some(job_from_json(&value)?)),
            None => Ok(None),
        }
    }

    fn renew(&mut self, run_id: &str, attempt_token: &str) -> Result<bool, WorkerError> {
        let run = parse_uuid(run_id, "run_id")?;
        let token = parse_uuid(attempt_token, "attempt_token")?;
        GpuWorkerApi::renew(self, run, token).map_err(map_err)
    }

    fn publish(
        &mut self,
        run_id: &str,
        attempt_token: &str,
        outcome: &Value,
    ) -> Result<(), WorkerError> {
        let run = parse_uuid(run_id, "run_id")?;
        let token = parse_uuid(attempt_token, "attempt_token")?;
        GpuWorkerApi::publish(self, run, token, outcome)
            .map(|_| ())
            .map_err(map_err)
    }
}

/// The GPU host opens a fresh session for each lease operation. If the
/// tunnel closes after a publish, replay uses a new session and the same token.
pub struct DirectGpuStore {
    sessions: DatabaseSessionFactory,
    listener: crate::publication_store_adapter::RetryingPublicationListener,
}

impl DirectGpuStore {
    pub fn new(config: crate::PgConfig) -> Self {
        compose_gpu_store(config)
    }

    pub fn with_clients(
        sessions: DatabaseSessionFactory,
        listener: crate::publication_store_adapter::RetryingPublicationListener,
    ) -> Self {
        Self { sessions, listener }
    }

    pub fn from_passfile(path: &std::path::Path, port: u16) -> Result<Self, WorkerError> {
        gpu_passfile_config(path, port).map(compose_gpu_store)
    }

    fn connect(&self) -> Result<GpuWorkerApi, WorkerError> {
        Ok(GpuWorkerApi::new(self.sessions.create().map_err(map_err)?))
    }
}

impl GpuStorePort for DirectGpuStore {
    fn advertise(&mut self, model: &str, ready: bool) -> Result<(), WorkerError> {
        GpuStorePort::advertise(&mut self.connect()?, model, ready)
    }
    fn next_model(&mut self, models: &[String]) -> Result<Option<String>, WorkerError> {
        GpuStorePort::next_model(&mut self.connect()?, models)
    }
    fn claim(&mut self, model: &str) -> Result<Option<GpuJob>, WorkerError> {
        GpuStorePort::claim(&mut self.connect()?, model)
    }
    fn renew(&mut self, run_id: &str, attempt: &str) -> Result<bool, WorkerError> {
        GpuStorePort::renew(&mut self.connect()?, run_id, attempt)
    }
    fn publish(&mut self, run_id: &str, attempt: &str, outcome: &Value) -> Result<(), WorkerError> {
        GpuStorePort::publish(&mut self.connect()?, run_id, attempt, outcome)
    }
    fn wait(&mut self, seconds: f64) {
        use forge_work::publication::publication::PublicationListenerPort;
        self.listener.wait(seconds);
    }
}
