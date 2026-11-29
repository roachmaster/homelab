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
# Executable owning-layer regression pin (Saga Track B):
# - I-2 SQL release() (< 3 queued, >= 3 failed) + both 11-sibling coordinator cascades
#   (`ExternalWorkflowStore::run_once` `cancel_children` and native `WorkflowStore::claim` /
#   `recover_tx` `escalate_workflow_tasks` over one DisposablePostgresCluster):
#   src/rust/forge-postgres/src/runner_incident_pins_pg_tests.rs
#   (`i2_external_release_and_both_coordinator_11_sibling_cascades`)
#
# Observed production nuance vs "same transition" shorthand:
# - `forge_external_agent_api.release(p_id, p_gen, p_token)` checks `generation >= 3`:
#   generation 1 re-queues (`resumed`); generation 3 marks the claimed task/assignment
#   `failed` (`actor = {kind: "agent", id: profile}`) while leaving all 11 siblings queued.
#   The subsequent coordinator tick (`cancel_children` / `escalate_workflow_tasks`)
#   transitions the workflow to `escalated` (`enabled = false`) and cancels all 11 open
#   siblings (`cancelled_at IS NOT NULL`, `cause = 'workflow_cancelled'`, `actor.kind = 'coordinator'`).

Feature: Failing one claimed task cancels the workflow's open tasks in the same transition
  The cascade is pinned as asserted behavior at the layer
  that owns it, so it can never change silently.

  Scenario: The claimed task is failed and its open siblings are cancelled together
    Given the SQL store can hold a workflow with one claimed task and eleven open tasks
    When the claimed task is failed through release semantics
    Then the claimed task is failed
    And all eleven open tasks are cancelled in the same transition
    And the workflow is terminal
