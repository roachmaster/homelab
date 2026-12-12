use std::collections::BTreeMap;
use std::path::{Component, PathBuf};

use serde_json::Value;

use crate::publication::ci_contract::{CiGateContractFactory, LEGACY_PROFILE};
use crate::publication::durable_files::effective_uid;

use super::*;

#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryProject {
    pub repository: String,
    pub canonical_repo: PathBuf,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryConfig {
    pub owner: String,
    pub worker_id: String,
    pub database: Value,
    pub projects: BTreeMap<String, DeliveryProject>,
    pub state_root: PathBuf,
    pub spool_root: PathBuf,
    pub results_root: PathBuf,
    pub github_config_dir: PathBuf,
    pub verifier: PathBuf,
    pub policy_path: Option<PathBuf>,
    pub policy_sha256: Option<String>,
    pub verifier_sha256: Option<String>,
    pub jenkins_job: String,
    pub verification_profile: String,
    pub jenkins_instance: Option<String>,
    /// Loopback `forge-ci-service` configuration replacing the retired Jenkins CLI.
    pub ci_service: CiServiceConfig,
}

fn is_identifier_64(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

fn absolute_path(value: &Value) -> Option<PathBuf> {
    let text = value.as_str()?;
    let path = PathBuf::from(text);
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    Some(path)
}

impl DeliveryConfig {
    pub fn parse(raw: &Value) -> DeliveryResult<Self> {
        let invalid = |message: &str| DeliveryError::value(message.to_string());
        let object = raw
            .as_object()
            .ok_or_else(|| invalid("Invalid delivery configuration fields"))?;
        let required = [
            "owner",
            "worker_id",
            "database",
            "projects",
            "state_root",
            "spool_root",
            "results_root",
            "github_config_dir",
            "verifier",
            "ci_service",
        ];
        let optional = [
            "jenkins_job",
            "verification_profile",
            "jenkins_instance",
            "policy_path",
            "policy_sha256",
            "verifier_sha256",
        ];
        if !required.iter().all(|key| object.contains_key(*key))
            || !object
                .keys()
                .all(|key| required.contains(&key.as_str()) || optional.contains(&key.as_str()))
        {
            return Err(invalid("Invalid delivery configuration fields"));
        }
        let ci_service = CiServiceConfig::parse(&raw["ci_service"])?;
        let owner = raw["owner"].as_str().unwrap_or_default();
        if owner.is_empty() || owner.len() > 128 {
            return Err(invalid("Invalid delivery owner"));
        }
        let worker_id = raw["worker_id"].as_str().unwrap_or_default();
        if !is_identifier_64(worker_id) {
            return Err(invalid("Invalid delivery worker"));
        }
        let database = &raw["database"];
        let database_keys: Vec<&str> = match database.as_object() {
            Some(map) => map.keys().map(String::as_str).collect(),
            None => return Err(invalid("Invalid delivery database scope")),
        };
        if database_keys.len() != 4
            || !["host", "port", "name", "user"]
                .iter()
                .all(|key| database_keys.contains(key))
            || database["host"].as_str() != Some("/var/run/postgresql")
            || database["port"].as_i64() != Some(5432)
            || database["name"].as_str() != Some("forge_agent")
            || database["user"].as_str() != Some("forge_coding_reconciler")
        {
            return Err(invalid("Invalid delivery database scope"));
        }
        let projects_raw = raw["projects"]
            .as_object()
            .ok_or_else(|| invalid("Invalid delivery projects"))?;
        if projects_raw.is_empty() || projects_raw.len() > 64 {
            return Err(invalid("Invalid delivery projects"));
        }
        let mut projects = BTreeMap::new();
        for (alias, value) in projects_raw {
            let repository = value["repository"].as_str().unwrap_or_default();
            let repository_valid = {
                let mut parts = repository.split('/');
                let owner_part = parts.next().unwrap_or_default();
                let name_part = parts.next().unwrap_or_default();
                parts.next().is_none()
                    && !owner_part.is_empty()
                    && !name_part.is_empty()
                    && repository.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-' | b'/')
                    })
            };
            let keys: Vec<&str> = match value.as_object() {
                Some(map) => map.keys().map(String::as_str).collect(),
                None => return Err(invalid("Invalid delivery repository")),
            };
            if !is_identifier_64(alias)
                || keys.len() != 2
                || !keys.contains(&"repository")
                || !keys.contains(&"canonical_repo")
                || !repository_valid
            {
                return Err(invalid("Invalid delivery repository"));
            }
            let canonical_repo = absolute_path(&value["canonical_repo"])
                .ok_or_else(|| invalid("Invalid canonical repository path"))?;
            projects.insert(
                alias.clone(),
                DeliveryProject {
                    repository: repository.to_string(),
                    canonical_repo,
                },
            );
        }
        let path_field = |key: &str| -> DeliveryResult<PathBuf> {
            absolute_path(&raw[key])
                .ok_or_else(|| invalid("Delivery paths must be explicit absolute paths"))
        };
        let job = raw["jenkins_job"]
            .as_str()
            .unwrap_or("forge-exact-candidate");
        if job != "forge-exact-candidate" && job != "forge-native-candidate" {
            return Err(invalid("Invalid fixed CI job"));
        }
        let instance = match raw.get("jenkins_instance") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let text = value.as_str().unwrap_or_default();
                if !is_identifier_64(text) {
                    return Err(invalid("Invalid delivery CI instance alias"));
                }
                Some(text.to_string())
            }
        };
        let profile = CiGateContractFactory::new(
            raw["verification_profile"]
                .as_str()
                .unwrap_or(LEGACY_PROFILE),
        )
        .map(|factory| factory.create().profile)
        .map_err(DeliveryError::value)?;
        let native = profile == forge_ci_common::native_policy::NATIVE_PROFILE;
        let binding_keys = ["policy_path", "policy_sha256", "verifier_sha256"];
        if native != binding_keys.iter().all(|k| raw.get(*k).is_some())
            || (!native && binding_keys.iter().any(|k| raw.get(*k).is_some()))
        {
            return Err(invalid(
                "Native verifier requires an explicit policy and binary binding",
            ));
        }
        let policy_path = if native {
            Some(path_field("policy_path")?)
        } else {
            None
        };
        let policy_sha256 = if native {
            Some(digest(raw["policy_sha256"].as_str().unwrap_or_default())?)
        } else {
            None
        };
        let verifier_sha256 = if native {
            Some(digest(raw["verifier_sha256"].as_str().unwrap_or_default())?)
        } else {
            None
        };
        Ok(DeliveryConfig {
            owner: owner.to_string(),
            worker_id: worker_id.to_string(),
            database: database.clone(),
            projects,
            state_root: path_field("state_root")?,
            spool_root: path_field("spool_root")?,
            results_root: path_field("results_root")?,
            github_config_dir: path_field("github_config_dir")?,
            verifier: path_field("verifier")?,
            policy_path,
            policy_sha256,
            verifier_sha256,
            jenkins_job: job.to_string(),
            verification_profile: profile,
            jenkins_instance: instance,
            ci_service,
        })
    }
}

