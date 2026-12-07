use serde_json::{json, Value};

use crate::publication::ci_contract::SCOPED_PROFILE;
use crate::publication::durable_files::{effective_uid, read_private};
use crate::publication::external_delivery::{
    BranchUpsert, ExternalDeliveryLease, ExternalDeliveryStorePort,
};
use crate::publication::external_identity::ExternalCandidateIdentityProvider;
use crate::publication::publication_clients::CommandExecutor;
use crate::publication::trusted_delivery::{
    contract_for_config, DeliveryConfig, DeliveryError, DeliveryResult, ForgeJenkinsPort,
    PARAMETERS,
};
use crate::publication::verifier_parity::RustAstPort;

use super::*;

/// The delivery provider factory: validates the Jenkins
/// client contract and the pinned binary, verifies verifier
/// policy parity where required, asserts the observer
/// scope, and composes the trusted port with its content
/// identity provider.
pub struct DeliveryProviderFactory {
    pub config: DeliveryConfig,
    pub observer: Option<Box<dyn crate::publication::trusted_delivery::JenkinsObserverPort>>,
}

impl DeliveryProviderFactory {
    pub fn create(
        self,
        jenkins_execute: Box<dyn CommandExecutor>,
        execute: Box<dyn CommandExecutor>,
        git_port: std::sync::Arc<
            dyn crate::publication::artifact_source::GitArtifactGitPort + Send + Sync,
        >,
    ) -> DeliveryResult<TrustedDeliveryPort> {
        let mut expected_endpoint = "http://127.0.0.1:18084/".to_string();
        if let Some(ci_service) = &self.config.ci_service {
            let _ = ci_service.read_token()?;
            expected_endpoint = ci_service.endpoint.clone();
        } else {
            let selected = parse_json(&read_private(
                &self.config.jenkins_config,
                65536,
                Some(effective_uid()),
            )?)?;
            let parameters: Vec<Value> = PARAMETERS.iter().map(|item| json!(item)).collect();
            if selected["endpoint"].as_str() != Some("http://127.0.0.1:18084/")
                || selected["allow_mutations"] != Value::Bool(true)
                || selected["observed_parameters"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    != parameters
            {
                return value_error(
                    "Jenkins must explicitly expose the complete public correlation contract",
                );
            }
            if sha256_hex(&read_private(
                &self.config.jenkins_binary,
                64 * 1024 * 1024,
                None,
            )?) != self.config.jenkins_binary_sha256
            {
                return value_error("Pinned Jenkins executable changed");
            }
        }
        let contract = contract_for_config(&self.config)?;
        let verifier_exists = self.config.verifier.exists()
            || self
                .config
                .verifier
                .symlink_metadata()
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(false);
        if contract.profile == forge_ci_common::native_policy::NATIVE_PROFILE {
            let descriptor = read_private(
                self.config
                    .policy_path
                    .as_ref()
                    .ok_or_else(|| DeliveryError::value("Missing native policy path"))?,
                262144,
                Some(0),
            )?;
            crate::publication::verifier_parity::verify_native_policy_descriptor(
                &descriptor,
                self.config.policy_sha256.as_deref().unwrap_or_default(),
            )?;
            let binary = read_private(&self.config.verifier, 64 * 1024 * 1024, Some(0))?;
            if self.config.verifier_sha256.as_deref() != Some(sha256_hex(&binary).as_str()) {
                return value_error("Pinned native verifier changed");
            }
        } else if contract.profile == SCOPED_PROFILE
            || contract.profile == crate::publication::ci_phases::EVENT_PROFILE
            || verifier_exists
        {
            let verifier_source = read_private(
                &self.config.verifier,
                crate::publication::trusted_delivery::verifier_maximum(
                    &self.config.verification_profile,
                ),
                Some(0),
            )?;
            crate::publication::verifier_parity::verify_verifier_policy_parity_contract(
                &contract,
                &verifier_source,
                &RustAstPort,
            )?;
        }
        let mut observer = self.observer;
        if let Some(observer) = observer.as_mut() {
            observer
                .assert_scope(
                    &self.config.jenkins_job,
                    &expected_endpoint,
                    &PARAMETERS
                        .iter()
                        .map(|item| item.to_string())
                        .collect::<Vec<_>>(),
                )
                .map_err(|error| {
                    let message = match error {
                        crate::publication::jenkins_observer::JenkinsObserverError::Unavailable(message)
                        | crate::publication::jenkins_observer::JenkinsObserverError::Invalid(message)
                        | crate::publication::jenkins_observer::JenkinsObserverError::Execute(message)
                        | crate::publication::jenkins_observer::JenkinsObserverError::Io(message) => message,
                    };
                    DeliveryError::value(message)
                })?;
        }
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&self.config.state_root)
                .map_err(|error| DeliveryError::value(error.to_string()))?;
        }
        let jenkins = ForgeJenkinsPort::new(self.config.clone(), jenkins_execute, observer);
        let mut delivery = TrustedDeliveryPort::new(self.config, jenkins, execute, None);
        delivery.identities = Some(ExternalCandidateIdentityProvider {
            artifacts: Box::new(
                crate::publication::external_identity::GitArtifactsProvider {
                    git: git_port,
                    limits: crate::publication::artifact_source::SourceLimits::default(),
                },
            ),
        });
        Ok(delivery)
    }
}

