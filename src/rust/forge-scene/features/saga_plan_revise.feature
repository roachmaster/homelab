# The plan and plan-review loop, end to end in memory,
# including the revise-resume dead end lived in production:
# a revise verdict on an externally authored attempt resumed a
# task the live worker could not resume, and the workflow
# escalated out of needs_reconcile.
# Bindings: tests/bdd_saga_plan_revise.rs.

Feature: Plan decisions drive the plan loop
  A plan is decided by resuming, revising, or cancelling it.
  Stale decisions are rejected without mutating the store, and
  a revise that cannot be resumed reconciles instead of
  silently succeeding.

  Scenario: A revise with a stale revision is rejected without mutating the store
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the worker can complete a plan task that awaits decision
    When the owner revises the plan with a stale expected revision
    Then the decision is rejected as a conflict
    And the event stream gains no new events

  Scenario: A revise with the current revision resumes the loop
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the worker can complete a plan task that awaits decision
    When the owner revises the plan with the current revision
    Then the event stream shows resumed and queued
    And the new plan task shares the original correlation id and plan lineage

  Scenario: A revise on an externally authored attempt reconciles and escalates
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And an external author can author a plan task that awaits decision
    When the reviewer revises the plan
    And the coordinator ticks
    Then the task enters needs reconcile because the worker cannot resume an externally authored attempt
    And the workflow escalates with the cause recorded
    And the plan is not lost and no silent success is recorded
