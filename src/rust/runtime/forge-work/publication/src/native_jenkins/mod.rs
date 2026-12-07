//! Native exact-source verification through the shared trusted
//! Jenkins port (work_native_jenkins.py).
//!
//! Only a current local-review lease may create a CI action.
//! Later hosted and merge checks reobserve that action; they
//! cannot start another build. Parent-owned sidecars retain the
//! native-to-Jenkins gate binding and restart cleanup intent.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::worker::ports_runtime::SupervisorPort;
use crate::worker::review_candidate::ReviewedCandidateProvider;

use crate::publication::ci_contract::{
    CiGateContract, CiGateContractFactory, CiGatePlan, LEGACY_PROFILE, SCOPED_PROFILE,
};
use crate::publication::durable_files::{effective_uid, read_private};
use crate::publication::native_identity_provider::NativeVerificationIdentityProvider;
use crate::publication::publication_clients::{
    GitHubPullRequestClient, GitRepositoryProvider, PublicationError,
};
use crate::publication::publication_config::PublicationConfig;
use crate::publication::trusted_delivery::{
    canonical_bytes, contract_for_config, validate_uid, DeliveryResult, RequireLease,
};
use crate::publication::trusted_delivery_provider::TrustedDeliveryPort;

pub(super) type Clock = Box<dyn Fn() -> f64 + Send>;
pub(super) type Wait = Box<dyn FnMut(f64) + Send>;
pub type Emitter = Box<dyn crate::publication::jenkins_lifecycle::JenkinsEventEmitter>;
pub type SharedEventLookup = dyn Fn(&str, &str, &str) -> Result<Vec<Value>, String> + Send + Sync;

pub fn monotonic_now() -> f64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Narrow transport boundary for observing and stopping an admitted verification.
pub(super) trait VerificationTransport: Send {
    fn observe(
        &mut self,
        delivery: &mut TrustedDeliveryPort,
        request: &Value,
        require_lease: &RequireLease<'_>,
    ) -> DeliveryResult<Value>;

    fn cancel(
        &mut self,
        delivery: &mut TrustedDeliveryPort,
        request: &Value,
        require_lease: &RequireLease<'_>,
    ) -> DeliveryResult<Value>;
}

struct TrustedVerificationTransport;

impl VerificationTransport for TrustedVerificationTransport {
    fn observe(
        &mut self,
        delivery: &mut TrustedDeliveryPort,
        request: &Value,
        require_lease: &RequireLease<'_>,
    ) -> DeliveryResult<Value> {
        delivery.verify(request, require_lease)
    }

    fn cancel(
        &mut self,
        delivery: &mut TrustedDeliveryPort,
        request: &Value,
        require_lease: &RequireLease<'_>,
    ) -> DeliveryResult<Value> {
        delivery.cancel(request, require_lease)
    }
}

pub struct NativeJenkinsVerification {
    pub config: PublicationConfig,
    pub store: Box<dyn NativeCiStorePort>,
    pub git: GitRepositoryProvider,
    pub candidates: ReviewedCandidateProvider,
    pub delivery: TrustedDeliveryPort,
    pub(super) transport: Box<dyn VerificationTransport>,
    pub supervisor: Box<dyn SupervisorPort + Send>,
    pub client: Option<GitHubPullRequestClient>,
    pub identities: Option<NativeVerificationIdentityProvider>,
    pub branch_provider: Option<Box<dyn BranchProviderObject>>,
    pub emitter: Option<Emitter>,
    pub event_lookup: Option<Arc<SharedEventLookup>>,
    pub jenkins_instance: Option<String>,
    pub contract: CiGateContract,
    pub version: String,
    pub stop: Arc<AtomicBool>,
    pub(super) clock: Clock,
    pub(super) wait: Wait,
    pub(super) drain: Option<Box<dyn FnMut() + Send>>,
    pub timeout: f64,
    pub cleanup_timeout: f64,
    pub(super) reconciliation_warnings: HashMap<String, ((String, String), f64, i64)>,
    pub(super) action_iterator: Option<VecDeque<PathBuf>>,
}

