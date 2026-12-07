use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{json, Value};

use crate::worker::agent_branch::{BranchError, BranchReservation};
use crate::worker::review_job::{gate_source_digest, protected_gate_path};

use crate::publication::ci_contract::{CiGateContractFactory, SCOPED_PROFILE};
use crate::publication::durable_files::{effective_uid, read_private};
use crate::publication::identity_contract::content_policy_path;
use crate::publication::native_identity_provider::NativeVerificationIdentityProvider;
use crate::publication::publication_clients::{branch_name, ProviderError, PublicationError};
use crate::publication::trusted_delivery::{
    derive_branch_scope, jenkins_gate_manifest, protected_delivery_gate, sha as validate_sha,
    validate_uid,
};
use crate::publication::verification::gate_manifest_sha256;

use super::bridges::reservation_value;
use super::*;

impl NativeJenkinsVerification {
    /// Publish only this leased stopped source, before starting
    /// Jenkins.
    pub fn publish_source(
        &mut self,
        job: &Value,
        repository: &Path,
        stop: Option<&AtomicBool>,
    ) -> Result<Value, PublicationError> {
        let context = self.store.native_ci_acquire_context(job)?;
        let scope = self.scope(&context, job)?;
        let stopped = self.stop.load(Ordering::SeqCst)
            || stop
                .map(|flag| flag.load(Ordering::SeqCst))
                .unwrap_or(false);
        if context.get("active") != Some(&json!(true))
            || stopped
            || !self.store.review_renew(job)?
        {
            return Err(err("native_branch_scope_inactive"));
        }
        let head = validate_sha(text(job, "candidate_commit"))
            .map_err(|_| err("native_ci_candidate_changed"))?;
        self.git.verify(repository, &head)?;
        let path = self
            .delivery
            .config
            .state_root
            .join("branches")
            .join(format!(
                "{}.json",
                scope["review_id"].as_str().unwrap_or_default()
            ));
        let existing = path.exists();
        let mut reservation: Option<BranchReservation> = None;
        if let Some(provider) = &mut self.branch_provider {
            if provider.persistent_enabled() {
                let mut acquire_job = job.clone();
                acquire_job["workflow_id"] = scope["workflow_id"].clone();
                acquire_job["correlation_id"] = scope["correlation_id"].clone();
                reservation = provider
                    .acquire(
                        &acquire_job,
                        scope.get("review_id").and_then(Value::as_str),
                        None,
                    )
                    .map_err(|error| match error {
                        BranchError::Conflict(conflict) => PublicationError::new(&conflict.code),
                        BranchError::Value(message) | BranchError::Store(message) => {
                            PublicationError::new(&message)
                        }
                    })?;
            }
        }
        let (selected, receipt, event) = if let Some(reservation) = &reservation {
            let mut selected = job.clone();
            selected["branch_publication_id"] = scope["review_id"].clone();
            selected["agent_profile"] = json!(reservation.agent_profile);
            selected["branch_name"] = json!(reservation.branch_name);
            let receipt = json!({
                "version": "forge-native-branch-v2",
                "scope": Value::Object(scope.clone()),
                "candidate_commit": head,
                "branch_publication_id": scope["review_id"],
                "branch": reservation.branch_name,
                "agent_profile": reservation.agent_profile,
                "reservation_epoch": reservation.reservation_epoch,
            });
            if existing && read_json(&path, Some(effective_uid()))? != receipt {
                return Err(err("native_branch_identity_changed"));
            }
            let remote = self.git.remote_head(&selected).map_err(to_publication)?;
            let mut allowed: Vec<Option<String>> = vec![None, Some(head.clone())];
            for known in [
                &reservation.head_commit_sha,
                &reservation.active_candidate_commit,
            ]
            .into_iter()
            .flatten()
            {
                allowed.push(Some(known.clone()));
            }
            if !allowed.contains(&remote) {
                return Err(err("native_branch_identity_changed"));
            }
            if remote.as_deref() != Some(head.as_str()) {
                if existing {
                    return Err(err("native_branch_requires_reconcile"));
                }
                write_json(&path, &receipt)?;
                let stopped = self.stop.load(Ordering::SeqCst)
                    || stop
                        .map(|flag| flag.load(Ordering::SeqCst))
                        .unwrap_or(false);
                if stopped || !self.store.review_renew(job)? {
                    return Err(err("native_branch_scope_inactive"));
                }
                let reservation_json = reservation_value(reservation);
                let push_result = self.git.push(
                    &selected,
                    repository,
                    &head,
                    remote.as_deref(),
                    Some(&reservation_json),
                    self.client.as_mut().map(|client| {
                        client as &mut dyn crate::publication::publication_clients::PublicationPullRequestsPort
                    }),
                );
                match push_result {
                    Ok(()) => {}
                    Err(error) if is_ownership_conflict(&error) => {
                        return Err(to_publication(error));
                    }
                    Err(_) => {
                        if self
                            .git
                            .remote_head(&selected)
                            .map_err(to_publication)?
                            .as_deref()
                            != Some(head.as_str())
                        {
                            return Err(err("native_branch_requires_reconcile"));
                        }
                    }
                }
                if self
                    .git
                    .remote_head(&selected)
                    .map_err(to_publication)?
                    .as_deref()
                    != Some(head.as_str())
                {
                    return Err(err("native_branch_requires_reconcile"));
                }
            } else if !existing {
                return Err(err("native_branch_identity_changed"));
            }
            let event = self.store.native_agent_branch_published(job, &receipt)?;
            (selected, receipt, event)
        } else {
            let mut selected = job.clone();
            selected["branch_publication_id"] = scope["review_id"].clone();
            let branch = branch_name(&selected, None)?;
            let receipt = json!({
                "version": "forge-native-branch-v1",
                "scope": Value::Object(scope.clone()),
                "candidate_commit": head,
                "branch_publication_id": scope["review_id"],
                "branch": branch,
            });
            if existing && read_json(&path, Some(effective_uid()))? != receipt {
                return Err(err("native_branch_identity_changed"));
            }
            let remote = self.git.remote_head(&selected).map_err(to_publication)?;
            if remote.is_some() && remote.as_deref() != Some(head.as_str()) {
                return Err(err("native_branch_identity_changed"));
            }
            if remote.as_deref() != Some(head.as_str()) {
                if existing {
                    return Err(err("native_branch_requires_reconcile"));
                }
                write_json(&path, &receipt)?;
                let stopped = self.stop.load(Ordering::SeqCst)
                    || stop
                        .map(|flag| flag.load(Ordering::SeqCst))
                        .unwrap_or(false);
                if stopped || !self.store.review_renew(job)? {
                    return Err(err("native_branch_scope_inactive"));
                }
                if let Err(error) = self
                    .git
                    .push(&selected, repository, &head, None, None, None)
                {
                    let _ = error;
                    if self
                        .git
                        .remote_head(&selected)
                        .map_err(to_publication)?
                        .as_deref()
                        != Some(head.as_str())
                    {
                        return Err(err("native_branch_requires_reconcile"));
                    }
                }
                if self
                    .git
                    .remote_head(&selected)
                    .map_err(to_publication)?
                    .as_deref()
                    != Some(head.as_str())
                {
                    return Err(err("native_branch_requires_reconcile"));
                }
            } else if !existing {
                return Err(err("native_branch_identity_changed"));
            }
            let event = self.store.native_branch_published(job, &receipt)?;
            (selected, receipt, event)
        };
        let _ = selected;
        if !event.is_object()
            || event.as_object().map(|object| object.len()).unwrap_or(0) != 2
            || !event
                .as_object()
                .map(|object| {
                    object.contains_key("event_id") && object.contains_key("correlation_id")
                })
                .unwrap_or(false)
            || validate_uid(text(&event, "correlation_id")).ok().as_deref()
                != scope.get("correlation_id").and_then(Value::as_str)
        {
            return Err(err("native_branch_event_unconfirmed"));
        }
        validate_uid(text(&event, "event_id"))
            .map_err(|_| err("native_branch_event_unconfirmed"))?;
        let event_path = path.with_extension("event.json");
        if event_path.exists() {
            if read_json(&event_path, None)? != event {
                return Err(err("native_branch_event_changed"));
            }
        } else {
            write_json(&event_path, &event)?;
        }
        let mut result = receipt;
        result["event_id"] = event["event_id"].clone();
        Ok(result)
    }