/// The external delivery worker: claims durable actions and
/// dispatches them to the trusted port under the lease
/// fence, with the persistent agent-branch reservation held
/// across prepare/verify/merge/cancel. The run loop and
/// process entry are host concerns (S7). The store sits
/// behind a RefCell because the lease fence and the dispatch
/// both need it, one call at a time (single-threaded
/// worker, as in Python).
pub struct ExternalDeliveryWorker {
    pub dao: std::rc::Rc<std::cell::RefCell<Box<dyn ExternalDeliveryStorePort>>>,
    pub delivery: TrustedDeliveryPort,
    pub worker_id: String,
    pub stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl ExternalDeliveryWorker {
    pub(super) fn lease_check(
        dao: &std::rc::Rc<std::cell::RefCell<Box<dyn ExternalDeliveryStorePort>>>,
        action: &ExternalDeliveryLease,
        stop: &std::sync::atomic::AtomicBool,
    ) -> DeliveryResult<()> {
        if stop.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(DeliveryError::LeaseLost);
        }
        match dao.borrow_mut().renew(action) {
            Ok(Value::Bool(true)) => Ok(()),
            Ok(_) => Err(DeliveryError::LeaseLost),
            // A store failure while renewing abandons the
            // action to its lease lapse rather than forging
            // ahead without a lease (Python propagates the
            // store exception to the run loop; the observable
            // outcome — no checkpoint under a dead lease —
            // is the same).
            Err(_) => Err(DeliveryError::LeaseLost),
        }
    }

