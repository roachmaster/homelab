# Model-route, quota, permission, and escalation recovery,
# end to end in memory: a blocked task is withheld, rerouted,
# or resumed by its owner — never silently retried — and an
# exhausted workflow can be approved by owner override.
# Bindings: tests/bdd_saga_recovery_routes.rs.

Feature: Blocked tasks recover by route, by wait, or by owner action
  Quota, permission, and auth blocks each carry their own
  recovery branch. The primary profile is withheld during its
  cooldown, a backup route can carry the task, and only the
  owner resumes a permission block.

  Scenario: A quota block cools down and the task completes on the backup route
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the primary worker profile can fail with a quota error
    When the worker ticks
    Then the event stream shows quota blocked
    And the primary profile is withheld until its reset
    When the coordinator recovers the model route
    And a backup worker ticks and completes the task
    Then the task awaits review on the backup profile
    And the correlation id is preserved across the route change

  Scenario: A permission block escalates and only the owner resume re-queues it
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the worker can fail with a permission denial
    When the worker ticks
    Then the event stream shows blocked permission
    And no automatic retry is queued
    When the owner resumes the task
    Then the event stream shows resumed and queued
    And the resume records the owner as its actor

  Scenario: An exhausted workflow approved by owner override proceeds
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And a workflow can be escalated after its review rounds are exhausted
    When the owner approves the workflow by override
    Then the override is recorded with the owner as its actor
    And the workflow proceeds to implementation