    /// Resolve the early owned branch from the immutable
    /// original receipt.
    pub fn publication_job(&mut self, job: &Value) -> Result<Value, PublicationError> {
        let original = job
            .get("source_review_id")
            .and_then(Value::as_str)
            .unwrap_or_else(|| text(job, "review_id"))
            .to_string();
        let manifest = self
            .candidates
            .read(&original)
            .map_err(|error| PublicationError::new(&error.to_string()))?;
        let Some(binding) = manifest.get("native_ci").cloned() else {
            return Ok(job.clone());
        };
        if !binding.is_object() || binding.get("source_publication").is_none() {
            return Ok(job.clone());
        }
        let source = binding["source_publication"].clone();
        let binding_read = self.read_binding(text(&binding["request"], "action_id"))?;
        if manifest.get("review_id").and_then(Value::as_str) != Some(original.as_str())
            || manifest.get("task_id") != job.get("task_id")
            || manifest.get("candidate_commit") != job.get("candidate_commit")
            || source.get("scope") != binding.get("scope")
            || source.get("candidate_commit") != job.get("candidate_commit")
            || source.get("branch_publication_id").and_then(Value::as_str)
                != Some(original.as_str())
            || binding_read != binding
        {
            return Err(err("native_branch_identity_changed"));
        }
        if source.get("version").and_then(Value::as_str) == Some("forge-native-branch-v2") {
            let mut selected = job.clone();
            selected["branch_publication_id"] =
                json!(validate_uid(&original).map_err(|_| err("native_branch_identity_changed"))?);
            selected["agent_profile"] = source["agent_profile"].clone();
            selected["branch_name"] = source["branch"].clone();
            if source.get("branch").and_then(Value::as_str)
                != branch_name(&selected, Some(&self.config)).ok().as_deref()
            {
                return Err(err("native_branch_identity_changed"));
            }
            return Ok(selected);
        }
        let mut selected = job.clone();
        selected["branch_publication_id"] =
            json!(validate_uid(&original).map_err(|_| err("native_branch_identity_changed"))?);
        if source.get("branch").and_then(Value::as_str)
            != branch_name(&selected, None).ok().as_deref()
        {
            return Err(err("native_branch_identity_changed"));
        }
        Ok(selected)
    }

