use crate::worker::diagnostic::{diagnostic_text, MAX_DIAGNOSTIC_BYTES};
use crate::worker::repair_policy::{decide_repair, failure_fingerprint, RepairObservation};
use crate::worker::review_job::{
    event_observation, event_used, hosted_deadline, py_truthy, repair_policy_for,
};
use crate::worker::review_ports::ReviewError;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

use super::*;

impl ReviewWorker {
    /// _process_source: one owner-authorized legacy repair
    /// import, never approval or publish.
    pub(super) fn process_source(&mut self, job: &Value) {
        let (guard, done, lost) = self.lease_guard(job);
        let heartbeat = spawn_heartbeat(guard.clone(), done.clone());
        let result = self.source_inner(job, &guard);
        if let Err(error) = result {
            if !lost.load(Ordering::SeqCst) {
                let code = error
                    .publication_code()
                    .unwrap_or_else(|| "owner_repair_import_unavailable".to_string());
                let outcome = json!({
                    "disposition": "handoff",
                    "reason": code,
                    "candidate_commit": job
                        .get("candidate_commit")
                        .cloned()
                        .unwrap_or(Value::Null),
                    "gate_manifest_sha256": Value::Null,
                    "findings": [],
                    "verified_finding_ids": [],
                    "fingerprint": Value::Null,
                    "summary": "The owner-selected candidate could not be imported safely.",
                    "verification": {
                        "checks_passed": false,
                        "source_import": true,
                        "candidate_workspace_digest": job
                            .get("workspace_digest")
                            .cloned()
                            .unwrap_or(Value::Null),
                        "repair_requires_new_workspace": true,
                        "toolchain": "Not reported",
                        "cleanup_confirmed": true,
                        "checks": [],
                    },
                });
                let _ = self.finish(job, outcome);
            }
        }
        done.store(true, Ordering::SeqCst);
        join_heartbeat(heartbeat);
    }

    pub(super) fn source_inner(
        &mut self,
        job: &Value,
        guard: &LeaseGuard,
    ) -> Result<(), ReviewError> {
        let _lock = acquire_lock(&self.config.state_root, job)?;
        guard.require()?;
        let (repository, head) = self.candidates.import_source(job)?;
        let source_digest = self.gate_digest(&repository, &head)?;
        let canonical = self.project_path(job)?;
        let lease = workspace_lease(&repository, &canonical, &jstr(job, "task_id")?, &head);
        let candidate_digest = lease
            .digest(&mut ReviewGitRunner(&mut *self.git))
            .map_err(|error| ReviewError::other(error.to_string()))?;
        let manifest = json!({
            "version": 1,
            "review_id": job.get("review_id").cloned().unwrap_or(Value::Null),
            "task_id": job.get("task_id").cloned().unwrap_or(Value::Null),
            "attempt_id": job.get("attempt_id").cloned().unwrap_or(Value::Null),
            "base_revision": job.get("base_revision").cloned().unwrap_or(Value::Null),
            "workspace_digest": job.get("workspace_digest").cloned().unwrap_or(Value::Null),
            "candidate_commit": head,
            "gate_manifest_sha256": self.config.gate_manifest(Some(&source_digest)),
            "gate_source_sha256": source_digest,
            "candidate_workspace_digest": candidate_digest,
            "repair_requires_new_workspace": true,
            "integration_base": head,
            "checks_passed": false,
        });
        self.candidates.record(job, &manifest)?;
        let findings = if py_truthy(job.get("findings")) {
            job.get("findings").cloned().unwrap_or(json!([]))
        } else if py_truthy(job.get("open_findings")) {
            job.get("open_findings").cloned().unwrap_or(json!([]))
        } else {
            json!([{
                "finding_id": "owner-repair-request",
                "category": "source",
                "summary": diagnostic_text(
                    job.get("summary")
                        .and_then(Value::as_str)
                        .unwrap_or("Owner requested correction of the delivered candidate."),
                    MAX_DIAGNOSTIC_BYTES
                ),
            }])
        };
        self.git.verify(&repository, &head)?;
        guard.require()?;
        self.finish(
            job,
            json!({
                "disposition": "repair",
                "reason": "owner_requested_source_repair",
                "candidate_commit": head,
                "gate_manifest_sha256": manifest
                    .get("gate_manifest_sha256")
                    .cloned()
                    .unwrap_or(Value::Null),
                "findings": findings,
                "verified_finding_ids": [],
                "fingerprint": Value::Null,
                "summary": diagnostic_text(
                    job.get("summary")
                        .and_then(Value::as_str)
                        .unwrap_or("Owner-authorized repair of the exact delivered candidate."),
                    MAX_DIAGNOSTIC_BYTES
                ),
                "verification": {
                    "source_import": true,
                    "checks_passed": false,
                    "candidate_workspace_digest": candidate_digest,
                    "repair_requires_new_workspace": true,
                    "toolchain": "Not reported",
                    "integration_base": head,
                    "cleanup_confirmed": true,
                    "checks": [],
                },
            }),
        )?;
        Ok(())
    }

