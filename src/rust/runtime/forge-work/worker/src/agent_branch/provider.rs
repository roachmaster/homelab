use super::errors::{ownership_conflict, value_error, BranchError, BranchOwnershipConflictError};
use super::policy::{
    branch_scope_for_branch, AgentBranchPolicy, BranchReservation, PERSISTENT_BRANCH_POLICY,
    VALID_RELEASE_REASONS,
};
use super::ports::{BranchProviderPort, PullRequestsPort};
use serde_json::{json, Value};
use std::collections::HashSet;

fn job_text(job: &Value, key: &str) -> Option<String> {
    match job.get(key) {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(other) => Some(other.to_string()),
    }
}

fn job_present(job: &Value, key: &str) -> bool {
    match job.get(key) {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Number(number)) => number.as_f64() != Some(0.0),
        Some(_) => true,
    }
}

/// Scoped runtime provider enforcing per-agent persistent branch
/// ownership.
pub struct AgentBranchProvider<S> {
    pub policy: AgentBranchPolicy,
    pub store: S,
}

impl<S: BranchProviderPort> AgentBranchProvider<S> {
    pub fn new(policy: AgentBranchPolicy, store: S) -> Self {
        AgentBranchProvider { policy, store }
    }

    pub fn persistent_enabled(&self) -> bool {
        self.policy.policy == PERSISTENT_BRANCH_POLICY
    }

    pub fn resolve_scope_for_job(&mut self, job: &Value) -> Result<Option<Value>, BranchError> {
        if !job.is_object() {
            return Ok(None);
        }
        let project_alias = job_text(job, "project_alias");
        let task_id = job_text(job, "task_id");
        if !job_present(job, "project_alias") || !job_present(job, "task_id") {
            return Ok(None);
        }
        let (project_alias, task_id) = (project_alias.unwrap(), task_id.unwrap());
        let agent_profile = job_text(job, "agent_profile");
        if job.get("agent_profile").is_none() || job["agent_profile"].is_null() {
            let resolved = self.store.task_branch_scope(&project_alias, &task_id)?;
            return Ok(match resolved {
                Some(value) if value.is_object() => Some(value),
                _ => None,
            });
        }
        let agent_profile = match agent_profile {
            Some(profile) if !profile.is_empty() => profile,
            _ => return Ok(None),
        };
        let workflow_id = job_text(job, "workflow_id");
        // Python's `repair_root or job.get("root_task_id") or task_id`
        // chain is truthiness-based at each step.
        let root_or_task = if job_present(job, "repair_root_task_id") {
            job_text(job, "repair_root_task_id").unwrap()
        } else if job_present(job, "root_task_id") {
            job_text(job, "root_task_id").unwrap()
        } else {
            task_id.clone()
        };
        let (scope_kind, scope_id, root_task_id) =
            if job.get("workflow_id").is_some() && !job["workflow_id"].is_null() {
                (
                    "native_workflow",
                    workflow_id.clone().unwrap_or_default(),
                    root_or_task,
                )
            } else {
                let root = if job_present(job, "repair_root_task_id") {
                    job_text(job, "repair_root_task_id").unwrap()
                } else {
                    task_id.clone()
                };
                ("standalone_task", root.clone(), root)
            };
        Ok(Some(json!({
            "project_alias": project_alias,
            "task_id": task_id,
            "agent_profile": agent_profile,
            "scope_kind": scope_kind,
            "scope_id": scope_id,
            "root_task_id": root_task_id,
            "workflow_id": workflow_id,
            "correlation_id": job_text(job, "correlation_id"),
        })))
    }

    pub fn branch_for_profile(
        &self,
        project_alias: &str,
        agent_profile: &str,
    ) -> Result<String, BranchError> {
        self.policy
            .resolve_branch(project_alias, agent_profile, false)
    }