    /// Read the genuine fixed-check build bound to this tested
    /// candidate.
    pub fn build_reference(&mut self, job: &Value) -> Result<Value, PublicationError> {
        let original = job
            .get("source_review_id")
            .and_then(Value::as_str)
            .unwrap_or_else(|| text(job, "review_id"))
            .to_string();
        let manifest = self
            .candidates
            .read(&original)
            .map_err(|error| PublicationError::new(&error.to_string()))?;
        let binding = manifest.get("native_ci").cloned().unwrap_or(Value::Null);
        if manifest.get("review_id").and_then(Value::as_str) != Some(original.as_str())
            || manifest.get("task_id") != job.get("task_id")
            || manifest.get("candidate_commit") != job.get("candidate_commit")
            || !binding.is_object()
            || self.read_binding(text(&binding["request"], "action_id"))? != binding
        {
            return Err(err("native_ci_existing_binding_required"));
        }
        let action = text(&binding["request"], "action_id").to_string();
        let observation = read_json(
            &self.directory(&action)?.join("observation.json"),
            Some(effective_uid()),
        )?;
        let receipt = observation.get("receipt").cloned().unwrap_or(Value::Null);
        let build_number = receipt.get("build_number").and_then(Value::as_i64);
        if observation.get("status").and_then(Value::as_str) != Some("passed")
            || receipt.get("cleanup_confirmed") != Some(&json!(true))
            || !is_int(receipt.get("build_number").unwrap_or(&Value::Null))
            || build_number.map(|number| number < 1).unwrap_or(true)
        {
            return Err(err("native_ci_completed_build_required"));
        }
        Ok(json!({
            "provider": "jenkins",
            "job": self.delivery.config.jenkins_job,
            "action_id": action,
            "queue_id": receipt.get("queue_id").cloned().unwrap_or(Value::Null),
            "build_number": build_number,
        }))
    }

