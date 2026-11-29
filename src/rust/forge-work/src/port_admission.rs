/// The admission port: idempotent lifecycle writers whose receipt, event, and task change commit in one transaction, plus the policy-digest pair.
pub trait WorkAdmissionPort {
    /// Receipt-only control lookup; defaults to no replay for legacy adapters.
    fn control_replay(
        &self,
        _request: &crate::control_replay::ControlReplayRequest,
    ) -> Result<Option<crate::ControlOutcome>, crate::WorkError> {
        Ok(None)
    }

    /// Exact recorded submit intent lookup before catalog resolution. This may
    /// acquire the normal project lock but must not admit or mutate work.
    fn submit_replay(
        &self,
        _request: &crate::work_requests::SubmitRequest,
    ) -> Result<Option<crate::work_types::ControlOutcome>, crate::work_error::WorkError> {
        Ok(None)
    }

    /// submit -> queued
    fn submit(
        &self,
        request: &crate::work_requests::SubmitRequest,
    ) -> Result<crate::work_types::ControlOutcome, crate::work_error::WorkError>;

    /// cancel -> cancel_requested
    fn cancel(
        &self,
        request: &crate::work_requests::CancelRequest,
    ) -> Result<crate::work_types::ControlOutcome, crate::work_error::WorkError>;

    /// accept -> completed
    fn accept(
        &self,
        request: &crate::work_requests::AcceptRequest,
    ) -> Result<crate::work_types::ControlOutcome, crate::work_error::WorkError>;

    /// resume -> resumed
    fn resume(
        &self,
        request: &crate::work_requests::ResumeRequest,
    ) -> Result<crate::work_types::ControlOutcome, crate::work_error::WorkError>;

    /// policy_identity pins a policy snapshot's digest
    fn policy_identity(
        &self,
        project_alias: &str,
        kind: &str,
        snapshot: &serde_json::Value,
    ) -> Result<crate::work_types::PolicyIdentity, crate::work_error::WorkError>;

    /// policy_drifted reports whether a workflow's pinned digest still matches the catalog's current one
    fn policy_drifted(
        &self,
        workflow_id: uuid::Uuid,
        snapshot: &serde_json::Value,
    ) -> Result<bool, crate::work_error::WorkError>;
}
