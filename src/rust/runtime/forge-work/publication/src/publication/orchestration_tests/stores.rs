use super::{EPOCH, PERSISTENT_BRANCH, PROFILE, WORKFLOW};
use crate::publication::publication::PublicationClaimPort;
use crate::publication::publication_clients::ProviderError;
use crate::worker::agent_branch::{branch_scope_for_branch, BranchError, BranchProviderPort};
use crate::worker::review_ports::{
    ChecksPort, ReviewError, ReviewSnapshot, SnapshotPort, VerificationFailure,
    VerificationReportData,
};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

#[derive(Debug, PartialEq)]
pub(super) struct Receipt {
    pub(super) status: String,
    pub(super) summary: String,
    pub(super) branch: Option<String>,
    pub(super) head: Option<String>,
    pub(super) url: Option<String>,
}

#[derive(Default)]
pub(super) struct ClaimStore {
    pub(super) pending: Mutex<Option<Value>>,
    pub(super) claims: Mutex<Vec<String>>,
    pub(super) receipts: Mutex<Vec<Receipt>>,
    pub(super) lose_after_publishing: bool,
    pub(super) persistent: bool,
    pub(super) rejected_finishes: Mutex<Vec<String>>,
}

impl PublicationClaimPort for ClaimStore {
    fn publication_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError> {
        assert!(!self.persistent);
        self.claims.lock().unwrap().push(worker_id.to_string());
        Ok(self.pending.lock().unwrap().take())
    }

    fn publication_claim_for_branch_policy(
        &self,
        worker_id: &str,
    ) -> Result<Option<Value>, ProviderError> {
        assert!(self.persistent);
        self.claims
            .lock()
            .unwrap()
            .push(format!("persistent:{worker_id}"));
        Ok(self.pending.lock().unwrap().take())
    }

    fn review_claim(&self, _worker_id: &str) -> Result<Option<Value>, ProviderError> {
        panic!("unexpected review claim")
    }

    fn review_claim_for_branch_policy(
        &self,
        _worker_id: &str,
    ) -> Result<Option<Value>, ProviderError> {
        panic!("unexpected persistent review claim")
    }

    fn merge_claim(&self, _worker_id: &str) -> Result<Option<Value>, ProviderError> {
        panic!("unexpected merge claim")
    }

    fn publication_renew(&self, job: &Value) -> Result<bool, ProviderError> {
        assert_eq!(job["lease_token"], super::super::job()["lease_token"]);
        Ok(!self.lose_after_publishing || self.receipts.lock().unwrap().is_empty())
    }

    fn publication_finish(
        &self,
        job: &Value,
        status: &str,
        summary: &str,
        branch: Option<&str>,
        commit_sha: Option<&str>,
        pr_url: Option<&str>,
    ) -> Result<Value, ProviderError> {
        for key in ["lease_token", "publication_id", "task_id", "review_id"] {
            assert_eq!(job[key], super::super::job()[key]);
        }
        let mut receipts = self.receipts.lock().unwrap();
        if self.lose_after_publishing && !receipts.is_empty() {
            self.rejected_finishes
                .lock()
                .unwrap()
                .push(status.to_string());
            return Ok(Value::Null);
        }
        receipts.push(Receipt {
            status: status.to_string(),
            summary: summary.to_string(),
            branch: branch.map(str::to_string),
            head: commit_sha.map(str::to_string),
            url: pr_url.map(str::to_string),
        });
        Ok(json!({"status": status}))
    }
}

#[derive(Default)]
pub(super) struct ReviewedOnly {
    pub(super) quiesced: Arc<Mutex<Vec<Value>>>,
    pub(super) denied: bool,
}

impl ChecksPort for ReviewedOnly {
    fn quiesce(&mut self, job: &Value) -> Result<(), ReviewError> {
        self.quiesced.lock().unwrap().push(job.clone());
        if self.denied {
            return Err(ReviewError::code("verification_scope_active"));
        }
        Ok(())
    }

    fn run(
        &mut self,
        _job: &Value,
        _repo: &Path,
        _lost: &AtomicBool,
    ) -> Result<VerificationReportData, VerificationFailure> {
        panic!("publication must consume the independently reviewed candidate")
    }
}

pub(super) struct NoSnapshot;

impl SnapshotPort for NoSnapshot {
    fn create(&mut self, _job: &Value) -> Result<ReviewSnapshot, ReviewError> {
        panic!("publication must not take a new snapshot")
    }
}

#[derive(Default)]
pub(super) struct BranchState {
    pub(super) workflow: Option<String>,
    pub(super) head: Option<String>,
    pub(super) active_pr: Option<String>,
    pub(super) ownership_checks: usize,
    pub(super) records: Vec<(String, Option<String>)>,
}

#[derive(Clone, Default)]
pub(super) struct BranchStore(pub(super) Arc<Mutex<BranchState>>);

impl BranchStore {
    pub(super) fn seeded(state: BranchState) -> Self {
        Self(Arc::new(Mutex::new(state)))
    }
}