    /// _process_hosted: observe one admitted exact-head
    /// check set; never rerun an agent.
    pub(super) fn process_hosted(&mut self, job: &Value) {
        let (guard, done, lost) = self.lease_guard(job);
        let heartbeat = spawn_heartbeat(guard.clone(), done.clone());
        let result = self.hosted_inner(job, &guard);
        if let Err(error) = result {
            if !lost.load(Ordering::SeqCst) {
                let code = error
                    .publication_code()
                    .unwrap_or_else(|| "hosted_review_unavailable".to_string());
                let outcome = json!({
                    "disposition": "handoff",
                    "reason": code,
                    "candidate_commit": job
                        .get("candidate_commit")
                        .cloned()
                        .unwrap_or(Value::Null),
                    "gate_manifest_sha256": job
                        .get("gate_manifest_sha256")
                        .cloned()
                        .unwrap_or(Value::Null),
                    "findings": [],
                    "verified_finding_ids": [],
                    "fingerprint": Value::Null,
                    "summary": "Hosted verification could not establish exact-head approval.",
                    "verification": {
                        "hosted": true,
                        "hosted_status": "failed",
                        "checks_passed": false,
                        "candidate_workspace_digest": job
                            .get("workspace_digest")
                            .cloned()
                            .unwrap_or(Value::Null),
                        "repair_requires_new_workspace": true,
                        "toolchain": "Not reported",
                        "cleanup_confirmed": true,
                        "checks": [],
                    },
                });
                let _ = self.finish(job, outcome);
            }
        }
        done.store(true, Ordering::SeqCst);
        join_heartbeat(heartbeat);
    }

