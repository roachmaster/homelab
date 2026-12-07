use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{json, Value};

use crate::worker::review_ports::{HostedReportData, VerificationFailure};

use crate::publication::ci_contract::LEGACY_PROFILE;
use crate::publication::durable_files::effective_uid;
use crate::publication::jenkins_lifecycle::LifecycleTracker;
use crate::publication::publication_clients::PublicationError;
use crate::publication::trusted_delivery::{validate_uid, DeliveryError};
use crate::publication::verification::{check_id, project_verification, VerificationReport};

use super::*;

/// raises both from the same method).
#[derive(Debug)]
pub enum NativeRunError {
    Failure(VerificationFailure),
    Publication(PublicationError),
}

impl From<PublicationError> for NativeRunError {
    fn from(error: PublicationError) -> Self {
        NativeRunError::Publication(error)
    }
}

pub(super) fn funnel_report(code: &str) -> VerificationReport {
    project_verification(
        &[],
        Some(code),
        1,
        code.as_bytes(),
        &sha256_hex(code.as_bytes()),
        false,
        None,
    )
}

impl NativeJenkinsVerification {
    pub fn run_native(
        &mut self,
        job: &Value,
        repository: &Path,
        stop: &AtomicBool,
    ) -> Result<VerificationReport, NativeRunError> {
        self.prepare_identity(job, repository)?;
        if self.config.native_delivery_mode == "branch-first-v1" {
            self.publish_source(job, repository, Some(stop))?;
        }
        let binding = self.prepare(job, repository)?;
        let mut tracker = self.lifecycle_tracker(&binding);
        let deadline = self.now() + self.timeout;
        let mut store = self.take_store();
        let outcome = self.run_loop(job, &binding, &mut store, stop, deadline, &mut tracker);
        self.store = store;
        outcome
    }

    pub(super) fn run_loop(
        &mut self,
        job: &Value,
        binding: &Value,
        store: &mut Box<dyn NativeCiStorePort>,
        stop: &AtomicBool,
        deadline: f64,
        tracker: &mut Option<LifecycleTracker>,
    ) -> Result<VerificationReport, NativeRunError> {
        use std::cell::RefCell;
        let store_cell = RefCell::new(store);
        let job = job.clone();
        loop {
            // require_lease, inlined: the delivery closure below
            // performs the same check through the lent store.
            if self.stop.load(Ordering::SeqCst)
                || stop.load(Ordering::SeqCst)
                || !store_cell.borrow_mut().review_renew(&job).unwrap_or(false)
            {
                return self.cancelled_outcome(binding, tracker);
            }
            if self.now() >= deadline {
                return self.cancelled_outcome(binding, tracker);
            }
            let self_stop = self.stop.clone();
            let stop_flag = stop;
            let require_lease = || -> Result<(), DeliveryError> {
                if self_stop.load(Ordering::SeqCst) || stop_flag.load(Ordering::SeqCst) {
                    return Err(DeliveryError::LeaseLost);
                }
                match store_cell.borrow_mut().review_renew(&job) {
                    Ok(true) => Ok(()),
                    _ => Err(DeliveryError::LeaseLost),
                }
            };
            let result =
                self.transport
                    .observe(&mut self.delivery, &binding["request"], &require_lease);
            match result {
                Ok(result) => {
                    let directory = self
                        .directory(text(&binding["request"], "action_id"))
                        .map_err(NativeRunError::Publication)?;
                    write_json(&directory.join("observation.json"), &result)
                        .map_err(NativeRunError::Publication)?;
                    if let Some(tracker) = tracker.as_mut() {
                        tracker.observe(&result);
                    }
                    let status = result
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if status == "passed" || status == "failed" {
                        self.persist_stage_artifacts(
                            binding,
                            &result,
                            store_cell.borrow_mut().as_mut(),
                        );
                        let mut report = self
                            .report(binding, &result, None, None)
                            .map_err(NativeRunError::Publication)?;
                        if !report.cleanup_confirmed {
                            let cleanup = self.cancel_wait(binding);
                            report = self
                                .report(
                                    binding,
                                    &result,
                                    Some("verification_scope_unstopped"),
                                    Some(cleanup),
                                )
                                .map_err(NativeRunError::Publication)?;
                        }
                        if !report.checks_passed {
                            return Err(NativeRunError::Failure(VerificationFailure {
                                report: Box::new(report.into_data()),
                            }));
                        }
                        let plan = self.plan(binding).map_err(NativeRunError::Publication)?;
                        report.summary = if plan.profile == LEGACY_PROFILE {
                            "Jenkins completed all fixed exact-source checks.".to_string()
                        } else if plan.scope == "branch" {
                            "Jenkins completed branch in-memory checks; browser/database were not run.".to_string()
                        } else {
                            "Jenkins completed full main browser and four-suite backend checks."
                                .to_string()
                        };
                        return Ok(report);
                    }
                    self.wait(2.0);
                }
                Err(DeliveryError::LeaseLost) => {
                    return self.cancelled_outcome(binding, tracker);
                }
                Err(_) => {
                    // Receipt, I/O or transport failures after a
                    // possible POST never imply the remote process
                    // stopped. Retain cancellation intent and
                    // require an actual cleanup observation.
                    let cleanup = self.cancel_wait(binding);
                    self.record_cancellation(tracker, binding);
                    let result = json!({
                        "status": "failed",
                        "summary": "Native Jenkins observation failed; scoped cleanup was requested.",
                    });
                    let report = self
                        .report(
                            binding,
                            &result,
                            Some("verification_process_unavailable"),
                            Some(cleanup),
                        )
                        .map_err(NativeRunError::Publication)?;
                    return Err(NativeRunError::Failure(VerificationFailure {
                        report: Box::new(report.into_data()),
                    }));
                }
            }
        }
    }