    /// Expose only genuine correlated build metadata for author
    /// feedback.
    pub fn failure_context(&mut self, job: &Value) -> Result<Option<Value>, PublicationError> {
        let index = read_json(
            &self.index_path(text(job, "review_id"))?,
            Some(effective_uid()),
        )?;
        let binding = self.read_binding(
            &validate_uid(text(&index, "action_id"))
                .map_err(|_| err("native_ci_binding_changed"))?,
        )?;
        if binding["scope"].get("review_id") != job.get("review_id")
            || binding["request"].get("candidate_commit") != job.get("candidate_commit")
        {
            return Err(err("native_ci_binding_changed"));
        }
        let action = text(&binding["request"], "action_id").to_string();
        let result = read_json(&self.directory(&action)?.join("observation.json"), None)?;
        let receipt = result.get("receipt").cloned().unwrap_or(Value::Null);
        let build_number = receipt.get("build_number").and_then(Value::as_i64);
        if !is_int(receipt.get("build_number").unwrap_or(&Value::Null))
            || build_number.map(|number| number < 1).unwrap_or(true)
        {
            return Ok(None);
        }
        Ok(Some(json!({
            "version": 1,
            "tested_candidate": job["candidate_commit"],
            "current_main": job["integration_base"],
            "conflict_paths": [],
            "build": {
                "provider": "jenkins",
                "job": self.delivery.config.jenkins_job,
                "action_id": action,
                "queue_id": receipt.get("queue_id").cloned().unwrap_or(Value::Null),
                "build_number": build_number,
            },
        })))
    }

    pub(super) fn index_path(&self, review_id: &str) -> Result<PathBuf, PublicationError> {
        let review = validate_uid(review_id).map_err(|_| err("native_ci_review_changed"))?;
        Ok(self
            .delivery
            .config
            .state_root
            .join("reviews")
            .join(format!("{review}.json")))
    }

    pub(super) fn files(
        &mut self,
        repository: &Path,
        head: &str,
    ) -> Result<BTreeMap<String, Value>, PublicationError> {
        let raw = self.git.git(
            Some(repository),
            &["ls-tree", "-r", "--full-tree", "-z", head],
            false,
            60.0,
        )?;
        let mut files = BTreeMap::new();
        for record in raw.split(|byte| *byte == 0) {
            if record.is_empty() {
                continue;
            }
            let tab = record
                .iter()
                .position(|byte| *byte == b'\t')
                .ok_or_else(|| err("native_ci_source_unsupported"))?;
            let description = String::from_utf8_lossy(&record[..tab]).into_owned();
            let parts: Vec<&str> = description.split(' ').collect();
            if parts.len() != 3 {
                return Err(err("native_ci_source_unsupported"));
            }
            let (mode, kind, blob) = (parts[0], parts[1], parts[2]);
            let path = String::from_utf8(record[tab + 1..].to_vec())
                .map_err(|_| err("native_ci_source_unsupported"))?;
            if kind != "blob"
                || !matches!(mode, "100644" | "100755")
                || files.len() >= 20_000
                || record.len() - tab - 1 > 1024
                || path.chars().any(|character| (character as u32) < 32)
                || path.starts_with('/')
                || path.split('/').any(|part| matches!(part, "" | "." | ".."))
            {
                return Err(err("native_ci_source_unsupported"));
            }
            files.insert(path, json!([mode, blob]));
        }
        Ok(files)
    }

    pub(super) fn legacy_source(
        &mut self,
        job: &Value,
        repository: &Path,
        branch_scope: Option<&str>,
    ) -> Result<(String, String, String, String, String, String), PublicationError> {
        let head = validate_sha(&self.git.git_text(
            Some(repository),
            &["rev-parse", "HEAD"],
            false,
            60.0,
        )?)
        .map_err(|_| err("native_ci_candidate_changed"))?;
        if head != text(job, "candidate_commit") {
            return Err(err("native_ci_candidate_changed"));
        }
        let tree = validate_sha(&self.git.git_text(
            Some(repository),
            &["rev-parse", &format!("{head}^{{tree}}")],
            false,
            60.0,
        )?)
        .map_err(|_| err("native_ci_candidate_changed"))?;
        let gate_tree = crate::worker::review_candidate::tree_map(&mut self.git, repository, &head)
            .map_err(|error| PublicationError::new(&error.to_string()))?;
        let gate_source = gate_source_digest(&gate_tree, &self.contract.profile);
        let native_gate = gate_manifest_sha256(
            &json!(self.config.checks),
            &json!(self.config.required_hosted_checks),
            Some(&json!(gate_source)),
        );
        if native_gate != text(job, "gate_manifest_sha256") {
            return Err(err("native_ci_gate_changed"));
        }
        let files = self.files(repository, &head)?;
        let (source, helper, gate) = if self.contract.profile == SCOPED_PROFILE
            || crate::publication::ci_phases::is_event_profile(&self.contract.profile)
        {
            jenkins_gate_manifest(&self.delivery.config, &files, branch_scope, false)
        } else {
            jenkins_gate_manifest(&self.delivery.config, &files, None, true)
        }
        .map_err(|error| PublicationError::new(&error.to_string()))?;
        Ok((head, tree, native_gate, source, helper, gate))
    }

