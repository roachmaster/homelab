# The revise-resume dead end, incident I-1 (2026-11-20/23):
# a Codex revise verdict on a Muse-authored plan resumed the
# task for a revision round, and the live coding worker could
# not resume an attempt it had not authored (no worker-
# managed workspace), so it published needs_reconcile within
# a second and the workflow escalated. That behavior lives in
# the worker's resume path and the SQL claim surface, not in
# the forge-work ports the saga harness drives, so this
# scenario is the behavior record for that layer's own test
# suite — it has no forge-scene bindings by design, and the
# working loop it produced is: revise the plan and submit a
# fresh workflow task; never rely on the in-workflow revision
# round for externally authored plans.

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