    pub(super) fn cancelled_outcome(
        &mut self,
        binding: &Value,
        tracker: &mut Option<LifecycleTracker>,
    ) -> Result<VerificationReport, NativeRunError> {
        let cleanup = self.cancel_wait(binding);
        self.record_cancellation(tracker, binding);
        let result = json!({
            "status": "failed",
            "summary": "Native Jenkins verification was cancelled or lost its lease.",
        });
        let report = self
            .report(
                binding,
                &result,
                Some("verification_timeout_or_cancelled"),
                Some(cleanup),
            )
            .map_err(NativeRunError::Publication)?;
        Err(NativeRunError::Failure(VerificationFailure {
            report: Box::new(report.into_data()),
        }))
    }

    pub fn evidence_binding(
        &mut self,
        job: &Value,
        repository: &Path,
    ) -> Result<Value, PublicationError> {
        let index = read_json(
            &self.index_path(text(job, "review_id"))?,
            Some(effective_uid()),
        )?;
        let binding = self.read_binding(
            &validate_uid(text(&index, "action_id"))
                .map_err(|_| err("native_ci_binding_changed"))?,
        )?;
        if binding["scope"].get("review_id") != job.get("review_id")
            || self
                .source(
                    job,
                    repository,
                    binding["request"]
                        .get("branch_scope")
                        .and_then(Value::as_str),
                )?
                .2
                != text(&binding, "native_gate_manifest_sha256")
        {
            return Err(err("native_ci_binding_changed"));
        }
        Ok(binding)
    }

    /// Hosted re-observation: exact-head status only, never a
    /// new build.
    pub fn observe_native(&mut self, job: &Value) -> Result<HostedReportData, PublicationError> {
        let job = self.publication_job(job)?;
        self.pr(&job)?;
        let original = job
            .get("source_review_id")
            .and_then(Value::as_str)
            .unwrap_or_else(|| text(&job, "review_id"))
            .to_string();
        let manifest = self
            .candidates
            .read(&original)
            .map_err(|error| PublicationError::new(&error.to_string()))?;
        if manifest.get("review_id").and_then(Value::as_str) != Some(original.as_str()) {
            return Err(err("native_ci_review_changed"));
        }
        let binding = manifest.get("native_ci").cloned().unwrap_or(Value::Null);
        if !binding.is_object()
            || self.read_binding(text(&binding["request"], "action_id"))? != binding
        {
            return Err(err("native_ci_existing_binding_required"));
        }
        let expected = [
            ("task_id", job["task_id"].clone()),
            ("candidate_commit", job["candidate_commit"].clone()),
            ("gate_manifest_sha256", job["gate_manifest_sha256"].clone()),
            ("checks_passed", json!(true)),
        ];
        if expected
            .iter()
            .any(|(key, value)| manifest.get(*key) != Some(value))
        {
            return Err(err("native_ci_candidate_changed"));
        }
        let mut normalized = job.clone();
        normalized["review_id"] = json!(original);
        normalized["attempt_id"] = manifest["attempt_id"].clone();
        normalized["workspace_digest"] = manifest["workspace_digest"].clone();
        let mut scope_job = normalized.clone();
        scope_job["owner_id"] = json!(self.config.worker.owner);
        self.scope(&binding["scope"], &scope_job)?;
        let (repository, _head) = self
            .candidates
            .acquire(&normalized)
            .map_err(|error| PublicationError::new(&error.to_string()))?;
        let mut source_job = normalized.clone();
        source_job["integration_base"] = manifest["integration_base"].clone();
        let source = self.source(
            &source_job,
            &repository,
            binding["request"]
                .get("branch_scope")
                .and_then(Value::as_str),
        )?;
        if source.2 != text(&binding, "native_gate_manifest_sha256")
            || source.4 != text(&binding, "verifier_sha256")
            || source.5 != text(&binding["request"], "gate_manifest_sha256")
        {
            return Err(err("native_ci_gate_changed"));
        }
        self.observe_saved_action(&job, &binding)
    }