    pub(super) fn frozen_executor(&mut self, snapshot: &Value) -> Result<Value, PublicationError> {
        let plan = NativeVerificationIdentityProvider::plan(snapshot)
            .map_err(|message| PublicationError::new(&message))?;
        let provenance = &snapshot["provenance"];
        let verifier_raw = read_private(
            &self.delivery.config.verifier,
            crate::publication::trusted_delivery::verifier_maximum(
                &self.delivery.config.verification_profile,
            ),
            Some(0),
        )
        .map_err(|message| PublicationError::new(&message))?;
        if plan.profile != self.contract.profile
            || plan.checks != self.config.checks
            || plan.required_hosted_checks() != self.config.required_hosted_checks
            || sha256_hex(&verifier_raw) != text(provenance, "verifier_sha256")
            || self.transport_digest()? != text(provenance, "transport_sha256")
        {
            return Err(err("native_identity_new_generation_required"));
        }
        let current = CiGateContractFactory::new(&self.contract.profile)
            .map_err(|message| PublicationError::new(&message))?
            .create()
            .plan(text(provenance, "branch_scope"))
            .map_err(|message| PublicationError::new(&message))?;
        if current != plan {
            return Err(err("native_identity_executor_unsupported"));
        }
        Ok(snapshot.clone())
    }

    /// Freeze/load before branch publication or CI submission;
    /// never migrates v1.
    pub fn prepare_identity(
        &mut self,
        job: &Value,
        repository: &Path,
    ) -> Result<Option<Value>, PublicationError> {
        let mut identities = match self.identities.take() {
            Some(identities) => identities,
            None => return Ok(None),
        };
        let result = self.prepare_identity_inner(&mut identities, job, repository);
        self.identities = Some(identities);
        result
    }

