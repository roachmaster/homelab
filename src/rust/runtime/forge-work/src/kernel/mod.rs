//! Pure FSM Event-Store Kernel (`orchestrations`, `sub_events`, `artifacts`, `outbox`).

pub mod bridge_coding;
pub mod bridge_review;
pub mod fsm;
pub mod memory;
pub mod port;
pub mod relay;
pub mod stage1_evidence;
pub mod types;

#[cfg(test)]
mod confirm_defect_tests;
#[cfg(test)]
mod slice2_tests;
#[cfg(test)]
mod stage1_evidence_tests;
#[cfg(test)]
mod tests;

pub use bridge_coding::{
    build_coding_accept, build_coding_cancel, build_coding_checkpoint, build_coding_claim_spec,
    build_coding_publish, build_coding_resume, build_coding_start, build_coding_stop,
    coding_queue_name, extract_usage_metrics, normalize_kernel_key, normalize_stage_name,
    task_dispatch_wakeup, CodingPublishSpec, CodingStartSpec, DEFAULT_CODING_LEASE_TTL_SECS,
};
pub use bridge_review::{
    build_parent_review_decision, build_review_claim_spec, build_review_finish, build_review_start,
    ParentReviewDecisionSpec, RepairDispatchTarget, ReviewDecisionPlan, ReviewFinishSpec,
    ReviewStartSpec, DEFAULT_REVIEW_LEASE_TTL_SECS, PUBLICATION_MERGE_QUEUE, REVIEW_QUEUE_NAME,
};
pub use fsm::{
    evaluate_start, evaluate_transition, StartOrchestrationCommand, TransitionAction,
    TransitionCommand,
};
pub use memory::MemoryKernelStore;
pub use port::{ClaimSpec, CommittedEvent, KernelStoreRequest, KernelStoreResponse};
pub use relay::{validate_outbox_delivery, KernelOutboxAdapter, DEFAULT_OUTBOX_LEASE_TTL_SECS};
pub use stage1_evidence::{
    frozen_feature_merge_policy_json, is_excluded_shared_db_role,
    parse_frozen_feature_merge_policy, Stage1EvidenceAppendInput, Stage1EvidenceReceipt,
    Stage1EvidenceRule, EXCLUDED_SHARED_VERIFIER_DB_ROLES, MAX_STAGE1_REPORT_BYTES,
    STAGE1_EVIDENCE_NODE_KIND, STAGE1_FEATURE_MERGE_POLICY_KIND, STAGE1_VERIFY_CAPABILITY,
};
pub use types::{
    ArtifactBlob, KernelError, LifecycleKind, NodeRole, OrchestrationHead, OrchestrationStatus,
    OutboxRecord, OutboxWakeup, SubEventPayload, SubEventRecord, UsageMetrics, VisibilityBoundary,
    MAX_ARTIFACT_BYTES, MAX_OVERVIEW_BYTES, MAX_PAYLOAD_BYTES,
};