    pub fn run_once(&mut self) -> Result<bool, String> {
        let Some(action) = self
            .dao
            .borrow_mut()
            .claim(&self.worker_id)
            .map_err(|error| error.to_string())?
        else {
            return Ok(false);
        };
        let dao = self.dao.clone();
        let stop_flag = self.stop.clone();
        let action_copy = action.clone();
        let require = move || -> DeliveryResult<()> {
            ExternalDeliveryWorker::lease_check(&dao, &action_copy, &stop_flag)
        };
        require().map_err(|_| "LeaseLost".to_string())?;
        let mut request = action.request.clone();
        request["action_id"] = json!(action.action_id);
        request["workflow_id"] = json!(action.workflow_id);
        request["project_alias"] = json!(action.project_alias);
        if matches!(action.kind.as_str(), "merge" | "expired_merge_observation") {
            request["observation_generation"] = json!(action.generation);
            // A new generation cannot checkpoint its predecessor's observation as its own.
            if let Some(previous) = request["previous_receipt"].as_object_mut() {
                previous.remove("observation_generation");
                previous.remove("observed_unchanged_main");
            }
        }
        let agent_profile = request["agent_profile"].as_str().map(str::to_string);
        let mut branch_reservation: Option<Value> = None;
        let mut branch_name_selected: Option<String> = None;
        if let Some(profile) = &agent_profile {
            if ["prepare", "verify", "merge", "cancel"].contains(&action.kind.as_str()) {
                let selected = request["source_branch"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| {
                        request["expected_agent_branch"]
                            .as_str()
                            .map(str::to_string)
                    })
                    .or_else(|| crate::worker::config_profile::default_agent_branch(profile).ok());
                if let Some(selected) = selected {
                    if selected != "main" {
                        let scope = crate::worker::agent_branch::branch_scope_for_branch(&selected)
                            .map_err(|error| error.to_string())?;
                        let root_task_id = request["root_task_id"]
                            .as_str()
                            .or_else(|| request["source_task_id"].as_str())
                            .unwrap_or(&action.workflow_id)
                            .to_string();
                        let task_id = request["source_task_id"]
                            .as_str()
                            .unwrap_or(&root_task_id)
                            .to_string();
                        branch_name_selected = Some(selected.clone());
                        let acquired = self
                            .dao
                            .borrow_mut()
                            .agent_branch_acquire(
                                &action.project_alias,
                                profile,
                                &selected,
                                &scope,
                                &action.workflow_id,
                                &root_task_id,
                                &task_id,
                            )
                            .map_err(|error| error.to_string())?;
                        if acquired["acquired"] != Value::Bool(true) {
                            let result = json!({
                                "status": "pending",
                                "receipt": request["previous_receipt"].clone(),
                                "summary": "Persistent agent branch is currently owned by another active workflow; waiting.",
                            });
                            require().map_err(|_| "LeaseLost".to_string())?;
                            self.dao
                                .borrow_mut()
                                .checkpoint(&action, &result)
                                .map_err(|error| error.to_string())?;
                            return Ok(true);
                        }
                        branch_reservation = Some(acquired);
                    }
                }
            }
        }
        let outcome: DeliveryResult<Value> = (|| match action.kind.as_str() {
            "source" => {
                let head = self.delivery.source_head(&action.project_alias)?;
                Ok(json!({
                    "status": "passed",
                    "receipt": {"base_revision": head},
                    "summary": "Current configured source head observed.",
                }))
            }
            "prepare" => {
                let candidate = self.delivery.prepare_candidate(&request, &require)?;
                let status = candidate["status"].as_str().unwrap_or("passed").to_string();
                let summary = if candidate["reason"].as_str() == Some("source_conflict") {
                    "Trusted source integration found conflicts; the preserved candidate needs its original author."
                } else {
                    "Exact external candidate prepared for independent review."
                };
                let result = json!({
                    "status": status,
                    "receipt": candidate.clone(),
                    "summary": summary,
                });
                if branch_reservation.is_some() && status == "passed" {
                    let resolved = candidate["source_branch"]
                        .as_str()
                        .map(str::to_string)
                        .or_else(|| branch_name_selected.clone());
                    if let Some(resolved) = resolved {
                        if resolved != "main" {
                            let scope =
                                crate::worker::agent_branch::branch_scope_for_branch(&resolved)
                                    .map_err(|error| DeliveryError::value(error.to_string()))?;
                            require()?;
                            self.dao
                                .borrow_mut()
                                .agent_branch_upsert(
                                    &action.project_alias,
                                    agent_profile.as_deref().unwrap_or_default(),
                                    &resolved,
                                    &scope,
                                    &BranchUpsert {
                                        head_commit_sha: candidate["candidate_commit"]
                                            .as_str()
                                            .map(str::to_string),
                                        fetched_main_sha: candidate["integration_base"]
                                            .as_str()
                                            .map(str::to_string),
                                        fetched_main_at: Some(
                                            crate::publication::publication_clients::utc_now_iso(),
                                        ),
                                        sync_status: Some("synced_with_main".to_string()),
                                        conflict_paths: Some(Vec::new()),
                                        cache_status: None,
                                        last_task_id: request["source_task_id"]
                                            .as_str()
                                            .map(str::to_string),
                                        last_correlation_id: request["correlation_id"]
                                            .as_str()
                                            .map(str::to_string),
                                    },
                                )
                                .map_err(|error| DeliveryError::value(error.to_string()))?;
                        }
                    }
                }
                Ok(result)
            }
            "verify" => {
                let result = self.delivery.verify(&request, &require)?;
                if branch_reservation.is_some() {
                    let cache = &result["receipt"]["cache"];
                    let cache_status = if cache.is_object() {
                        let raw = cache["restore_status"]
                            .as_str()
                            .or_else(|| cache["status"].as_str());
                        match raw {
                            Some("hit_main_seed") => Some("hit_main".to_string()),
                            Some(status @ ("hit_branch" | "hit_main" | "miss" | "disabled")) => {
                                Some(status.to_string())
                            }
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let (Some(status), Some(selected)) = (cache_status, &branch_name_selected) {
                        let scope = crate::worker::agent_branch::branch_scope_for_branch(selected)
                            .map_err(|error| DeliveryError::value(error.to_string()))?;
                        require()?;
                        self.dao
                            .borrow_mut()
                            .agent_branch_upsert(
                                &action.project_alias,
                                agent_profile.as_deref().unwrap_or_default(),
                                selected,
                                &scope,
                                &BranchUpsert {
                                    cache_status: Some(status),
                                    last_task_id: request["source_task_id"]
                                        .as_str()
                                        .map(str::to_string),
                                    last_correlation_id: request["correlation_id"]
                                        .as_str()
                                        .map(str::to_string),
                                    ..Default::default()
                                },
                            )
                            .map_err(|error| DeliveryError::value(error.to_string()))?;
                    }
                }
                Ok(result)
            }
            "expired_merge_observation" => {
                request["observation_only"] = json!(true);
                self.delivery.merge(&request, &require)
            }
            "merge" => {
                if let Some(reservation) = &branch_reservation {
                    let epoch = reservation["reservation_epoch"]
                        .as_i64()
                        .unwrap_or_default();
                    let check = self
                        .dao
                        .borrow_mut()
                        .agent_branch_verify_owner(
                            &action.project_alias,
                            agent_profile.as_deref().unwrap_or_default(),
                            &action.workflow_id,
                            epoch,
                        )
                        .map_err(|error| DeliveryError::value(error.to_string()))?;
                    if check["valid"] != Value::Bool(true) {
                        return value_error(
                            "Persistent branch ownership lost before external merge",
                        );
                    }
                }
                self.delivery.merge(&request, &require)
            }
            "cancel" => {
                let result = self.delivery.cancel(&request, &require)?;
                if let Some(reservation) = branch_reservation
                    .as_ref()
                    .filter(|_| result["status"].as_str() == Some("cancelled"))
                {
                    let epoch = reservation["reservation_epoch"]
                        .as_i64()
                        .unwrap_or_default();
                    require()?;
                    self.dao
                        .borrow_mut()
                        .agent_branch_release(
                            &action.project_alias,
                            agent_profile.as_deref().unwrap_or_default(),
                            &action.workflow_id,
                            epoch,
                            "cancelled",
                            true,
                            None,
                        )
                        .map_err(|error| DeliveryError::value(error.to_string()))?;
                }
                Ok(result)
            }
            _ => value_error("Unknown delivery action"),
        })();
        let result = match outcome {
            Ok(result) => result,
            Err(DeliveryError::Artifacts(error)) => {
                if action.kind != "prepare"
                    || error.candidate_commit
                        != request["candidate_commit"].as_str().unwrap_or_default()
                    || error.candidate_tree
                        != request["candidate_tree"].as_str().unwrap_or_default()
                {
                    return Err(
                        "Source rejection does not match its claimed preparation".to_string()
                    );
                }
                error.result()
            }
            Err(DeliveryError::Unavailable(_)) | Err(DeliveryError::Publication(_)) => json!({
                "status": "pending",
                "receipt": request["previous_receipt"].clone(),
                "summary": "Trusted delivery observation is temporarily unavailable; retaining the same bounded action.",
            }),
            Err(DeliveryError::Value(_)) if request["observation_only"] == true => json!({
                "status":"pending","receipt":request["previous_receipt"],
                "summary":"The protected source observation is incomplete. The original merge remains reserved."
            }),
            Err(DeliveryError::Value(_)) => json!({
                "status": "failed",
                "receipt": {},
                "summary": "Trusted delivery failed: ValueError",
            }),
            Err(DeliveryError::LeaseLost) => return Err("LeaseLost".to_string()),
        };
        require().map_err(|_| "LeaseLost".to_string())?;
        self.dao
            .borrow_mut()
            .checkpoint(&action, &result)
            .map_err(|error| error.to_string())?;
        if action.kind == "merge" && result["status"] == "merged" {
            if let Some(reservation) = branch_reservation.as_ref() {
                // The receipt precedes cleanup. An epoch mismatch or transport error
                // leaves cleanup to the existing periodic branch reconciler.
                self.dao
                    .borrow_mut()
                    .agent_branch_release(
                        &action.project_alias,
                        agent_profile.as_deref().unwrap_or_default(),
                        &action.workflow_id,
                        reservation["reservation_epoch"]
                            .as_i64()
                            .unwrap_or_default(),
                        "merged",
                        true,
                        result["receipt"]["merge_commit"].as_str(),
                    )
                    .map_err(|error| {
                        format!("Confirmed merge recorded; branch reconciliation pending: {error}")
                    })?;
            }
        }
        Ok(true)
    }
}