    pub(super) fn hosted_inner(
        &mut self,
        job: &Value,
        guard: &LeaseGuard,
    ) -> Result<(), ReviewError> {
        let _lock = acquire_lock(&self.config.state_root, job)?;
        guard.require()?;
        if self.hosted_checks.is_none()
            || job
                .get("source_review_id")
                .map(Value::is_null)
                .unwrap_or(true)
        {
            return Err(ReviewError::code("hosted_review_provider_unavailable"));
        }
        let (repository, head, prior) = self.candidates.retry(job)?;
        if prior.get("checks_passed") != Some(&Value::Bool(true))
            || job.get("candidate_commit").and_then(Value::as_str) != Some(&head)
            || prior.get("gate_manifest_sha256") != job.get("gate_manifest_sha256")
        {
            return Err(ReviewError::code("hosted_review_source_changed"));
        }
        let prior_digest = str_field(&prior, "candidate_workspace_digest")?;
        let prior_base = str_field(&prior, "integration_base")?;
        let prior_gate = str_field(&prior, "gate_manifest_sha256")?;
        let now_nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as i128)
            .unwrap_or(0);
        if now_nanos >= hosted_deadline(job).map_err(ReviewError::code)? {
            let mut record = prior.clone();
            insert(
                &mut record,
                "review_id",
                job.get("review_id").cloned().unwrap_or(Value::Null),
            );
            self.candidates.record(job, &record)?;
            let policy = repair_policy_for(job).map_err(ReviewError::other)?;
            let observation = RepairObservation::new(
                "infrastructure",
                0,
                0,
                0,
                false,
                false,
                false,
                false,
                false,
                true,
                true,
            )
            .map_err(|error| ReviewError::other(error.0))?;
            let decision = decide_repair(&observation, &policy);
            guard.require()?;
            self.finish(
                job,
                json!({
                    "disposition": decision.disposition,
                    "reason": "hosted_wait_exhausted",
                    "candidate_commit": head,
                    "gate_manifest_sha256": prior_gate,
                    "findings": [],
                    "verified_finding_ids": [],
                    "fingerprint": Value::Null,
                    "summary": "The required hosted checks exceeded their persisted wait budget.",
                    "verification": {
                        "hosted": true,
                        "hosted_status": "failed",
                        "checks_passed": false,
                        "candidate_workspace_digest": prior_digest,
                        "repair_requires_new_workspace": true,
                        "toolchain": "Not reported",
                        "integration_base": prior_base,
                        "cleanup_confirmed": true,
                        "checks": [],
                    },
                }),
            )?;
            return Ok(());
        }
        let report = self
            .hosted_checks
            .as_mut()
            .expect("checked above")
            .observe(job)?;
        self.git.verify(&repository, &head)?;
        guard.require()?;
        let passed = report.status == "passed";
        let policy = repair_policy_for(job).map_err(ReviewError::other)?;
        let mut verified: Vec<String> = Vec::new();
        if passed {
            if let Some(findings) = job.get("open_findings").and_then(Value::as_array) {
                for finding in findings {
                    let status = match finding.get("status") {
                        None => "open",
                        Some(value) => value.as_str().unwrap_or(""),
                    };
                    if status != "open" {
                        continue;
                    }
                    let check_id = finding.get("check_id").and_then(Value::as_str);
                    let witnessed = report.checks.iter().any(|row| {
                        row.get("name").and_then(Value::as_str) == check_id
                            && row.get("status").and_then(Value::as_str) == Some("success")
                            && row.get("head_sha").and_then(Value::as_str) == Some(&head)
                    });
                    if witnessed {
                        verified.push(str_field(finding, "finding_id")?);
                    }
                }
            }
        }
        let (disposition, reason);
        if report.status == "pending" {
            disposition = "awaiting_review".to_string();
            reason = "hosted_pending".to_string();
        } else {
            let category = if passed {
                "pass".to_string()
            } else if let Some(first) = report.findings.first() {
                str_field(first, "category")?
            } else {
                "infrastructure".to_string()
            };
            let outcome_stub = json!({
                "verification": {
                    "checks_passed": passed,
                    "checks": report.checks,
                    "hosted_status": report.status,
                },
            });
            let retry_observation = event_observation(job, None, Some(&outcome_stub), true);
            let used = event_used(job, retry_observation.as_ref()).map_err(ReviewError::code)?;
            let observation = RepairObservation::new(
                &category,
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
                passed,
                false,
                false,
                false,
                true,
                false,
            )
            .map_err(|error| ReviewError::other(error.0))?;
            let decision = decide_repair(&observation, &policy);
            let (mut next_disposition, mut next_reason) = (decision.disposition, decision.reason);
            if next_disposition == "repair" && !jbool(job, "auto_repair") {
                next_disposition = "awaiting_review".to_string();
                next_reason = "owner_repair_decision_required".to_string();
            }
            disposition = next_disposition;
            reason = next_reason;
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
        let mut manifest = prior.clone();
        insert(
            &mut manifest,
            "review_id",
            job.get("review_id").cloned().unwrap_or(Value::Null),
        );
        self.candidates.record(job, &manifest)?;
        let outcome = json!({
            "disposition": disposition,
            "reason": reason,
            "candidate_commit": head,
            "gate_manifest_sha256": prior_gate,
            "findings": report.findings,
            "verified_finding_ids": verified,
            "fingerprint": fingerprint,
            "summary": report.summary,
            "verification": {
                "hosted": true,
                "hosted_status": report.status,
                "checks_passed": passed,
                "candidate_workspace_digest": prior_digest,
                "repair_requires_new_workspace": true,
                "toolchain": report.toolchain,
                "integration_base": prior_base,
                "cleanup_confirmed": true,
                "checks": report.checks,
            },
        });
        guard.require()?;
        self.finish(job, outcome)?;
        Ok(())
    }
}
