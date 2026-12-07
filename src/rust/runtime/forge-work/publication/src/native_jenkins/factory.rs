use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use serde_json::Value;

use crate::worker::ports_runtime::SupervisorPort;
use crate::worker::review_candidate::ReviewedCandidateProvider;
use crate::worker::review_ports::{
    ChecksPort, HostedChecksPort, HostedReportData, NativeCiPort, ReviewError, VerificationFailure,
};

use crate::publication::ci_contract::SCOPED_PROFILE;
use crate::publication::durable_files::{effective_uid, read_private};
use crate::publication::merge::MergeNativeCiPort;
use crate::publication::native_identity_provider::NativeVerificationIdentityProvider;
use crate::publication::publication_clients::{
    GitHubPullRequestClient, GitRepositoryProvider, ProviderError, PublicationError,
};
use crate::publication::publication_config::PublicationConfig;
use crate::publication::trusted_delivery::{contract_for_config, DeliveryConfig};

use super::bridges::*;
use super::run_loop::funnel_report;
use super::*;

/// Composition inputs for create_native_jenkins: the Python
/// factory's injectable factories become explicit parameters.
pub struct NativeJenkinsOptions {
    pub client: Option<GitHubPullRequestClient>,
    pub stop: Option<Arc<AtomicBool>>,
    pub emitter: Option<Emitter>,
    pub event_lookup: Option<Arc<SharedEventLookup>>,
    pub jenkins_instance: Option<String>,
    pub identity_provider: Option<NativeVerificationIdentityProvider>,
    pub branch_provider: Option<Box<dyn BranchProviderObject>>,
    pub observer: Option<Box<dyn crate::publication::trusted_delivery::JenkinsObserverPort>>,
    pub jenkins_execute: Box<dyn crate::publication::publication_clients::CommandExecutor>,
    pub execute: Box<dyn crate::publication::publication_clients::CommandExecutor>,
    pub git_port: Arc<dyn crate::publication::artifact_source::GitArtifactGitPort + Send + Sync>,
}

