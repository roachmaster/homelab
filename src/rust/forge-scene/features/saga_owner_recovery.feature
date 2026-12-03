# Owner recovery, end to end in memory: a permission block
# waits for the owner with no automatic retry, and an
# exhausted external workflow can be approved by owner
# override. (The owner's resume of a permission-blocked
# native task is decided through the SQL decision port —
# the same layer as incidents I-1 and I-2 — so that scenario
# is the behavior record for that layer's own suite.)
# Bindings: tests/bdd_saga_owner_recovery.rs.

Feature: Blocked and exhausted work recovers only by owner action
  Permission and authority blocks are not retryable failures.
  They wait for the owner, and the owner's action is the
  recorded cause of the recovery.

  Scenario: A permission block is left alone by the coordinator
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the store can hold a permission-blocked task with its block recorded
    When the coordinator ticks
    Then the task remains blocked on permission
    And no automatic retry is queued

  Scenario: An exhausted workflow approved by owner override proceeds
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And a workflow can be escalated after its plan revisions are exhausted
    When the owner approves the workflow by override
    Then the override is recorded with the owner as its actor
    And the workflow proceeds to implementation