    pub(super) fn observe_saved_action(
        &mut self,
        job: &Value,
        binding: &Value,
    ) -> Result<HostedReportData, PublicationError> {
        let action = text(&binding["request"], "action_id").to_string();
        if !self.directory(&action)?.join("jenkins.json").exists() {
            return Err(err("native_ci_submission_journal_required"));
        }
        // The source fence defers its cancellation to just after
        // the observation aborts, matching the durable outcome of
        // the Python closure (cancel intent + no observation).
        let store = self.take_store();
        let result = {
            use std::cell::Cell;
            let inactive = Cell::new(false);
            let store_cell = std::cell::RefCell::new(store);
            let require_source = || -> Result<(), DeliveryError> {
                let mut store = store_cell.borrow_mut();
                match self_current(&mut store, binding) {
                    Ok(true) => Ok(()),
                    Ok(false) => {
                        inactive.set(true);
                        Err(DeliveryError::LeaseLost)
                    }
                    Err(error) => Err(DeliveryError::Publication(error)),
                }
            };
            let observed =
                self.transport
                    .observe(&mut self.delivery, &binding["request"], &require_source);
            if inactive.get() {
                let _ = self.cancel_once(binding);
                self.store = store_cell.into_inner();
                return Err(err("native_ci_source_inactive"));
            }
            self.store = store_cell.into_inner();
            observed
        };
        let result = result.map_err(|error| PublicationError::new(&error.to_string()))?;
        self.pr(job)?;
        let receipt = result.get("receipt").cloned().unwrap_or(Value::Null);
        if !receipt.is_object() {
            return Err(err("native_ci_check_accounting_invalid"));
        }
        let status = result
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let plan = self.plan(binding)?;
        let (status, checks, findings) = if status == "passed" || status == "failed" {
            let report = self.report(binding, &result, None, None)?;
            let commands = self.commands(binding)?;
            let accounting = native_check_accounting(&commands, Some(&receipt));
            if !accounting.valid || (status == "passed" && !report.checks_passed) {
                return Err(err("native_ci_check_accounting_invalid"));
            }
            if !report.cleanup_confirmed {
                return Err(err("native_ci_scope_unstopped"));
            }
            if !report.checks_passed
                && report
                    .checks
                    .iter()
                    .all(|check| check.get("status").and_then(Value::as_str) == Some("passed"))
            {
                // Hosted SQL records per-check success before
                // overall status. Its schema cannot represent a
                // global/source failure with all commands green,
                // so never persist an all-green hosted set.
                return Err(err("native_ci_failure_outside_fixed_checks"));
            }
            let status = if report.checks_passed {
                "passed"
            } else {
                "failed"
            }
            .to_string();
            let (states, logical): (Vec<String>, std::collections::HashMap<String, String>) =
                if crate::publication::ci_phases::is_event_profile(&plan.profile) {
                    let mut states = Vec::new();
                    for name in &plan.logical_checks {
                        let members: Vec<&str> = plan
                            .phases
                            .iter()
                            .enumerate()
                            .filter(|(_, phase)| &phase.logical_gate == name)
                            .map(|(index, _)| {
                                report.checks[index]
                                    .get("status")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                            })
                            .collect();
                        if members.is_empty() {
                            return Err(err("native_ci_logical_phase_missing"));
                        }
                        states.push(
                            if members.contains(&"failed") {
                                "failure"
                            } else if members.iter().all(|value| *value == "passed") {
                                "success"
                            } else {
                                "skipped"
                            }
                            .to_string(),
                        );
                    }
                    let logical = commands
                        .iter()
                        .enumerate()
                        .map(|(index, command)| {
                            (
                                check_id(command, index),
                                plan.phases[index].logical_gate.clone(),
                            )
                        })
                        .collect();
                    (states, logical)
                } else {
                    let states = report
                        .checks
                        .iter()
                        .map(|check| {
                            match check.get("status").and_then(Value::as_str) {
                                Some("passed") => "success",
                                Some("failed") => "failure",
                                _ => "skipped",
                            }
                            .to_string()
                        })
                        .collect();
                    let logical = commands
                        .iter()
                        .enumerate()
                        .map(|(index, command)| {
                            (check_id(command, index), plan.logical_checks[index].clone())
                        })
                        .collect();
                    (states, logical)
                };
            let findings: Vec<Value> = report
                .findings
                .iter()
                .map(|finding| {
                    let mut finding = finding.clone();
                    let fallback = plan.logical_checks.first().cloned().unwrap_or_default();
                    let mapped = finding
                        .get("check_id")
                        .and_then(Value::as_str)
                        .and_then(|id| logical.get(id))
                        .cloned()
                        .unwrap_or(fallback);
                    finding["check_id"] = json!(mapped);
                    finding
                })
                .collect();
            let checks: Vec<Value> = plan
                .logical_checks
                .iter()
                .zip(states.iter())
                .map(|(name, state)| {
                    json!({
                        "name": name,
                        "status": state,
                        "head_sha": job["candidate_commit"],
                        "provider": "jenkins",
                        "job": self.delivery.config.jenkins_job,
                        "action_id": action,
                        "queue_id": receipt.get("queue_id").cloned().unwrap_or(Value::Null),
                        "build_number": receipt.get("build_number").cloned().unwrap_or(Value::Null),
                    })
                })
                .collect();
            (status, checks, findings)
        } else {
            let states = vec!["pending".to_string(); plan.logical_checks.len()];
            let checks: Vec<Value> = plan
                .logical_checks
                .iter()
                .zip(states.iter())
                .map(|(name, state)| {
                    json!({
                        "name": name,
                        "status": state,
                        "head_sha": job["candidate_commit"],
                        "provider": "jenkins",
                        "job": self.delivery.config.jenkins_job,
                        "action_id": action,
                        "queue_id": receipt.get("queue_id").cloned().unwrap_or(Value::Null),
                        "build_number": receipt.get("build_number").cloned().unwrap_or(Value::Null),
                    })
                })
                .collect();
            (status, checks, Vec::new())
        };
        Ok(HostedReportData {
            status,
            checks,
            findings,
            summary: format!(
                "Jenkins: {}",
                result
                    .get("summary")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            ),
            toolchain: "Not reported".to_string(),
        })
    }

