//! Compose the checked Stage-1 delivery and the existing main verification guard.
use super::github_feature_merge::GitHubFeatureMerge;
use forge_postgres::{PgGuardianStore, PgStage1EvidenceStore};
use forge_work::branch_guardian::dlq::Uuid;
use forge_work::branch_guardian::feature_merge::{
    FeatureMergeDelivery, FeatureMergeLedger, FeatureMergePolicy, MergeAdmission, MergedMain,
    TransitionBlockDecision,
};
use forge_work::branch_guardian::{BranchGuardian, GuardianError};
use forge_work::event_delivery::{DeliveryEvent, DeliveryKind, WorkspacePrReady};

struct Ledger<'a>(&'a PgGuardianStore);

impl FeatureMergeLedger for Ledger<'_> {
    fn admit(
        &self,
        event_id: Uuid,
        ready: &WorkspacePrReady,
    ) -> Result<MergeAdmission, GuardianError> {
        self.0.admit_feature_merge(event_id, ready)
    }

    fn record_block(
        &self,
        event_id: Uuid,
        ready: &WorkspacePrReady,
        decision: &TransitionBlockDecision,
    ) -> Result<(), GuardianError> {
        self.0.record_feature_merge_block(event_id, ready, decision)
    }

    fn record_merge(
        &self,
        event_id: Uuid,
        ready: &WorkspacePrReady,
        policy: &FeatureMergePolicy,
        main: &MergedMain,
    ) -> Result<(), GuardianError> {
        self.0
            .record_feature_merge(event_id, ready, &policy.version, main)
    }
}

pub(super) fn handle(
    guardian: &BranchGuardian<'_>,
    store: &PgGuardianStore,
    evidence: &PgStage1EvidenceStore,
    remote: &GitHubFeatureMerge<'_>,
    subject: &str,
    payload: &[u8],
) -> Result<(), GuardianError> {
    FeatureMergeDelivery {
        ledger: &Ledger(store),
        evidence,
        remote,
    }
    .handle(subject, payload)?;
    let event = DeliveryEvent::from_payload(payload).map_err(|_| GuardianError::InvalidEvent)?;
    let DeliveryKind::WorkspacePrReady(ready) = event.kind else {
        return Err(GuardianError::InvalidEvent);
    };
    if let Some(main) = store.pending_merged_main(event.event_id, &ready)? {
        guardian.verify_landed_main(&ready, &main, |source| store.claim_landed_main(source))?;
    }
    Ok(())
}
