use serde_json::Value;
use uuid::Uuid;

use crate::work_error::WorkError;

use super::tx::WorkflowTx;

/// Vends workflow transactions (WorkflowStore._transaction with
/// its lock/statement timeouts; read_only for the scan passes).
/// The body returns a Value (Null for unit) so the trait stays
/// dyn-compatible for the service's boxed factory.
pub trait WorkflowTxFactory {
    fn run(
        &self,
        read_only: bool,
        body: &mut dyn FnMut(&mut dyn WorkflowTx) -> Result<Value, WorkError>,
    ) -> Result<Value, WorkError>;

    // F4d recovery scans: each runs in its own read-only
    // transaction (the Python _recover_* passes) and returns the
    // projected candidate rows the ingress driver replays.

    /// _recover_native_timeouts candidates: reconciled deadline
    /// stops with no deadline-retry action yet.
    fn native_timeout_candidates(
        &self,
        retry_events: bool,
        native_digests: &[String],
    ) -> Result<Vec<Value>, WorkError>;
    /// _recover_peer_verdicts candidates: escalated code
    /// reviews stopped on the peer wire error.
    fn peer_verdict_candidates(&self) -> Result<Vec<Value>, WorkError>;
    /// _recover_preparations candidates: handed-off local
    /// reviews stopped on publication_command_failed.
    fn preparation_candidates(&self) -> Result<Vec<Value>, WorkError>;
    /// _recover_source_readiness candidates: handed-off local
    /// reviews with a newer trusted readiness receipt.
    fn readiness_candidates(&self) -> Result<Vec<Value>, WorkError>;
    /// ExecutionPolicyProvider.run_once candidates:
    /// quota_blocked plan/implement tasks of enabled
    /// workflows in an authoring phase, each with its latest
    /// reconciliation receipt.
    fn quota_candidates(&self) -> Result<Vec<Value>, WorkError>;
    /// AgentHandoffProvider.run_once candidates: quota_blocked
    /// or queued author tasks of handoff-configured profiles,
    /// keyset-paged by (updated_at, id), LIMIT 64.
    fn handoff_candidates(
        &self,
        profiles: &[String],
        position: Option<(&str, Uuid)>,
    ) -> Result<Vec<Value>, WorkError>;
    /// The coding_workflow_author_handoff(uuid) delegation
    /// function's availability probe (older schemas lack it).
    fn handoff_available(&self) -> Result<bool, WorkError>;
    /// SupersedingReviewProvider.recover candidates: escalated
    /// workflow reviews of escalated, disabled workflows with
    /// the legacy peer-error reason, not yet superseded,
    /// LIMIT 16.
    fn superseding_candidates(&self) -> Result<Vec<Value>, WorkError>;
    /// FeedbackRecovery.run_once candidates: needs_reconcile
    /// implement tasks whose latest stopped attempt carries
    /// one of the failure summaries and a revision-bound
    /// reconciliation receipt, LIMIT 64. The peer consumer
    /// passes its own summary list.
    fn feedback_recovery_candidates(&self, summaries: &[String]) -> Result<Vec<Value>, WorkError>;
}
