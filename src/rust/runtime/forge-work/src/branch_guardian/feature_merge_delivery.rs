//! Stage 1 delivery effects and settlement boundaries.

use super::{
    CheckedFeatureMerge, FeatureMergePolicy, RemotePullRequest, ResolvedArtifact, Revision,
    TransitionBlockDecision,
};
use crate::branch_guardian::GuardianError;
use crate::event_delivery::{DeliveryEvent, DeliveryKind, StageOneArtifactRef, WorkspacePrReady};
use uuid::Uuid;

pub trait EvidenceResolver {
    /// Resolve a locator in the admitted candidate's scope. The verifier identity
    /// comes from authenticated provenance. Missing evidence is distinct from failure
    /// to contact the resolver.
    fn resolve(
        &self,
        ready: &WorkspacePrReady,
        reference: &StageOneArtifactRef,
    ) -> Result<Option<ResolvedArtifact>, GuardianError>;
}

pub struct MergedMain {
    pub previous_oid: String,
    pub revision: Revision,
}

pub enum MergeResult {
    Merged(MergedMain),
    HeadChanged,
}

pub trait FeatureMergeRemote {
    fn read(&self, number: u64) -> Result<RemotePullRequest, GuardianError>;

    /// Check the branch and tree again and use the checked SHA as GitHub's
    /// atomic merge precondition. Reconcile an already merged PR against that
    /// same head and return the original main revision on replay.
    fn merge(
        &self,
        checked: CheckedFeatureMerge,
        ready: &WorkspacePrReady,
    ) -> Result<MergeResult, GuardianError>;
}

pub enum MergeAdmission {
    Pending(FeatureMergePolicy),
    Settled,
}

pub trait FeatureMergeLedger {
    /// Authorize the exact owner, project, agent, work item, lease and candidate,
    /// and return its frozen Stage 1 policy. A previously settled event may
    /// be acknowledged again after matching its recorded candidate.
    fn admit(
        &self,
        event_id: Uuid,
        ready: &WorkspacePrReady,
    ) -> Result<MergeAdmission, GuardianError>;

    fn record_block(
        &self,
        event_id: Uuid,
        ready: &WorkspacePrReady,
        decision: &TransitionBlockDecision,
    ) -> Result<(), GuardianError>;

    /// Persist the merged fact before settlement and make replay idempotent.
    /// The installed implementation also owns the durable Order-2 handoff.
    fn record_merge(
        &self,
        event_id: Uuid,
        ready: &WorkspacePrReady,
        policy: &FeatureMergePolicy,
        main: &MergedMain,
    ) -> Result<(), GuardianError>;
}

pub struct FeatureMergeDelivery<'a> {
    pub ledger: &'a dyn FeatureMergeLedger,
    pub evidence: &'a dyn EvidenceResolver,
    pub remote: &'a dyn FeatureMergeRemote,
}

impl FeatureMergeDelivery<'_> {
    /// Success authorizes acknowledgment. A failed effect must remain retryable.
    pub fn handle(&self, subject: &str, payload: &[u8]) -> Result<(), GuardianError> {
        let event =
            DeliveryEvent::from_payload(payload).map_err(|_| GuardianError::InvalidEvent)?;
        let DeliveryKind::WorkspacePrReady(ready) = event.kind else {
            return Err(GuardianError::InvalidEvent);
        };
        if subject != ready.guardian_subject() {
            return Err(GuardianError::InvalidEvent);
        }

        let MergeAdmission::Pending(policy) = self.ledger.admit(event.event_id, &ready)? else {
            return Ok(());
        };
        let remote = self.remote.read(ready.pr_number)?;
        if let Some(decision) = policy.check_head(&ready, &remote) {
            return self.ledger.record_block(event.event_id, &ready, &decision);
        }
        for (rule_id, rule, reference) in policy.evidence_rules(&ready) {
            let artifact = self.evidence.resolve(&ready, reference)?;
            if let Err(decision) = policy.require_artifact(
                rule_id,
                rule,
                reference,
                artifact.as_ref(),
                &remote.head.tree,
            ) {
                return self.ledger.record_block(event.event_id, &ready, &decision);
            }
        }
        match self
            .remote
            .merge(CheckedFeatureMerge::from_remote(&remote), &ready)?
        {
            MergeResult::Merged(main) => {
                self.ledger
                    .record_merge(event.event_id, &ready, &policy, &main)
            }
            MergeResult::HeadChanged => {
                self.ledger
                    .record_block(event.event_id, &ready, &policy.head_block(&ready))
            }
        }
    }
}