/// Verification transport port backed by `forge-ci-service` (`/forge/v1/dispatch`),
/// replacing the retired `ForgeJenkinsPort` CLI and read-observer adapters.
pub trait CiVerifierPort: Send {
    fn find(&mut self, job: &str, expected: &Value) -> DeliveryResult<Option<(String, Value)>>;
    fn submit(&mut self, parameters: &Value) -> DeliveryResult<i64>;
    fn stop(&mut self, queue: Option<i64>, build: Option<i64>) -> DeliveryResult<Value>;
    fn queue_cancelled_without_build(&mut self, queue_text: &str) -> DeliveryResult<bool>;
}

impl CiVerifierPort for CiServiceClient {
    fn find(&mut self, job: &str, expected: &Value) -> DeliveryResult<Option<(String, Value)>> {
        CiServiceClient::find(self, job, expected)
    }

    fn submit(&mut self, parameters: &Value) -> DeliveryResult<i64> {
        CiServiceClient::submit(self, parameters)
    }

    fn stop(&mut self, queue: Option<i64>, build: Option<i64>) -> DeliveryResult<Value> {
        CiServiceClient::stop(self, queue, build)
    }

    fn queue_cancelled_without_build(&mut self, queue_text: &str) -> DeliveryResult<bool> {
        let queue_id = queue_text
            .parse::<i64>()
            .map_err(|_| DeliveryError::value("Invalid forge-ci-service queue ID".to_string()))?;
        CiServiceClient::queue_cancelled_without_build(self, queue_id)
    }
}

