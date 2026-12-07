# The revise-resume dead end, incident I-1 (2026-11-20/23):
# a Codex revise verdict on a Muse-authored plan resumed the
# task for a revision round, and the live coding worker could
# not resume an attempt it had not authored (no worker-
# managed workspace), so it published needs_reconcile within
# a second and the workflow escalated. That behavior lives in
# the worker's resume path and the SQL claim surface, not in
# the forge-work ports the saga harness drives, so this
# scenario is the behavior record for those owning layers'
# own test suites — it has no forge-scene bindings by design,
# and the working loop it produced is: revise the plan and
# submit a fresh workflow task; never rely on the in-workflow
# revision round for externally authored plans.
#
# Executable owning-layer pinpoint regression pins (Track B + pinpoint-scenarios):
# - I-1(a) workspace digest mismatch -> needs_reconcile:
#   src/rust/runtime/forge-work/worker/src/workspace_provider.rs
#   (`tests::i1a_acquire_with_stale_resume_workspace_digest_returns_needs_reconcile`)
# - I-1(a) worker loop FlowError::Other -> supervisor.stop + record_stop("scope_stopped"):
#   src/rust/runtime/forge-work/worker/src/worker.rs
#   (`tests::i1a_workspace_needs_reconcile_records_scope_stopped_without_running_or_publishing`)
# - I-1(a) coordinator escalation on needs_reconcile preserving prior plan artifact:
#   src/rust/authoring/forge-scene/tests/pinpoint_incidents.rs
#   (`i1a_coordinator_escalation_on_needs_reconcile_preserves_plan_artifact`)
# - I-1(b) cancelled-task resume surface over MemoryResumePort (Option A pinned as-is):
#   src/rust/runtime/forge-postgres/src/manager/strategies/work/work_admission_resume.rs
#   (`tests::i1b_cancelled_workflow_task_resume_rejected_not_reviewable`,
#    `tests::i1b_cancelled_standalone_task_without_attempt_rejected_reconcile_required`,
#    `tests::i1b_cancelled_standalone_task_with_stopped_attempt_and_receipt_resumes_to_queued`)
#
# Observed production divergences from the historical scenario prose:
# - I-1(a): `CodingWorker::process` routes workspace `needs_reconcile` through
#   `FlowError::Other` (`worker.rs:1018-1038`) -> `store.record_stop(..., "scope_stopped")`
#   (not `publish_attempt`), which `forge_coding_worker_api.record_stop` records as
#   `status = 'needs_reconcile'` (`reason = 'stopped_without_publication'`,
#   `cause = 'scope_stopped'`, `actor.kind = 'worker'`) before `WorkflowStore::recover_tx`
#   escalates with `"Agent stopped: needs_reconcile"` while preserving the prior plan artifact.
# - I-1(b) (Option A): `work_admission_resume.rs` leaves `"cancelled"` outside `NON_RESUMABLE`
#   and clears `cancelled_at = NULL`, so workflow-bound cancelled tasks reject with 409
#   `not_reviewable`, non-workflow cancelled tasks without an attempt reject with 409
#   `reconcile_required`, and non-workflow cancelled tasks with a stopped attempt plus
#   matching `coding_reconciliation_receipts` row still resume to `queued`.

Feature: A revise on an externally authored attempt reconciles and escalates
  The plan is never lost and the failure is never recorded
  as a silent success.

  Scenario: The worker cannot resume an externally authored attempt
    Given an external author can author a plan task that awaits decision
    When the reviewer revises the plan
    And the coordinator ticks
    Then the task enters needs reconcile because the worker cannot resume an externally authored attempt
    And the workflow escalates with the cause recorded
    And the plan is not lost and no silent success is recorded
