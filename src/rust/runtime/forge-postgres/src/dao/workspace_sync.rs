//! Owner-scoped workspace ledger storage. Decisions run under a row lock.

use crate::io_client::{execute_transaction, TransactionClient, TransactionMode};
use crate::AdapterError;
use forge_core::io_client::IoClient;
use forge_work::worker::workspace_sync::{
    Assignment, PublishDisposition, PublishLease, PublishStop, PublishStore, RepairDisposition,
    RepairLease, RepairStop, RepairStore, SyncAttempt, SyncStoreRequest, SyncStoreResponse, Target,
    WorkspaceLedger,
};
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

const LATEST_TARGET: &str = "SELECT jsonb_build_object('sequence',sequence,'revision',revision) FROM forge_agent.workspace_main_target WHERE owner_id=$1 AND project_alias=$2";
const LOCK: &str = "SELECT state FROM forge_agent.workspace_sync WHERE owner_id=$1 AND project_alias=$2 AND agent=$3 FOR UPDATE";
// Both the scope and the PVC are unique. Let either constraint arbitrate
// concurrent enrollment, then lock and validate the caller's own assignment.
pub(crate) const ENROLL: &str = "INSERT INTO forge_agent.workspace_sync (owner_id,project_alias,agent,namespace,claim,state) VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING";
const SAVE: &str = "UPDATE forge_agent.workspace_sync SET state=$4 WHERE owner_id=$1 AND project_alias=$2 AND agent=$3";

#[derive(Clone)]
pub struct PgWorkspaceStore {
    transactions: Arc<dyn TransactionClient>,
    assignment: Assignment,
    holder: Uuid,
}

impl PgWorkspaceStore {
    pub(crate) fn new(
        transactions: Arc<dyn TransactionClient>,
        assignment: Assignment,
        holder: Uuid,
    ) -> Self {
        Self {
            transactions,
            assignment,
            holder,
        }
    }

    /// Record a revision only after its confirmed main receipt is accepted.
    pub fn desire(&self, target: Target) -> Result<bool, String> {
        self.update(true, |state| state.desire(target).map_err(protocol))
    }

    pub fn acquire_feature(&self, lease: Uuid) -> Result<bool, String> {
        self.update(true, |state| Ok(state.acquire_feature(lease)))
    }

    pub fn release_feature(&self, lease: Uuid) -> Result<bool, String> {
        self.update(false, |state| Ok(state.release_feature(lease)))
    }