    pub(super) fn pr(&mut self, job: &Value) -> Result<(), PublicationError> {
        let Some(client) = &mut self.client else {
            return Err(err("native_ci_pull_request_provider_unavailable"));
        };
        let repository = self
            .config
            .repositories
            .get(text(job, "project_alias"))
            .cloned()
            .unwrap_or_default();
        let prefix = format!("https://github.com/{repository}/pull/");
        let url = job
            .get("pr_url")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let number = url.strip_prefix(&prefix).unwrap_or_default();
        if number.is_empty()
            || !number.chars().all(|character| character.is_ascii_digit())
            || number
                .parse::<i64>()
                .map(|value| value < 1 || value.to_string() != number)
                .unwrap_or(true)
        {
            return Err(err("native_ci_pull_request_changed"));
        }
        let target = validate_uid(text(job, "target_publication_id"))
            .map_err(|_| err("native_ci_pull_request_changed"))?;
        let mut identity = job.clone();
        identity["publication_id"] = json!(target);
        identity["target_publication_id"] = json!(target);
        let value = client.api("GET", &format!("repos/{repository}/pulls/{number}"), None)?;
        client.validated(&identity, text(job, "candidate_commit"), &value)?;
        if value.get("state").and_then(Value::as_str) != Some("open")
            || value
                .get("merged_at")
                .map(|value| !value.is_null())
                .unwrap_or(false)
        {
            return Err(err("native_ci_pull_request_changed"));
        }
        Ok(())
    }

