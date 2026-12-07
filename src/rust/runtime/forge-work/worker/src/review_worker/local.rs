use crate::worker::diagnostic::{diagnostic_text, MAX_DIAGNOSTIC_BYTES};
use crate::worker::repair_policy::{decide_repair, failure_fingerprint, RepairObservation};
use crate::worker::review_candidate::{source_map, tree_map};
use crate::worker::review_job::{
    event_observation, event_used, protected_gate_path, repair_policy_for, verification_job,
    ReportSignals,
};
use crate::worker::review_ports::{
    BranchReservationData, ReviewError, SourceIntegrationConflict, VerificationReportData,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use super::*;

impl ReviewWorker {
    pub(super) fn process_local(&mut self, job: &Value) {
        let (guard, done, lost) = self.lease_guard(job);
        let heartbeat = spawn_heartbeat(guard.clone(), done.clone());
        let mut state = LocalState {
            head: None,
            candidate_digest: job
                .get("workspace_digest")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            source_gate_digest: None,
            gate_changes: true,
            requires_new: false,
            integration_base: job
                .get("base_revision")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            stage: "acquire_review",
        };
        if let Err(error) = self.local_inner(job, &guard, &mut state) {
            if !lost.load(Ordering::SeqCst) {
                let code = error.local_code();
                let uncertain = matches!(
                    code.as_str(),
                    "prior_verification_scope_unstopped"
                        | "verification_scope_unstopped"
                        | "native_branch_requires_reconcile"
                );
                let outcome = json!({
                    "disposition": if uncertain { "needs_reconcile" } else { "handoff" },
                    "reason": code,
                    "candidate_commit": state.head,
                    "gate_manifest_sha256": self
                        .config
                        .gate_manifest(state.source_gate_digest.as_deref()),
                    "findings": [],
                    "verified_finding_ids": [],
                    "fingerprint": Value::Null,
                    "summary": "Independent review stopped before approval.",
                    "verification": {
                        "checks_passed": false,
                        "candidate_workspace_digest": state.candidate_digest,
                        "repair_requires_new_workspace": state.requires_new,
                        "toolchain": "Not reported",
                        "failure_stage": state.stage,
                        "exception_type": error
                            .type_name()
                            .chars()
                            .take(64)
                            .collect::<String>(),
                        "integration_base": state.integration_base,
                        "cleanup_confirmed": !uncertain,
                        "checks": [],
                    },
                });
                // A failed failure-receipt is logged in Python
                // and never replays a check or remote action.
                let _ = self.finish(job, outcome);
            }
        }
        done.store(true, Ordering::SeqCst);
        join_heartbeat(heartbeat);
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn local_inner(
        &mut self,
        job: &Value,
        guard: &LeaseGuard,
        state: &mut LocalState,
    ) -> Result<(), ReviewError> {
        let _lock = acquire_lock(&self.config.state_root, job)?;
        guard.require()?;
        let mut check_job = verification_job(job);
        if let Some(branch) = &mut self.branch_provider {
            if branch.persistent_enabled() {
                state.stage = "acquire_branch";
                let review_id = jstr(job, "review_id")?;
                if let Some(reservation) = branch.acquire(job, &review_id)? {
                    let reservation: BranchReservationData = reservation;
                    insert(
                        &mut check_job,
                        "agent_profile",
                        json!(reservation.agent_profile),
                    );
                    insert(
                        &mut check_job,
                        "branch_name",
                        json!(reservation.branch_name),
                    );
                    insert(
                        &mut check_job,
                        "reservation_epoch",
                        json!(reservation.reservation_epoch),
                    );
                }
            }
        }
        state.stage = "quiesce";
        self.checks.quiesce(&check_job)?;
        let has_source_review = job
            .get("source_review_id")
            .map(|value| !value.is_null())
            .unwrap_or(false);
        let has_candidate = job
            .get("candidate_commit")
            .map(|value| !value.is_null())
            .unwrap_or(false);
        let (repository, mut head) = if has_source_review && has_candidate {
            let (repo, head, prior) = self.candidates.retry(job)?;
            state.head = Some(head.clone());
            state.candidate_digest = str_field(&prior, "candidate_workspace_digest")?;
            state.requires_new = prior
                .get("repair_requires_new_workspace")
                .and_then(Value::as_bool)
                .ok_or_else(|| {
                    ReviewError::other("prior manifest lacks repair_requires_new_workspace")
                })?;
            state.integration_base = str_field(&prior, "integration_base")?;
            (repo, head)
        } else {
            state.stage = "snapshot";
            let snapshot = self.snapshot(&check_job, guard)?;
            state.stage = "prepare";
            let branch_first = self.config.native_delivery_mode == "branch-first-v1";
            let prepared = if branch_first {
                self.git.prepare_source(&check_job, &snapshot)
            } else {
                self.git.prepare(&check_job, &snapshot)
            };
            let (repo, head) = match prepared {
                Ok(pair) => pair,
                Err(ReviewError::Conflict(conflict)) => {
                    self.finish_source_conflict(job, &conflict, guard)?;
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            state.head = Some(head.clone());
            let raw = self
                .git
                .git_bytes(Some(&repo), &["rev-parse", "FETCH_HEAD"])?;
            state.integration_base = String::from_utf8(raw)
                .map_err(|_| ReviewError::other("FETCH_HEAD is not UTF-8"))?
                .trim()
                .to_string();
            let tree = tree_map(&mut *self.git, &repo, &head)?;
            state.requires_new = source_map(&snapshot.files) != tree;
            let canonical = self.project_path(job)?;
            let lease = workspace_lease(&repo, &canonical, &jstr(job, "task_id")?, &head);
            state.candidate_digest = lease
                .digest(&mut ReviewGitRunner(&mut *self.git))
                .map_err(|error| ReviewError::other(error.to_string()))?;
            (repo, head)
        };
        guard.require()?;
        insert(&mut check_job, "candidate_commit", json!(head));
        insert(
            &mut check_job,
            "integration_base",
            json!(state.integration_base),
        );
        let identity_snapshot = match &mut self.native_ci {
            Some(native) if self.config.native_identity_protocol == "content-v2" => {
                native.prepare_identity(&check_job, &repository)?
            }
            _ => None,
        };
        let selected_gate = if let Some(snapshot) = &identity_snapshot {
            let frozen = snapshot
                .get("provenance")
                .ok_or_else(|| ReviewError::other("identity snapshot lacks provenance"))?;
            state.source_gate_digest = Some(str_field(frozen, "native_gate_source_sha256")?);
            state.gate_changes = frozen
                .get("gate_changes_require_review")
                .and_then(Value::as_bool)
                .ok_or_else(|| {
                    ReviewError::other("identity provenance lacks gate_changes_require_review")
                })?;
            str_field(frozen, "native_gate_manifest_sha256")?
        } else {
            let digest = self.gate_digest(&repository, &head)?;
            state.source_gate_digest = Some(digest.clone());
            let selected = self.config.gate_manifest(Some(&digest));
            let changed = self.git.git_bytes(
                Some(&repository),
                &[
                    "diff",
                    "--name-only",
                    "-z",
                    &jstr(job, "base_revision")?,
                    &head,
                ],
            )?;
            state.gate_changes = changed
                .split(|byte| *byte == 0)
                .filter(|path| !path.is_empty())
                .any(|path| {
                    protected_gate_path(
                        &String::from_utf8_lossy(path),
                        &self.config.jenkins_verification_profile,
                    )
                });
            selected
        };
        insert(&mut check_job, "gate_manifest_sha256", json!(selected_gate));
        state.stage = "checks";
        let mut report = match self.checks.run(&check_job, &repository, &guard.lost) {
            Ok(report) => report,
            Err(failure) => *failure.report,
        };
        self.git.verify(&repository, &head)?;
        guard.require()?;
        let tested_head = head.clone();
        let mut native_binding = None;
        let mut delivery_failure = None;
        if let Some(native) = &mut self.native_ci {
            native_binding = native.evidence(&check_job, &repository)?;
            if !report.checks_passed {
                delivery_failure = native.failure_context(&check_job)?;
            }
        }
        let mut repository = repository;
        let repair = if report.code == "main_ancestor_required" && report.cleanup_confirmed {
            self.repair_sources.as_mut().zip(delivery_failure.as_ref())
        } else {
            None
        };
        if let Some((repair_sources, failure)) = repair {
            state.stage = "prepare_delivery_repair";
            let build = failure
                .get("build")
                .cloned()
                .ok_or_else(|| ReviewError::other("delivery failure lacks build"))?;
            let mut require = || guard.require();
            let seed = repair_sources.prepare_local(
                &check_job,
                &repository,
                native_binding.as_ref(),
                &build,
                &mut require,
            )?;
            repository = PathBuf::from(str_field(&seed, "repository")?);
            head = str_field(&seed, "candidate_commit")?;
            state.head = Some(head.clone());
            state.candidate_digest = str_field(&seed, "candidate_workspace_digest")?;
            state.integration_base = str_field(&seed, "integration_base")?;
            state.source_gate_digest = Some(str_field(&seed, "gate_source_sha256")?);
            state.requires_new = true;
            delivery_failure = Some(
                seed.get("delivery_failure")
                    .cloned()
                    .ok_or_else(|| ReviewError::other("repair seed lacks delivery_failure"))?,
            );
            let findings = seed
                .get("findings")
                .and_then(Value::as_array)
                .ok_or_else(|| ReviewError::other("repair seed lacks findings"))?
                .clone();
            let summary = findings
                .first()
                .and_then(|finding| finding.get("summary"))
                .and_then(Value::as_str)
                .ok_or_else(|| ReviewError::other("repair seed finding lacks summary"))?
                .to_string();
            let evidence_digest = str_field(&seed, "evidence_digest")?;
            report = VerificationReportData {
                findings,
                summary,
                evidence_digest,
                ..report
            };
            self.git.verify(&repository, &head)?;
            guard.require()?;
        }
        let policy = repair_policy_for(job).map_err(ReviewError::other)?;
        let mut passed_checks = BTreeSet::new();
        if report.checks_passed && !state.gate_changes {
            for check in &report.checks {
                if check.get("status").and_then(Value::as_str) == Some("passed") {
                    passed_checks.insert(str_field(check, "check_id")?);
                }
            }
        }
        let mut verified: Vec<String> = Vec::new();
        if let Some(findings) = job.get("open_findings").and_then(Value::as_array) {
            for finding in findings {
                let status = match finding.get("status") {
                    None => "open",
                    Some(value) => value.as_str().unwrap_or(""),
                };
                let check_id = finding.get("check_id").and_then(Value::as_str);
                if status == "open"
                    && check_id
                        .map(|id| passed_checks.contains(id))
                        .unwrap_or(false)
                {
                    verified.push(str_field(finding, "finding_id")?);
                }
            }
        }
        let signals = ReportSignals {
            retry_observation: report.retry_observation.as_ref(),
            checks_passed: report.checks_passed,
            category: Some(&report.category),
            evidence_digest: Some(&report.evidence_digest),
        };
        let retry_observation = event_observation(
            job,
            Some(&signals),
            None,
            !state.gate_changes && report.cleanup_confirmed,
        );
        let used = event_used(job, retry_observation.as_ref()).map_err(ReviewError::code)?;
        let observation = RepairObservation::new(
            &report.category,
            used,
            if retry_observation.is_some() {
                0
            } else {
                jint(job, "stagnant_rounds")
            },
            if retry_observation.is_some() {
                used
            } else {
                jint(job, "infrastructure_retries")
            },
            !verified.is_empty(),
            report.checks_passed,
            false,
            false,
            false,
            report.cleanup_confirmed,
            false,
        )
        .map_err(|error| ReviewError::other(error.0))?;
        let decision = decide_repair(&observation, &policy);
        let (mut disposition, mut reason) = (decision.disposition, decision.reason);
        if disposition == "repair" && !jbool(job, "auto_repair") {
            disposition = "awaiting_review".to_string();
            reason = "owner_repair_decision_required".to_string();
        }
        let fingerprint = if report.findings.is_empty() {
            None
        } else {
            let finding = &report.findings[0];
            Some(
                failure_fingerprint(
                    &str_field(finding, "check_id")?,
                    &str_field(finding, "diagnostic_code")?,
                    &str_field(finding, "path")?,
                    &str_field(finding, "summary")?,
                )
                .map_err(|error| ReviewError::other(error.0))?,
            )
        };
        let mut manifest = json!({
            "version": 1,
            "review_id": job.get("review_id").cloned().unwrap_or(Value::Null),
            "task_id": job.get("task_id").cloned().unwrap_or(Value::Null),
            "attempt_id": job.get("attempt_id").cloned().unwrap_or(Value::Null),
            "base_revision": job.get("base_revision").cloned().unwrap_or(Value::Null),
            "workspace_digest": job.get("workspace_digest").cloned().unwrap_or(Value::Null),
            "candidate_commit": head,
            "gate_manifest_sha256": self
                .config
                .gate_manifest(state.source_gate_digest.as_deref()),
            "gate_source_sha256": state.source_gate_digest,
            "candidate_workspace_digest": state.candidate_digest,
            "repair_requires_new_workspace": state.requires_new,
            "integration_base": state.integration_base,
            "checks_passed": report.checks_passed,
        });
        if let Some(binding) = &native_binding {
            insert(&mut manifest, "native_ci", binding.clone());
        }
        if let Some(snapshot) = identity_snapshot.as_ref().filter(|_| head == tested_head) {
            insert(&mut manifest, "version", json!(2));
            let reference = self
                .native_ci
                .as_mut()
                .expect("identity snapshot implies the port")
                .identity_reference(snapshot)?;
            insert(&mut manifest, "content_identity", reference);
            let gate = snapshot
                .get("provenance")
                .and_then(|provenance| provenance.get("native_gate_manifest_sha256"))
                .cloned()
                .ok_or_else(|| {
                    ReviewError::other("identity provenance lacks native_gate_manifest_sha256")
                })?;
            insert(&mut manifest, "gate_manifest_sha256", gate);
        }
        if let Some(failure) = &delivery_failure {
            insert(&mut manifest, "delivery_failure", failure.clone());
        }
        if report.cleanup_confirmed {
            self.candidates.record(job, &manifest)?;
        }
        let checks_with_head: Vec<Value> = report
            .checks
            .iter()
            .map(|check| {
                let mut check = check.clone();
                insert(&mut check, "head_sha", json!(tested_head));
                check
            })
            .collect();
        let mut outcome = json!({
            "disposition": disposition,
            "reason": reason,
            "candidate_commit": head,
            "gate_manifest_sha256": manifest
                .get("gate_manifest_sha256")
                .cloned()
                .unwrap_or(Value::Null),
            "findings": report.findings,
            "verified_finding_ids": verified,
            "fingerprint": fingerprint,
            "summary": diagnostic_text(&report.summary, MAX_DIAGNOSTIC_BYTES),
            "verification": {
                "checks_passed": report.checks_passed,
                "candidate_workspace_digest": state.candidate_digest,
                "repair_requires_new_workspace": state.requires_new,
                "toolchain": report.toolchain,
                "integration_base": state.integration_base,
                "cleanup_confirmed": report.cleanup_confirmed,
                "gate_changes_require_review": state.gate_changes,
                "checks": checks_with_head,
            },
        });
        if let Some(observation) = &retry_observation {
            insert(&mut outcome, "retry_observation", observation.clone());
        }
        if let Some(failure) = &delivery_failure {
            let mut verification = outcome
                .get("verification")
                .cloned()
                .unwrap_or_else(|| json!({}));
            insert(&mut verification, "delivery_failure", failure.clone());
            insert(&mut outcome, "verification", verification);
        }
        guard.require()?;
        self.finish(job, outcome)?;
        Ok(())
    }

    /// _finish_source_conflict: persist honest pre-CI source
    /// feedback, with no push/build identity.
    pub(super) fn finish_source_conflict(
        &mut self,
        job: &Value,
        conflict: &SourceIntegrationConflict,
        guard: &LeaseGuard,
    ) -> Result<(), ReviewError> {
        guard.require()?;
        let repository = conflict.repository.clone();
        let head = conflict.candidate_commit.clone();
        self.git.verify(&repository, &head)?;
        let details = json!({
            "version": 1,
            "authored_commit": conflict.authored_commit,
            "current_main": conflict.integration_base,
            "candidate_commit": head,
            "conflict_paths": conflict.conflict_paths,
        });
        let evidence = crate::worker::contexts::sha256_hex(
            crate::worker::policy::canonical_json(&details).as_bytes(),
        );
        let first_path = conflict
            .conflict_paths
            .first()
            .ok_or_else(|| ReviewError::other("source conflict lacks paths"))?;
        let finding = json!({
            "finding_id": format!("source-integration-{}", &evidence[..24]),
            "category": "source",
            "check_id": "main-integration",
            "path": first_path,
            "diagnostic_code": "main_merge_conflict",
            "summary": "Resolve the preserved private three-way conflict against current main; no branch was pushed and no Jenkins build ran.",
            "reproduction": format!(
                "Inspect git diff {} HEAD and both commit parents; retain nonconflicting current-main files.",
                conflict.integration_base
            ),
            "expected": "Resolve source, then pass fresh fixed checks and independent code review.",
            "actual": diagnostic_text(
                &crate::worker::policy::canonical_json(&details),
                MAX_DIAGNOSTIC_BYTES
            ),
            "evidence_digest": evidence,
            "status": "open",
        });
        let gate_source = self.gate_digest(&repository, &head)?;
        let gate = self.config.gate_manifest(Some(&gate_source));
        let canonical = self.project_path(job)?;
        let lease = workspace_lease(&repository, &canonical, &jstr(job, "task_id")?, &head);
        let digest = lease
            .source_digest(&mut ReviewGitRunner(&mut *self.git))
            .map_err(|error| ReviewError::other(error.to_string()))?;
        let manifest = json!({
            "version": 1,
            "review_id": job.get("review_id").cloned().unwrap_or(Value::Null),
            "task_id": job.get("task_id").cloned().unwrap_or(Value::Null),
            "attempt_id": job.get("attempt_id").cloned().unwrap_or(Value::Null),
            "base_revision": job.get("base_revision").cloned().unwrap_or(Value::Null),
            "workspace_digest": job.get("workspace_digest").cloned().unwrap_or(Value::Null),
            "candidate_commit": head,
            "gate_manifest_sha256": gate,
            "gate_source_sha256": gate_source,
            "candidate_workspace_digest": digest,
            "repair_requires_new_workspace": true,
            "integration_base": conflict.integration_base,
            "checks_passed": false,
            "source_integration": details,
        });
        self.candidates.record(job, &manifest)?;
        let retry_observation =
            if job.get("retry_policy").and_then(Value::as_str) == Some("event-v1") {
                Some(json!({
                    "failure_kind": "merge",
                    "phase_id": "main-integration",
                    "passed_kinds": [],
                    "passed_phase_ids": [],
                    "stage_evidence_digest": evidence,
                }))
            } else {
                None
            };
        let observation = RepairObservation::new(
            "source",
            event_used(job, retry_observation.as_ref()).map_err(ReviewError::code)?,
            if retry_observation.is_some() {
                0
            } else {
                jint(job, "stagnant_rounds")
            },
            if retry_observation.is_some() {
                0
            } else {
                jint(job, "infrastructure_retries")
            },
            false,
            false,
            false,
            false,
            false,
            true,
            false,
        )
        .map_err(|error| ReviewError::other(error.0))?;
        let policy = repair_policy_for(job).map_err(ReviewError::other)?;
        let mut disposition = decide_repair(&observation, &policy).disposition;
        if disposition == "repair" && !jbool(job, "auto_repair") {
            disposition = "handoff".to_string();
        }
        guard.require()?;
        let fingerprint = failure_fingerprint(
            "main-integration",
            "main_merge_conflict",
            first_path,
            &str_field(&finding, "summary")?,
        )
        .map_err(|error| ReviewError::other(error.0))?;
        let mut outcome = json!({
            "disposition": disposition,
            "reason": "main_merge_conflict",
            "candidate_commit": head,
            "gate_manifest_sha256": gate,
            "findings": [finding],
            "verified_finding_ids": [],
            "fingerprint": fingerprint,
            "summary": "Resolve the preserved private three-way conflict against current main; no branch was pushed and no Jenkins build ran.",
            "verification": {
                "checks_passed": false,
                "candidate_workspace_digest": digest,
                "repair_requires_new_workspace": true,
                "integration_base": conflict.integration_base,
                "cleanup_confirmed": true,
                "toolchain": "Not run: source conflict before CI",
                "checks": [],
                "source_integration": details,
            },
        });
        if let Some(observation) = &retry_observation {
            insert(&mut outcome, "retry_observation", observation.clone());
        }
        self.finish(job, outcome)?;
        Ok(())
    }
}