/// The process effective uid, for composition code that
/// needs the delivery owner.
pub fn owner_uid() -> u32 {
    effective_uid()
}

/// Native executables have a separate bounded limit from legacy script sources.
pub fn verifier_maximum(profile: &str) -> usize {
    if profile == forge_ci_common::native_policy::NATIVE_PROFILE {
        64 * 1024 * 1024
    } else {
        1024 * 1024
    }
}

/// In-memory `CiVerifierPort` double for offline unit, component, and BDD tests.
#[cfg(any(test, feature = "test-doubles"))]
#[derive(Clone, Default)]
pub struct MemoryCiVerifier {
    state: std::sync::Arc<std::sync::Mutex<MemoryCiState>>,
}

#[cfg(any(test, feature = "test-doubles"))]
#[derive(Default)]
struct MemoryCiState {
    finds: std::collections::VecDeque<DeliveryResult<Option<(String, Value)>>>,
    submits: std::collections::VecDeque<DeliveryResult<i64>>,
    stops: std::collections::VecDeque<DeliveryResult<Value>>,
    cancelled: std::collections::VecDeque<DeliveryResult<bool>>,
    find_calls: Vec<(String, Value)>,
    submit_calls: Vec<Value>,
    stop_calls: Vec<(Option<i64>, Option<i64>)>,
    cancelled_calls: Vec<String>,
}

#[cfg(any(test, feature = "test-doubles"))]
impl MemoryCiVerifier {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_find(&self, reply: DeliveryResult<Option<(String, Value)>>) {
        self.state.lock().unwrap().finds.push_back(reply);
    }

    pub fn push_submit(&self, reply: DeliveryResult<i64>) {
        self.state.lock().unwrap().submits.push_back(reply);
    }

    pub fn push_stop(&self, reply: DeliveryResult<Value>) {
        self.state.lock().unwrap().stops.push_back(reply);
    }

    pub fn push_cancelled(&self, reply: DeliveryResult<bool>) {
        self.state.lock().unwrap().cancelled.push_back(reply);
    }

    pub fn find_calls(&self) -> Vec<(String, Value)> {
        self.state.lock().unwrap().find_calls.clone()
    }

    pub fn submit_calls(&self) -> Vec<Value> {
        self.state.lock().unwrap().submit_calls.clone()
    }

    pub fn stop_calls(&self) -> Vec<(Option<i64>, Option<i64>)> {
        self.state.lock().unwrap().stop_calls.clone()
    }

    pub fn cancelled_calls(&self) -> Vec<String> {
        self.state.lock().unwrap().cancelled_calls.clone()
    }
}

#[cfg(any(test, feature = "test-doubles"))]
impl CiVerifierPort for MemoryCiVerifier {
    fn find(&mut self, job: &str, expected: &Value) -> DeliveryResult<Option<(String, Value)>> {
        let mut state = self.state.lock().unwrap();
        state.find_calls.push((job.to_string(), expected.clone()));
        state.finds.pop_front().unwrap_or(Ok(None))
    }

    fn submit(&mut self, parameters: &Value) -> DeliveryResult<i64> {
        let mut state = self.state.lock().unwrap();
        state.submit_calls.push(parameters.clone());
        state.submits.pop_front().unwrap_or(Ok(1))
    }

    fn stop(&mut self, queue: Option<i64>, build: Option<i64>) -> DeliveryResult<Value> {
        let mut state = self.state.lock().unwrap();
        state.stop_calls.push((queue, build));
        state.stops.pop_front().unwrap_or(Ok(Value::Null))
    }

    fn queue_cancelled_without_build(&mut self, queue_text: &str) -> DeliveryResult<bool> {
        let mut state = self.state.lock().unwrap();
        state.cancelled_calls.push(queue_text.to_string());
        state.cancelled.pop_front().unwrap_or(Ok(false))
    }
}