    pub fn acquire(
        &mut self,
        job: &Value,
        review_id: Option<&str>,
        publication_id: Option<&str>,
    ) -> Result<Option<BranchReservation>, BranchError> {
        if !self.persistent_enabled() {
            return Ok(None);
        }
        let scope = match self.resolve_scope_for_job(job)? {
            Some(scope) => scope,
            None => return Ok(None),
        };
        let branch = self.branch_for_profile(
            scope["project_alias"].as_str().unwrap_or_default(),
            scope["agent_profile"].as_str().unwrap_or_default(),
        )?;
        let branch_scope = branch_scope_for_branch(&branch)?;
        let review = review_id
            .map(|value| value.to_string())
            .or_else(|| job_text(job, "review_id"));
        let publication = publication_id
            .map(|value| value.to_string())
            .or_else(|| job_text(job, "publication_id"));
        let result = self.store.agent_branch_acquire(
            scope["project_alias"].as_str().unwrap_or_default(),
            scope["agent_profile"].as_str().unwrap_or_default(),
            &branch,
            &branch_scope,
            scope["scope_kind"].as_str().unwrap_or_default(),
            scope["scope_id"].as_str().unwrap_or_default(),
            scope["root_task_id"].as_str().unwrap_or_default(),
            scope["task_id"].as_str().unwrap_or_default(),
            review.as_deref(),
            publication.as_deref(),
        )?;
        if !result.is_object() || result["acquired"] != json!(true) {
            return Err(ownership_conflict(
                BranchOwnershipConflictError::from_result(
                    "Persistent agent branch is owned by another active workflow",
                    "branch_ownership_conflict",
                    result.as_object().map(|_| &result),
                ),
            ));
        }
        Ok(Some(BranchReservation {
            project_alias: scope["project_alias"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            agent_profile: scope["agent_profile"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            branch_name: result["branch_name"]
                .as_str()
                .ok_or_else(|| BranchError::Store("branch_name missing".to_string()))?
                .to_string(),
            branch_scope: result["branch_scope"]
                .as_str()
                .ok_or_else(|| BranchError::Store("branch_scope missing".to_string()))?
                .to_string(),
            scope_kind: scope["scope_kind"].as_str().unwrap_or_default().to_string(),
            scope_id: scope["scope_id"].as_str().unwrap_or_default().to_string(),
            root_task_id: scope["root_task_id"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            task_id: scope["task_id"].as_str().unwrap_or_default().to_string(),
            reservation_epoch: result["reservation_epoch"]
                .as_i64()
                .ok_or_else(|| BranchError::Store("reservation_epoch missing".to_string()))?,
            head_commit_sha: result["head_commit_sha"].as_str().map(str::to_string),
            active_candidate_commit: result["active_candidate_commit"]
                .as_str()
                .map(str::to_string),
            active_pr_url: result["active_pr_url"].as_str().map(str::to_string),
            reentrant: result["reentrant"] == json!(true),
            reservation_blocker: result["reservation_blocker"].as_str().map(str::to_string),
        }))
    }

    pub fn verify_owner(&mut self, reservation: &BranchReservation) -> Result<Value, BranchError> {
        let result = self.store.agent_branch_verify_owner(
            &reservation.project_alias,
            &reservation.agent_profile,
            &reservation.scope_kind,
            &reservation.scope_id,
            reservation.reservation_epoch,
        )?;
        if !result.is_object() || result["valid"] != json!(true) {
            return Err(ownership_conflict(
                BranchOwnershipConflictError::from_result(
                    "Persistent branch ownership lost or epoch changed",
                    "branch_ownership_lost",
                    result.as_object().map(|_| &result),
                ),
            ));
        }
        Ok(result)
    }

    pub fn verify_merge_owner(
        &mut self,
        job: &Value,
    ) -> Result<Option<BranchReservation>, BranchError> {
        if !self.persistent_enabled() {
            return Ok(None);
        }
        let scope = match self.resolve_scope_for_job(job)? {
            Some(scope) => scope,
            None => return Ok(None),
        };
        let row = self.store.agent_branch_get(
            scope["project_alias"].as_str().unwrap_or_default(),
            scope["agent_profile"].as_str().unwrap_or_default(),
        )?;
        let row = match row {
            Some(row) if row.is_object() && row["reservation_status"] == json!("active") => row,
            _ => {
                return Err(ownership_conflict(BranchOwnershipConflictError::new(
                    "Persistent branch is not actively reserved for merge",
                )))
            }
        };
        if row["active_scope_kind"] != scope["scope_kind"]
            || row["active_scope_id"].as_str() != scope["scope_id"].as_str()
        {
            let mut error = BranchOwnershipConflictError::new(
                "Persistent branch owned by another workflow during merge",
            );
            error.active_scope_kind = row["active_scope_kind"].as_str().map(str::to_string);
            error.active_scope_id = row["active_scope_id"].as_str().map(str::to_string);
            return Err(ownership_conflict(error));
        }
        let expected_pr = job_text(job, "pr_url");
        if let (Some(expected), Some(actual)) = (&expected_pr, row["active_pr_url"].as_str()) {
            if actual != expected {
                return Err(ownership_conflict(BranchOwnershipConflictError::new(
                    "Persistent branch active PR mismatch during merge",
                )));
            }
        }
        let expected_candidate = job_text(job, "candidate_commit");
        if let (Some(expected), Some(actual)) =
            (&expected_candidate, row["active_candidate_commit"].as_str())
        {
            if actual != expected {
                return Err(ownership_conflict(BranchOwnershipConflictError::new(
                    "Persistent branch active candidate commit mismatch during merge",
                )));
            }
        }
        Ok(Some(BranchReservation {
            project_alias: scope["project_alias"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            agent_profile: scope["agent_profile"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            branch_name: row["branch_name"]
                .as_str()
                .ok_or_else(|| BranchError::Store("branch_name missing".to_string()))?
                .to_string(),
            branch_scope: row["branch_scope"]
                .as_str()
                .ok_or_else(|| BranchError::Store("branch_scope missing".to_string()))?
                .to_string(),
            scope_kind: scope["scope_kind"].as_str().unwrap_or_default().to_string(),
            scope_id: scope["scope_id"].as_str().unwrap_or_default().to_string(),
            root_task_id: scope["root_task_id"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            task_id: scope["task_id"].as_str().unwrap_or_default().to_string(),
            reservation_epoch: row["reservation_epoch"]
                .as_i64()
                .ok_or_else(|| BranchError::Store("reservation_epoch missing".to_string()))?,
            head_commit_sha: row["head_commit_sha"].as_str().map(str::to_string),
            active_candidate_commit: row["active_candidate_commit"].as_str().map(str::to_string),
            active_pr_url: row["active_pr_url"].as_str().map(str::to_string),
            reentrant: true,
            reservation_blocker: row["reservation_blocker"].as_str().map(str::to_string),
        }))
    }

    pub fn record_publication(
        &mut self,
        reservation: &BranchReservation,
        candidate_commit: Option<&str>,
        pr_url: Option<&str>,
        publication_id: Option<&str>,
    ) -> Result<Value, BranchError> {
        self.store.agent_branch_record_publication(
            &reservation.project_alias,
            &reservation.agent_profile,
            &reservation.scope_kind,
            &reservation.scope_id,
            reservation.reservation_epoch,
            candidate_commit,
            pr_url,
            publication_id,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_sync(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        branch_name: &str,
        head_commit_sha: Option<&str>,
        fetched_main_sha: Option<&str>,
        fetched_main_at: Option<&str>,
        sync_status: Option<&str>,
        conflict_paths: Option<Vec<String>>,
        cache_status: Option<&str>,
        last_task_id: Option<&str>,
        last_correlation_id: Option<&str>,
    ) -> Result<Value, BranchError> {
        let branch_scope = branch_scope_for_branch(branch_name)?;
        self.store.agent_branch_upsert(
            project_alias,
            agent_profile,
            branch_name,
            &branch_scope,
            head_commit_sha,
            fetched_main_sha,
            fetched_main_at,
            sync_status,
            conflict_paths,
            cache_status,
            last_task_id,
            last_correlation_id,
        )
    }

    pub fn set_blocker(
        &mut self,
        reservation: &BranchReservation,
        blocker: Option<&str>,
    ) -> Result<Value, BranchError> {
        self.store.agent_branch_set_blocker(
            &reservation.project_alias,
            &reservation.agent_profile,
            &reservation.scope_kind,
            &reservation.scope_id,
            reservation.reservation_epoch,
            blocker,
        )
    }

    pub fn release(
        &mut self,
        reservation: &BranchReservation,
        release_reason: &str,
        remote_open_pr_confirmed_none: bool,
        merge_commit: Option<&str>,
    ) -> Result<Value, BranchError> {
        if !VALID_RELEASE_REASONS.contains(&release_reason) {
            return Err(value_error("Invalid branch release reason"));
        }
        if !remote_open_pr_confirmed_none {
            let mut error = BranchOwnershipConflictError::new(
                "Cannot release persistent branch without confirming zero open PRs",
            );
            error.code = "open_pr_awaiting_closure".to_string();
            return Err(ownership_conflict(error));
        }
        self.store.agent_branch_release(
            &reservation.project_alias,
            &reservation.agent_profile,
            &reservation.scope_kind,
            &reservation.scope_id,
            reservation.reservation_epoch,
            release_reason,
            true,
            merge_commit,
        )
    }

    /// Deterministically reconcile terminal active reservations on
    /// restart/tick: release only when the PR port confirms zero
    /// open PRs on the branch; otherwise mark the blocker so
    /// unrelated workflows keep waiting safely.
    pub fn reconcile_reservations<P: PullRequestsPort>(
        &mut self,
        pull_requests: &mut P,
        repositories: &HashSet<String>,
    ) -> Result<Value, BranchError> {
        let mut summary = json!({"checked": 0, "released": 0, "blocked": 0, "errors": 0});
        if !self.persistent_enabled() {
            return Ok(summary);
        }
        let candidates = match self.store.agent_branch_reconcilable_reservations()? {
            Some(rows) => rows,
            None => return Ok(summary),
        };
        for row in &candidates {
            let project_alias = row["project_alias"].as_str().unwrap_or_default();
            if !repositories.contains(project_alias) {
                continue;
            }
            summary["checked"] = json!(summary["checked"].as_i64().unwrap_or(0) + 1);
            let outcome = (|| -> Result<bool, BranchError> {
                let probe = json!({
                    "project_alias": project_alias,
                    "agent_profile": row["agent_profile"],
                    "branch_name": row["branch_name"],
                });
                let open_prs = pull_requests.list_open(&probe)?;
                if !open_prs.is_empty() {
                    if row["reservation_blocker"] != json!("open_pr_awaiting_closure") {
                        self.store.agent_branch_set_blocker(
                            project_alias,
                            row["agent_profile"].as_str().unwrap_or_default(),
                            row["active_scope_kind"].as_str().unwrap_or_default(),
                            row["active_scope_id"].as_str().unwrap_or_default(),
                            row["reservation_epoch"].as_i64().unwrap_or(0),
                            Some("open_pr_awaiting_closure"),
                        )?;
                    }
                    return Ok(false);
                }
                self.store.agent_branch_release(
                    project_alias,
                    row["agent_profile"].as_str().unwrap_or_default(),
                    row["active_scope_kind"].as_str().unwrap_or_default(),
                    row["active_scope_id"].as_str().unwrap_or_default(),
                    row["reservation_epoch"].as_i64().unwrap_or(0),
                    "reconciled_terminal",
                    true,
                    None,
                )?;
                Ok(true)
            })();
            match outcome {
                Ok(true) => {
                    summary["released"] = json!(summary["released"].as_i64().unwrap_or(0) + 1)
                }
                Ok(false) => {
                    summary["blocked"] = json!(summary["blocked"].as_i64().unwrap_or(0) + 1)
                }
                Err(_) => summary["errors"] = json!(summary["errors"].as_i64().unwrap_or(0) + 1),
            }
        }
        Ok(summary)
    }
}

/// The review worker's branch surface over this provider (the
/// publication factory passes the same provider Python shares).
impl<S: BranchProviderPort + Send> crate::worker::review_ports::ReviewBranchPort
    for AgentBranchProvider<S>
{
    fn persistent_enabled(&self) -> bool {
        AgentBranchProvider::persistent_enabled(self)
    }

    fn acquire(
        &mut self,
        job: &Value,
        review_id: &str,
    ) -> Result<
        Option<crate::worker::review_ports::BranchReservationData>,
        crate::worker::review_ports::ReviewError,
    > {
        let reservation = AgentBranchProvider::acquire(self, job, Some(review_id), None)
            .map_err(|error| crate::worker::review_ports::ReviewError::other(error.to_string()))?;
        Ok(reservation.map(
            |reservation| crate::worker::review_ports::BranchReservationData {
                agent_profile: reservation.agent_profile,
                branch_name: reservation.branch_name,
                reservation_epoch: reservation.reservation_epoch,
            },
        ))
    }
}
