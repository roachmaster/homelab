use std::path::{Path, PathBuf};

use forge_ci_common::config::JenkinsConfig;
use forge_ci_common::events::validate_origin;
use forge_ci_common::store::JenkinsStorePort;
use serde_json::Value;

use crate::publication::durable_files::durable_json;
use crate::publication::trusted_delivery::DeliveryConfig;

use super::state_files::{build_url_for, read_jenkins_cli_endpoint, read_json_file};

// -- the producer ---------------------------------------------------------------

pub(in crate::publication::jenkins_lifecycle) type ProgressRecords =
    Vec<(i64, serde_json::Map<String, Value>)>;

pub(in crate::publication::jenkins_lifecycle) struct ProducerIdentity {
    pub(in crate::publication::jenkins_lifecycle) project_alias: Option<Value>,
    pub(in crate::publication::jenkins_lifecycle) jenkins_instance: String,
    pub(in crate::publication::jenkins_lifecycle) job_name: Option<Value>,
    pub(in crate::publication::jenkins_lifecycle) commit_sha: Option<Value>,
    pub(in crate::publication::jenkins_lifecycle) correlation_id: Option<Value>,
    pub(in crate::publication::jenkins_lifecycle) origin: Option<String>,
}

pub(in crate::publication::jenkins_lifecycle) type ProducerClock =
    Box<dyn Fn() -> f64 + Send + Sync>;

pub struct LifecycleProducer {
    pub(in crate::publication::jenkins_lifecycle) store: Box<dyn JenkinsStorePort>,
    pub(in crate::publication::jenkins_lifecycle) config: DeliveryConfig,
    pub(in crate::publication::jenkins_lifecycle) jenkins_config: Option<JenkinsConfig>,
    pub(in crate::publication::jenkins_lifecycle) clock: ProducerClock,
    pub(in crate::publication::jenkins_lifecycle) progress_owner: u32,
}

/// Build the lifecycle producer for a delivery config, or None when
/// the config names no Jenkins instance (create_lifecycle_producer).
/// The store replaces Python's connect_factory-built JenkinsStore:
/// composition hands over a ready store port.
pub fn create_lifecycle_producer(
    delivery_config: &DeliveryConfig,
    jenkins_config: Option<&JenkinsConfig>,
    store: Option<Box<dyn JenkinsStorePort>>,
    clock: Option<ProducerClock>,
) -> Result<Option<LifecycleProducer>, String> {
    let Some(instance) = delivery_config.jenkins_instance.clone() else {
        return Ok(None);
    };
    let Some(jenkins_config) = jenkins_config else {
        return Err("lifecycle producer requires a Jenkins event configuration".to_string());
    };
    let origin = jenkins_config.instance_origin(&instance).ok_or_else(|| {
        format!("lifecycle producer Jenkins instance is not admitted: {instance}")
    })?;
    let endpoint = delivery_config
        .ci_service
        .as_ref()
        .map(|svc| svc.endpoint.clone())
        .or_else(|| read_jenkins_cli_endpoint(&delivery_config.jenkins_config));
    let endpoint_ok = endpoint
        .as_deref()
        .and_then(|value| validate_origin(value).ok())
        .is_some_and(|normalized| normalized == origin);
    if !endpoint_ok {
        return Err(
            "lifecycle producer Jenkins origin does not match the delivery client".to_string(),
        );
    }
    let Some(store) = store else {
        return Err("lifecycle producer requires a database connect factory".to_string());
    };
    Ok(Some(LifecycleProducer::new(
        store,
        delivery_config.clone(),
        Some(jenkins_config.clone()),
        clock,
        0,
    )))
}