/// The create_native_jenkins factory: validates the delivery
/// configuration against the publication scope before building
/// the verification.
#[allow(clippy::too_many_arguments)]
pub fn create_native_jenkins(
    config: &PublicationConfig,
    store: Box<dyn NativeCiStorePort>,
    git: GitRepositoryProvider,
    candidates: ReviewedCandidateProvider,
    supervisor: Box<dyn SupervisorPort + Send>,
    options: NativeJenkinsOptions,
) -> Result<NativeJenkinsVerification, String> {
    let config_path = config
        .jenkins_delivery_config
        .clone()
        .ok_or_else(|| "Native Jenkins delivery configuration is unavailable".to_string())?;
    let raw = read_private(&config_path, 65_536, Some(effective_uid()))?;
    let raw: Value =
        serde_json::from_slice(&raw).map_err(|_| "Invalid delivery configuration".to_string())?;
    let mut selected = DeliveryConfig::parse(&raw).map_err(|error| error.to_string())?;
    let contract = contract_for_config(&selected).map_err(|error| error.to_string())?;
    if contract.profile != config.jenkins_verification_profile {
        return Err("Native Jenkins profile selections disagree".to_string());
    }
    let expected_scope = if config.jenkins_verification_scope == "main" {
        "main"
    } else {
        "detached"
    };
    let expected_plan = contract.plan(expected_scope)?;
    let legacy_logical_ok = {
        let names: std::collections::HashSet<&str> = config
            .required_hosted_checks
            .iter()
            .map(|row| row[2].as_str())
            .collect();
        names
            == LOGICAL_CHECKS
                .iter()
                .copied()
                .collect::<std::collections::HashSet<&str>>()
    };
    if selected.owner != config.worker.owner
        || selected.github_config_dir != config.github_config_dir
        || config.checks != expected_plan.checks
        || if contract.profile == SCOPED_PROFILE
            || crate::publication::ci_phases::is_event_profile(&contract.profile)
        {
            config.required_hosted_checks != expected_plan.required_hosted_checks()
        } else {
            !legacy_logical_ok
        }
    {
        return Err("Native Jenkins configuration does not match publication scope".to_string());
    }
    if config.native_delivery_mode == "branch-first-v1"
        && selected.jenkins_job != "forge-native-candidate"
    {
        return Err("Branch-first delivery requires the isolated native Jenkins job".to_string());
    }
    for (alias, repository) in &config.repositories {
        let project = selected
            .projects
            .get(alias)
            .ok_or_else(|| "Native Jenkins project scope changed".to_string())?;
        let canonical = config
            .worker
            .projects
            .iter()
            .find(|(name, _)| name == alias)
            .map(|(_, path)| path.clone());
        if &project.repository != repository || Some(&project.canonical_repo) != canonical.as_ref()
        {
            return Err("Native Jenkins project scope changed".to_string());
        }
    }
    selected.state_root = config.state_root().join("native-ci");
    let factory = crate::publication::trusted_delivery_provider::DeliveryProviderFactory {
        config: selected,
        observer: options.observer,
    };
    let delivery = factory
        .create(options.jenkins_execute, options.execute, options.git_port)
        .map_err(|error| error.to_string())?;
    let mut verification = NativeJenkinsVerification::new(
        config.clone(),
        store,
        git,
        candidates,
        delivery,
        supervisor,
    )
    .map_err(|error| error.code().to_string())?;
    verification.client = options.client;
    if let Some(stop) = options.stop {
        verification.stop = stop;
    }
    verification.emitter = options.emitter;
    verification.event_lookup = options.event_lookup;
    verification.jenkins_instance = options.jenkins_instance;
    verification
        .install_identities(options.identity_provider)
        .map_err(|error| error.code().to_string())?;
    verification.branch_provider = options.branch_provider;
    Ok(verification)
}

impl ChecksPort for NativeJenkinsVerification {
    fn quiesce(&mut self, job: &Value) -> Result<(), ReviewError> {
        NativeJenkinsVerification::quiesce(self, job)
            .map_err(|error| ReviewError::other(error.code()))
    }

    fn run(
        &mut self,
        job: &Value,
        repo: &Path,
        lost: &AtomicBool,
    ) -> Result<crate::worker::review_ports::VerificationReportData, VerificationFailure> {
        match self.run_native(job, repo, lost) {
            Ok(report) => Ok(report.into_data()),
            Err(NativeRunError::Failure(failure)) => Err(failure),
            Err(NativeRunError::Publication(error)) => Err(VerificationFailure {
                report: Box::new(funnel_report(error.code()).into_data()),
            }),
        }
    }
}

impl HostedChecksPort for NativeJenkinsVerification {
    fn observe(&mut self, job: &Value) -> Result<HostedReportData, ReviewError> {
        self.observe_native(job)
            .map_err(|error| ReviewError::other(error.code()))
    }
}

impl NativeCiPort for NativeJenkinsVerification {
    fn prepare_identity(&mut self, job: &Value, repo: &Path) -> Result<Option<Value>, ReviewError> {
        NativeJenkinsVerification::prepare_identity(self, job, repo)
            .map_err(|error| ReviewError::other(error.code()))
    }

    fn evidence(&mut self, job: &Value, repo: &Path) -> Result<Option<Value>, ReviewError> {
        if !self
            .index_path(text(job, "review_id"))
            .map(|path| path.exists())
            .unwrap_or(false)
        {
            return Ok(None);
        }
        self.evidence_binding(job, repo)
            .map(Some)
            .map_err(|error| ReviewError::other(error.code()))
    }

    fn failure_context(&mut self, job: &Value) -> Result<Option<Value>, ReviewError> {
        NativeJenkinsVerification::failure_context(self, job)
            .map_err(|error| ReviewError::other(error.code()))
    }

