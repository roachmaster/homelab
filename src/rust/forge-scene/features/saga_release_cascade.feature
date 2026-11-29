# The release() cascade, incident I-2 (2026-11-23): failing
# one claimed task through release semantics failed the
# claimed task and cancelled the workflow's eleven other open
# tasks in the same transition. That behavior lives in the
# SQL finish/release path (forge-postgres), not in the
# forge-work ports the saga harness drives, so this scenario
# is the behavior record for the SQL layer's own test suite —
# it has no forge-scene bindings by design, and the standing
# rule it produced is: never release() to skip a claimed
# task; let the lease lapse instead.

Feature: Failing one claimed task cancels the workflow's open tasks in the same transition
  The cascade is pinned as asserted behavior at the layer
  that owns it, so it can never change silently.

  Scenario: The claimed task is failed and its open siblings are cancelled together
    Given the SQL store can hold a workflow with one claimed task and eleven open tasks
    When the claimed task is failed through release semantics
    Then the claimed task is failed
    And all eleven open tasks are cancelled in the same transition
    And the workflow is terminal