impl NativeJenkinsVerification {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: PublicationConfig,
        store: Box<dyn NativeCiStorePort>,
        git: GitRepositoryProvider,
        candidates: ReviewedCandidateProvider,
        delivery: TrustedDeliveryPort,
        supervisor: Box<dyn SupervisorPort + Send>,
    ) -> Result<Self, PublicationError> {
        let contract = contract_for_config(&delivery.config)
            .map_err(|error| PublicationError::new(&error.to_string()))?;
        let version = binding_version(&contract.profile)
            .map_err(|message| PublicationError::new(&message))?;
        Ok(NativeJenkinsVerification {
            config,
            store,
            git,
            candidates,
            delivery,
            transport: Box::new(TrustedVerificationTransport),
            supervisor,
            client: None,
            identities: None,
            branch_provider: None,
            emitter: None,
            event_lookup: None,
            jenkins_instance: None,
            contract,
            version,
            stop: Arc::new(AtomicBool::new(false)),
            clock: Box::new(monotonic_now),
            wait: Box::new(|seconds| {
                std::thread::sleep(std::time::Duration::from_secs_f64(seconds.max(0.0)))
            }),
            drain: None,
            timeout: 3600.0,
            cleanup_timeout: 45.0,
            reconciliation_warnings: HashMap::new(),
            action_iterator: None,
        })
    }

    pub fn set_clock(&mut self, clock: Clock) {
        self.clock = clock;
    }

    pub fn set_wait(&mut self, wait: Wait) {
        self.wait = wait;
    }

    pub(super) fn now(&self) -> f64 {
        (self.clock)()
    }

    pub(super) fn wait(&mut self, seconds: f64) {
        if let Some(drain) = &mut self.drain {
            drain();
        }
        (self.wait)(seconds);
    }

    /// Drain the owner's existing notification socket during
    /// long CI waits (Python's listen_scope context manager):
    /// the returned guard clears the drain on drop.
    pub fn listen_scope(&mut self, drain: Box<dyn FnMut() + Send>) -> ListenScope<'_> {
        self.drain = Some(drain);
        ListenScope { owner: self }
    }

    /// Set or clear the wait drain directly (the host run loop
    /// installs it for the duration of a listen scope, where the
    /// guard form cannot be held across the worker's own borrows).
    pub fn set_drain(&mut self, drain: Option<Box<dyn FnMut() + Send>>) {
        self.drain = drain;
    }

    pub(super) fn scope(
        &self,
        value: &Value,
        job: &Value,
    ) -> Result<Map<String, Value>, PublicationError> {
        if !value.is_object()
            || text(value, "owner_id") != self.config.worker.owner
            || !self
                .config
                .repositories
                .contains_key(text(value, "project_alias"))
        {
            return Err(err("native_ci_scope_denied"));
        }
        for key in [
            "task_id",
            "attempt_id",
            "review_id",
            "workflow_id",
            "correlation_id",
        ] {
            validate_uid(text(value, key)).map_err(|_| err("native_ci_scope_denied"))?;
        }
        for key in IDENTITY {
            if let Some(expected) = job.get(key) {
                let expected_text = match expected {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                if text(value, key) != expected_text {
                    return Err(err("native_ci_scope_changed"));
                }
            }
        }
        let mut scope = Map::new();
        for key in IDENTITY {
            scope.insert(key.to_string(), json!(text(value, key)));
        }
        Ok(scope)
    }

    pub(super) fn directory(&self, action: &str) -> Result<PathBuf, PublicationError> {
        let action = validate_uid(action).map_err(|_| err("native_ci_state_changed"))?;
        let path = self
            .delivery
            .config
            .state_root
            .join("actions")
            .join(&action);
        let parent = path.parent().expect("actions parent").to_path_buf();
        let is_link = |candidate: &Path| {
            candidate
                .symlink_metadata()
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(false)
        };
        if is_link(&path) || is_link(&parent) {
            return Err(err("native_ci_state_changed"));
        }
        Ok(path)
    }

    pub(super) fn read_binding(&self, action: &str) -> Result<Value, PublicationError> {
        let value = read_json(
            &self.directory(action)?.join("native-binding.json"),
            Some(effective_uid()),
        )?;
        if value.get("version").and_then(Value::as_str) != Some(self.version.as_str())
            || value
                .get("request")
                .and_then(|request| request.get("action_id"))
                .and_then(Value::as_str)
                != Some(action)
            || value.get("transport_sha256").and_then(Value::as_str)
                != Some(self.transport_digest()?.as_str())
        {
            return Err(err("native_ci_state_changed"));
        }
        if self.contract.profile == SCOPED_PROFILE
            || crate::publication::ci_phases::is_event_profile(&self.contract.profile)
        {
            let plan = self.plan(&value)?;
            if plan.checks != self.config.checks
                || plan.required_hosted_checks() != self.config.required_hosted_checks
            {
                return Err(err("native_ci_configured_scope_changed"));
            }
        }
        Ok(value)
    }

    pub(super) fn transport_digest(&self) -> Result<String, PublicationError> {
        let selected = &self.delivery.config;
        let (binary_sha256, config_sha256) = if let Some(ci_service) = &selected.ci_service {
            let token = ci_service
                .read_token()
                .map_err(|error| PublicationError::new(&error.to_string()))?;
            (
                sha256_hex(ci_service.endpoint.as_bytes()),
                sha256_hex(token.as_bytes()),
            )
        } else {
            let raw = read_private(&selected.jenkins_config, 65_536, None)
                .map_err(|message| PublicationError::new(&message))?;
            (selected.jenkins_binary_sha256.clone(), sha256_hex(&raw))
        };
        let mut identity = json!({
            "binary_sha256": binary_sha256,
            "config_sha256": config_sha256,
            "job": selected.jenkins_job,
            "spool": selected.spool_root.to_string_lossy(),
            "results": selected.results_root.to_string_lossy(),
            "verifier": selected.verifier.to_string_lossy(),
        });
        if self.contract.profile == SCOPED_PROFILE
            || crate::publication::ci_phases::is_event_profile(&self.contract.profile)
        {
            identity["verification_profile"] = json!(self.contract.profile);
            identity["verification_scope"] = json!(self.config.jenkins_verification_scope);
        }
        if self.contract.profile == forge_ci_common::native_policy::NATIVE_PROFILE {
            identity["policy_path"] = json!(selected.policy_path);
            identity["policy_sha256"] = json!(selected.policy_sha256);
            identity["verifier_sha256"] = json!(selected.verifier_sha256);
        }
        Ok(sha256_hex(&canonical_bytes(&identity)))
    }

    pub(super) fn plan(&self, binding: &Value) -> Result<CiGatePlan, PublicationError> {
        let request = &binding["request"];
        let profile = request
            .get("verification_profile")
            .and_then(Value::as_str)
            .unwrap_or(LEGACY_PROFILE)
            .to_string();
        let expected =
            binding_version(&profile).map_err(|message| PublicationError::new(&message))?;
        if binding.get("version").and_then(Value::as_str) != Some(expected.as_str()) {
            return Err(err("native_ci_profile_changed"));
        }
        if let Some(reference) = binding.get("content_identity") {
            let identities = self
                .identities
                .as_ref()
                .ok_or_else(|| err("native_identity_provider_required"))?;
            let generation = text(reference, "generation");
            let snapshot = identities.read(generation)?;
            if !NativeVerificationIdentityProvider::reference_matches(reference, &snapshot)
                || snapshot.get("scope") != binding.get("scope")
                || snapshot["provenance"]["native_gate_manifest_sha256"]
                    != binding["native_gate_manifest_sha256"]
            {
                return Err(err("native_identity_source_changed"));
            }
            return NativeVerificationIdentityProvider::plan(&snapshot)
                .map_err(|message| PublicationError::new(&message));
        }
        let plan = CiGateContractFactory::new(&profile)
            .map_err(|message| PublicationError::new(&message))?
            .create()
            .plan(
                request
                    .get("branch_scope")
                    .and_then(Value::as_str)
                    .unwrap_or("detached"),
            )
            .map_err(|message| PublicationError::new(&message))?;
        if (profile == SCOPED_PROFILE || crate::publication::ci_phases::is_event_profile(&profile))
            && (binding.get("logical_checks") != Some(&json!(plan.logical_checks))
                || binding.get("policy_required_hosted_checks")
                    != Some(&json!(plan.logical_checks)))
        {
            return Err(err("native_ci_policy_scope_changed"));
        }
        Ok(plan)
    }

    pub(super) fn commands(
        &mut self,
        binding: &Value,
    ) -> Result<Vec<Vec<String>>, PublicationError> {
        let plan = self.plan(binding)?;
        Ok(if plan.profile == LEGACY_PROFILE {
            self.config.checks.clone()
        } else {
            plan.checks.clone()
        })
    }
}

pub struct ListenScope<'a> {
    pub(super) owner: &'a mut NativeJenkinsVerification,
}

impl<'a> ListenScope<'a> {
    pub fn owner(&mut self) -> &mut NativeJenkinsVerification {
        self.owner
    }
}

impl Drop for ListenScope<'_> {
    fn drop(&mut self) {
        self.owner.drain = None;
    }
}

mod accounting;
mod bridges;
mod factory;
mod prepare;
mod publish;
mod run_loop;
mod spool;
mod stage_evidence;

pub use accounting::{
    binding_version, native_check_accounting, NativeCheckAccounting, NativeCiStorePort, IDENTITY,
    LOGICAL_CHECKS, SCOPED_VERSION, VERSION,
};
pub use bridges::BranchProviderObject;
pub(crate) use bridges::{is_ownership_conflict, reservation_value_pub};
pub use factory::{create_native_jenkins, NativeJenkinsOptions, SharedNativeCi};
pub use publish::to_publication;
pub use run_loop::NativeRunError;

use accounting::{err, is_int, read_json, sha256_hex, text, text_map, write_json};

#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
mod offline_more_tests;
#[cfg(test)]
mod tests;
