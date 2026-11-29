# The plan decision seam, end to end in memory: the Plan
# transition records resume / revise / cancel decisions
# against a completed plan attempt. Stale decisions conflict
# without mutating the store. (The revise-resume dead end on
# externally authored attempts — incident I-1 — lives at the
# worker layer: features/saga_revise_resume_deadend.feature.)
# Bindings: tests/bdd_saga_plan_revise.rs.

Feature: Plan decisions drive the plan loop
  A plan is decided by resuming, revising, or cancelling it.
  The decision names the plan attempt it decided and the
  revision it expected; anything else conflicts.

  Scenario: A revise with a stale revision is rejected without mutating the store
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the worker can complete a plan task that awaits decision
    When the owner revises the plan with a stale expected revision
    Then the decision is rejected as a conflict
    And the event stream gains no new events

  Scenario: A revise with the current revision records the decision and queues the next plan
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the worker can complete a plan task that awaits decision
    When the owner revises the plan with the current revision
    Then the decision is recorded as revise
    And a new plan task is queued in the same lineage
    And the decided plan task is completed

  Scenario: A resume with the current revision queues the implementation
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the worker can complete a plan task that awaits decision
    When the owner resumes the plan with the current revision
    Then the decision is recorded as resume
    And an implementation task is queued against the decision
