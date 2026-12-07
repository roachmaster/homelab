# The release() cascade, incident I-2 (2026-11-23): failing
# one claimed task through release semantics failed the
# claimed task and the coordinator cascade cancelled the
# workflow's eleven other open tasks. That behavior lives in
# the SQL release path and workflow coordinator cascade
# (forge-postgres / forge-work), not in the saga harness
# bindings, so this scenario is the behavior record for the
# SQL layer's own test suite — it has no forge-scene bindings
# by design, and the standing rule it produced is: never
# release() to skip a claimed task; let the lease lapse instead.
#
# Executable owning-layer pinpoint regression pins (Track B + pinpoint-scenarios):
# - I-2(a) External gen-3 failed task cascades across 11 queued siblings:
#   src/rust/authoring/forge-scene/tests/pinpoint_incidents.rs
#   (`i2a_external_gen3_failed_task_cascades_across_11_queued_siblings`)
# - I-2(b) External gen-1 release re-queues without cascading 11 siblings:
#   src/rust/authoring/forge-scene/tests/pinpoint_incidents.rs
#   (`i2b_external_gen1_released_task_does_not_cascade_siblings`)
# - I-2(c) Native WorkflowStore::recover_tx failed task cascades across 11 queued siblings:
#   src/rust/authoring/forge-scene/tests/pinpoint_incidents.rs
#   (`i2c_native_recover_tx_failed_task_cascades_across_11_queued_siblings`)
#
# Observed production nuance vs "same transition" shorthand:
# - `forge_external_agent_api.release(p_id, p_gen, p_token)` checks `generation >= 3`:
#   generation 1 re-queues to `queued` (`resumed`); generation 3 marks the claimed task and
#   assignment `failed` (`actor = {kind: "agent", id: profile}`) while leaving siblings queued.
#   The subsequent coordinator step (`ExternalWorkflowStore::run_once` -> `cancel_children`,
#   or native `WorkflowStore::recover_tx` -> `escalate_workflow_tasks`) transitions the workflow
#   to `escalated` (`enabled = false`) and cancels all 11 open siblings (`cancelled_at` set,
#   `cause = 'workflow_cancelled'`, `actor.kind = 'coordinator'`).

Feature: Failing one claimed task cancels the workflow's open tasks in the same transition
  The cascade is pinned as asserted behavior at the layer
  that owns it, so it can never change silently.

  Scenario: The claimed task is failed and its open siblings are cancelled together
    Given the SQL store can hold a workflow with one claimed task and eleven open tasks
    When the claimed task is failed through release semantics
    Then the claimed task is failed
    And all eleven open tasks are cancelled in the same transition
    And the workflow is terminal
