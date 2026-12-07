//! In-memory doubles for `forge-agent-driver::boot`.

use super::{
    BenchmarkRequest, BenchmarkResponse, BootError, CommandPolicyRequest, CommandPolicyResponse,
    BENCHMARK_BINDING, COMMAND_POLICY_BINDING,
};
use crate::driver::benchmark::Case;
use crate::driver::command_policy;
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const MEMORY_GROUP_ID: &str = "forge.agent_driver.memory";

/// In-memory `BenchmarkRequest` `IoClient` double.
#[derive(Clone, Default, Debug)]
pub struct MemoryBenchmarkClient {
    cases: Arc<Mutex<BTreeMap<PathBuf, Vec<Case>>>>,
    chat_reply: Arc<Mutex<Value>>,
}

impl MemoryBenchmarkClient {
    pub fn new() -> Self {
        Self {
            cases: Arc::new(Mutex::new(BTreeMap::new())),
            chat_reply: Arc::new(Mutex::new(json!({"choices": []}))),
        }
    }

    pub fn seed_cases(&self, path: impl Into<PathBuf>, cases: Vec<Case>) {
        self.cases
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(path.into(), cases);
    }

    pub fn set_chat_reply(&self, reply: Value) {
        *self.chat_reply.lock().unwrap_or_else(|p| p.into_inner()) = reply;
    }
}

impl IoClient for MemoryBenchmarkClient {
    type Request = BenchmarkRequest;
    type Response = BenchmarkResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            BenchmarkRequest::LoadCases { path } => self
                .cases
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&path)
                .cloned()
                .map(BenchmarkResponse::Cases)
                .ok_or_else(|| {
                    BootError::Construction(format!("missing fixture {}", path.display()))
                }),
            BenchmarkRequest::ChatRequest { .. } => Ok(BenchmarkResponse::Json(
                self.chat_reply
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone(),
            )),
        }
    }
}

/// In-memory `CommandPolicyRequest` `IoClient` double that runs the real
/// pure `parse_command` grammar check without spawning OS processes.
#[derive(Clone, Debug)]
pub struct MemoryCommandPolicyClient {
    stdout: String,
    recorded: Arc<Mutex<Vec<Vec<Vec<String>>>>>,
}

impl MemoryCommandPolicyClient {
    pub fn returning(stdout: impl Into<String>) -> Self {
        Self {
            stdout: stdout.into(),
            recorded: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn recorded_pipelines(&self) -> Vec<Vec<Vec<String>>> {
        self.recorded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

impl Default for MemoryCommandPolicyClient {
    fn default() -> Self {
        Self::returning("")
    }
}

impl IoClient for MemoryCommandPolicyClient {
    type Request = CommandPolicyRequest;
    type Response = CommandPolicyResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let pipeline = command_policy::parse_command(&request.command, &request.files)
            .map_err(|err| BootError::Configuration(err.to_string()))?;
        self.recorded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(pipeline);
        Ok(CommandPolicyResponse {
            exit_code: 0,
            stdout: self.stdout.clone(),
            stderr: String::new(),
        })
    }
}

#[derive(Clone, Default, Debug)]
pub struct MemorySeed {
    pub benchmark: MemoryBenchmarkClient,
    pub command_policy: MemoryCommandPolicyClient,
}

#[derive(Clone, Debug)]
pub struct MemoryFactory<T>(T);

impl<T: Clone> Factory<T> for MemoryFactory<T> {
    type Error = BootError;

    fn create(&self) -> Result<T, Self::Error> {
        Ok(self.0.clone())
    }
}

#[derive(Clone, Debug)]
pub struct MemoryFactories {
    pub benchmark: MemoryFactory<MemoryBenchmarkClient>,
    pub command_policy: MemoryFactory<MemoryCommandPolicyClient>,
}

/// Stage in-memory doubles for `forge-agent-driver` (`requires: &[]`).
pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryFactories>, BootError> {
    PreparedGroup::new(
        MEMORY_GROUP_ID,
        &[BENCHMARK_BINDING, COMMAND_POLICY_BINDING],
        &[],
        MemoryFactories {
            benchmark: MemoryFactory(seed.benchmark),
            command_policy: MemoryFactory(seed.command_policy),
        },
    )
    .map_err(BootError::Registration)
}