    pub(super) fn prepare_identity_inner(
        &mut self,
        identities: &mut NativeVerificationIdentityProvider,
        job: &Value,
        repository: &Path,
    ) -> Result<Option<Value>, PublicationError> {
        if !identities.selected(job)? {
            return Ok(None);
        }
        let head = self
            .git
            .git_text(Some(repository), &["rev-parse", "HEAD"], false, 60.0)?;
        if validate_sha(head.trim()).map_err(|_| err("native_ci_candidate_changed"))?
            != text(job, "candidate_commit")
        {
            return Err(err("native_ci_candidate_changed"));
        }
        let review = text(job, "review_id").to_string();
        if identities.snapshot_exists(&review) {
            let snapshot = identities.acquire(job, repository, None)?;
            return self.frozen_executor(&snapshot).map(Some);
        }
        let context = self.store.native_ci_acquire_context(job)?;
        let scope = self.scope(&context, job)?;
        if context.get("active") != Some(&json!(true)) {
            return Err(err("native_ci_scope_inactive"));
        }
        let head = validate_sha(text(job, "candidate_commit"))
            .map_err(|_| err("native_ci_candidate_changed"))?;
        let main = validate_sha(text(job, "integration_base"))
            .map_err(|_| err("native_ci_candidate_changed"))?;
        let branch = if self.config.native_delivery_mode == "branch-first-v1" {
            let mut selected = job.clone();
            selected["branch_publication_id"] = scope["review_id"].clone();
            Some(branch_name(&selected, None)?)
        } else if head == main {
            Some("main".to_string())
        } else {
            None
        };
        let branch_scope = derive_branch_scope(&head, &main, branch.as_deref())
            .map_err(|error| PublicationError::new(&error.to_string()))?;
        let plan = self
            .contract
            .plan(&branch_scope)
            .map_err(|message| PublicationError::new(&message))?;
        let gate_tree = crate::worker::review_candidate::tree_map(&mut self.git, repository, &head)
            .map_err(|error| PublicationError::new(&error.to_string()))?;
        let gate_source = gate_source_digest(&gate_tree, &self.contract.profile);
        let gate = gate_manifest_sha256(
            &json!(self.config.checks),
            &json!(self.config.required_hosted_checks),
            Some(&json!(gate_source)),
        );
        let mut selected = job.clone();
        selected["gate_manifest_sha256"] = json!(gate);
        let observed = self.legacy_source(&selected, repository, Some(&branch_scope))?;
        let base = job
            .get("base_revision")
            .and_then(Value::as_str)
            .unwrap_or(&main)
            .to_string();
        let changed = self.git.git(
            Some(repository),
            &["diff", "--name-only", "-z", &base, &head],
            false,
            60.0,
        )?;
        let profile = self.contract.profile.clone();
        let gate_changes = changed
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
            .any(|path| {
                let path = String::from_utf8_lossy(path).into_owned();
                content_policy_path(&path, |candidate| protected_gate_path(candidate, &profile))
            });
        let provenance = json!({
            "candidate_commit": observed.0,
            "candidate_tree": observed.1,
            "integration_base": main,
            "branch_scope": branch_scope,
            "native_gate_source_sha256": gate_source,
            "native_gate_manifest_sha256": observed.2,
            "jenkins_gate_source_sha256": observed.3,
            "verifier_sha256": observed.4,
            "jenkins_gate_manifest_sha256": observed.5,
            "transport_sha256": self.transport_digest()?,
            "gate_changes_require_review": gate_changes,
        });
        let profile_for_protects = self.contract.profile.clone();
        let snapshot = identities.freeze(
            &selected,
            repository,
            &Value::Object(scope),
            &plan,
            &provenance,
            &|path: &str| {
                content_policy_path(path, |candidate| {
                    protected_gate_path(candidate, &profile_for_protects)
                })
            },
            &|path: &str| {
                content_policy_path(path, |candidate| {
                    protected_delivery_gate(candidate, &profile_for_protects)
                })
            },
        )?;
        match snapshot {
            Some(snapshot) => self.frozen_executor(&snapshot).map(Some),
            None => Ok(None),
        }
    }

    pub(super) fn source(
        &mut self,
        job: &Value,
        repository: &Path,
        branch_scope: Option<&str>,
    ) -> Result<(String, String, String, String, String, String), PublicationError> {
        let has_snapshot = self
            .identities
            .as_ref()
            .map(|identities| identities.snapshot_exists(text(job, "review_id")))
            .unwrap_or(false);
        if has_snapshot {
            let mut identities = self.identities.take().expect("checked");
            let head = self
                .git
                .git_text(Some(repository), &["rev-parse", "HEAD"], false, 60.0)?;
            if validate_sha(head.trim()).map_err(|_| err("native_ci_candidate_changed"))?
                != text(job, "candidate_commit")
            {
                return Err(err("native_ci_candidate_changed"));
            }
            let snapshot = identities.acquire(job, repository, None)?;
            self.identities = Some(identities);
            let snapshot = self.frozen_executor(&snapshot)?;
            let provenance = &snapshot["provenance"];
            if let Some(expected) = branch_scope {
                if text(provenance, "branch_scope") != expected {
                    return Err(err("native_identity_source_changed"));
                }
            }
            return Ok((
                text(provenance, "candidate_commit").to_string(),
                text(provenance, "candidate_tree").to_string(),
                text(provenance, "native_gate_manifest_sha256").to_string(),
                text(provenance, "jenkins_gate_source_sha256").to_string(),
                text(provenance, "verifier_sha256").to_string(),
                text(provenance, "jenkins_gate_manifest_sha256").to_string(),
            ));
        }
        self.legacy_source(job, repository, branch_scope)
    }
}

pub fn to_publication(error: ProviderError) -> PublicationError {
    match error {
        ProviderError::Publication(publication) => publication,
        ProviderError::Other(message) => PublicationError::new(&message),
        ProviderError::SourceArtifacts(error) => PublicationError::new(&error.code),
    }
}