    fn identity_reference(&mut self, snapshot: &Value) -> Result<Value, ReviewError> {
        if self.identities.is_none() {
            return Err(ReviewError::other("native_identity_provider_required"));
        }
        NativeVerificationIdentityProvider::reference(snapshot)
            .map_err(|error| ReviewError::other(error.code()))
    }
}

impl MergeNativeCiPort for NativeJenkinsVerification {
    fn publication_job(&mut self, job: &Value) -> Result<Value, ProviderError> {
        NativeJenkinsVerification::publication_job(self, job).map_err(ProviderError::Publication)
    }
}

/// Shared ownership of the one verification object: Python's
/// factory passes the same NativeJenkinsVerification to the
/// publication worker, the reviewer, the merger and the repair
/// provider. The Rust composition shares it through this handle;
/// every port locks per call (the composition is single-threaded
/// in the same interleaving as Python's).
#[derive(Clone)]
pub struct SharedNativeCi(pub Arc<std::sync::Mutex<NativeJenkinsVerification>>);

impl SharedNativeCi {
    pub fn new(verification: NativeJenkinsVerification) -> SharedNativeCi {
        SharedNativeCi(Arc::new(std::sync::Mutex::new(verification)))
    }

    pub fn lock(&self) -> std::sync::MutexGuard<'_, NativeJenkinsVerification> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn reconcile_once(&self, limit: i64) -> Result<(), PublicationError> {
        self.lock().reconcile_once(limit)
    }

    pub fn publication_job(&self, job: &Value) -> Result<Value, PublicationError> {
        self.lock().publication_job(job)
    }

    pub fn set_drain(&self, drain: Option<Box<dyn FnMut() + Send>>) {
        self.lock().set_drain(drain);
    }
}

impl ChecksPort for SharedNativeCi {
    fn quiesce(&mut self, job: &Value) -> Result<(), ReviewError> {
        ChecksPort::quiesce(&mut *self.lock(), job)
    }

    fn run(
        &mut self,
        job: &Value,
        repo: &Path,
        lost: &AtomicBool,
    ) -> Result<crate::worker::review_ports::VerificationReportData, VerificationFailure> {
        ChecksPort::run(&mut *self.lock(), job, repo, lost)
    }
}

impl HostedChecksPort for SharedNativeCi {
    fn observe(&mut self, job: &Value) -> Result<HostedReportData, ReviewError> {
        HostedChecksPort::observe(&mut *self.lock(), job)
    }
}

impl NativeCiPort for SharedNativeCi {
    fn prepare_identity(&mut self, job: &Value, repo: &Path) -> Result<Option<Value>, ReviewError> {
        NativeCiPort::prepare_identity(&mut *self.lock(), job, repo)
    }

    fn evidence(&mut self, job: &Value, repo: &Path) -> Result<Option<Value>, ReviewError> {
        NativeCiPort::evidence(&mut *self.lock(), job, repo)
    }

    fn failure_context(&mut self, job: &Value) -> Result<Option<Value>, ReviewError> {
        NativeCiPort::failure_context(&mut *self.lock(), job)
    }

    fn identity_reference(&mut self, snapshot: &Value) -> Result<Value, ReviewError> {
        NativeCiPort::identity_reference(&mut *self.lock(), snapshot)
    }
}

impl MergeNativeCiPort for SharedNativeCi {
    fn publication_job(&mut self, job: &Value) -> Result<Value, ProviderError> {
        MergeNativeCiPort::publication_job(&mut *self.lock(), job)
    }
}

impl crate::publication::native_repair::RepairNativeCiPort for SharedNativeCi {
    fn build_reference(&mut self, job: &Value) -> Result<Value, ReviewError> {
        self.lock()
            .build_reference(job)
            .map_err(|error| ReviewError::other(error.code()))
    }
}