    /// Record an independently verified publication receipt derived from a
    /// stopped, bundle-ready `workspace_verification_inputs` row and bound to
    /// the verified `(candidate_commit, candidate_tree)` (M89).
    pub fn record_verified_publish_receipt(
        &self,
        source_lease: Uuid,
        verification_digest: &str,
        verified_by: &str,
        candidate_commit: &str,
        candidate_tree: &str,
    ) -> Result<Uuid, String> {
        let scope = &self.assignment.scope;
        execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
            tx.call_scalar::<Uuid>(
                "SELECT forge_agent.record_verified_publish_receipt($1,$2,$3,$4,$5,$6,$7,$8)",
                &[
                    &scope.owner,
                    &scope.project,
                    &scope.agent,
                    &source_lease,
                    &verification_digest,
                    &verified_by,
                    &candidate_commit,
                    &candidate_tree,
                ],
            )?
            .ok_or_else(|| protocol("missing verified publish receipt id"))
        })
        .map_err(|error| error.to_string())
    }

    /// Acquire an exclusive `Publish` writer lease bound to an independently
    /// verified publication receipt identity.
    pub fn acquire_publish(
        &self,
        target: Target,
        verification_receipt_id: Uuid,
    ) -> Result<Option<PublishLease>, String> {
        self.update(true, |state| {
            Ok(state.acquire_publish(self.holder, Uuid::new_v4(), target, verification_receipt_id))
        })
    }

    pub fn promote_verified_publish(
        &self,
        source_lease: Uuid,
        verification_receipt_id: Uuid,
    ) -> Result<PublishLease, String> {
        self.update(false, |state| {
            state
                .promote_verified_publish(
                    self.holder,
                    source_lease,
                    Uuid::new_v4(),
                    verification_receipt_id,
                )
                .map_err(protocol)
        })
    }

    pub fn active_sync(&self) -> Result<Option<SyncAttempt>, String> {
        self.update(true, |state| Ok(state.active_sync(self.holder)))
    }

    pub fn active_publish(&self) -> Result<Option<PublishLease>, String> {
        self.update(true, |state| Ok(state.active_publish(self.holder)))
    }

    pub fn finish_publish(&self, lease: &PublishLease) -> Result<bool, String> {
        self.update(false, |state| {
            Ok(state.finish_publish(self.holder, lease.lease, &lease.main_revision))
        })
    }

    pub fn fail_publish(
        &self,
        lease: &PublishLease,
        stop: PublishStop,
    ) -> Result<PublishDisposition, String> {
        self.update(false, |state| {
            Ok(state.fail_publish(self.holder, lease.lease, stop))
        })
    }

    pub fn settle_publish(&self, lease: Uuid) -> Result<bool, String> {
        self.update(false, |state| Ok(state.settle_publish(self.holder, lease)))
    }

    pub fn publish_orders(&self) -> crate::dao::workspace_jobs::PublishOrders {
        crate::dao::workspace_jobs::PublishOrders(crate::dao::workspace_jobs::WorkspaceOrders::new(
            Arc::clone(&self.transactions),
            self.assignment.clone(),
            self.holder,
        ))
    }

    fn update<T>(
        &self,
        enroll: bool,
        apply: impl FnOnce(&mut WorkspaceLedger) -> Result<T, AdapterError>,
    ) -> Result<T, String> {
        let Assignment {
            scope,
            namespace,
            claim,
            ..
        } = &self.assignment;
        execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
            if enroll {
                let initial = WorkspaceLedger::new(self.assignment.clone()).map_err(protocol)?;
                let initial = serde_json::to_value(initial).map_err(protocol)?;
                tx.execute_count(
                    ENROLL,
                    &[
                        &scope.owner,
                        &scope.project,
                        &scope.agent,
                        namespace,
                        claim,
                        &initial,
                    ],
                )?;
            }
            let saved: Value = tx
                .call_json(LOCK, &[&scope.owner, &scope.project, &scope.agent])?
                .ok_or_else(|| protocol("workspace assignment is not enrolled"))?;
            let mut state: WorkspaceLedger =
                serde_json::from_value(saved.clone()).map_err(protocol)?;
            if state.assignment() != &self.assignment {
                return Err(protocol("workspace assignment differs from the stored PVC"));
            }
            // Observe after taking the workspace row lock. A wakeup is only a
            // hint: startup and reconnect discover the same durable target.
            if let Some(value) = tx.call_json(LATEST_TARGET, &[&scope.owner, &scope.project])? {
                let desired = serde_json::from_value(value).map_err(protocol)?;
                state.desire(desired).map_err(protocol)?;
            }
            let result = apply(&mut state)?;
            let next = serde_json::to_value(state).map_err(protocol)?;
            if next != saved
                && tx.execute_count(SAVE, &[&scope.owner, &scope.project, &scope.agent, &next])?
                    != 1
            {
                return Err(protocol("workspace state was not saved"));
            }
            Ok(result)
        })
        .map_err(|error| error.to_string())
    }
}

fn protocol(error: impl std::fmt::Display) -> AdapterError {
    AdapterError::Protocol(error.to_string())
}

impl IoClient for PgWorkspaceStore {
    type Request = SyncStoreRequest;
    type Response = SyncStoreResponse;
    type Error = String;