impl BranchProviderPort for BranchStore {
    fn agent_branch_acquire(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        branch_name: &str,
        branch_scope: &str,
        scope_kind: &str,
        scope_id: &str,
        root_task_id: &str,
        task_id: &str,
        review_id: Option<&str>,
        publication_id: Option<&str>,
    ) -> Result<Value, BranchError> {
        assert_eq!((project_alias, agent_profile), ("homelab", PROFILE));
        assert_eq!(branch_name, PERSISTENT_BRANCH);
        assert_eq!(
            branch_scope,
            branch_scope_for_branch(PERSISTENT_BRANCH).unwrap()
        );
        assert_eq!((scope_kind, scope_id), ("native_workflow", WORKFLOW));
        let job = super::super::job();
        assert_eq!(Some(root_task_id), job["task_id"].as_str());
        assert_eq!(Some(task_id), job["task_id"].as_str());
        assert_eq!(review_id, job["review_id"].as_str());
        assert_eq!(publication_id, job["publication_id"].as_str());

        let mut state = self.0.lock().unwrap();
        let reentrant = match state.workflow.as_deref() {
            Some(owner) if owner != scope_id => {
                return Ok(json!({
                    "acquired": false,
                    "active_scope_kind": scope_kind,
                    "active_scope_id": owner,
                    "reservation_epoch": EPOCH,
                }));
            }
            owner => owner.is_some(),
        };
        state.workflow = Some(scope_id.to_string());
        Ok(json!({
            "acquired": true,
            "branch_name": branch_name,
            "branch_scope": branch_scope,
            "reservation_epoch": EPOCH,
            "head_commit_sha": state.head,
            "active_candidate_commit": state.head,
            "active_pr_url": state.active_pr,
            "reentrant": reentrant,
        }))
    }

    fn agent_branch_verify_owner(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        scope_kind: &str,
        scope_id: &str,
        expected_epoch: i64,
    ) -> Result<Value, BranchError> {
        assert_eq!(
            (project_alias, agent_profile, scope_kind),
            ("homelab", PROFILE, "native_workflow")
        );
        assert_eq!(scope_id, WORKFLOW);
        let mut state = self.0.lock().unwrap();
        state.ownership_checks += 1;
        Ok(json!({"valid": state.workflow.as_deref() == Some(scope_id) && expected_epoch == EPOCH}))
    }

    fn agent_branch_get(
        &mut self,
        _project_alias: &str,
        _agent_profile: &str,
    ) -> Result<Option<Value>, BranchError> {
        panic!("unexpected branch lookup")
    }

    fn agent_branch_record_publication(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        scope_kind: &str,
        scope_id: &str,
        expected_epoch: i64,
        candidate_commit: Option<&str>,
        pr_url: Option<&str>,
        publication_id: Option<&str>,
    ) -> Result<Value, BranchError> {
        assert_eq!(
            (project_alias, agent_profile, scope_kind),
            ("homelab", PROFILE, "native_workflow")
        );
        assert_eq!(scope_id, WORKFLOW);
        assert_eq!(
            publication_id,
            super::super::job()["publication_id"].as_str()
        );
        let mut state = self.0.lock().unwrap();
        if state.workflow.as_deref() != Some(scope_id) || expected_epoch != EPOCH {
            return Err(BranchError::Store("lost branch reservation".to_string()));
        }
        let head = candidate_commit.expect("publication records its reviewed candidate");
        state.head = Some(head.to_string());
        if let Some(url) = pr_url {
            state.active_pr = Some(url.to_string());
        }
        state
            .records
            .push((head.to_string(), pr_url.map(str::to_string)));
        Ok(json!({"active_candidate_commit": state.head, "active_pr_url": state.active_pr}))
    }

    fn agent_branch_upsert(
        &mut self,
        _project_alias: &str,
        _agent_profile: &str,
        _branch_name: &str,
        _branch_scope: &str,
        _head_commit_sha: Option<&str>,
        _fetched_main_sha: Option<&str>,
        _fetched_main_at: Option<&str>,
        _sync_status: Option<&str>,
        _conflict_paths: Option<Vec<String>>,
        _cache_status: Option<&str>,
        _last_task_id: Option<&str>,
        _last_correlation_id: Option<&str>,
    ) -> Result<Value, BranchError> {
        panic!("unexpected branch cache sync")
    }

    fn agent_branch_set_blocker(
        &mut self,
        _project_alias: &str,
        _agent_profile: &str,
        _scope_kind: &str,
        _scope_id: &str,
        _expected_epoch: i64,
        _blocker: Option<&str>,
    ) -> Result<Value, BranchError> {
        panic!("unexpected reservation blocker")
    }

    fn agent_branch_release(
        &mut self,
        _project_alias: &str,
        _agent_profile: &str,
        _scope_kind: &str,
        _scope_id: &str,
        _expected_epoch: i64,
        _release_reason: &str,
        _remote_open_pr_confirmed_none: bool,
        _merge_commit: Option<&str>,
    ) -> Result<Value, BranchError> {
        panic!("publication must leave the reservation active for independent merge")
    }
}