impl LifecycleProducer {
    pub fn new(
        store: Box<dyn JenkinsStorePort>,
        delivery_config: DeliveryConfig,
        jenkins_config: Option<JenkinsConfig>,
        clock: Option<ProducerClock>,
        progress_owner: u32,
    ) -> Self {
        Self {
            store,
            config: delivery_config,
            jenkins_config,
            clock: clock.unwrap_or_else(|| {
                Box::new(|| {
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|duration| duration.as_secs_f64())
                        .unwrap_or(0.0)
                })
            }),
            progress_owner,
        }
    }

    pub(in crate::publication::jenkins_lifecycle) fn now(&self) -> f64 {
        (self.clock)()
    }

    // -- identity ---------------------------------------------------------

    /// Resolve the event identity from the binding and the journal.
    /// The journaled instance wins over the delivery config. Returns
    /// None when no Jenkins instance can be established (fail closed).
    pub(in crate::publication::jenkins_lifecycle) fn identity(
        &self,
        binding: &Value,
        journal: &serde_json::Map<String, Value>,
    ) -> Option<ProducerIdentity> {
        let request = binding
            .get("request")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let journal_instance = journal.get("jenkins_instance").and_then(Value::as_str);
        let config_instance = self.config.jenkins_instance.as_deref();
        let instance = journal_instance.or(config_instance)?.to_string();
        if let Some(config) = &self.jenkins_config {
            config.instance_origin(&instance)?;
        }
        let origin = self
            .jenkins_config
            .as_ref()
            .and_then(|config| config.instance_origin(&instance).map(str::to_string));
        Some(ProducerIdentity {
            project_alias: request.get("project_alias").cloned(),
            jenkins_instance: instance,
            job_name: Some(Value::String(self.config.jenkins_job.clone())),
            commit_sha: request.get("candidate_commit").cloned(),
            correlation_id: request.get("action_id").cloned(),
            origin,
        })
    }

    pub(in crate::publication::jenkins_lifecycle) fn build_url(
        &self,
        identity: &ProducerIdentity,
        build_number: Option<&Value>,
    ) -> Option<String> {
        let origin = identity.origin.as_ref()?;
        let build_number = build_number?;
        let job_name = identity.job_name.as_ref()?.as_str()?;
        build_url_for(origin, job_name, build_number)
    }

    // -- per-binding state files ------------------------------------------

    pub(in crate::publication::jenkins_lifecycle) fn directory(&self, action_id: &str) -> PathBuf {
        self.config.state_root.join("actions").join(action_id)
    }

    pub(in crate::publication::jenkins_lifecycle) fn load_state(
        &self,
        directory: &Path,
        filename: &str,
    ) -> serde_json::Map<String, Value> {
        read_json_file(&directory.join(filename)).unwrap_or_default()
    }

    pub(in crate::publication::jenkins_lifecycle) fn save_state(
        &self,
        directory: &Path,
        filename: &str,
        value: &serde_json::Map<String, Value>,
    ) {
        let _ = durable_json(
            &directory.join(filename),
            &Value::Object(value.clone()),
            0o600,
        );
    }

    pub(in crate::publication::jenkins_lifecycle) fn read_journal(
        &self,
        directory: &Path,
    ) -> serde_json::Map<String, Value> {
        read_json_file(&directory.join("jenkins.json")).unwrap_or_default()
    }

    pub(in crate::publication::jenkins_lifecycle) fn journal_mtime(
        &self,
        directory: &Path,
    ) -> Option<f64> {
        let metadata = std::fs::metadata(directory.join("jenkins.json")).ok()?;
        let modified = metadata.modified().ok()?;
        modified
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|duration| duration.as_secs_f64())
    }

    pub(in crate::publication::jenkins_lifecycle) fn read_observation(
        &self,
        directory: &Path,
    ) -> Option<Value> {
        read_json_file(&directory.join("observation.json")).map(Value::Object)
    }

    pub(in crate::publication::jenkins_lifecycle) fn read_binding(
        &self,
        directory: &Path,
        action_id: &str,
    ) -> Option<Value> {
        let binding = read_json_file(&directory.join("native-binding.json"))?;
        let request = binding.get("request")?.as_object()?;
        if request.get("action_id").and_then(Value::as_str) != Some(action_id) {
            return None;
        }
        Some(Value::Object(binding))
    }
}