    fn execute(&self, request: SyncStoreRequest) -> Result<SyncStoreResponse, String> {
        match request {
            SyncStoreRequest::Acquire(scope) if scope == self.assignment.scope => {
                let result = self.update(true, |state| {
                    Ok(state.acquire_sync(self.holder, Uuid::new_v4()))
                })?;
                Ok(SyncStoreResponse::Acquired(result))
            }
            SyncStoreRequest::Settle { attempt, result }
                if attempt.scope == self.assignment.scope =>
            {
                let result = self.update(false, |state| {
                    state
                        .settle_sync(self.holder, attempt, result)
                        .map_err(protocol)
                })?;
                Ok(SyncStoreResponse::Settled(result))
            }
            _ => Err("workspace store refuses a foreign assignment".into()),
        }
    }
}

impl RepairStore for PgWorkspaceStore {
    fn acquire_repair(&self) -> Result<Option<RepairLease>, String> {
        self.update(true, |state| {
            Ok(state.acquire_repair(self.holder, Uuid::new_v4()))
        })
    }

    fn stop_repair(
        &self,
        lease: RepairLease,
        outcome: RepairStop,
    ) -> Result<RepairDisposition, String> {
        self.update(false, |state| {
            state
                .stop_repair(self.holder, &lease, outcome)
                .map_err(protocol)
        })
    }

    fn finish_repair(&self, lease: RepairLease, main: String) -> Result<bool, String> {
        self.update(false, |state| {
            Ok(state.finish_repair(self.holder, &lease, &main))
        })
    }

    fn active_sync(&self) -> Result<Option<SyncAttempt>, String> {
        PgWorkspaceStore::active_sync(self)
    }

    fn record_verified_publish_receipt(
        &self,
        source_lease: Uuid,
        verification_digest: &str,
        verified_by: &str,
        candidate_commit: &str,
        candidate_tree: &str,
    ) -> Result<Uuid, String> {
        PgWorkspaceStore::record_verified_publish_receipt(
            self,
            source_lease,
            verification_digest,
            verified_by,
            candidate_commit,
            candidate_tree,
        )
    }

    fn promote_verified_publish(
        &self,
        source_lease: Uuid,
        verification_receipt_id: Uuid,
    ) -> Result<PublishLease, String> {
        PgWorkspaceStore::promote_verified_publish(self, source_lease, verification_receipt_id)
    }

    fn active_publish(&self) -> Result<Option<PublishLease>, String> {
        PgWorkspaceStore::active_publish(self)
    }

    fn finish_publish(&self, lease: &PublishLease) -> Result<bool, String> {
        PgWorkspaceStore::finish_publish(self, lease)
    }

    fn fail_publish(
        &self,
        lease: &PublishLease,
        stop: PublishStop,
    ) -> Result<PublishDisposition, String> {
        PgWorkspaceStore::fail_publish(self, lease, stop)
    }
}

impl PublishStore for PgWorkspaceStore {
    fn record_verified_publish_receipt(
        &self,
        source_lease: Uuid,
        verification_digest: &str,
        verified_by: &str,
        candidate_commit: &str,
        candidate_tree: &str,
    ) -> Result<Uuid, String> {
        PgWorkspaceStore::record_verified_publish_receipt(
            self,
            source_lease,
            verification_digest,
            verified_by,
            candidate_commit,
            candidate_tree,
        )
    }

    fn promote_verified_publish(
        &self,
        source_lease: Uuid,
        verification_receipt_id: Uuid,
    ) -> Result<PublishLease, String> {
        PgWorkspaceStore::promote_verified_publish(self, source_lease, verification_receipt_id)
    }

    fn active_publish(&self) -> Result<Option<PublishLease>, String> {
        PgWorkspaceStore::active_publish(self)
    }

    fn finish_publish(&self, lease: &PublishLease) -> Result<bool, String> {
        PgWorkspaceStore::finish_publish(self, lease)
    }

    fn fail_publish(
        &self,
        lease: &PublishLease,
        stop: PublishStop,
    ) -> Result<PublishDisposition, String> {
        PgWorkspaceStore::fail_publish(self, lease, stop)
    }
}