    pub(super) fn reconciliation_warning(
        &mut self,
        directory: &Path,
        code: &str,
        error_type: &str,
    ) {
        let action = directory
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| validate_uid(name).ok())
            .unwrap_or_else(|| "unavailable".to_string());
        let code = if !code.is_empty()
            && code.len() <= 80
            && code
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            code.to_string()
        } else {
            "observation_unavailable".to_string()
        };
        let error_type = if !error_type.is_empty()
            && error_type.len() <= 64
            && error_type
                .chars()
                .next()
                .map(|c| c.is_ascii_alphabetic() || c == '_')
                .unwrap_or(false)
            && error_type
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            error_type.to_string()
        } else {
            "Exception".to_string()
        };
        let key = (code, error_type);
        let now = self.now();
        if let Some((previous_key, first, suppressed)) = self.reconciliation_warnings.get(&action) {
            if *previous_key == key && now - first < 60.0 {
                let suppressed = (*suppressed).min(2_147_483_646) + 1;
                self.reconciliation_warnings
                    .insert(action, (key, *first, suppressed));
                return;
            }
        }
        if !self.reconciliation_warnings.contains_key(&action)
            && self.reconciliation_warnings.len() >= 128
        {
            if let Some(oldest) = self.reconciliation_warnings.keys().next().cloned() {
                self.reconciliation_warnings.remove(&oldest);
            }
        }
        self.reconciliation_warnings.insert(action, (key, now, 0));
    }

    pub fn reconcile_once(&mut self, limit: i64) -> Result<(), PublicationError> {
        let actions = self.delivery.config.state_root.join("actions");
        if !actions.is_dir() {
            return Ok(());
        }
        if !(1..=128).contains(&limit) {
            return Err(err("Invalid native CI reconciliation batch"));
        }
        if self.action_iterator.is_none() {
            let mut entries: Vec<PathBuf> = std::fs::read_dir(&actions)
                .map(|read| {
                    read.filter_map(|entry| entry.ok().map(|entry| entry.path()))
                        .collect()
                })
                .unwrap_or_default();
            entries.sort();
            self.action_iterator = Some(entries.into());
        }
        for _ in 0..limit {
            let Some(directory) = self
                .action_iterator
                .as_mut()
                .and_then(|iterator| iterator.pop_front())
            else {
                self.action_iterator = None;
                return Ok(());
            };
            let is_link = directory
                .symlink_metadata()
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(false);
            if !directory.is_dir() || is_link || !directory.join("native-binding.json").exists() {
                continue;
            }
            let outcome = self.reconcile_directory(&directory);
            if let Err(error) = outcome {
                self.reconciliation_warning(&directory, error.code(), "PublicationError");
            }
        }
        Ok(())
    }

    pub(super) fn reconcile_directory(&mut self, directory: &Path) -> Result<(), PublicationError> {
        if self.historical_terminal(directory) {
            return Ok(());
        }
        let action = validate_uid(
            directory
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default(),
        )
        .map_err(|_| err("native_ci_state_changed"))?;
        let binding = self.read_binding(&action)?;
        let cancelled = directory.join("cancel-observation.json");
        if cancelled.exists() {
            let previous = read_json(&cancelled, Some(effective_uid()))?;
            if previous.get("status").and_then(Value::as_str) == Some("cancelled")
                && (previous["receipt"].get("cleanup_confirmed") == Some(&json!(true))
                    || previous["receipt"].get("process_started") == Some(&json!(false)))
            {
                return Ok(());
            }
        }
        let observed = directory.join("observation.json");
        if observed.exists() {
            let result = read_json(&observed, Some(effective_uid()))?;
            if matches!(
                result.get("status").and_then(Value::as_str),
                Some("passed" | "failed")
            ) && result["receipt"].get("cleanup_confirmed") == Some(&json!(true))
            {
                return Ok(());
            }
        }
        if directory.join("cancel-intent.json").exists() || !self.current(&binding)? {
            self.cancel_once(&binding)?;
        }
        Ok(())
    }
}

pub(super) fn self_current(
    store: &mut Box<dyn NativeCiStorePort>,
    binding: &Value,
) -> Result<bool, PublicationError> {
    let current = store.native_ci_binding(&binding["scope"])?;
    if let Some(candidate) = current.get("candidate_commit") {
        if !candidate.is_null()
            && text(&current, "candidate_commit") != text(&binding["request"], "candidate_commit")
        {
            return Err(err("native_ci_candidate_changed"));
        }
    }
    Ok(current.get("active") == Some(&json!(true)))
}
